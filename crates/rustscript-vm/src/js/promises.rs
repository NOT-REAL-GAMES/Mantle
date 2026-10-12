//! Promise slots, resolving functions and queued reactions. Guest-visible Gets
//! and Calls are performed by ordinary resumable bytecode helper frames.
use super::*;
#[path = "promises_code.rs"]
mod code;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Pending,
    Fulfilled,
    Rejected,
}
#[derive(Clone, Debug)]
pub(super) struct Reaction {
    pub(super) capability: Option<u64>,
    pub(super) handler: JsValue,
    pub(super) rejected: bool,
}
impl Reaction {
    fn bytes(&self) -> usize {
        value_bytes(&self.handler)
    }
    fn trace(&self, pending: &mut Vec<u64>) {
        pending.extend(self.capability);
        trace_value(&self.handler, pending);
    }
}
#[derive(Clone, Debug)]
pub(super) struct Promise {
    status: Status,
    result: JsValue,
    handled: bool,
    reactions: Vec<Reaction>,
    drain: usize,
}
impl Promise {
    fn new() -> Self {
        Self {
            status: Status::Pending,
            result: JsValue::Undefined,
            handled: false,
            reactions: Vec::new(),
            drain: 0,
        }
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + value_bytes(&self.result)
            + self.reactions.capacity() * std::mem::size_of::<Reaction>()
            + self.reactions.iter().map(Reaction::bytes).sum::<usize>()
    }
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        trace_value(&self.result, pending);
        for reaction in &self.reactions {
            reaction.trace(pending);
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct Capability {
    promise: JsValue,
    resolve: JsValue,
    reject: JsValue,
}
impl Capability {
    fn empty() -> Self {
        Self {
            promise: JsValue::Undefined,
            resolve: JsValue::Undefined,
            reject: JsValue::Undefined,
        }
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + value_bytes(&self.promise)
            + value_bytes(&self.resolve)
            + value_bytes(&self.reject)
    }
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        for value in [&self.promise, &self.resolve, &self.reject] {
            trace_value(value, pending);
        }
    }
}
#[derive(Clone, Debug)]
pub(super) enum Function {
    Resolve {
        promise: u64,
        cell: u64,
        rejected: bool,
    },
    Executor {
        capability: u64,
    },
    Reaction {
        reaction: Reaction,
        argument: JsValue,
    },
    Thenable {
        promise: u64,
        thenable: JsValue,
        then: JsValue,
    },
    Combinator(promise_combinators::CombinatorFunction),
    AsyncGeneratorAwait(async_generators::AwaitContinuation),
    Await {
        state: u64,
        rejected: bool,
    },
}
impl Function {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                Self::Combinator(function) => function.heap_bytes(),
                Self::Reaction { reaction, argument } => reaction.bytes() + value_bytes(argument),
                Self::Thenable { thenable, then, .. } => value_bytes(thenable) + value_bytes(then),
                _ => 0,
            }
    }
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        match self {
            Self::Combinator(function) => function.trace(pending),
            Self::Await { state, .. } => pending.push(*state),
            Self::AsyncGeneratorAwait(continuation) => pending.push(continuation.generator),
            Self::Resolve { promise, cell, .. } => pending.extend([*promise, *cell]),
            Self::Executor { capability } => pending.push(*capability),
            Self::Reaction { reaction, argument } => {
                reaction.trace(pending);
                trace_value(argument, pending);
            }
            Self::Thenable {
                promise,
                thenable,
                then,
            } => {
                pending.push(*promise);
                trace_value(thenable, pending);
                trace_value(then, pending);
            }
        }
    }
}
fn trace_value(value: &JsValue, pending: &mut Vec<u64>) {
    if let JsValue::Object(id) = value {
        pending.push(*id);
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid Promise internal state".into())
}
fn clone_work(value: &JsValue) -> u64 {
    if let JsValue::HostFunction(name) = value {
        name.len() as u64 + 1
    } else {
        1
    }
}
fn overflow() -> JsError {
    JsError::Resource("Promise storage exhausted".into())
}
fn object_id(value: &JsValue) -> Result<u64, JsError> {
    if let JsValue::Object(id) = value {
        Ok(*id)
    } else {
        Err(invalid())
    }
}

impl JsRuntime {
    fn promise(&self, id: u64) -> Result<&Promise, JsError> {
        match &self.get_object(id)?.kind {
            ObjectKind::Promise(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn promise_mut(&mut self, id: u64) -> Result<&mut Promise, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::Promise(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn capability(&self, id: u64) -> Result<&Capability, JsError> {
        match &self.get_object(id)?.kind {
            ObjectKind::PromiseCapability(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn capability_mut(&mut self, id: u64) -> Result<&mut Capability, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::PromiseCapability(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    pub(super) fn is_promise(&self, value: &JsValue) -> bool {
        matches!(value, JsValue::Object(id) if self.get_object(*id).is_ok_and(|object| matches!(object.kind, ObjectKind::Promise(_))))
    }
    pub(super) fn new_intrinsic_promise(&mut self) -> Result<u64, JsError> {
        self.new_promise(self.promise_prototype)
    }
    fn new_promise(&mut self, prototype: u64) -> Result<u64, JsError> {
        self.charge_bytes(std::mem::size_of::<Promise>())?;
        object_id(&self.object(
            ObjectKind::Promise(Box::new(Promise::new())),
            Some(prototype),
        )?)
    }
    pub(super) fn promise_function(
        &mut self,
        function: Function,
        length: u8,
    ) -> Result<JsValue, JsError> {
        self.charge_bytes(function.bytes())?;
        let value = self.object(
            ObjectKind::PromiseFunction(Box::new(function)),
            Some(self.function_prototype),
        )?;
        let id = object_id(&value)?;
        self.intrinsic_property(id, "length", JsValue::Number(length as f64), false, true)?;
        self.intrinsic_property(id, "name", JsValue::string(""), false, true)?;
        Ok(value)
    }
    fn new_capability(&mut self) -> Result<u64, JsError> {
        self.charge_bytes(std::mem::size_of::<Capability>())?;
        object_id(&self.object(
            ObjectKind::PromiseCapability(Box::new(Capability::empty())),
            None,
        )?)
    }
    pub(super) fn promise_capability_parts(
        &mut self,
        value: &JsValue,
    ) -> Result<(JsValue, JsValue, JsValue), Fault> {
        let id = object_id(value)?;
        let cap = self.capability(id)?;
        let work = clone_work(&cap.promise) + clone_work(&cap.resolve) + clone_work(&cap.reject);
        let bytes =
            value_bytes(&cap.promise) + value_bytes(&cap.resolve) + value_bytes(&cap.reject);
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        let cap = self.capability(id)?;
        Ok((cap.promise.clone(), cap.resolve.clone(), cap.reject.clone()))
    }
    pub(super) fn resolving_capability(&mut self, promise: u64) -> Result<u64, JsError> {
        let cell = self.allocate(HeapEntry::PromiseResolved(false))?;
        let resolve = self.promise_function(
            Function::Resolve {
                promise,
                cell,
                rejected: false,
            },
            1,
        )?;
        let reject = self.promise_function(
            Function::Resolve {
                promise,
                cell,
                rejected: true,
            },
            1,
        )?;
        let cap = self.new_capability()?;
        *self.capability_mut(cap)? = Capability {
            promise: JsValue::Object(promise),
            resolve,
            reject,
        };
        Ok(cap)
    }
    fn promise_mark_handled(&mut self, id: u64) -> Result<(), JsError> {
        self.promise_mut(id)?.handled = true;
        self.charge(self.promise_unhandled.len() as u64 + 1)?;
        self.promise_unhandled.retain(|candidate| *candidate != id);
        Ok(())
    }
    pub(super) fn settle_promise(
        &mut self,
        id: u64,
        value: JsValue,
        rejected: bool,
    ) -> Result<(), JsError> {
        if self.promise(id)?.status != Status::Pending {
            return Ok(());
        }
        self.charge_bytes(value_bytes(&value))?;
        if rejected && !self.promise(id)?.handled {
            let old = self.promise_unhandled.capacity();
            if self.promise_unhandled.len() == old {
                let next = old.saturating_mul(2).max(4);
                self.charge_bytes(
                    next.checked_mul(std::mem::size_of::<u64>())
                        .ok_or_else(overflow)?,
                )?;
                self.promise_unhandled
                    .try_reserve_exact(next - self.promise_unhandled.len())
                    .map_err(|_| overflow())?;
                let actual = self.promise_unhandled.capacity();
                self.charge_bytes((actual - next) * std::mem::size_of::<u64>())?;
                self.stats.owned_heap_bytes = self
                    .stats
                    .owned_heap_bytes
                    .checked_sub(old * std::mem::size_of::<u64>())
                    .ok_or_else(invalid)?;
            }
            self.promise_unhandled.push(id);
        }
        let promise = self.promise_mut(id)?;
        promise.status = if rejected {
            Status::Rejected
        } else {
            Status::Fulfilled
        };
        promise.result = value;
        Ok(())
    }
    fn enqueue_reaction(&mut self, reaction: Reaction, argument: JsValue) -> Result<(), JsError> {
        let job = self.promise_function(Function::Reaction { reaction, argument }, 0)?;
        self.enqueue_microtask(job, JsValue::Undefined, vec![])
    }
    pub(super) fn perform_promise_then(
        &mut self,
        promise: u64,
        fulfilled: JsValue,
        rejected: JsValue,
        capability: Option<u64>,
    ) -> Result<(), JsError> {
        self.promise(promise)?;
        let fulfill = Reaction {
            capability,
            handler: if self.is_callable(&fulfilled) {
                fulfilled
            } else {
                JsValue::Undefined
            },
            rejected: false,
        };
        let reject = Reaction {
            capability,
            handler: if self.is_callable(&rejected) {
                rejected
            } else {
                JsValue::Undefined
            },
            rejected: true,
        };
        self.promise_mark_handled(promise)?;
        let status = self.promise(promise)?.status;
        if status == Status::Pending {
            self.charge_bytes(fulfill.bytes() + reject.bytes())?;
            let old = self.promise(promise)?.reactions.capacity();
            let len = self.promise(promise)?.reactions.len();
            if old - len < 2 {
                let next = (len + 2).max(old.saturating_mul(2));
                self.charge(len as u64 + 1)?;
                self.charge_bytes(
                    next.checked_mul(std::mem::size_of::<Reaction>())
                        .ok_or_else(overflow)?,
                )?;
                self.promise_mut(promise)?
                    .reactions
                    .try_reserve_exact(next - len)
                    .map_err(|_| overflow())?;
                let actual = self.promise(promise)?.reactions.capacity();
                self.charge_bytes((actual - next) * std::mem::size_of::<Reaction>())?;
                self.stats.owned_heap_bytes = self
                    .stats
                    .owned_heap_bytes
                    .checked_sub(old * std::mem::size_of::<Reaction>())
                    .ok_or_else(invalid)?;
            }
            self.promise_mut(promise)?
                .reactions
                .extend([fulfill, reject]);
        } else {
            self.charge(clone_work(&self.promise(promise)?.result))?;
            self.charge_bytes(value_bytes(&self.promise(promise)?.result))?;
            let value = self.promise(promise)?.result.clone();
            self.enqueue_reaction(
                if status == Status::Rejected {
                    reject
                } else {
                    fulfill
                },
                value,
            )?;
        }
        Ok(())
    }
    fn drain_promise_reactions(&mut self, id: u64) -> Result<bool, JsError> {
        let status = self.promise(id)?.status;
        if status == Status::Pending {
            return Err(invalid());
        }
        for _ in 0..128 {
            self.charge(1)?;
            let state = self.promise(id)?;
            if state.drain == state.reactions.len() {
                let bytes = state.reactions.capacity() * std::mem::size_of::<Reaction>();
                let reactions = std::mem::take(&mut self.promise_mut(id)?.reactions);
                drop(reactions);
                self.promise_mut(id)?.drain = 0;
                self.stats.owned_heap_bytes = self
                    .stats
                    .owned_heap_bytes
                    .checked_sub(bytes)
                    .ok_or_else(invalid)?;
                return Ok(false);
            }
            let index = state.drain;
            let selected = state.reactions[index].rejected == (status == Status::Rejected);
            if selected {
                let work = clone_work(&state.result);
                let bytes = value_bytes(&state.result);
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                let value = self.promise(id)?.result.clone();
                let reaction = std::mem::replace(
                    &mut self.promise_mut(id)?.reactions[index],
                    Reaction {
                        capability: None,
                        handler: JsValue::Undefined,
                        rejected: false,
                    },
                );
                self.enqueue_reaction(reaction, value)?;
            }
            self.promise_mut(id)?.drain += 1;
        }
        Ok(true)
    }
    /// Drain bounded host diagnostics only at checkpoint quiescence. This is
    /// host observation, like inspect_exception: it executes no guest code and
    /// neither consumes nor changes a completed job's resource budget. The
    /// total count is exact; at most 64 bounded text summaries are copied.
    pub fn take_unhandled_rejections(
        &mut self,
        limit: usize,
    ) -> Result<(usize, Vec<inspection::JsExceptionInfo>), JsError> {
        if !self.is_idle() {
            return Err(JsError::Verification(
                "Promise checkpoint is not quiescent".into(),
            ));
        }
        let total = self.promise_unhandled.len();
        let count = total.min(limit.min(64));
        let mut values = Vec::with_capacity(count);
        for id in self.promise_unhandled.iter().take(count) {
            values.push(self.inspect_exception(&self.promise(*id)?.result));
        }
        self.promise_unhandled.clear();
        Ok((total, values))
    }
}

impl JsRuntime {
    pub(super) fn promise_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.promise_intrinsic == 0 {
            self.promise_intrinsic = object_id(&self.builtin("[[promise]]")?)?;
        }
        Ok(JsValue::Object(self.promise_intrinsic))
    }
    pub(super) fn invoke_promise_helper(
        &mut self,
        operation: &str,
        mut values: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.promise_helper(operation)?;
        let intrinsic = self.promise_intrinsic()?;
        values.resize(5, JsValue::Undefined);
        values.push(intrinsic);
        self.invoke(helper, JsValue::Undefined, values, destination, false, host)
    }
    pub(super) fn promise_capability(
        &mut self,
        constructor: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.invoke_promise_helper("capability", vec![constructor], destination, host)
    }
    pub(super) fn promise_resolve(
        &mut self,
        constructor: JsValue,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.invoke_promise_helper("resolve", vec![constructor, value], destination, host)
    }
    pub(super) fn promise_species_constructor(
        &mut self,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.invoke_promise_helper("species", vec![value], destination, host)
    }
    pub(super) fn call_promise_constructor(
        &mut self,
        args: Vec<JsValue>,
        target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(target) = target else {
            return Err(JsException::type_error("Promise requires new").into());
        };
        let executor = args.into_iter().next().unwrap_or(JsValue::Undefined);
        self.invoke_promise_helper("constructor", vec![executor, target], destination, host)
    }
    pub(super) fn call_promise_function(
        &mut self,
        id: u64,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let ObjectKind::PromiseFunction(function) = &self.get_object(id)?.kind else {
            return Err(invalid().into());
        };
        let work = match function.as_ref() {
            Function::Reaction { reaction, argument } => {
                clone_work(&reaction.handler) + clone_work(argument)
            }
            Function::Thenable { thenable, then, .. } => clone_work(thenable) + clone_work(then),
            _ => 1,
        };
        let bytes = function.bytes();
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        let ObjectKind::PromiseFunction(function) = &self.get_object(id)?.kind else {
            return Err(invalid().into());
        };
        let function = (**function).clone();
        match function {
            Function::Resolve {
                promise,
                cell,
                rejected,
            } => {
                let Some(HeapEntry::PromiseResolved(already)) = self.heap.get_mut(&cell) else {
                    return Err(invalid().into());
                };
                if *already {
                    return Ok(InvocationResult::Value(JsValue::Undefined));
                }
                *already = true;
                let value = args.into_iter().next().unwrap_or(JsValue::Undefined);
                if rejected {
                    self.settle_promise(promise, value, true)?;
                    self.invoke_promise_helper(
                        "drain",
                        vec![JsValue::Object(promise)],
                        destination,
                        host,
                    )
                } else {
                    self.invoke_promise_helper(
                        "resolveValue",
                        vec![JsValue::Object(promise), value],
                        destination,
                        host,
                    )
                }
            }
            Function::Executor { capability } => {
                let cap = self.capability(capability)?;
                if cap.resolve != JsValue::Undefined || cap.reject != JsValue::Undefined {
                    return Err(JsException::type_error(
                        "Promise capability executor called more than once",
                    )
                    .into());
                }
                let mut args = args.into_iter();
                let resolve = args.next().unwrap_or(JsValue::Undefined);
                let reject = args.next().unwrap_or(JsValue::Undefined);
                self.charge_bytes(value_bytes(&resolve) + value_bytes(&reject))?;
                let cap = self.capability_mut(capability)?;
                cap.resolve = resolve;
                cap.reject = reject;
                Ok(InvocationResult::Value(JsValue::Undefined))
            }
            Function::Reaction { reaction, argument } => self.invoke_promise_helper(
                "reaction",
                vec![
                    reaction.handler,
                    argument,
                    JsValue::Boolean(reaction.rejected),
                    reaction
                        .capability
                        .map_or(JsValue::Undefined, JsValue::Object),
                ],
                destination,
                host,
            ),
            Function::Thenable {
                promise,
                thenable,
                then,
            } => self.invoke_promise_helper(
                "thenable",
                vec![JsValue::Object(promise), thenable, then],
                destination,
                host,
            ),
            Function::Combinator(function) => {
                self.call_promise_combinator_function(function, args, destination, host)
            }
            Function::AsyncGeneratorAwait(continuation) => self.resume_async_generator_await(
                continuation,
                args.into_iter().next().unwrap_or(JsValue::Undefined),
                destination,
                host,
            ),
            Function::Await { state, rejected } => self.resume_async(
                state,
                args.into_iter().next().unwrap_or(JsValue::Undefined),
                rejected,
                destination,
            ),
        }
    }
    pub(super) fn call_promise_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let value = if name == "[[promise]]" {
            let Some(JsValue::String(units)) = args.first() else {
                return Err(invalid().into());
            };
            if units.len() > 32 {
                return Err(invalid().into());
            }
            self.charge(units.len() as u64 + 1 + args.iter().map(clone_work).sum::<u64>() * 3)?;
            self.charge_bytes(units.len() * 3 + args.iter().map(value_bytes).sum::<usize>() * 3)?;
            let operation = String::from_utf16(units).map_err(|_| invalid())?;
            let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
            match operation.as_str() {
                "constructor" => {
                    let value = arg(1);
                    if !self.array_from_is_constructor(value.clone())? {
                        return Err(JsException::type_error(
                            "Promise operation requires a constructor",
                        )
                        .into());
                    }
                    value
                }
                "object" => {
                    let value = arg(1);
                    if !is_object(&value) {
                        return Err(JsException::type_error(
                            "Promise constructor is not an object",
                        )
                        .into());
                    }
                    value
                }
                "brand" => {
                    let value = arg(1);
                    if !self.is_promise(&value) {
                        return Err(JsException::type_error(
                            "Promise receiver has no Promise slots",
                        )
                        .into());
                    }
                    value
                }
                "isPromise" => JsValue::Boolean(self.is_promise(&arg(1))),
                "defaultConstructor" => JsValue::Object(self.promise_constructor),
                "speciesKey" => JsValue::Symbol(JsWellKnownSymbol::Species.symbol()),
                "newCap" => JsValue::Object(self.new_capability()?),
                "executor" => self.promise_function(
                    Function::Executor {
                        capability: object_id(&arg(1))?,
                    },
                    2,
                )?,
                "finishCap" => {
                    let id = object_id(&arg(1))?;
                    let cap = self.capability(id)?;
                    if !self.is_callable(&cap.resolve) || !self.is_callable(&cap.reject) {
                        return Err(JsException::type_error(
                            "Promise capability has noncallable resolving functions",
                        )
                        .into());
                    }
                    let promise = arg(2);
                    self.charge_bytes(value_bytes(&promise))?;
                    self.capability_mut(id)?.promise = promise;
                    JsValue::Object(id)
                }
                "capPromise" | "capResolve" | "capReject" => {
                    let (p, r, j) = self.promise_capability_parts(&arg(1))?;
                    match operation.as_str() {
                        "capPromise" => p,
                        "capResolve" => r,
                        _ => j,
                    }
                }
                "newPromise" => {
                    let proto = match arg(1) {
                        JsValue::Object(id) => {
                            self.get_object(id)?;
                            id
                        }
                        JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                            return Err(JsException::unsupported(
                                "native Promise prototype objects are not implemented",
                            )
                            .into());
                        }
                        _ => self.promise_prototype,
                    };
                    JsValue::Object(self.new_promise(proto)?)
                }
                "resolving" => JsValue::Object(self.resolving_capability(object_id(&arg(1))?)?),
                "selfError" => self.error_object("TypeError", "Promise cannot resolve itself")?,
                "fulfill" | "reject" => {
                    self.settle_promise(object_id(&arg(1))?, arg(2), operation == "reject")?;
                    JsValue::Undefined
                }
                "drain" => JsValue::Boolean(self.drain_promise_reactions(object_id(&arg(1))?)?),
                "thenable" => {
                    let job = self.promise_function(
                        Function::Thenable {
                            promise: object_id(&arg(1))?,
                            thenable: arg(2),
                            then: arg(3),
                        },
                        0,
                    )?;
                    self.enqueue_microtask(job, JsValue::Undefined, vec![])?;
                    JsValue::Undefined
                }
                "perform" => {
                    self.perform_promise_then(
                        object_id(&arg(1))?,
                        arg(2),
                        arg(3),
                        Some(object_id(&arg(4))?),
                    )?;
                    JsValue::Undefined
                }
                "capRecord" => {
                    let record = self.object(ObjectKind::Ordinary, Some(self.object_prototype))?;
                    let id = object_id(&record)?;
                    for (name, index) in [("promise", 1), ("resolve", 2), ("reject", 3)] {
                        self.own_set(id, pkey(name), arg(index))?;
                    }
                    record
                }
                "tryCall" => {
                    let list = arg(1);
                    let callback = self.arguments_shift(&list)?;
                    let values = self.consume_constructor_list(&list)?;
                    return self.invoke(
                        callback,
                        JsValue::Undefined,
                        values,
                        destination,
                        false,
                        host,
                    );
                }
                "resolveValue" => {
                    return self.invoke_promise_helper(
                        "resolveValue",
                        vec![arg(1), arg(2)],
                        destination,
                        host,
                    );
                }
                "capability" => return self.promise_capability(arg(1), destination, host),
                "resolve" => return self.promise_resolve(arg(1), arg(2), destination, host),
                "species" => return self.promise_species_constructor(arg(1), destination, host),
                "awaitSuspend" => {
                    return self.suspend_async(
                        object_id(&arg(1))?,
                        object_id(&arg(2))?,
                        destination,
                    );
                }
                _ => return Err(invalid().into()),
            }
        } else {
            return match name {
                "get Promise[Symbol.species]" => Ok(InvocationResult::Value(this)),
                "Promise.prototype.then" => {
                    let mut a = args.into_iter();
                    self.invoke_promise_helper(
                        "then",
                        vec![
                            this,
                            a.next().unwrap_or(JsValue::Undefined),
                            a.next().unwrap_or(JsValue::Undefined),
                        ],
                        destination,
                        host,
                    )
                }
                "Promise.prototype.catch" => self.invoke_promise_helper(
                    "catch",
                    vec![this, args.into_iter().next().unwrap_or(JsValue::Undefined)],
                    destination,
                    host,
                ),
                "Promise.resolve" => self.promise_resolve(
                    this,
                    args.into_iter().next().unwrap_or(JsValue::Undefined),
                    destination,
                    host,
                ),
                "Promise.reject" => self.invoke_promise_helper(
                    "reject",
                    vec![this, args.into_iter().next().unwrap_or(JsValue::Undefined)],
                    destination,
                    host,
                ),
                "Promise.withResolvers" => {
                    self.invoke_promise_helper("withResolvers", vec![this], destination, host)
                }
                "Promise.try" => {
                    let list = self.arguments_adopt(args)?;
                    let result = self.invoke_promise_helper(
                        "try",
                        vec![this, list.clone()],
                        destination,
                        host,
                    );
                    self.claim_constructor_list(result, list)
                }
                _ => Err(invalid().into()),
            };
        };
        Ok(InvocationResult::Value(value))
    }
}

#[cfg(test)]
#[path = "promises_tests.rs"]
mod tests;
