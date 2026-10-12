//! Async generator requests retain intrinsic capabilities in a FIFO. Execution
//! uses the same movable frames as synchronous generators; awaiting and queue
//! draining are interpreter continuations, not native recursive calls.
use super::*;
use generators::{Generator, ResumePoint, State};
#[path = "async_generators_code.rs"]
mod code;

#[derive(Clone, Debug)]
struct Request {
    mode: u8,
    value: JsValue,
    capability: u64,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct AwaitContinuation {
    pub(super) generator: u64,
    rejected: bool,
    draining: bool,
    epoch: u64,
}
#[derive(Clone, Debug)]
pub(super) struct AsyncGenerator {
    pub(super) execution: Generator,
    queue: VecDeque<Request>,
    draining: bool,
    waiting: bool,
    settling: bool,
    await_destination: u16,
    epoch: u64,
    tracked: bool,
}
impl AsyncGenerator {
    pub(super) fn new() -> Self {
        Self {
            execution: Generator::new(),
            queue: VecDeque::new(),
            draining: false,
            waiting: false,
            settling: false,
            await_destination: 0,
            epoch: 0,
            tracked: true,
        }
    }
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        self.execution.trace(pending);
        for request in &self.queue {
            pending.push(request.capability);
            if let JsValue::Object(id) = request.value {
                pending.push(id);
            }
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() - std::mem::size_of::<Generator>()
            + self.execution.heap_bytes()
            + self.queue.capacity() * std::mem::size_of::<Request>()
            + self
                .queue
                .iter()
                .map(|r| value_bytes(&r.value))
                .sum::<usize>()
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid async generator continuation".into())
}
fn overflow() -> JsError {
    JsError::Resource("async generator storage exhausted".into())
}
fn id(value: &JsValue) -> Result<u64, JsError> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(invalid()),
    }
}
fn clone_work(value: &JsValue) -> u64 {
    match value {
        JsValue::HostFunction(name) => name.len() as u64 + 1,
        _ => 1,
    }
}
impl JsRuntime {
    pub(super) fn is_async_generator(&self, id: u64) -> bool {
        self.get_object(id)
            .is_ok_and(|o| matches!(o.kind, ObjectKind::AsyncGenerator(_)))
    }
    fn async_generator(&self, id: u64) -> Result<&AsyncGenerator, JsError> {
        match &self.get_object(id)?.kind {
            ObjectKind::AsyncGenerator(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn async_generator_mut(&mut self, id: u64) -> Result<&mut AsyncGenerator, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::AsyncGenerator(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    pub(super) fn async_generator_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.async_generator_intrinsic == 0 {
            let function = self.builtin("[[asyncGenerator]]")?;
            self.async_generator_intrinsic = id(&function)?;
        }
        Ok(JsValue::Object(self.async_generator_intrinsic))
    }
    fn invoke_async_generator_helper(
        &mut self,
        operation: &str,
        mut args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.async_generator_helper(operation)?;
        while args.len() < 5 {
            args.push(JsValue::Undefined);
        }
        args.push(self.async_generator_intrinsic()?);
        self.invoke(helper, JsValue::Undefined, args, destination, false, host)
    }
    fn enqueue_async_generator(&mut self, generator: u64, request: Request) -> Result<(), JsError> {
        if !self.async_generator(generator)?.tracked {
            self.track_async_state(generator)?;
            self.async_generator_mut(generator)?.tracked = true;
        }
        let state = self.async_generator(generator)?;
        let old = state.queue.capacity();
        let len = state.queue.len();
        self.charge_bytes(value_bytes(&request.value))?;
        if old == len {
            self.charge(len as u64 + 1)?;
            let next = old.checked_mul(2).ok_or_else(overflow)?.max(4);
            let unit = std::mem::size_of::<Request>();
            let bytes = next.checked_mul(unit).ok_or_else(overflow)?;
            self.charge_bytes(bytes)?;
            self.async_generator_mut(generator)?
                .queue
                .try_reserve_exact(next - len)
                .map_err(|_| overflow())?;
            let actual = self.async_generator(generator)?.queue.capacity();
            self.charge_bytes((actual - next).checked_mul(unit).ok_or_else(overflow)?)?;
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(old * unit)
                .ok_or_else(invalid)?;
        }
        self.async_generator_mut(generator)?
            .queue
            .push_back(request);
        Ok(())
    }
    fn async_front_value(&mut self, generator: u64) -> Result<JsValue, JsError> {
        let value = &self
            .async_generator(generator)?
            .queue
            .front()
            .ok_or_else(invalid)?
            .value;
        let work = clone_work(value);
        let bytes = value_bytes(value);
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        Ok(self
            .async_generator(generator)?
            .queue
            .front()
            .ok_or_else(invalid)?
            .value
            .clone())
    }
    /// Move the complete executing helper segment only after capacity and
    /// continuation setup have been admitted. No collection occurs in transfer.
    fn store_async_generator_frames(
        &mut self,
        generator: u64,
        root: usize,
    ) -> Result<Option<u16>, JsError> {
        let count = self.frames.len().checked_sub(root).ok_or_else(invalid)?;
        if !self.generator(generator)?.frames.is_empty() {
            return Err(invalid());
        }
        self.charge(count as u64 + 1)?;
        self.reserve_generator_frames(generator, count)?;
        let destination = self.frames[root].destination.take();
        let mut stored = std::mem::take(&mut self.generator_mut(generator)?.frames);
        stored.extend(self.frames.drain(root..));
        self.generator_mut(generator)?.frames = stored;
        Ok(destination)
    }
    fn return_async_generator_caller(&mut self, destination: Option<u16>) {
        if let (Some(frame), Some(dst)) = (self.frames.last_mut(), destination) {
            frame.registers[dst as usize] = JsValue::Undefined;
        } else if self.frames.is_empty() {
            self.last_result = JsValue::Undefined;
        }
    }
    pub(super) fn async_generator_yield(
        &mut self,
        value: JsValue,
        point: ResumePoint,
        raw: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let (root, generator) = self.yield_context(raw)?;
        if !raw {
            let ResumePoint::Value(dst) = point else {
                return Err(invalid().into());
            };
            self.invoke_async_generator_helper(
                "yield",
                vec![JsValue::Object(generator), value],
                Some(dst),
                host,
            )?;
            return Ok(());
        }
        // Async yield* deliberately does not await IteratorValue a second time.
        let helper = self.async_generator_helper("driver")?;
        let intrinsic = self.async_generator_intrinsic()?;
        let destination = self.store_async_generator_frames(generator, root)?;
        let state = self.async_generator_mut(generator)?;
        // CompleteStep may invoke an inherited result.then getter. Keep the
        // generator executing until its capability resolve returns.
        state.execution.state = State::Executing;
        state.execution.resume = point;
        self.push_async_generator_helper(
            helper,
            intrinsic,
            vec![
                JsValue::Object(generator),
                JsValue::Boolean(true),
                value,
                JsValue::Boolean(false),
                JsValue::Boolean(false),
            ],
            destination,
        )?;
        Ok(())
    }
    fn push_async_generator_helper(
        &mut self,
        helper: JsValue,
        intrinsic: JsValue,
        mut args: Vec<JsValue>,
        destination: Option<u16>,
    ) -> Result<(), JsError> {
        let ObjectKind::Function {
            program,
            function,
            environment,
            ..
        } = self.get_object(id(&helper)?)?.kind
        else {
            return Err(invalid());
        };
        while args.len() < 5 {
            args.push(JsValue::Undefined);
        }
        args.push(intrinsic);
        match self.push_frame(
            program,
            function,
            environment,
            JsValue::Undefined,
            args,
            destination,
            None,
            FrameKind::Function,
        ) {
            Ok(()) => Ok(()),
            Err(fault) => self.handle_fault(fault),
        }
    }
    pub(super) fn finish_async_generator(
        &mut self,
        value: JsValue,
        rejected: bool,
    ) -> Result<(), JsError> {
        let generator = self
            .frames
            .last()
            .and_then(|f| f.generator)
            .ok_or_else(invalid)?;
        let helper = self.async_generator_helper("driver")?;
        let intrinsic = self.async_generator_intrinsic()?;
        let mut frame = self.frames.pop().ok_or_else(invalid)?;
        frame.generator = None;
        let destination = frame.destination;
        self.release_frame_owners(&mut frame);
        let state = self.async_generator_mut(generator)?;
        state.execution.state = State::Completed;
        state.draining = true;
        self.drop_async_generator_frames(generator)?;
        self.push_async_generator_helper(
            helper,
            intrinsic,
            vec![
                JsValue::Object(generator),
                JsValue::Boolean(true),
                value,
                JsValue::Boolean(rejected),
                JsValue::Boolean(true),
            ],
            destination,
        )
    }
    pub(super) fn async_generator_delegate(
        &mut self,
        value: JsValue,
        destination: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let read = self.iterator_intrinsic("[[iterator.read]]")?;
        let validate = self.iterator_intrinsic("[[iterator.object]]")?;
        self.invoke_async_generator_helper(
            "delegate",
            vec![value, read, validate],
            Some(destination),
            host,
        )?;
        Ok(())
    }
    pub(super) fn await_async_generator(
        &mut self,
        generator: u64,
        value: JsValue,
        destination: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        self.invoke_async_generator_helper(
            "await",
            vec![JsValue::Object(generator), value],
            Some(destination),
            host,
        )?;
        Ok(())
    }
    fn wait_async_generator(
        &mut self,
        generator: u64,
        promise: u64,
        destination: Option<u16>,
        draining: bool,
    ) -> Result<InvocationResult, Fault> {
        let epoch = self.async_generator(generator)?.epoch;
        let fulfill = self.promise_function(
            promises::Function::AsyncGeneratorAwait(AwaitContinuation {
                generator,
                rejected: false,
                draining,
                epoch,
            }),
            1,
        )?;
        let reject = self.promise_function(
            promises::Function::AsyncGeneratorAwait(AwaitContinuation {
                generator,
                rejected: true,
                draining,
                epoch,
            }),
            1,
        )?;
        if !draining {
            let (root, actual) = self.generator_root()?;
            if actual != generator {
                return Err(invalid().into());
            }
            // Reserve before installing reactions, then retain all frames before
            // the next interpreter safepoint can execute a queued reaction.
            self.reserve_generator_frames(generator, self.frames.len() - root)?;
            self.perform_promise_then(promise, fulfill, reject, None)?;
            let outer = self.store_async_generator_frames(generator, root)?;
            let state = self.async_generator_mut(generator)?;
            state.waiting = true;
            state.await_destination = destination.ok_or_else(invalid)?;
            self.return_async_generator_caller(outer);
            Ok(InvocationResult::Frame)
        } else {
            self.perform_promise_then(promise, fulfill, reject, None)?;
            self.async_generator_mut(generator)?.waiting = true;
            Ok(InvocationResult::Value(JsValue::Undefined))
        }
    }
    fn restore_async_generator_frames(
        &mut self,
        generator: u64,
        destination: Option<u16>,
    ) -> Result<usize, JsError> {
        let state = self.generator(generator)?;
        let count = state.frames.len();
        let registers = state
            .frames
            .iter()
            .map(|f| f.registers.len())
            .sum::<usize>();
        if count == 0
            || self
                .frames
                .len()
                .checked_add(count)
                .is_none_or(|n| n > self.limits.frames)
            || self
                .frames
                .iter()
                .map(|f| f.registers.len())
                .sum::<usize>()
                .checked_add(registers)
                .is_none_or(|n| n > self.limits.registers)
        {
            return Err(overflow());
        }
        self.charge(count as u64 + 1)?;
        self.reserve_active_frames(self.frames.len() + count)?;
        let root = self.frames.len();
        let mut stored = std::mem::take(&mut self.generator_mut(generator)?.frames);
        self.frames.append(&mut stored);
        self.generator_mut(generator)?.frames = stored;
        self.frames[root].destination = destination;
        self.generator_mut(generator)?.state = State::Executing;
        Ok(root)
    }
    pub(super) fn resume_async_generator_await(
        &mut self,
        continuation: AwaitContinuation,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let AwaitContinuation {
            generator,
            rejected,
            draining,
            epoch,
        } = continuation;
        if self.async_generator(generator)?.epoch != epoch {
            return Ok(InvocationResult::Value(JsValue::Undefined));
        }
        if !self.async_generator(generator)?.waiting {
            return Err(invalid().into());
        }
        self.charge_bytes(value_bytes(&value))?;
        if draining {
            self.async_generator_mut(generator)?.waiting = false;
            return self.invoke_async_generator_helper(
                "driver",
                vec![
                    JsValue::Object(generator),
                    JsValue::Boolean(true),
                    value,
                    JsValue::Boolean(rejected),
                    JsValue::Boolean(true),
                ],
                destination,
                host,
            );
        }
        let resume = self.async_generator(generator)?.await_destination;
        self.restore_async_generator_frames(generator, destination)?;
        self.async_generator_mut(generator)?.waiting = false;
        if rejected {
            self.handle_fault(Fault::Exception(value))?;
        } else {
            self.put(resume, value)?;
        }
        Ok(InvocationResult::Frame)
    }
    fn resume_async_generator_request(
        &mut self,
        generator: u64,
        destination: Option<u16>,
    ) -> Result<InvocationResult, Fault> {
        let request = self
            .async_generator(generator)?
            .queue
            .front()
            .ok_or_else(invalid)?;
        let mode = request.mode;
        let value = self.async_front_value(generator)?;
        let point = self.generator(generator)?.resume;
        self.restore_async_generator_frames(generator, destination)?;
        match point {
            ResumePoint::Start => {}
            ResumePoint::Result {
                mode: dst_mode,
                value: dst_value,
            } => {
                self.put(dst_mode, JsValue::Number(f64::from(mode)))?;
                self.put(dst_value, value)?;
            }
            ResumePoint::Value(_) => return Err(invalid().into()),
        }
        Ok(InvocationResult::Frame)
    }
    /// Cancellation never runs guest finally blocks or settles abandoned work.
    pub(super) fn cancel_async_generator(&mut self, generator: u64) {
        let result = (|| {
            let state = self.async_generator_mut(generator)?;
            state.epoch = state.epoch.checked_add(1).ok_or_else(overflow)?;
            state.tracked = false;
            state.execution.state = State::Completed;
            state.waiting = false;
            state.settling = false;
            state.draining = false;
            let queue = std::mem::take(&mut state.queue);
            let bytes = queue.capacity() * std::mem::size_of::<Request>()
                + queue.iter().map(|r| value_bytes(&r.value)).sum::<usize>();
            drop(queue);
            self.drop_async_generator_frames(generator)?;
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(bytes)
                .ok_or_else(invalid)?;
            Ok::<_, JsError>(())
        })();
        if let Err(error) = result {
            self.deferred_fault = Some(error);
        }
    }
    fn drop_async_generator_frames(&mut self, generator: u64) -> Result<(), JsError> {
        let mut frames = std::mem::take(&mut self.generator_mut(generator)?.frames);
        let bytes = frames.capacity() * std::mem::size_of::<Frame>();
        for frame in &mut frames {
            frame.generator = None;
            self.release_frame_owners(frame);
        }
        drop(frames);
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        Ok(())
    }
    pub(super) fn call_async_generator_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name != "[[asyncGenerator]]" {
            let mode = match name {
                "AsyncGenerator.prototype.next" => 0,
                "AsyncGenerator.prototype.throw" => 1,
                "AsyncGenerator.prototype.return" => 2,
                _ => return Err(invalid().into()),
            };
            let promise = self.new_intrinsic_promise()?;
            let capability = self.resolving_capability(promise)?;
            return self.invoke_async_generator_helper(
                "request",
                vec![
                    this,
                    JsValue::Number(mode as f64),
                    args.into_iter().next().unwrap_or(JsValue::Undefined),
                    JsValue::Object(capability),
                ],
                destination,
                host,
            );
        }
        let Some(JsValue::String(units)) = args.first() else {
            return Err(invalid().into());
        };
        if units.len() > 32 {
            return Err(invalid().into());
        }
        self.charge(units.len() as u64 + 1 + args.iter().map(clone_work).sum::<u64>() * 3)?;
        self.charge_bytes(units.len() * 3 + args.iter().map(value_bytes).sum::<usize>() * 3)?;
        let operation = String::from_utf16(units).map_err(|_| invalid())?;
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let value = match operation.as_str() {
            "enqueue" => {
                let generator = match arg(1) {
                    JsValue::Object(id) if self.is_async_generator(id) => id,
                    _ => {
                        return Err(JsException::type_error(
                            "async generator method receiver has no generator slots",
                        )
                        .into());
                    }
                };
                let JsValue::Number(mode) = arg(2) else {
                    return Err(invalid().into());
                };
                self.enqueue_async_generator(
                    generator,
                    Request {
                        mode: mode as u8,
                        value: arg(3),
                        capability: id(&arg(4))?,
                    },
                )?;
                JsValue::Undefined
            }
            "capPromise" | "capResolve" | "capReject" => {
                let (promise, resolve, reject) = self.promise_capability_parts(&arg(1))?;
                match operation.as_str() {
                    "capPromise" => promise,
                    "capResolve" => resolve,
                    _ => reject,
                }
            }
            "driver" => {
                return self.invoke_async_generator_helper(
                    "driver",
                    vec![arg(1)],
                    destination,
                    host,
                );
            }
            "action" => {
                let generator = id(&arg(1))?;
                let state = self.async_generator(generator)?;
                if state.waiting
                    || state.settling
                    || state.execution.state == State::Executing
                    || state.queue.is_empty()
                {
                    if state.draining && !state.waiting && state.queue.is_empty() {
                        self.async_generator_mut(generator)?.draining = false;
                    }
                    JsValue::Number(0.0)
                } else {
                    let mode = state.queue.front().ok_or_else(invalid)?.mode;
                    if state.execution.state == State::Start && mode != 0 {
                        self.charge(state.execution.frames.len() as u64 + 1)?;
                        self.drop_async_generator_frames(generator)?;
                        let state = self.async_generator_mut(generator)?;
                        state.execution.state = State::Completed;
                        state.draining = true;
                    }
                    if self.generator(generator)?.state == State::Completed {
                        let state = self.async_generator_mut(generator)?;
                        state.draining = true;
                        if mode == 2 {
                            state.waiting = true;
                        }
                        JsValue::Number(if mode == 2 { 2.0 } else { 3.0 })
                    } else {
                        JsValue::Number(1.0)
                    }
                }
            }
            "resume" => return self.resume_async_generator_request(id(&arg(1))?, destination),
            "frontValue" => self.async_front_value(id(&arg(1))?)?,
            "frontThrow" => JsValue::Boolean(
                self.async_generator(id(&arg(1))?)?
                    .queue
                    .front()
                    .ok_or_else(invalid)?
                    .mode
                    == 1,
            ),
            "takeCap" => {
                let state = self.async_generator_mut(id(&arg(1))?)?;
                let request = state.queue.pop_front().ok_or_else(invalid)?;
                state.settling = true;
                JsValue::Object(request.capability)
            }
            "settled" => {
                let state = self.async_generator_mut(id(&arg(1))?)?;
                state.settling = false;
                if !arg(2).is_truthy() {
                    state.execution.state = State::Yield;
                }
                JsValue::Undefined
            }
            "result" => self.generator_result(arg(1), arg(2).is_truthy())?,
            "resolve" => {
                return self.promise_resolve(
                    JsValue::Object(self.promise_constructor),
                    arg(1),
                    destination,
                    host,
                );
            }
            "wait" | "waitReturn" => {
                return self.wait_async_generator(
                    id(&arg(1))?,
                    id(&arg(2))?,
                    destination,
                    operation == "waitReturn",
                );
            }
            "returnFailed" => {
                self.async_generator_mut(id(&arg(1))?)?.waiting = false;
                JsValue::Undefined
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
}

#[cfg(test)]
#[path = "async_generators_tests.rs"]
mod tests;
