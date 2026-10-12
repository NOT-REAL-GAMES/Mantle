//! Stackless synchronous generators. Suspensions move VM frames, never clone
//! their registers, environments, pending completions, or native owners.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use array_like::Code;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Start,
    Yield,
    Executing,
    Completed,
}
#[derive(Clone, Copy, Debug)]
pub(super) enum ResumePoint {
    Start,
    Value(u16),
    Result { mode: u16, value: u16 },
}
#[derive(Clone, Debug)]
pub(super) struct Generator {
    pub(super) state: State,
    pub(super) frames: Vec<Frame>,
    pub(super) resume: ResumePoint,
}
impl Generator {
    pub(super) fn new() -> Self {
        Self {
            state: State::Executing,
            frames: Vec::new(),
            resume: ResumePoint::Start,
        }
    }
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        for frame in &self.frames {
            trace_frame(frame, pending);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        self.frames.iter().fold(
            std::mem::size_of::<Self>() + self.frames.capacity() * std::mem::size_of::<Frame>(),
            |n, frame| n.saturating_add(frame_heap_bytes(frame)),
        )
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid generator execution state".into())
}
fn overflow() -> JsError {
    JsError::Resource("generator frame storage exhausted".into())
}

/// The same retained frame representation is counted whether active or suspended.
pub(super) fn frame_heap_bytes(frame: &Frame) -> usize {
    let mut bytes = std::mem::size_of_val(&frame.spread_state)
        + std::mem::size_of_val(&frame.binary_scratch)
        + std::mem::size_of_val(&frame.typed_list)
        + std::mem::size_of_val(&frame.bigint_scratch)
        + std::mem::size_of_val(&frame.typed_method_scratch)
        + std::mem::size_of_val(&frame.array_copy_scratch)
        + std::mem::size_of_val(&frame.generator)
        + std::mem::size_of_val(&frame.async_state)
        + std::mem::size_of_val(&frame.promise_combinator_finish)
        + std::mem::size_of_val(&frame.iterator_helper_active)
        + std::mem::size_of_val(&frame.pending_class_init)
        + std::mem::size_of_val(&frame.caught_origin)
        + std::mem::size_of_val(&frame.incoming_arguments)
        + std::mem::size_of_val(&frame.parameters)
        + frame.handlers.capacity() * std::mem::size_of::<Handler>()
        + frame.scopes.capacity() * std::mem::size_of::<u64>()
        + frame
            .caught_origin
            .as_ref()
            .map_or(0, |(url, _)| url.capacity())
        + value_bytes(&frame.this)
        + frame.constructed.as_ref().map_or(0, value_bytes)
        + (frame.registers.capacity() - frame.registers.len()) * std::mem::size_of::<JsValue>();
    if frame.parameters.is_some() {
        bytes += std::mem::size_of::<parameters::ParameterState>();
    }
    if let Some(values) = &frame.incoming_arguments {
        bytes += (values.capacity() - values.len()) * std::mem::size_of::<JsValue>();
        for value in values {
            bytes = bytes.saturating_add(value_bytes(value));
        }
    }
    for handler in &frame.handlers {
        if let HandlerKind::ActiveFinally(completion) = &handler.kind {
            bytes = bytes.saturating_add(completion_bytes(completion));
        }
    }
    for value in &frame.registers {
        bytes = bytes.saturating_add(value_bytes(value));
    }
    bytes
}
pub(super) fn trace_frame(frame: &Frame, pending: &mut Vec<u64>) {
    pending.extend([frame.environment, frame.variable_environment, frame.context]);
    pending.extend(frame.spread_state);
    pending.extend(frame.binary_scratch);
    pending.extend(frame.typed_list);
    pending.extend(frame.bigint_scratch);
    pending.extend(frame.typed_method_scratch);
    pending.extend(frame.array_copy_scratch);
    pending.extend(frame.generator);
    pending.extend(frame.async_state);
    pending.extend(frame.promise_combinator_finish);
    pending.extend(frame.iterator_helper_active);
    pending.extend(frame.super_return);
    if let Some((class, receiver)) = frame.pending_class_init {
        pending.extend([class, receiver]);
    }
    pending.extend(frame.scopes.iter().copied());
    if let Some(state) = &frame.parameters {
        state.trace(pending);
    }
    let visit = |value: &JsValue, pending: &mut Vec<u64>| {
        if let JsValue::Object(id) = value {
            pending.push(*id);
        }
    };
    if let Some(values) = &frame.incoming_arguments {
        for value in values {
            visit(value, pending);
        }
    }
    for handler in &frame.handlers {
        pending.push(handler.environment);
        if let HandlerKind::ActiveFinally(
            Completion::Return(value)
            | Completion::GeneratorReturn(value)
            | Completion::Throw { value, .. },
        ) = &handler.kind
        {
            visit(value, pending);
        }
    }
    visit(&frame.this, pending);
    if let Some(value) = &frame.constructed {
        visit(value, pending);
    }
    for value in &frame.registers {
        visit(value, pending);
    }
}
impl JsRuntime {
    pub(super) fn generator(&self, id: u64) -> Result<&Generator, JsError> {
        match &self.get_object(id)?.kind {
            ObjectKind::Generator(state) => Ok(state),
            ObjectKind::AsyncGenerator(state) => Ok(&state.execution),
            _ => Err(invalid()),
        }
    }
    pub(super) fn generator_mut(&mut self, id: u64) -> Result<&mut Generator, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::Generator(state) => Ok(state),
            ObjectKind::AsyncGenerator(state) => Ok(&mut state.execution),
            _ => Err(invalid()),
        }
    }
    pub(super) fn generator_root(&self) -> Result<(usize, u64), JsError> {
        self.frames
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, f)| f.generator.map(|g| (i, g)))
            .ok_or_else(invalid)
    }
    pub(super) fn generator_result(
        &mut self,
        value: JsValue,
        done: bool,
    ) -> Result<JsValue, JsError> {
        let value_result = self.ordinary()?;
        let JsValue::Object(id) = value_result else {
            unreachable!()
        };
        self.own_set(id, key("value"), value)?;
        self.own_set(id, key("done"), JsValue::Boolean(done))?;
        Ok(value_result)
    }
    pub(super) fn reserve_generator_frames(
        &mut self,
        id: u64,
        count: usize,
    ) -> Result<(), JsError> {
        let old = self.generator(id)?.frames.capacity();
        if old >= count {
            return Ok(());
        }
        let unit = std::mem::size_of::<Frame>();
        let bytes = count.checked_mul(unit).ok_or_else(overflow)?;
        if let Err(error) = self.charge_bytes(bytes) {
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(bytes)
                .ok_or_else(invalid)?;
            return Err(error);
        }
        let frames = &mut self.generator_mut(id)?.frames;
        if frames.try_reserve_exact(count - frames.len()).is_err() {
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(bytes)
                .ok_or_else(invalid)?;
            return Err(overflow());
        }
        let actual = self.generator(id)?.frames.capacity();
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(old * unit)
            .ok_or_else(invalid)?;
        self.charge_bytes((actual - count).checked_mul(unit).ok_or_else(overflow)?)
    }
    /// Active and suspended frame vectors both retain real capacity. Admission
    /// includes replacement overlap before reserve; frame payloads are moved.
    pub(super) fn reserve_active_frames(&mut self, count: usize) -> Result<(), JsError> {
        let old = self.frames.capacity();
        if old >= count {
            return Ok(());
        }
        let capacity = count.max(old.saturating_mul(2)).min(self.limits.frames);
        let unit = std::mem::size_of::<Frame>();
        let bytes = capacity.checked_mul(unit).ok_or_else(overflow)?;
        if let Err(error) = self.charge_bytes(bytes) {
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(bytes)
                .ok_or_else(invalid)?;
            return Err(error);
        }
        if self
            .frames
            .try_reserve_exact(capacity - self.frames.len())
            .is_err()
        {
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(bytes)
                .ok_or_else(invalid)?;
            return Err(overflow());
        }
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(old * unit)
            .ok_or_else(invalid)?;
        self.charge_bytes(
            (self.frames.capacity() - capacity)
                .checked_mul(unit)
                .ok_or_else(overflow)?,
        )
    }
    pub(super) fn yield_context(&self, private: bool) -> Result<(usize, u64), JsError> {
        let (root, id) = self.generator_root()?;
        let frame = self.frames.last().ok_or_else(invalid)?;
        let trusted =
            self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64)) != 0;
        if private {
            if !trusted {
                return Err(JsError::Verification(
                    "private generator continuation outside trusted helper".into(),
                ));
            }
        } else {
            let definition =
                &self.programs[frame.program as usize].functions[frame.function as usize];
            if self.frames.len() - 1 != root
                && (!definition.arrow || frame.context != self.frames[root].context)
            {
                return Err(JsError::Verification(
                    "yield outside its generator lexical context".into(),
                ));
            }
        }
        Ok((root, id))
    }
    pub(super) fn generator_return(&mut self, value: JsValue) -> Result<(), JsError> {
        self.yield_context(true)?;
        self.resume_completion(Completion::GeneratorReturn(value))
    }
    pub(super) fn generator_start(&mut self) -> Result<(), Fault> {
        let frame = self.frames.last().ok_or_else(invalid)?;
        if frame.parameters.is_some()
            || frame.generator.is_some()
            || !self.programs[frame.program as usize].functions[frame.function as usize].generator
        {
            return Err(invalid().into());
        }
        let Some(HeapEntry::FunctionContext {
            function: Some(function),
            ..
        }) = self.heap.get(&frame.context)
        else {
            return Err(invalid().into());
        };
        let asynchronous =
            self.programs[frame.program as usize].functions[frame.function as usize].async_function;
        let default_prototype = if asynchronous {
            self.async_generator_prototype
        } else {
            self.generator_prototype
        };
        let object = self.get_object(*function)?;
        // Generator functions always have a nonconfigurable own data prototype.
        // Its value is mutable, but its Get cannot invoke a guest accessor.
        self.charge((object.properties.len() as u64).saturating_mul(10))?;
        let frame = self.frames.last().ok_or_else(invalid)?;
        let Some(HeapEntry::FunctionContext {
            function: Some(function),
            ..
        }) = self.heap.get(&frame.context)
        else {
            return Err(invalid().into());
        };
        let prototype =
            self.get_object(*function)?.properties.iter().find(|p| {
                p.key.as_string() == Some(&[112, 114, 111, 116, 111, 116, 121, 112, 101])
            });
        let prototype = match prototype {
            Some(p) if !p.accessor => match &p.value {
                JsValue::Object(id) => {
                    self.get_object(*id)?;
                    *id
                }
                JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native generator prototype is unsupported",
                    )
                    .into());
                }
                _ => default_prototype,
            },
            _ => return Err(invalid().into()),
        };
        let object = self.object(
            if asynchronous {
                ObjectKind::AsyncGenerator(Box::new(async_generators::AsyncGenerator::new()))
            } else {
                ObjectKind::Generator(Box::new(Generator::new()))
            },
            Some(prototype),
        )?;
        let JsValue::Object(id) = object else {
            unreachable!()
        };
        if asynchronous {
            self.track_async_state(id)?;
        }
        self.frames.last_mut().ok_or_else(invalid)?.generator = Some(id);
        self.suspend_generator(id, self.frames.len() - 1, ResumePoint::Start, object)?;
        Ok(())
    }
    fn suspend_generator(
        &mut self,
        id: u64,
        root: usize,
        resume: ResumePoint,
        result: JsValue,
    ) -> Result<(), JsError> {
        if self.generator(id)?.state != State::Executing || !self.generator(id)?.frames.is_empty() {
            return Err(invalid());
        }
        let count = self.frames.len().checked_sub(root).ok_or_else(invalid)?;
        self.charge(count as u64)?;
        self.reserve_generator_frames(id, count)?;
        let result = if self.frames[root].typeof_return {
            JsValue::string(self.type_of(&result))
        } else {
            result
        };
        self.charge_bytes(value_bytes(&result).saturating_sub(std::mem::size_of::<JsValue>()))?;
        let destination = self.frames[root].destination.take();
        self.frames[root].typeof_return = false;
        // Both owners remain rooted until all fallible admission has finished.
        let mut stored = std::mem::take(&mut self.generator_mut(id)?.frames);
        stored.extend(self.frames.drain(root..));
        let state = self.generator_mut(id)?;
        state.frames = stored;
        state.resume = resume;
        state.state = if matches!(resume, ResumePoint::Start) {
            State::Start
        } else {
            State::Yield
        };
        if let (Some(frame), Some(dst)) = (self.frames.last_mut(), destination) {
            frame.registers[usize::from(dst)] = result;
        } else if self.frames.is_empty() {
            self.last_result = result;
        }
        Ok(())
    }
    pub(super) fn generator_yield(
        &mut self,
        value: JsValue,
        resume: ResumePoint,
        raw: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let (root, id) = self.yield_context(raw)?;
        if self.is_async_generator(id) {
            return self.async_generator_yield(value, resume, raw, host);
        }
        let result = if raw {
            value
        } else {
            self.generator_result(value, false)?
        };
        self.suspend_generator(id, root, resume, result)?;
        Ok(())
    }
    /// Drop native owners when any active/suspended execution is abandoned.
    pub(super) fn release_frame_owners(&mut self, frame: &mut Frame) {
        if let Some(id) = frame.iterator_helper_active.take() {
            self.release_iterator_helper_active(id);
        }
        if let Some(id) = frame.promise_combinator_finish.take() {
            self.release_combinator_finish(id);
        }
        if let Some(state) = frame.parameters.take() {
            self.release_parameters(*state);
        }
        if let Some(state) = frame.spread_state.take() {
            self.release_object_spread(state);
        }
        if let Some(state) = frame.binary_scratch.take() {
            self.release_binary_scratch(state);
        }
        if let Some(state) = frame.typed_list.take() {
            self.release_typed_list(state);
        }
        if let Some(state) = frame.bigint_scratch.take() {
            self.release_bigint_scratch(state);
        }
        if let Some(state) = frame.typed_method_scratch.take() {
            self.release_typed_method_scratch(state);
        }
        if let Some(state) = frame.array_copy_scratch.take() {
            self.release_array_copy_scratch(state);
        }
        if let Some(id) = frame.generator.take() {
            self.complete_generator(id);
        }
    }
    pub(super) fn complete_generator(&mut self, id: u64) {
        if self.is_async_generator(id) {
            self.cancel_async_generator(id);
            return;
        }
        let result = (|| {
            let state = self.generator_mut(id)?;
            state.state = State::Completed;
            let mut frames = std::mem::take(&mut state.frames);
            let bytes = frames
                .capacity()
                .checked_mul(std::mem::size_of::<Frame>())
                .ok_or_else(overflow)?;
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
            Ok::<_, JsError>(())
        })();
        if let Err(error) = result {
            self.deferred_fault = Some(error);
        }
    }
    pub(super) fn call_generator_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        _host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let JsValue::Object(id) = this else {
            return Err(
                JsException::type_error("generator method receiver is not a generator").into(),
            );
        };
        if !matches!(self.get_object(id)?.kind, ObjectKind::Generator(_)) {
            return Err(
                JsException::type_error("generator method receiver is not a generator").into(),
            );
        }
        let mode = match name {
            "Generator.prototype.next" => 0,
            "Generator.prototype.throw" => 1,
            "Generator.prototype.return" => 2,
            _ => return Err(invalid().into()),
        };
        let state = self.generator(id)?.state;
        if state == State::Executing {
            return Err(JsException::type_error("generator is already executing").into());
        }
        let value = args.into_iter().next().unwrap_or(JsValue::Undefined);
        if state == State::Completed || (state == State::Start && mode != 0) {
            self.complete_generator(id);
            if mode == 1 {
                return Err(Fault::Exception(value));
            }
            return Ok(InvocationResult::Value(self.generator_result(
                if mode == 2 { value } else { JsValue::Undefined },
                true,
            )?));
        }
        let count = self.generator(id)?.frames.len();
        let registers = self
            .generator(id)?
            .frames
            .iter()
            .map(|f| f.registers.len())
            .sum::<usize>();
        self.charge(count as u64)?;
        if self
            .frames
            .len()
            .checked_add(count)
            .is_none_or(|n| n > self.limits.frames)
        {
            return Err(JsError::Resource("call frame limit exceeded".into()).into());
        }
        if self
            .frames
            .iter()
            .map(|f| f.registers.len())
            .sum::<usize>()
            .checked_add(registers)
            .is_none_or(|n| n > self.limits.registers)
        {
            return Err(JsError::Resource("register limit exceeded".into()).into());
        }
        self.charge_bytes(value_bytes(&value))?;
        let origin_bytes = if mode == 1 {
            self.diagnostic_origin().map_or(0, |(url, _)| url.len())
        } else {
            0
        };
        self.charge_bytes(origin_bytes)?;
        let origin = if mode == 1 {
            self.diagnostic_origin()
                .map(|(url, loc)| (url.to_owned(), loc))
                .unwrap_or_default()
        } else {
            Default::default()
        };
        self.reserve_active_frames(self.frames.len() + count)?;
        let root = self.frames.len();
        let state = self.generator_mut(id)?;
        let point = state.resume;
        state.state = State::Executing;
        let mut stored = std::mem::take(&mut state.frames);
        self.frames.append(&mut stored);
        self.generator_mut(id)?.frames = stored;
        self.frames.get_mut(root).ok_or_else(invalid)?.destination = destination;
        match point {
            ResumePoint::Start => {}
            ResumePoint::Result {
                mode: mode_register,
                value: dst,
            } => {
                self.put(mode_register, JsValue::Number(f64::from(mode)))?;
                self.put(dst, value)?;
            }
            ResumePoint::Value(dst) => match mode {
                0 => self.put(dst, value)?,
                1 => self.resume_completion(Completion::Throw {
                    value,
                    source_url: origin.0,
                    location: origin.1,
                })?,
                _ => self.resume_completion(Completion::GeneratorReturn(value))?,
            },
        }
        Ok(InvocationResult::Frame)
    }
    pub(super) fn generator_delegate(
        &mut self,
        value: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let (_, generator) = self.yield_context(false)?;
        if self.is_async_generator(generator) {
            return self.async_generator_delegate(value, dst, host);
        }
        let helper = self.generator_delegate_helper()?;
        let read = self.iterator_intrinsic("[[iterator.read]]")?;
        let validate = self.iterator_intrinsic("[[iterator.object]]")?;
        match self.invoke(
            helper,
            JsValue::Undefined,
            vec![value, read, validate],
            Some(dst),
            false,
            host,
        )? {
            InvocationResult::Frame => {}
            InvocationResult::Value(value) => self.put(dst, value)?,
        }
        Ok(())
    }
    fn generator_delegate_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[GeneratorDelegation]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(Vec::new());
        for (dst, name) in ["iterable", "read", "validate"].iter().enumerate() {
            c.emit(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        c.constant(3, C::Undefined);
        c.emit(I::GetIterator { dst: 0, value: 0 });
        c.constant(4, C::Number(1.0));
        c.call(5, 1, 3, &[0, 4]); // iterator
        c.constant(4, C::Number(2.0));
        c.call(6, 1, 3, &[0, 4]); // captured next
        c.constant(7, C::Number(0.0));
        c.constant(8, C::Undefined); // received kind/value
        let again = c.at();
        c.constant(9, C::Number(0.0));
        c.binary(10, B::StrictEqual, 7, 9);
        let not_next = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.call(11, 6, 5, &[8]);
        let next_done = c.jump();
        c.patch(not_next, c.at());
        c.constant(9, C::Number(1.0));
        c.binary(10, B::StrictEqual, 7, 9);
        let return_branch = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.constant(4, C::String(key("throw").into()));
        c.get(12, 5, 4);
        let throw_missing = emit_nullish(&mut c, 12, 10, 9);
        c.call(11, 12, 5, &[8]);
        let throw_done = c.jump();
        let missing = c.at();
        for jump in throw_missing {
            c.patch(jump, missing);
        }
        let close = c.emit(I::PushFinally { target: 0 });
        let run = c.emit(I::RunFinally { resume: 0 });
        let close_at = c.at();
        c.patch(close, close_at);
        c.emit(I::IteratorClose { iterator: 0 });
        c.emit(I::EndFinally);
        let after = c.at();
        if let I::RunFinally { resume } = &mut c.0[run] {
            *resume = after;
        }
        c.emit(I::ThrowTypeError {
            message: "delegated iterator has no throw method".into(),
        });
        c.patch(return_branch, c.at());
        c.constant(4, C::String(key("return").into()));
        c.get(12, 5, 4);
        let return_missing = emit_nullish(&mut c, 12, 10, 9);
        c.call(11, 12, 5, &[8]);
        let return_done = c.jump();
        let missing = c.at();
        for jump in return_missing {
            c.patch(jump, missing);
        }
        c.emit(I::GeneratorReturn { value: 8 });
        let completed = c.at();
        for jump in [next_done, throw_done, return_done] {
            c.patch(jump, completed);
        }
        c.call(11, 2, 3, &[11]);
        c.constant(4, C::String(key("done").into()));
        c.get(10, 11, 4);
        let yielding = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.constant(4, C::String(key("value").into()));
        c.get(8, 11, 4);
        c.constant(9, C::Number(2.0));
        c.binary(10, B::StrictEqual, 7, 9);
        let normal = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.emit(I::GeneratorReturn { value: 8 });
        c.patch(normal, c.at());
        c.ret(8);
        c.patch(yielding, c.at());
        c.emit(I::YieldResult {
            mode: 7,
            value: 8,
            result: 11,
        });
        c.emit(I::Jump { target: again });
        self.save_helper(
            name.into(),
            vec!["iterable".into(), "read".into(), "validate".into()],
            c.0,
            13,
        )
    }
}
/// Return unconditional jump sites for undefined/null, without coercion.
fn emit_nullish(c: &mut Code, input: u16, test: u16, scratch: u16) -> [usize; 2] {
    c.constant(scratch, C::Undefined);
    c.binary(test, B::StrictEqual, input, scratch);
    let non_undefined = c.emit(I::JumpIfFalse {
        condition: test,
        target: 0,
    });
    let undefined = c.jump();
    c.patch(non_undefined, c.at());
    c.constant(scratch, C::Null);
    c.binary(test, B::StrictEqual, input, scratch);
    let non_null = c.emit(I::JumpIfFalse {
        condition: test,
        target: 0,
    });
    let null = c.jump();
    c.patch(non_null, c.at());
    [undefined, null]
}
