//! ECMA-262 edition 16 Promise combinators and generic finally continuations.
//! Observable calls execute in VM helper frames; no guest callback runs through
//! native recursion. Private records retain values and per-element call guards.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

#[derive(Clone, Copy, Debug)]
pub(super) enum CombinatorFunction {
    Element {
        state: u64,
        index: usize,
        rejected: bool,
    },
    Finally {
        state: u64,
        rejected: bool,
    },
    Thunk {
        state: u64,
        rejected: bool,
    },
}
impl CombinatorFunction {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        let (Self::Element { state, .. } | Self::Finally { state, .. } | Self::Thunk { state, .. }) =
            self;
        pending.push(*state);
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    All,
    Settled,
    Any,
    Race,
}
#[derive(Clone, Debug)]
pub(super) struct Element {
    value: JsValue,
    called: bool,
}
#[derive(Clone, Debug)]
pub(super) enum CombinatorState {
    Group {
        kind: Kind,
        capability: JsValue,
        remaining: usize,
        completed: bool,
        values: Vec<Element>,
        payload_bytes: usize,
    },
    Finally {
        constructor: JsValue,
        callback: JsValue,
    },
    Thunk {
        value: JsValue,
    },
}
impl CombinatorState {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        let mut value = |value: &JsValue| {
            if let JsValue::Object(id) = value {
                pending.push(*id);
            }
        };
        match self {
            Self::Group {
                capability, values, ..
            } => {
                value(capability);
                for entry in values {
                    value(&entry.value);
                }
            }
            Self::Finally {
                constructor,
                callback,
            } => {
                value(constructor);
                value(callback);
            }
            Self::Thunk { value: captured } => value(captured),
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + match self {
                Self::Group {
                    capability,
                    values,
                    payload_bytes,
                    ..
                } => {
                    payload(capability)
                        + values.capacity() * std::mem::size_of::<Element>()
                        + payload_bytes
                }
                Self::Finally {
                    constructor,
                    callback,
                } => payload(constructor) + payload(callback),
                Self::Thunk { value } => payload(value),
            }
    }
}
fn payload(value: &JsValue) -> usize {
    value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>())
}
fn invalid() -> JsError {
    JsError::Verification("invalid Promise combinator continuation".into())
}
fn storage() -> JsError {
    JsError::Resource("Promise combinator storage exhausted".into())
}
fn id(value: &JsValue) -> Result<u64, JsError> {
    let JsValue::Object(id) = value else {
        return Err(invalid());
    };
    Ok(*id)
}

fn combinator_field(state: &CombinatorState, field: usize) -> Result<&JsValue, JsError> {
    match (state, field) {
        (CombinatorState::Group { capability, .. }, 0) => Ok(capability),
        (CombinatorState::Finally { constructor, .. }, 0) => Ok(constructor),
        (CombinatorState::Finally { callback, .. }, 1) => Ok(callback),
        (CombinatorState::Thunk { value }, 0) => Ok(value),
        _ => Err(invalid()),
    }
}

// Registers 0..2 are helper parameters; 30 is undefined and 31 selects a
// private operation. Every user-observable action is an ordinary instruction.
struct Code(Vec<I>);
impl Code {
    fn new(names: &[&str]) -> Self {
        let mut c = Self(Vec::new());
        for (dst, name) in names.iter().enumerate() {
            c.emit(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        c.constant(30, C::Undefined);
        c
    }
    fn emit(&mut self, instruction: I) -> usize {
        let at = self.0.len();
        self.0.push(instruction);
        at
    }
    fn here(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize) {
        let target = self.here();
        match &mut self.0[at] {
            I::Jump { target: slot }
            | I::JumpIfFalse { target: slot, .. }
            | I::PushFinally { target: slot }
            | I::PushCatch { target: slot, .. } => *slot = target,
            _ => unreachable!("Promise helper branch"),
        }
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn string(&mut self, dst: u16, value: &str) {
        self.constant(dst, C::String(key(value).into()));
    }
    fn mov(&mut self, dst: u16, src: u16) {
        self.emit(I::Move { dst, src });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.to_vec(),
        });
    }
    fn native(&mut self, dst: u16, operation: &str, args: &[u16]) {
        self.string(31, operation);
        let mut values = vec![31];
        values.extend_from_slice(args);
        self.call(dst, 2, 30, &values);
    }
    fn get(&mut self, dst: u16, object: u16, name: &str) {
        self.string(29, name);
        self.emit(I::GetProperty {
            dst,
            object,
            key: 29,
        });
    }
    fn unless(&mut self, condition: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition,
            target: 0,
        })
    }
    fn jump(&mut self) -> usize {
        self.emit(I::Jump { target: 0 })
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
}

impl JsRuntime {
    fn combinator_state(&self, value: &JsValue) -> Result<&CombinatorState, JsError> {
        match &self.get_object(id(value)?)?.kind {
            ObjectKind::PromiseCombinator(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn combinator_state_mut(&mut self, value: &JsValue) -> Result<&mut CombinatorState, JsError> {
        match &mut self.get_object_mut(id(value)?)?.kind {
            ObjectKind::PromiseCombinator(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn combinator_clone(&mut self, state: &JsValue, field: usize) -> Result<JsValue, JsError> {
        let value = combinator_field(self.combinator_state(state)?, field)?;
        let work = match value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        let bytes = value_bytes(value);
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        Ok(combinator_field(self.combinator_state(state)?, field)?.clone())
    }
    fn combinator_append(&mut self, state: &JsValue) -> Result<usize, JsError> {
        let CombinatorState::Group { values, .. } = self.combinator_state(state)? else {
            return Err(invalid());
        };
        let index = values.len();
        let old_capacity = values.capacity();
        if index == old_capacity {
            // A growing contiguous buffer may copy every existing entry even
            // though no guest values are cloned. Admit that work before reserve.
            self.charge(index as u64)?;
            let capacity = old_capacity.saturating_mul(2).max(4);
            let bytes = capacity
                .checked_mul(std::mem::size_of::<Element>())
                .ok_or_else(storage)?;
            // Reallocation temporarily owns both the old and new buffers. Keep
            // that conservative admission until GC rather than subtracting old
            // debt that might have been reset by an intervening collection.
            self.charge_bytes(bytes)?;
            let CombinatorState::Group { values, .. } = self.combinator_state_mut(state)? else {
                return Err(invalid());
            };
            values
                .try_reserve_exact(capacity - index)
                .map_err(|_| storage())?;
            let actual = values
                .capacity()
                .checked_mul(std::mem::size_of::<Element>())
                .ok_or_else(storage)?;
            if actual > bytes {
                self.charge_bytes(actual - bytes)?;
            }
        }
        self.charge(1)?;
        let CombinatorState::Group { values, .. } = self.combinator_state_mut(state)? else {
            return Err(invalid());
        };
        values.push(Element {
            value: JsValue::Undefined,
            called: false,
        });
        Ok(index)
    }
    fn combinator_increment(&mut self, state: &JsValue) -> Result<(), JsError> {
        let CombinatorState::Group { remaining, .. } = self.combinator_state_mut(state)? else {
            return Err(invalid());
        };
        *remaining = remaining.checked_add(1).ok_or_else(storage)?;
        Ok(())
    }
    fn combinator_decrement(&mut self, state: &JsValue) -> Result<bool, JsError> {
        let CombinatorState::Group {
            remaining,
            completed,
            ..
        } = self.combinator_state_mut(state)?
        else {
            return Err(invalid());
        };
        *remaining = remaining.checked_sub(1).ok_or_else(invalid)?;
        *completed = *remaining == 0;
        Ok(*completed)
    }
}

impl JsRuntime {
    pub(super) fn promise_combinator_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.promise_combinator_intrinsic == 0 {
            let function = self.builtin("[[promiseCombinator]]")?;
            self.promise_combinator_intrinsic = id(&function)?;
        }
        Ok(JsValue::Object(self.promise_combinator_intrinsic))
    }
    pub(super) fn call_promise_combinator_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[promiseCombinator]]" {
            return self.call_combinator_intrinsic(args, destination, host);
        }
        let value = args.into_iter().next().unwrap_or(JsValue::Undefined);
        let helper = if name == "Promise.prototype.finally" {
            if !is_object(&this) {
                return Err(
                    JsException::type_error("Promise finally receiver is not an object").into(),
                );
            }
            self.promise_finally_helper()?
        } else {
            let kind = match name {
                "Promise.all" => Kind::All,
                "Promise.allSettled" => Kind::Settled,
                "Promise.any" => Kind::Any,
                "Promise.race" => Kind::Race,
                _ => return Err(invalid().into()),
            };
            self.promise_combination_helper(kind)?
        };
        let intrinsic = self.promise_combinator_intrinsic()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![this, value, intrinsic],
            destination,
            false,
            host,
        )
    }
    fn call_combinator_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let mut arguments = args.into_iter();
        let Some(JsValue::String(operation)) = arguments.next() else {
            return Err(invalid().into());
        };
        if operation.len() > 32 {
            return Err(invalid().into());
        }
        let operation = String::from_utf16(&operation).map_err(|_| invalid())?;
        let first = arguments.next().unwrap_or(JsValue::Undefined);
        let second = arguments.next().unwrap_or(JsValue::Undefined);
        let third = arguments.next().unwrap_or(JsValue::Undefined);
        let result = match operation.as_str() {
            "capability" => return self.promise_capability(first, destination, host),
            "species" => return self.promise_species_constructor(first, destination, host),
            "resolve" => return self.promise_resolve(first, second, destination, host),
            "part" => {
                let (promise, resolve, reject) = self.promise_capability_parts(&first)?;
                match second {
                    JsValue::Number(0.0) => promise,
                    JsValue::Number(1.0) => resolve,
                    JsValue::Number(2.0) => reject,
                    _ => return Err(invalid().into()),
                }
            }
            "callable" => JsValue::Boolean(self.is_callable(&first)),
            "requireCallable" => {
                if !self.is_callable(&first) {
                    return Err(JsException::type_error("Promise resolve is not callable").into());
                }
                first
            }
            "group" => {
                let kind = match second {
                    JsValue::Number(0.0) => Kind::All,
                    JsValue::Number(1.0) => Kind::Settled,
                    JsValue::Number(2.0) => Kind::Any,
                    JsValue::Number(3.0) => Kind::Race,
                    _ => return Err(invalid().into()),
                };
                self.object(
                    ObjectKind::PromiseCombinator(Box::new(CombinatorState::Group {
                        kind,
                        capability: first,
                        remaining: 1,
                        completed: false,
                        values: Vec::new(),
                        payload_bytes: 0,
                    })),
                    None,
                )?
            }
            "append" => JsValue::Number(self.combinator_append(&first)? as f64),
            "increment" => {
                self.combinator_increment(&first)?;
                JsValue::Undefined
            }
            "element" => {
                let JsValue::Number(index) = second else {
                    return Err(invalid().into());
                };
                let JsValue::Boolean(rejected) = third else {
                    return Err(invalid().into());
                };
                let CombinatorState::Group { values, .. } = self.combinator_state(&first)? else {
                    return Err(invalid().into());
                };
                if index < 0.0 || index.fract() != 0.0 || index >= values.len() as f64 {
                    return Err(invalid().into());
                }
                self.promise_function(
                    promises::Function::Combinator(CombinatorFunction::Element {
                        state: id(&first)?,
                        index: index as usize,
                        rejected,
                    }),
                    1,
                )?
            }
            "done" => {
                if self.combinator_decrement(&first)? {
                    return self.finish_combinator(first, true, destination, host);
                }
                JsValue::Undefined
            }
            "length" => {
                let CombinatorState::Group { values, .. } = self.combinator_state(&first)? else {
                    return Err(invalid().into());
                };
                JsValue::Number(values.len() as f64)
            }
            "take" => {
                let JsValue::Number(index) = second else {
                    return Err(invalid().into());
                };
                let CombinatorState::Group { values, .. } = self.combinator_state(&first)? else {
                    return Err(invalid().into());
                };
                if index < 0.0 || index.fract() != 0.0 || index >= values.len() as f64 {
                    return Err(invalid().into());
                }
                let bytes = value_bytes(&values[index as usize].value);
                self.charge_bytes(bytes)?;
                let CombinatorState::Group {
                    values,
                    payload_bytes,
                    ..
                } = self.combinator_state_mut(&first)?
                else {
                    return Err(invalid().into());
                };
                let result =
                    std::mem::replace(&mut values[index as usize].value, JsValue::Undefined);
                *payload_bytes = payload_bytes
                    .checked_sub(payload(&result))
                    .ok_or_else(invalid)?;
                result
            }
            "clear" => {
                self.release_combinator_finish(id(&first)?);
                if let Some(error) = self.deferred_fault.take() {
                    return Err(error.into());
                }
                JsValue::Undefined
            }
            "aggregate" => {
                let prototype = *self
                    .error_prototypes
                    .get("AggregateError")
                    .ok_or_else(invalid)?;
                let error = self.object(ObjectKind::Error, Some(prototype))?;
                self.intrinsic_property(id(&error)?, "errors", first, true, true)?;
                error
            }
            "finallyState" => self.object(
                ObjectKind::PromiseCombinator(Box::new(CombinatorState::Finally {
                    constructor: first,
                    callback: second,
                })),
                None,
            )?,
            "finallyFunction" => {
                let JsValue::Boolean(rejected) = second else {
                    return Err(invalid().into());
                };
                if !matches!(
                    self.combinator_state(&first)?,
                    CombinatorState::Finally { .. }
                ) {
                    return Err(invalid().into());
                }
                self.promise_function(
                    promises::Function::Combinator(CombinatorFunction::Finally {
                        state: id(&first)?,
                        rejected,
                    }),
                    1,
                )?
            }
            "thunk" => {
                let JsValue::Boolean(rejected) = second else {
                    return Err(invalid().into());
                };
                let state = self.object(
                    ObjectKind::PromiseCombinator(Box::new(CombinatorState::Thunk {
                        value: first,
                    })),
                    None,
                )?;
                self.promise_function(
                    promises::Function::Combinator(CombinatorFunction::Thunk {
                        state: id(&state)?,
                        rejected,
                    }),
                    0,
                )?
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }
    fn promise_combination_helper(&mut self, kind: Kind) -> Result<JsValue, JsError> {
        let name = match kind {
            Kind::All => "[[PromiseAll]]",
            Kind::Settled => "[[PromiseAllSettled]]",
            Kind::Any => "[[PromiseAny]]",
            Kind::Race => "[[PromiseRace]]",
        };
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code::new(&["constructor", "iterable", "intrinsic"]);
        c.native(4, "capability", &[0]);
        for (dst, index) in [(5, 0.0), (6, 1.0), (7, 2.0)] {
            c.constant(18, C::Number(index));
            c.native(dst, "part", &[4, 18]);
        }
        // NewPromiseCapability failures throw. Later failures reject through
        // that capability, including iterator-close errors that win normally.
        let caught = c.emit(I::PushCatch {
            target: 0,
            register: 17,
        });
        c.get(8, 0, "resolve");
        c.native(8, "requireCallable", &[8]);
        c.emit(I::GetIterator { dst: 9, value: 1 });
        if kind != Kind::Race {
            c.constant(
                18,
                C::Number(match kind {
                    Kind::All => 0.0,
                    Kind::Settled => 1.0,
                    Kind::Any => 2.0,
                    Kind::Race => unreachable!(),
                }),
            );
            c.native(10, "group", &[4, 18]);
        }
        let close = c.emit(I::PushFinally { target: 0 });
        let start = c.here();
        c.emit(I::IteratorStep {
            dst: 11,
            iterator: 9,
        });
        let done = c.unless(11);
        c.emit(I::IteratorValue {
            dst: 12,
            iterator: 9,
        });
        if kind != Kind::Race {
            c.native(18, "append", &[10]);
        }
        c.call(13, 8, 0, &[12]);
        match kind {
            Kind::All => {
                c.constant(19, C::Boolean(false));
                c.native(14, "element", &[10, 18, 19]);
                c.mov(15, 7);
            }
            Kind::Settled => {
                c.constant(19, C::Boolean(false));
                c.native(14, "element", &[10, 18, 19]);
                c.constant(19, C::Boolean(true));
                c.native(15, "element", &[10, 18, 19]);
            }
            Kind::Any => {
                c.mov(14, 6);
                c.constant(19, C::Boolean(true));
                c.native(15, "element", &[10, 18, 19]);
            }
            Kind::Race => {
                c.mov(14, 6);
                c.mov(15, 7);
            }
        }
        if kind != Kind::Race {
            c.native(19, "increment", &[10]);
        }
        c.get(16, 13, "then");
        c.call(19, 16, 13, &[14, 15]);
        for register in [12, 13, 14, 15, 16, 19] {
            c.mov(register, 30);
        }
        c.emit(I::Jump { target: start });
        c.patch(done);
        c.emit(I::PopFinally);
        if kind != Kind::Race {
            c.native(19, "done", &[10]);
        }
        c.emit(I::PopCatch);
        c.ret(5);
        c.patch(close);
        // IteratorStepValue marks Done on its own abrupt paths. IteratorClose
        // therefore runs only when a later per-element operation failed.
        c.emit(I::IteratorClose { iterator: 9 });
        c.emit(I::EndFinally);
        c.patch(caught);
        c.call(19, 7, 30, &[17]);
        c.ret(5);
        self.save_helper(
            name.into(),
            vec!["constructor".into(), "iterable".into(), "intrinsic".into()],
            c.0,
            32,
        )
    }
}

impl JsRuntime {
    pub(super) fn call_promise_combinator_function(
        &mut self,
        function: CombinatorFunction,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let value = args.into_iter().next().unwrap_or(JsValue::Undefined);
        match function {
            CombinatorFunction::Thunk { state, rejected } => {
                let value = self.combinator_clone(&JsValue::Object(state), 0)?;
                if rejected {
                    Err(Fault::Exception(value))
                } else {
                    Ok(InvocationResult::Value(value))
                }
            }
            CombinatorFunction::Finally { state, rejected } => {
                let state = JsValue::Object(state);
                let constructor = self.combinator_clone(&state, 0)?;
                let callback = self.combinator_clone(&state, 1)?;
                let helper = self.promise_finally_callback_helper()?;
                let intrinsic = self.promise_combinator_intrinsic()?;
                self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        constructor,
                        callback,
                        intrinsic,
                        value,
                        JsValue::Boolean(rejected),
                    ],
                    destination,
                    false,
                    host,
                )
            }
            CombinatorFunction::Element {
                state,
                index,
                rejected,
            } => {
                let state = JsValue::Object(state);
                let CombinatorState::Group {
                    kind,
                    values,
                    completed,
                    ..
                } = self.combinator_state(&state)?
                else {
                    return Err(invalid().into());
                };
                if *completed {
                    return Ok(InvocationResult::Value(JsValue::Undefined));
                }
                let kind = *kind;
                let entry = values.get(index).ok_or_else(invalid)?;
                if entry.called {
                    return Ok(InvocationResult::Value(JsValue::Undefined));
                }
                if (kind == Kind::All && rejected)
                    || (kind == Kind::Any && !rejected)
                    || kind == Kind::Race
                {
                    return Err(invalid().into());
                }
                let CombinatorState::Group { values, .. } = self.combinator_state_mut(&state)?
                else {
                    return Err(invalid().into());
                };
                values[index].called = true;
                let value = if kind == Kind::Settled {
                    let object = self.ordinary()?;
                    self.own_set(
                        id(&object)?,
                        pkey("status"),
                        JsValue::string(if rejected { "rejected" } else { "fulfilled" }),
                    )?;
                    self.own_set(
                        id(&object)?,
                        pkey(if rejected { "reason" } else { "value" }),
                        value,
                    )?;
                    object
                } else {
                    value
                };
                let extra = payload(&value);
                let CombinatorState::Group { payload_bytes, .. } = self.combinator_state(&state)?
                else {
                    return Err(invalid().into());
                };
                let payload_bytes = payload_bytes.checked_add(extra).ok_or_else(storage)?;
                self.charge_bytes(extra)?;
                let CombinatorState::Group {
                    values,
                    payload_bytes: stored,
                    ..
                } = self.combinator_state_mut(&state)?
                else {
                    return Err(invalid().into());
                };
                values[index].value = value;
                *stored = payload_bytes;
                if self.combinator_decrement(&state)? {
                    self.finish_combinator(state, false, destination, host)
                } else {
                    Ok(InvocationResult::Value(JsValue::Undefined))
                }
            }
        }
    }
    fn finish_combinator(
        &mut self,
        state: JsValue,
        initial: bool,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let state_id = id(&state)?;
        let before = self.frames.len();
        let result = (|| {
            let CombinatorState::Group { kind, .. } = self.combinator_state(&state)? else {
                return Err(invalid().into());
            };
            let any = *kind == Kind::Any;
            let capability = self.combinator_clone(&state, 0)?;
            let (_, resolve, reject) = self.promise_capability_parts(&capability)?;
            let helper = self.promise_combinator_finish_helper()?;
            let intrinsic = self.promise_combinator_intrinsic()?;
            let result = self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    state,
                    if any { reject } else { resolve },
                    intrinsic,
                    JsValue::Boolean(any),
                    JsValue::Boolean(initial),
                ],
                destination,
                false,
                host,
            )?;
            if !matches!(result, InvocationResult::Frame) || self.frames.len() != before + 1 {
                return Err(invalid().into());
            }
            let frame = self.frames.last_mut().ok_or_else(invalid)?;
            if frame.promise_combinator_finish.is_some() {
                return Err(invalid().into());
            }
            // No safepoint lies between the successful helper push and claim.
            frame.promise_combinator_finish = Some(state_id);
            Ok(result)
        })();
        if result.is_err() {
            self.release_combinator_finish(state_id);
        }
        result
    }
    pub(super) fn release_combinator_finish(&mut self, state: u64) {
        let bytes = match self.combinator_state_mut(&JsValue::Object(state)) {
            Ok(CombinatorState::Group {
                completed: true,
                values,
                payload_bytes,
                ..
            }) => {
                let bytes = values.capacity() * std::mem::size_of::<Element>() + *payload_bytes;
                *values = Vec::new();
                *payload_bytes = 0;
                bytes
            }
            _ => {
                self.deferred_fault = Some(invalid());
                return;
            }
        };
        match self.stats.owned_heap_bytes.checked_sub(bytes) {
            Some(owned) => self.stats.owned_heap_bytes = owned,
            None => {
                self.deferred_fault = Some(JsError::Internal(
                    "Promise combinator ownership underflow".into(),
                ))
            }
        }
    }
    fn promise_combinator_finish_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[PromiseCombinatorFinish]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code::new(&["state", "settle", "intrinsic", "any", "initial"]);
        c.emit(I::Array {
            dst: 5,
            items: vec![],
        });
        c.native(6, "length", &[0]);
        c.constant(7, C::Number(0.0));
        c.constant(9, C::Number(1.0));
        let next = c.here();
        c.emit(I::Binary {
            dst: 10,
            op: B::Less,
            left: 7,
            right: 6,
        });
        let done = c.unless(10);
        c.native(8, "take", &[0, 7]);
        c.emit(I::DefineDataProperty {
            object: 5,
            key: 7,
            value: 8,
        });
        c.mov(8, 30);
        c.emit(I::Binary {
            dst: 7,
            op: B::Add,
            left: 7,
            right: 9,
        });
        c.emit(I::Jump { target: next });
        c.patch(done);
        c.native(10, "clear", &[0]);
        let not_any = c.unless(3);
        c.native(5, "aggregate", &[5]);
        let not_initial = c.unless(4);
        // PerformPromiseAny throws its empty/all-already-rejected aggregate;
        // the public wrapper catches it and invokes the capability's Reject.
        c.emit(I::Throw { value: 5 });
        c.patch(not_initial);
        c.patch(not_any);
        c.call(10, 1, 30, &[5]);
        c.ret(10);
        self.save_helper(
            name.into(),
            ["state", "settle", "intrinsic", "any", "initial"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            c.0,
            32,
        )
    }
    fn promise_finally_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[PromiseFinally]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code::new(&["promise", "callback", "intrinsic"]);
        c.native(3, "species", &[0]);
        c.native(4, "callable", &[1]);
        let not_callable = c.unless(4);
        c.native(5, "finallyState", &[3, 1]);
        c.constant(8, C::Boolean(false));
        c.native(6, "finallyFunction", &[5, 8]);
        c.constant(8, C::Boolean(true));
        c.native(7, "finallyFunction", &[5, 8]);
        let selected = c.jump();
        c.patch(not_callable);
        c.mov(6, 1);
        c.mov(7, 1);
        c.patch(selected);
        c.get(8, 0, "then");
        c.call(9, 8, 0, &[6, 7]);
        c.ret(9);
        self.save_helper(
            name.into(),
            vec!["promise".into(), "callback".into(), "intrinsic".into()],
            c.0,
            32,
        )
    }
    fn promise_finally_callback_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[PromiseFinallyCallback]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code::new(&["constructor", "callback", "intrinsic", "value", "rejected"]);
        c.call(5, 1, 30, &[]);
        c.native(6, "resolve", &[0, 5]);
        c.native(7, "thunk", &[3, 4]);
        c.get(8, 6, "then");
        // The then invocation has exactly one argument, including when it is a
        // custom generic then rather than the intrinsic Promise method.
        c.call(9, 8, 6, &[7]);
        c.ret(9);
        self.save_helper(
            name.into(),
            ["constructor", "callback", "intrinsic", "value", "rejected"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            c.0,
            32,
        )
    }
}

#[cfg(test)]
#[path = "promise_combinator_tests.rs"]
mod tests;
