//! Ordinary async execution reuses interpreter frames. Await transfers ownership
//! of the entire lexical helper segment; no native stack survives suspension.
use super::*;
#[derive(Clone, Debug)]
pub(super) struct AsyncState {
    promise: u64,
    frames: Vec<Frame>,
    resume: u16,
    waiting: bool,
    completed: bool,
}
impl AsyncState {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        pending.push(self.promise);
        for frame in &self.frames {
            generators::trace_frame(frame, pending);
        }
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.frames.capacity() * std::mem::size_of::<Frame>()
            + self
                .frames
                .iter()
                .map(generators::frame_heap_bytes)
                .sum::<usize>()
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid async execution state".into())
}
fn overflow() -> JsError {
    JsError::Resource("async frame storage exhausted".into())
}
impl JsRuntime {
    fn async_state(&self, id: u64) -> Result<&AsyncState, JsError> {
        match self.heap.get(&id) {
            Some(HeapEntry::AsyncState(state)) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn async_state_mut(&mut self, id: u64) -> Result<&mut AsyncState, JsError> {
        match self.heap.get_mut(&id) {
            Some(HeapEntry::AsyncState(state)) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn new_async_state(&mut self, promise: u64) -> Result<u64, JsError> {
        self.charge_bytes(std::mem::size_of::<AsyncState>())?;
        let id = self.allocate(HeapEntry::AsyncState(Box::new(AsyncState {
            promise,
            frames: Vec::new(),
            resume: 0,
            waiting: false,
            completed: false,
        })))?;
        self.track_async_state(id)?;
        Ok(id)
    }
    pub(super) fn track_async_state(&mut self, id: u64) -> Result<(), JsError> {
        let old = self.async_states.capacity();
        let len = self.async_states.len();
        if old == len {
            self.charge(len as u64 + 1)?;
            let next = old.saturating_mul(2).max(4);
            let bytes = next
                .checked_mul(std::mem::size_of::<u64>())
                .ok_or_else(overflow)?;
            self.charge_bytes(bytes)?;
            self.async_states
                .try_reserve_exact(next - len)
                .map_err(|_| overflow())?;
            self.charge_bytes((self.async_states.capacity() - next) * std::mem::size_of::<u64>())?;
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(old * std::mem::size_of::<u64>())
                .ok_or_else(invalid)?;
        }
        self.async_states.push(id);
        Ok(())
    }
    pub(super) fn invoke_async(
        &mut self,
        function: u64,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let promise = self.new_intrinsic_promise()?;
        let state = self.new_async_state(promise)?;
        // The capability exists before any parameter/declaration initialization.
        match self.invoke_guest_prepared(function, this, args, destination, None, None, host) {
            Ok(InvocationResult::Frame) => {
                self.frames.last_mut().ok_or_else(invalid)?.async_state = Some(state);
                Ok(InvocationResult::Frame)
            }
            Ok(InvocationResult::Value(_)) => Err(invalid().into()),
            Err(fault) => {
                let error = self.fault_value(fault)?;
                self.async_state_mut(state)?.completed = true;
                self.forget_async(state)?;
                self.invoke_promise_helper(
                    "asyncRejected",
                    vec![JsValue::Object(promise), error],
                    destination,
                    host,
                )
            }
        }
    }
    /// Starts a module body that awaits at its top level. Like an async
    /// function call, the result is the promise of the body's completion.
    pub(super) fn start_async_module(
        &mut self,
        program: u32,
        function: u32,
        environment: u64,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let promise = self.new_intrinsic_promise()?;
        let state = self.new_async_state(promise)?;
        self.modules.entering = Some(environment);
        match self.push_frame(
            program,
            function,
            self.global_env,
            JsValue::Undefined,
            Vec::new(),
            destination,
            None,
            FrameKind::Module,
        ) {
            Ok(()) => {
                self.frames.last_mut().ok_or_else(invalid)?.async_state = Some(state);
                Ok(InvocationResult::Frame)
            }
            Err(fault) => {
                let error = self.fault_value(fault)?;
                self.async_state_mut(state)?.completed = true;
                self.forget_async(state)?;
                self.invoke_promise_helper(
                    "asyncRejected",
                    vec![JsValue::Object(promise), error],
                    destination,
                    host,
                )
            }
        }
    }
    fn forget_async(&mut self, id: u64) -> Result<(), JsError> {
        self.charge(self.async_states.len() as u64 + 1)?;
        self.async_states.retain(|entry| *entry != id);
        Ok(())
    }
    fn async_context(&self) -> Result<(usize, u64), JsError> {
        let (root, id) = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, f)| f.async_state.map(|id| (i, id)))
            .ok_or_else(invalid)?;
        let frame = self.frames.last().ok_or_else(invalid)?;
        let definition = &self.programs[frame.program as usize].functions[frame.function as usize];
        if self.frames.len() - 1 != root
            && (self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64))
                == 0)
            && (!definition.arrow || frame.context != self.frames[root].context)
        {
            return Err(JsError::Verification(
                "await outside its async lexical context".into(),
            ));
        }
        Ok((root, id))
    }
    pub(super) fn await_value(
        &mut self,
        destination: u16,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        // The nearest owning context wins (an ordinary async function called by
        // an async generator has its own independent Promise and suspension).
        if let Some((root, generator)) = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, f)| {
                if f.async_state.is_some() {
                    Some((i, None))
                } else {
                    f.generator.map(|id| (i, Some(id)))
                }
            })
            .and_then(|(i, g)| g.map(|g| (i, g)))
            && self.is_async_generator(generator)
        {
            let frame = self.frames.last().ok_or_else(invalid)?;
            let definition =
                &self.programs[frame.program as usize].functions[frame.function as usize];
            let trusted = self.helper_programs[frame.program as usize / 64]
                & (1 << (frame.program % 64))
                != 0;
            if self.frames.len() - 1 != root
                && !trusted
                && (!definition.arrow || frame.context != self.frames[root].context)
            {
                return Err(JsError::Verification(
                    "await outside its async generator context".into(),
                )
                .into());
            }
            return self.await_async_generator(generator, value, destination, host);
        }
        let (_, state) = self.async_context()?;
        match self.invoke_promise_helper(
            "asyncAwait",
            vec![JsValue::Object(state), value],
            Some(destination),
            host,
        )? {
            InvocationResult::Frame => Ok(()),
            InvocationResult::Value(_) => Err(invalid().into()),
        }
    }
    pub(super) fn suspend_async(
        &mut self,
        id: u64,
        promise: u64,
        destination: Option<u16>,
    ) -> Result<InvocationResult, Fault> {
        let frame = self.frames.last().ok_or_else(invalid)?;
        if self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64)) == 0 {
            return Err(invalid().into());
        }
        let root = self
            .frames
            .iter()
            .position(|f| f.async_state == Some(id))
            .ok_or_else(invalid)?;
        let state = self.async_state(id)?;
        if state.waiting || state.completed || !state.frames.is_empty() {
            return Err(invalid().into());
        }
        let returned = JsValue::Object(state.promise);
        let count = self.frames.len() - root;
        let old = state.frames.capacity();
        self.charge(count as u64 + 1)?;
        if old < count {
            let bytes = count
                .checked_mul(std::mem::size_of::<Frame>())
                .ok_or_else(overflow)?;
            self.charge_bytes(bytes)?;
            self.async_state_mut(id)?
                .frames
                .try_reserve_exact(count)
                .map_err(|_| overflow())?;
            let actual = self.async_state(id)?.frames.capacity();
            self.charge_bytes((actual - count) * std::mem::size_of::<Frame>())?;
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(old * std::mem::size_of::<Frame>())
                .ok_or_else(invalid)?;
        }
        let fulfill = self.promise_function(
            promises::Function::Await {
                state: id,
                rejected: false,
            },
            1,
        )?;
        let reject = self.promise_function(
            promises::Function::Await {
                state: id,
                rejected: true,
            },
            1,
        )?;
        // Queue first while all active frames still root the state. No job can
        // execute and no collection occurs until the transfer is complete.
        self.perform_promise_then(promise, fulfill, reject, None)?;
        let returned = if self.frames[root].typeof_return {
            JsValue::string(self.type_of(&returned))
        } else {
            returned
        };
        self.charge_bytes(value_bytes(&returned))?;
        let outer_destination = self.frames[root].destination.take();
        self.frames[root].typeof_return = false;
        let mut stored = std::mem::take(&mut self.async_state_mut(id)?.frames);
        stored.extend(self.frames.drain(root..));
        let state = self.async_state_mut(id)?;
        state.frames = stored;
        state.waiting = true;
        state.resume = destination.ok_or_else(invalid)?;
        if let (Some(parent), Some(dst)) = (self.frames.last_mut(), outer_destination) {
            parent.registers[dst as usize] = returned;
        } else if self.frames.is_empty() {
            self.last_result = returned;
        }
        Ok(InvocationResult::Frame)
    }
    pub(super) fn resume_async(
        &mut self,
        id: u64,
        value: JsValue,
        rejected: bool,
        destination: Option<u16>,
    ) -> Result<InvocationResult, Fault> {
        let state = self.async_state(id)?;
        if state.completed {
            return Ok(InvocationResult::Value(JsValue::Undefined));
        }
        if !state.waiting || state.frames.is_empty() {
            return Err(invalid().into());
        }
        let count = state.frames.len();
        let registers = state
            .frames
            .iter()
            .map(|f| f.registers.len())
            .sum::<usize>();
        if self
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
            return Err(overflow().into());
        }
        self.charge(count as u64 + 1)?;
        self.charge_bytes(value_bytes(&value))?;
        self.reserve_active_frames(self.frames.len() + count)?;
        let root = self.frames.len();
        let mut stored = std::mem::take(&mut self.async_state_mut(id)?.frames);
        self.frames.append(&mut stored);
        let state = self.async_state_mut(id)?;
        state.frames = stored;
        state.waiting = false;
        let resume = state.resume;
        self.frames[root].destination = destination;
        if rejected {
            self.handle_fault(Fault::Exception(value))?;
        } else {
            self.put(resume, value)?;
        }
        Ok(InvocationResult::Frame)
    }
    /// Called only after normal completion has crossed all guest handlers.
    pub(super) fn finish_async(&mut self, value: JsValue, rejected: bool) -> Result<(), JsError> {
        let frame = self.frames.last().ok_or_else(invalid)?;
        let id = frame.async_state.ok_or_else(invalid)?;
        let promise = self.async_state(id)?.promise;
        let helper = self.promise_helper(if rejected {
            "asyncRejected"
        } else {
            "asyncComplete"
        })?;
        let intrinsic = self.promise_intrinsic()?;
        self.forget_async(id)?;
        self.async_state_mut(id)?.completed = true;
        let mut frame = self.frames.pop().ok_or_else(invalid)?;
        frame.async_state = None;
        let destination = frame.destination;
        let type_of = frame.typeof_return;
        self.release_frame_owners(&mut frame);
        let JsValue::Object(function) = helper else {
            return Err(invalid());
        };
        let ObjectKind::Function {
            program,
            function,
            environment,
            ..
        } = self.get_object(function)?.kind
        else {
            return Err(invalid());
        };
        // Private helper entry has no guest side effects during frame admission.
        match self.push_frame(
            program,
            function,
            environment,
            JsValue::Undefined,
            vec![
                JsValue::Object(promise),
                value,
                JsValue::Undefined,
                JsValue::Undefined,
                JsValue::Undefined,
                intrinsic,
            ],
            destination,
            None,
            FrameKind::Function,
        ) {
            Ok(()) => {
                self.frames.last_mut().ok_or_else(invalid)?.typeof_return = type_of;
                Ok(())
            }
            Err(fault) => self.handle_fault(fault),
        }
    }
    pub(super) fn cancel_async_states(&mut self) {
        while let Some(id) = self.async_states.pop() {
            if self.is_async_generator(id) {
                self.cancel_async_generator(id);
                continue;
            }
            let Some(HeapEntry::AsyncState(state)) = self.heap.get_mut(&id) else {
                continue;
            };
            state.completed = true;
            state.waiting = false;
            let mut frames = std::mem::take(&mut state.frames);
            while let Some(mut frame) = frames.pop() {
                frame.async_state = None;
                self.release_frame_owners(&mut frame);
            }
            // Frame allocations are physically released here; pre-GC debt is
            // never subtracted. A later collection recounts remaining metadata.
            let bytes = frames.capacity() * std::mem::size_of::<Frame>();
            drop(frames);
            if let Some(bytes) = self.stats.owned_heap_bytes.checked_sub(bytes) {
                self.stats.owned_heap_bytes = bytes;
            } else {
                self.deferred_fault = Some(invalid());
            }
        }
    }
}
