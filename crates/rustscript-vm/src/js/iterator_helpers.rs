//! ES2025 synchronous Iterator helpers. Observable operations run in verified
//! frames; lazy continuations retain only two records and scalar progress.
use super::*;
use iterators::IteratorRecord;

#[path = "iterator_helper_code.rs"]
mod code;
#[cfg(test)]
#[path = "iterator_helper_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HelperKind {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
}
#[derive(Clone, Debug)]
pub(super) struct IteratorHelper {
    outer: Option<u64>,
    inner: Option<u64>,
    callback: JsValue,
    kind: HelperKind,
    counter: u64,
    remaining: f64,
    started: bool,
    executing: bool,
    completed: bool,
}
impl IteratorHelper {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        pending.extend(self.outer);
        pending.extend(self.inner);
        if let JsValue::Object(id) = self.callback {
            pending.push(id);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + value_bytes(&self.callback)
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid Iterator helper continuation".into())
}
fn id(value: &JsValue) -> Result<u64, JsError> {
    if let JsValue::Object(id) = value {
        Ok(*id)
    } else {
        Err(invalid())
    }
}
impl JsRuntime {
    pub(super) fn initialize_iterator_helpers(&mut self) -> Result<(), JsError> {
        self.charge_bytes(4 * std::mem::size_of::<u64>())?;
        self.iterator_constructor = id(&self.builtin("Iterator")?)?;
        self.intrinsic_property(
            self.iterator_constructor,
            "prototype",
            JsValue::Object(self.iterator_prototype),
            false,
            false,
        )?;
        self.intrinsic_property(
            self.global_object,
            "Iterator",
            JsValue::Object(self.iterator_constructor),
            true,
            true,
        )?;
        self.method(self.iterator_constructor, "from", "Iterator.from")?;
        self.iterator_helper_prototype =
            id(&self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?)?;
        self.iterator_wrapper_prototype =
            id(&self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?)?;
        for (target, prefix) in [
            (self.iterator_helper_prototype, "IteratorHelper"),
            (self.iterator_wrapper_prototype, "IteratorWrapper"),
        ] {
            for name in ["next", "return"] {
                self.method(target, name, &format!("{prefix}.prototype.{name}"))?;
            }
        }
        self.own_set(
            self.iterator_helper_prototype,
            Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            JsValue::string("Iterator Helper"),
        )?;
        let p = self
            .get_object_mut(self.iterator_helper_prototype)?
            .properties
            .last_mut()
            .expect("tag");
        p.enumerable = false;
        p.writable = false;
        for name in [
            "map", "filter", "take", "drop", "flatMap", "reduce", "toArray", "forEach", "some",
            "every", "find",
        ] {
            self.method(
                self.iterator_prototype,
                name,
                &format!("Iterator.prototype.{name}"),
            )?;
        }
        for (name, key) in [
            ("constructor", Key::String(key("constructor"))),
            (
                "[Symbol.toStringTag]",
                Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            ),
        ] {
            let getter = self.builtin(&format!("get Iterator.prototype.{name}"))?;
            let setter = self.builtin(&format!("set Iterator.prototype.{name}"))?;
            self.define_accessor(
                self.iterator_prototype,
                key.clone(),
                Some(getter),
                Some(setter),
            )?;
            let p = self
                .get_object_mut(self.iterator_prototype)?
                .properties
                .iter_mut()
                .find(|p| p.key == key)
                .expect("accessor");
            p.enumerable = false;
            p.configurable = true;
        }
        Ok(())
    }
    fn iterator_helper_native(&mut self) -> Result<JsValue, JsError> {
        if self.iterator_helper_intrinsic == 0 {
            self.iterator_helper_intrinsic = id(&self.builtin("[[iteratorHelper]]")?)?;
        }
        Ok(JsValue::Object(self.iterator_helper_intrinsic))
    }
    fn helper_state(&self, value: &JsValue) -> Result<&IteratorHelper, Fault> {
        if let JsValue::Object(id) = value
            && let ObjectKind::IteratorHelper(state) = &self.get_object(*id)?.kind
        {
            return Ok(state);
        }
        Err(JsException::type_error("incompatible Iterator Helper receiver").into())
    }
    fn helper_state_mut(&mut self, value: &JsValue) -> Result<&mut IteratorHelper, JsError> {
        if let ObjectKind::IteratorHelper(state) = &mut self.get_object_mut(id(value)?)?.kind {
            Ok(state)
        } else {
            Err(invalid())
        }
    }
    fn helper_complete(&mut self, value: &JsValue) -> Result<(), JsError> {
        let state = self.helper_state_mut(value)?;
        let released =
            value_bytes(&state.callback).saturating_sub(value_bytes(&JsValue::Undefined));
        state.outer = None;
        state.inner = None;
        state.callback = JsValue::Undefined;
        state.executing = false;
        state.completed = true;
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(released)
            .ok_or_else(invalid)?;
        Ok(())
    }
    pub(super) fn release_iterator_helper_active(&mut self, id: u64) {
        if let Err(error) = self.helper_complete(&JsValue::Object(id)) {
            self.deferred_fault = Some(error);
        }
    }
    fn helper_disarm(&mut self, value: &JsValue) -> Result<(), JsError> {
        let id = id(value)?;
        let frame = self.frames.last_mut().ok_or_else(invalid)?;
        if frame.iterator_helper_active != Some(id) {
            return Err(invalid());
        }
        frame.iterator_helper_active = None;
        self.helper_state_mut(value)?.executing = false;
        Ok(())
    }
    fn helper_read(&mut self, value: &JsValue, slot: u8) -> ResultValue {
        let s = self.helper_state(value)?;
        let result = match slot {
            0 => return Ok(s.outer.map(JsValue::Object).unwrap_or(JsValue::Undefined)),
            1 => return Ok(s.inner.map(JsValue::Object).unwrap_or(JsValue::Undefined)),
            2 => &s.callback,
            3 => return Ok(JsValue::Number(s.counter as f64)),
            4 => return Ok(JsValue::Number(s.remaining)),
            _ => return Err(invalid().into()),
        };
        let bytes = value_bytes(result);
        let work = if let JsValue::HostFunction(name) = result {
            name.len() as u64 + 1
        } else {
            1
        };
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        Ok(self.helper_state(value)?.callback.clone())
    }
    pub(super) fn call_iterator_helper_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        new_target: Option<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[iteratorHelper]]" {
            return self.iterator_helper_operation(args, destination, host);
        }
        let present = args.len() >= 2;
        let mut args = args.into_iter();
        let first = args.next().unwrap_or(JsValue::Undefined);
        let second = args.next().unwrap_or(JsValue::Undefined);
        if name == "get Iterator.prototype.constructor" {
            return Ok(InvocationResult::Value(JsValue::Object(
                self.iterator_constructor,
            )));
        }
        if name == "get Iterator.prototype.[Symbol.toStringTag]" {
            return Ok(InvocationResult::Value(JsValue::string("Iterator")));
        }
        let operation = match name {
            "Iterator" => {
                let Some(target) = new_target else {
                    return Err(
                        JsException::type_error("Iterator requires a derived constructor").into(),
                    );
                };
                if target == JsValue::Object(self.iterator_constructor) {
                    return Err(
                        JsException::type_error("Iterator is an abstract constructor").into(),
                    );
                }
                let helper = self.iterator_constructor_code()?;
                let native = self.iterator_helper_native()?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![target, native],
                    destination,
                    false,
                    host,
                );
            }
            "Iterator.from" => "from",
            "IteratorWrapper.prototype.next" => "wrapperNext",
            "IteratorWrapper.prototype.return" => "wrapperReturn",
            "IteratorHelper.prototype.next" | "IteratorHelper.prototype.return" => {
                let state = self.helper_state(&this)?;
                if state.executing {
                    return Err(
                        JsException::type_error("Iterator Helper is already executing").into(),
                    );
                }
                if state.completed {
                    return Ok(InvocationResult::Value(
                        self.iterator_result(JsValue::Undefined, true)?,
                    ));
                }
                if name.ends_with(".return") {
                    "helperReturn"
                } else {
                    match state.kind {
                        HelperKind::Map => "nextMap",
                        HelperKind::Filter => "nextFilter",
                        HelperKind::Take => "nextTake",
                        HelperKind::Drop => "nextDrop",
                        HelperKind::FlatMap => "nextFlatMap",
                    }
                }
            }
            "set Iterator.prototype.constructor" => "setConstructor",
            "set Iterator.prototype.[Symbol.toStringTag]" => "setTag",
            _ => name
                .strip_prefix("Iterator.prototype.")
                .ok_or_else(invalid)?,
        };
        let helper = self.iterator_public_code(operation)?;
        let native = self.iterator_helper_native()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![this, first, second, JsValue::Boolean(present), native],
            destination,
            false,
            host,
        )
    }
    fn iterator_helper_operation(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let mut args = args.into_iter();
        let JsValue::Number(operation) = args.next().unwrap_or(JsValue::Undefined) else {
            return Err(invalid().into());
        };
        let a = args.next().unwrap_or(JsValue::Undefined);
        let b = args.next().unwrap_or(JsValue::Undefined);
        let c = args.next().unwrap_or(JsValue::Undefined);
        let d = args.next().unwrap_or(JsValue::Undefined);
        self.charge(1)?;
        let value = match operation as u8 {
            // Require an object, optionally allowing primitive strings for from.
            0 => {
                if !is_object(&a) && !(b.is_truthy() && matches!(a, JsValue::String(_))) {
                    return Err(
                        JsException::type_error("Iterator receiver must be an object").into(),
                    );
                }
                a
            }
            1 => self.object(
                ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                    iterator: a,
                    next: b,
                    current: JsValue::Undefined,
                    done: false,
                    has_value: false,
                })),
                None,
            )?,
            2 => {
                if !self.is_callable(&a) {
                    return Err(JsException::type_error("Iterator callback is not callable").into());
                }
                a
            }
            3 => {
                let JsValue::Number(n) = a else {
                    return Err(invalid().into());
                };
                if n.is_nan() {
                    return Err(JsException::new(
                        "RangeError",
                        "Iterator limit must be nonnegative",
                    )
                    .into());
                }
                let n = number_builtins::to_integer_or_infinity(n);
                if n < 0.0 {
                    return Err(JsException::new(
                        "RangeError",
                        "Iterator limit must be nonnegative",
                    )
                    .into());
                }
                JsValue::Number(n)
            }
            4 => {
                // Create a lazy helper; callback/record are transferred, not cloned.
                self.record(&a)?;
                let JsValue::Number(kind) = b else {
                    return Err(invalid().into());
                };
                let kind = match kind as u8 {
                    0 => HelperKind::Map,
                    1 => HelperKind::Filter,
                    2 => HelperKind::Take,
                    3 => HelperKind::Drop,
                    4 => HelperKind::FlatMap,
                    _ => return Err(invalid().into()),
                };
                let remaining = if let JsValue::Number(n) = d { n } else { 0.0 };
                self.object(
                    ObjectKind::IteratorHelper(Box::new(IteratorHelper {
                        outer: Some(id(&a)?),
                        inner: None,
                        callback: c,
                        kind,
                        counter: 0,
                        remaining,
                        started: false,
                        executing: false,
                        completed: false,
                    })),
                    Some(self.iterator_helper_prototype),
                )?
            }
            5 => {
                // Claim ownership only after the verified helper frame exists.
                let state = self.helper_state(&a)?;
                if state.executing {
                    return Err(
                        JsException::type_error("Iterator Helper is already executing").into(),
                    );
                }
                if state.completed {
                    return Err(invalid().into());
                }
                let frame = self.frames.last_mut().ok_or_else(invalid)?;
                if frame.iterator_helper_active.is_some() {
                    return Err(invalid().into());
                }
                frame.iterator_helper_active = Some(id(&a)?);
                let state = self.helper_state_mut(&a)?;
                state.started = true;
                state.executing = true;
                JsValue::Undefined
            }
            6 => {
                let JsValue::Number(slot) = b else {
                    return Err(invalid().into());
                };
                self.helper_read(&a, slot as u8)?
            }
            7 => {
                let next = self
                    .helper_state(&a)?
                    .counter
                    .checked_add(1)
                    .ok_or_else(|| JsError::Resource("Iterator counter exhausted".into()))?;
                self.helper_state_mut(&a)?.counter = next;
                JsValue::Undefined
            }
            8 => {
                let state = self.helper_state_mut(&a)?;
                if state.remaining.is_finite() && state.remaining > 0.0 {
                    state.remaining -= 1.0;
                }
                JsValue::Undefined
            }
            9 => {
                if !matches!(b, JsValue::Undefined) {
                    self.record(&b)?;
                }
                self.helper_state_mut(&a)?.inner = if matches!(b, JsValue::Undefined) {
                    None
                } else {
                    Some(id(&b)?)
                };
                JsValue::Undefined
            }
            10 => {
                // Allocate before releasing active ownership.
                let result = self.iterator_result(b, false)?;
                self.helper_disarm(&a)?;
                result
            }
            11 => {
                let result = self.iterator_result(JsValue::Undefined, true)?;
                self.helper_complete(&a)?;
                self.helper_disarm(&a)?;
                result
            }
            12 => {
                self.helper_complete(&a)?;
                self.helper_disarm(&a)?;
                JsValue::Undefined
            }
            13 => {
                // Explicit close shares the existing exact completion precedence.
                self.record(&a)?;
                let helper = self.iterator_close_helper()?;
                let read = self.iterator_intrinsic("[[iterator.read]]")?;
                let store = self.iterator_intrinsic("[[iterator.store]]")?;
                let validate = self.iterator_intrinsic("[[iterator.object]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![a, b, read, store, validate],
                    destination,
                    false,
                    host,
                );
            }
            14 => {
                let slot = match b {
                    JsValue::Number(n) => n as u8,
                    _ => return Err(invalid().into()),
                };
                let record = self.record(&a)?;
                let v = if slot == 1 {
                    &record.iterator
                } else {
                    &record.next
                };
                let bytes = value_bytes(v);
                let work = if let JsValue::HostFunction(s) = v {
                    s.len() as u64 + 1
                } else {
                    1
                };
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                let record = self.record(&a)?;
                if slot == 1 {
                    record.iterator.clone()
                } else {
                    record.next.clone()
                }
            }
            15 => {
                // Iterator.from uses intrinsic OrdinaryHasInstance, not @@hasInstance.
                self.record(&a)?;
                let iterator = &self.record(&a)?.iterator;
                let mut current = match iterator {
                    JsValue::Object(i) => Some(*i),
                    JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                        return Err(JsException::unsupported(
                            "native Iterator.from prototype capability is unavailable",
                        )
                        .into());
                    }
                    _ => return Err(invalid().into()),
                };
                let mut found = false;
                for _ in 0..128 {
                    self.charge(1)?;
                    let Some(i) = current else {
                        break;
                    };
                    current = self.get_object(i)?.prototype;
                    if current == Some(self.iterator_prototype) {
                        found = true;
                        break;
                    }
                }
                if found {
                    self.iterator_record_iterator(&a)?
                } else {
                    if current.is_some() {
                        return Err(
                            JsError::Resource("Iterator prototype depth exceeded".into()).into(),
                        );
                    }
                    self.object(
                        ObjectKind::IteratorWrapper(id(&a)?),
                        Some(self.iterator_wrapper_prototype),
                    )?
                }
            }
            16 => {
                if let JsValue::Object(i) = a
                    && let ObjectKind::IteratorWrapper(record) = self.get_object(i)?.kind
                {
                    JsValue::Object(record)
                } else {
                    return Err(
                        JsException::type_error("incompatible Iterator wrapper receiver").into(),
                    );
                }
            }
            17 => {
                let helper = self.iterator_flattenable_code()?;
                let native = self.iterator_helper_native()?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![a, b, native],
                    destination,
                    false,
                    host,
                );
            }
            18 => {
                // ToArray owns its new Array in ordinary frame registers.
                let JsValue::Number(index) = b else {
                    return Err(invalid().into());
                };
                if index >= (u32::MAX as f64) {
                    return Err(JsException::new(
                        "RangeError",
                        "Iterator result Array is too large",
                    )
                    .into());
                }
                self.array_from_define(
                    a,
                    Key::String((index as u32).to_string().encode_utf16().collect()),
                    c,
                )?;
                JsValue::Undefined
            }
            19 => self.array(vec![])?,
            20 => {
                return Err(JsException::type_error(
                    "reduce of empty iterator without initial value",
                )
                .into());
            }
            21 => {
                let proto = match a {
                    JsValue::Object(i) => {
                        self.get_object(i)?;
                        i
                    }
                    JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                        return Err(JsException::unsupported(
                            "native constructor prototype capability is unavailable",
                        )
                        .into());
                    }
                    _ => self.iterator_prototype,
                };
                self.object(ObjectKind::Ordinary, Some(proto))?
            }
            22 => {
                // SetterThatIgnoresPrototypeProperties own-descriptor decision.
                if !is_object(&a) || a == JsValue::Object(self.iterator_prototype) {
                    return Err(JsException::type_error(
                        "invalid Iterator prototype setter receiver",
                    )
                    .into());
                }
                let JsValue::Object(i) = a else {
                    return Err(JsException::unsupported(
                        "native Iterator setter descriptor capability is unavailable",
                    )
                    .into());
                };
                let k = if b.is_truthy() {
                    Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol())
                } else {
                    Key::String(key("constructor"))
                };
                self.descriptor_definition_charge(i, &k)?;
                // Both keys are non-index keys, so all supported exotics use
                // their ordinary own-property table. Inspect presence without
                // cloning an arbitrary owning descriptor payload.
                let present = self
                    .get_object(i)?
                    .properties
                    .iter()
                    .any(|property| property.key == k);
                if !present {
                    self.array_from_define(a, k, c)?;
                }
                JsValue::Boolean(present)
            }
            23 => self.iterator_result(JsValue::Undefined, true)?,
            24 => {
                // Suspended-start return completes before observable closing.
                let state = self.helper_state(&a)?;
                if state.executing {
                    return Err(
                        JsException::type_error("Iterator Helper is already executing").into(),
                    );
                }
                if state.completed {
                    return Err(invalid().into());
                }
                let frame = self.frames.last_mut().ok_or_else(invalid)?;
                if frame.iterator_helper_active.is_some() {
                    return Err(invalid().into());
                }
                frame.iterator_helper_active = Some(id(&a)?);
                let state = self.helper_state_mut(&a)?;
                if state.started {
                    state.executing = true;
                } else {
                    state.completed = true;
                }
                JsValue::Undefined
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn iterator_record_iterator(&mut self, record: &JsValue) -> ResultValue {
        // Every valid record iterator here is a local Object; no owning clone.
        if let JsValue::Object(id) = self.record(record)?.iterator {
            Ok(JsValue::Object(id))
        } else {
            Err(invalid().into())
        }
    }
}
