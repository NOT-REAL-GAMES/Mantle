//! Synchronous iterator records and branded Array/String iterator closures.
//! Observable getters, next/return calls and ToLength/ToString conversions run
//! in ordinary verified helper frames; native slices never execute guest code.
use super::*;
use JsConstant as C;
use JsInstruction as I;

// Only freshly allocated objects or values whose private brand was checked
// above may reach this helper; arbitrary guest receivers never do.
fn as_id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        unreachable!("validated iterator object")
    };
    id
}

#[derive(Clone, Debug)]
pub(super) struct IteratorRecord {
    pub(super) iterator: JsValue,
    pub(super) next: JsValue,
    pub(super) current: JsValue,
    pub(super) done: bool,
    pub(super) has_value: bool,
}

impl IteratorRecord {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        for value in [&self.iterator, &self.next, &self.current] {
            if let JsValue::Object(id) = value {
                pending.push(*id);
            }
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + value_bytes(&self.iterator)
            + value_bytes(&self.next)
            + value_bytes(&self.current)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Suspended,
    Executing,
    Completed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArrayKind {
    Keys,
    Values,
    Entries,
}
#[derive(Clone, Debug)]
enum Data {
    Array {
        target: JsValue,
        index: u64,
        kind: ArrayKind,
    },
    String {
        text: Arc<[u16]>,
        index: usize,
    },
}
#[derive(Clone, Debug)]
pub(super) struct NativeIterator {
    data: Data,
    state: State,
}
impl NativeIterator {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        if let Data::Array {
            target: JsValue::Object(id),
            ..
        } = &self.data
        {
            pending.push(*id);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + match &self.data {
                Data::Array { target, .. } => value_bytes(target),
                Data::String { text, .. } => text.len() * 2 + 2 * std::mem::size_of::<usize>(),
            }
    }
    fn complete(&mut self) {
        self.state = State::Completed;
        match &mut self.data {
            Data::Array { target, .. } => *target = JsValue::Undefined,
            Data::String { text, .. } => *text = Arc::from([]),
        }
    }
}

// Kept distinct from a guest result object: the private consumer can use the
// already-proven data fields while public next still receives the fresh object.
struct FastArrayNext {
    result: JsValue,
    value: JsValue,
    done: bool,
}

struct Code(Vec<I>);
impl Code {
    fn emit(&mut self, instruction: I) -> usize {
        let at = self.0.len();
        self.0.push(instruction);
        at
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: slot }
            | I::JumpIfFalse { target: slot, .. }
            | I::PushCatch { target: slot, .. } => *slot = target,
            _ => unreachable!("iterator helper branch"),
        }
    }
    fn name(&mut self, dst: u16, name: &str) {
        self.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.to_vec(),
        });
    }
    fn get(&mut self, dst: u16, object: u16, key: u16) {
        self.emit(I::GetProperty { dst, object, key });
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
}

impl JsRuntime {
    pub(super) fn initialize_iterators(&mut self) -> Result<(), JsError> {
        self.charge_bytes(
            std::mem::size_of_val(&self.iterator_intrinsics)
                + std::mem::size_of_val(&self.array_values_function),
        )?;
        self.iterator_prototype = as_id(self.ordinary()?);
        self.array_iterator_prototype =
            as_id(self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?);
        self.string_iterator_prototype =
            as_id(self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?);
        for (id, name, value, writable) in [
            (
                self.iterator_prototype,
                JsWellKnownSymbol::Iterator,
                self.builtin("Iterator.prototype.[Symbol.iterator]")?,
                true,
            ),
            (
                self.array_iterator_prototype,
                JsWellKnownSymbol::ToStringTag,
                JsValue::string("Array Iterator"),
                false,
            ),
            (
                self.string_iterator_prototype,
                JsWellKnownSymbol::ToStringTag,
                JsValue::string("String Iterator"),
                false,
            ),
        ] {
            let key = Key::Symbol(name.symbol());
            self.own_set(id, key.clone(), value)?;
            let property = self
                .get_object_mut(id)?
                .properties
                .iter_mut()
                .find(|p| p.key == key)
                .expect("iterator property");
            property.enumerable = false;
            property.writable = writable;
        }
        self.method(
            self.array_iterator_prototype,
            "next",
            "ArrayIterator.prototype.next",
        )?;
        self.method(
            self.string_iterator_prototype,
            "next",
            "StringIterator.prototype.next",
        )?;
        for name in ["keys", "values", "entries"] {
            self.method(
                self.array_prototype,
                name,
                &format!("Array.prototype.{name}"),
            )?;
        }
        let values = self
            .get_object(self.array_prototype)?
            .properties
            .iter()
            .find(|p| p.key == key("values"))
            .expect("values method")
            .value
            .clone();
        // Arguments objects receive the intrinsic, not a later guest replacement
        // of Array.prototype.values or Array.prototype[Symbol.iterator].
        self.array_values_function = as_id(values.clone());
        for (id, value) in [
            (self.array_prototype, values),
            (
                self.string_prototype,
                self.builtin("String.prototype.[Symbol.iterator]")?,
            ),
        ] {
            let key = Key::Symbol(JsWellKnownSymbol::Iterator.symbol());
            self.own_set(id, key.clone(), value)?;
            self.get_object_mut(id)?
                .properties
                .iter_mut()
                .find(|p| p.key == key)
                .expect("iterator method")
                .enumerable = false;
        }
        Ok(())
    }
    pub(super) fn initialize_arguments_iterator(&mut self, id: u64) -> Result<(), JsError> {
        let key = Key::Symbol(JsWellKnownSymbol::Iterator.symbol());
        self.own_set(id, key.clone(), JsValue::Object(self.array_values_function))?;
        let property = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|property| property.key == key)
            .expect("arguments iterator property");
        property.enumerable = false;
        // own_set creates writable and configurable data properties. This
        // deliberately bypasses any poisoned inherited Symbol.iterator setter.
        Ok(())
    }
    pub(super) fn iterator_intrinsic(&mut self, name: &str) -> Result<JsValue, JsError> {
        let index = match name {
            "[[iterator.object]]" => 0,
            "[[iterator.record]]" => 1,
            "[[iterator.read]]" => 2,
            "[[iterator.store]]" => 3,
            "[[iterator.string]]" => 4,
            "[[iterator.arrayRead]]" => 5,
            "[[iterator.length]]" => 6,
            "[[iterator.arrayFinish]]" => 7,
            "[[iterator.complete]]" => 8,
            _ => return Err(JsError::Internal("unknown iterator intrinsic".into())),
        };
        let id = self.iterator_intrinsics[index];
        if id != 0 {
            return Ok(JsValue::Object(id));
        }
        let function = self.builtin(name)?;
        self.iterator_intrinsics[index] = as_id(function.clone());
        Ok(function)
    }
    pub(super) fn is_iterator_builtin(name: &str) -> bool {
        matches!(
            name,
            "Array.prototype.keys"
                | "Array.prototype.values"
                | "Array.prototype.entries"
                | "TypedArray.prototype.keys"
                | "TypedArray.prototype.values"
                | "TypedArray.prototype.entries"
                | "ArrayIterator.prototype.next"
                | "StringIterator.prototype.next"
                | "String.prototype.[Symbol.iterator]"
                | "Iterator.prototype.[Symbol.iterator]"
        ) || name.starts_with("[[iterator.")
    }
    pub(super) fn record(&self, value: &JsValue) -> Result<&IteratorRecord, Fault> {
        if let JsValue::Object(id) = value
            && let ObjectKind::IteratorRecord(record) = &self.get_object(*id)?.kind
        {
            return Ok(record);
        }
        Err(
            JsError::Verification("iterator instruction requires a private iterator record".into())
                .into(),
        )
    }
    fn native_iterator(&self, value: &JsValue, array: bool) -> Result<&NativeIterator, Fault> {
        if let JsValue::Object(id) = value
            && let ObjectKind::NativeIterator(iterator) = &self.get_object(*id)?.kind
            && matches!(iterator.data, Data::Array { .. }) == array
        {
            return Ok(iterator);
        }
        Err(JsException::type_error("incompatible iterator receiver").into())
    }
    fn complete_native_iterator(&mut self, value: &JsValue) -> Result<(), Fault> {
        let JsValue::Object(id) = value else {
            return Err(JsError::Verification("iterator state missing".into()).into());
        };
        let ObjectKind::NativeIterator(iterator) = &mut self.get_object_mut(*id)?.kind else {
            return Err(JsError::Verification("iterator state missing".into()).into());
        };
        iterator.complete();
        Ok(())
    }
    pub(super) fn iterator_result(&mut self, value: JsValue, done: bool) -> ResultValue {
        let object = self.ordinary()?;
        let id = as_id(object.clone());
        self.own_set(id, key("value"), value)?;
        self.own_set(id, key("done"), JsValue::Boolean(done))?;
        Ok(object)
    }
    /// One bounded, callback-free element. A miss leaves the iterator entirely
    /// unchanged so the existing helper performs all observable Gets/yields.
    fn array_iterator_fast_next(
        &mut self,
        input: &JsValue,
    ) -> Result<Option<FastArrayNext>, Fault> {
        let iterator = self.native_iterator(input, true)?;
        match iterator.state {
            State::Executing => {
                return Err(JsException::type_error("iterator is already executing").into());
            }
            State::Completed => {
                self.charge(4)?;
                return Ok(Some(FastArrayNext {
                    result: self.iterator_result(JsValue::Undefined, true)?,
                    value: JsValue::Undefined,
                    done: true,
                }));
            }
            State::Suspended => {}
        }
        let Data::Array {
            target: JsValue::Object(target),
            index,
            kind,
        } = iterator.data
        else {
            return Ok(None);
        };
        let object = self.get_object(target)?;
        let ObjectKind::Array(length) = object.kind else {
            return Ok(None);
        };
        // Array writes synchronize this slot and the nonconfigurable own data
        // descriptor. Validate the dense layout too, so even a trusted embedder
        // changing/reordering descriptors cannot turn the hint into semantics.
        if !object.properties.first().is_some_and(|property| {
            !property.accessor
                && property.key.as_string() == Some(&[108, 101, 110, 103, 116, 104])
                && property.value == JsValue::Number(f64::from(length))
        }) {
            return Ok(None);
        }
        let done = index >= u64::from(length);
        let value = if done || kind == ArrayKind::Keys {
            self.charge(4)?;
            JsValue::Undefined
        } else {
            // Array indices fit in ten decimal UTF-16 units. Only probe the
            // dense layout, never scan here: sparse/reordered slots fall back.
            let digits = index.checked_ilog10().unwrap_or(0) as usize + 1;
            self.charge(4 + 2 * digits as u64)?;
            let mut text = [0u16; 10];
            let mut n = index;
            for place in (0..digits).rev() {
                text[place] = u16::from(b'0') + (n % 10) as u16;
                n /= 10;
            }
            let Some(slot) = usize::try_from(index).ok().and_then(|i| i.checked_add(1)) else {
                return Ok(None);
            };
            let Some(property) = self.get_object(target)?.properties.get(slot) else {
                return Ok(None);
            };
            if property.accessor || property.key.as_string() != Some(&text[..digits]) {
                return Ok(None);
            }
            let bytes = value_bytes(&property.value);
            let work = match &property.value {
                JsValue::HostFunction(name) => name.len() as u64 + 1,
                _ => 1,
            };
            self.charge(work)?;
            self.charge_bytes(bytes)?;
            // HostFunction owns a String, unlike the shared guest String/ID
            // variants. Admit the copy before allocating, then reborrow.
            self.get_object(target)?.properties[slot].value.clone()
        };
        let value = if done {
            JsValue::Undefined
        } else {
            match kind {
                ArrayKind::Keys => JsValue::Number(index as f64),
                ArrayKind::Values => value,
                ArrayKind::Entries => {
                    self.array(vec![Some(JsValue::Number(index as f64)), Some(value)])?
                }
            }
        };
        // No safepoint or guest call lies between the source read, intrinsic
        // allocations and publishing state. The caller/record roots the source;
        // fresh pair/result objects are charged by the normal constructors.
        let work = match &value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        self.charge(work)?;
        self.charge_bytes(value_bytes(&value))?;
        let result = self.iterator_result(value.clone(), done)?;
        let ObjectKind::NativeIterator(iterator) =
            &mut self.get_object_mut(as_id(input.clone()))?.kind
        else {
            unreachable!()
        };
        if done {
            iterator.complete();
        } else {
            let Data::Array { index, .. } = &mut iterator.data else {
                unreachable!()
            };
            *index += 1;
            iterator.state = State::Suspended;
        }
        Ok(Some(FastArrayNext {
            result,
            value,
            done,
        }))
    }

    pub(super) fn store_iterator_value(
        &mut self,
        input: &JsValue,
        done: bool,
        value: JsValue,
    ) -> ResultValue {
        self.record(input)?;
        self.charge_bytes(value_bytes(&value))?;
        let ObjectKind::IteratorRecord(record) =
            &mut self.get_object_mut(as_id(input.clone()))?.kind
        else {
            unreachable!()
        };
        record.done = done;
        record.has_value = !done;
        record.current = if done { JsValue::Undefined } else { value };
        if done {
            record.iterator = JsValue::Undefined;
            record.next = JsValue::Undefined;
        }
        Ok(JsValue::Boolean(!done))
    }

    pub(super) fn iterator_value(&mut self, value: &JsValue) -> ResultValue {
        let record = self.record(value)?;
        if record.done || !record.has_value {
            return Err(JsError::Verification("iterator has no current value".into()).into());
        }
        let work = if let JsValue::HostFunction(name) = &record.current {
            name.len() as u64 + 1
        } else {
            1
        };
        // The destination register's fixed slot already exists. Admit its
        // retained payload before cloning, replacing (not adding to) put's fee.
        let bytes = value_bytes(&record.current).saturating_sub(std::mem::size_of::<JsValue>());
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        Ok(self.record(value)?.current.clone())
    }
    pub(super) fn iterator_get(
        &mut self,
        value: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let helper = self.get_iterator_helper()?;
        let validate = self.iterator_intrinsic("[[iterator.object]]")?;
        let record = self.iterator_intrinsic("[[iterator.record]]")?;
        match self.invoke(
            helper,
            JsValue::Undefined,
            vec![value, validate, record],
            Some(dst),
            false,
            host,
        )? {
            InvocationResult::Value(value) => self.put(dst, value)?,
            InvocationResult::Frame => {}
        }
        Ok(())
    }
    pub(super) fn iterator_from_method(
        &mut self,
        value: JsValue,
        method: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let helper = self.iterator_from_method_helper()?;
        let validate = self.iterator_intrinsic("[[iterator.object]]")?;
        let record = self.iterator_intrinsic("[[iterator.record]]")?;
        match self.invoke(
            helper,
            JsValue::Undefined,
            vec![value, method, validate, record],
            Some(dst),
            false,
            host,
        )? {
            InvocationResult::Value(value) => self.put(dst, value)?,
            InvocationResult::Frame => {}
        }
        Ok(())
    }
    pub(super) fn iterator_step(
        &mut self,
        value: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let record = self.record(&value)?;
        if record.done {
            self.put(dst, JsValue::Boolean(false))?;
            return Ok(());
        }
        // Inspect borrowed variants before copying anything: custom next can
        // be a HostFunction with an arbitrarily long, owning String payload.
        let candidate = match (&record.next, &record.iterator) {
            (JsValue::Object(next), JsValue::Object(iterator)) => Some((*next, *iterator)),
            _ => None,
        };
        // Use the captured internal builtin, not a mutable name/prototype Get.
        // Bound/custom next functions and non-native receivers retain the full
        // yielding protocol, including result done/value accessors.
        if let Some((next, iterator)) = candidate
            && matches!(&self.get_object(next)?.kind, ObjectKind::Builtin(name) if name == "ArrayIterator.prototype.next")
            && matches!(&self.get_object(iterator)?.kind, ObjectKind::NativeIterator(native) if matches!(native.data, Data::Array { .. }))
        {
            match self.array_iterator_fast_next(&JsValue::Object(iterator)) {
                Ok(Some(step)) => {
                    let available = self.store_iterator_value(&value, step.done, step.value)?;
                    self.put(dst, available)?;
                    return Ok(());
                }
                Ok(None) => {}
                Err(fault @ (Fault::Native(_) | Fault::Exception(_))) => {
                    // Reentrant builtin next errors have the same record-done
                    // handling as IteratorStepValue's catch; fatal limits bypass.
                    self.store_iterator_value(&value, true, JsValue::Undefined)?;
                    return Err(fault);
                }
                Err(fault) => return Err(fault),
            }
        }
        self.iterator_step_with_value(value, dst, true, host)
    }
    pub(super) fn iterator_skip(
        &mut self,
        value: JsValue,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        if self.record(&value)?.done {
            self.put(dst, JsValue::Boolean(false))?;
            return Ok(());
        }
        self.iterator_step_with_value(value, dst, false, host)
    }
    fn iterator_step_with_value(
        &mut self,
        value: JsValue,
        dst: u16,
        read_value: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let helper = self.iterator_step_helper(read_value)?;
        let read = self.iterator_intrinsic("[[iterator.read]]")?;
        let store = self.iterator_intrinsic("[[iterator.store]]")?;
        let validate = self.iterator_intrinsic("[[iterator.object]]")?;
        match self.invoke(
            helper,
            JsValue::Undefined,
            vec![value, read, store, validate],
            Some(dst),
            false,
            host,
        )? {
            InvocationResult::Value(value) => self.put(dst, value)?,
            InvocationResult::Frame => {}
        }
        Ok(())
    }
    pub(super) fn iterator_close(
        &mut self,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        self.record(&value)?;
        let Some(Handler {
            kind: HandlerKind::ActiveFinally(completion),
            ..
        }) = self.frames.last().and_then(|frame| frame.handlers.last())
        else {
            return Err(JsError::Verification(
                "IteratorClose requires an active finally completion".into(),
            )
            .into());
        };
        let preserve_throw = matches!(completion, Completion::Throw { .. });
        let helper = self.iterator_close_helper()?;
        let read = self.iterator_intrinsic("[[iterator.read]]")?;
        let store = self.iterator_intrinsic("[[iterator.store]]")?;
        let validate = self.iterator_intrinsic("[[iterator.object]]")?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                value,
                JsValue::Boolean(preserve_throw),
                read,
                store,
                validate,
            ],
            None,
            false,
            host,
        )?;
        Ok(())
    }
    pub(super) fn call_iterator_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "Iterator.prototype.[Symbol.iterator]" => this,
            "Array.prototype.keys"
            | "Array.prototype.values"
            | "Array.prototype.entries"
            | "TypedArray.prototype.keys"
            | "TypedArray.prototype.values"
            | "TypedArray.prototype.entries" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(
                        JsException::type_error("iterator receiver is null or undefined").into(),
                    );
                }
                let target = if name.starts_with("TypedArray.") {
                    self.typed_validate(&this)?;
                    this
                } else {
                    self.box_value(this)?
                };
                let kind = if name.ends_with(".keys") {
                    ArrayKind::Keys
                } else if name.ends_with(".entries") {
                    ArrayKind::Entries
                } else {
                    ArrayKind::Values
                };
                self.object(
                    ObjectKind::NativeIterator(Box::new(NativeIterator {
                        data: Data::Array {
                            target,
                            index: 0,
                            kind,
                        },
                        state: State::Suspended,
                    })),
                    Some(self.array_iterator_prototype),
                )?
            }
            "String.prototype.[Symbol.iterator]" => {
                let helper = self.string_iterator_helper()?;
                let create = self.iterator_intrinsic("[[iterator.string]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![this, create],
                    destination,
                    false,
                    host,
                );
            }
            "ArrayIterator.prototype.next" => {
                if let Some(step) = self.array_iterator_fast_next(&this)? {
                    return Ok(InvocationResult::Value(step.result));
                }
                // The brand/state check occurs before the helper catch: a
                // reentrant attempt must not complete the already-running call.
                let iterator = self.native_iterator(&this, true)?;
                match iterator.state {
                    State::Executing => {
                        return Err(JsException::type_error("iterator is already executing").into());
                    }
                    State::Completed => {
                        return Ok(InvocationResult::Value(
                            self.iterator_result(JsValue::Undefined, true)?,
                        ));
                    }
                    State::Suspended => {}
                }
                let helper = self.array_iterator_next_helper()?;
                let read = self.iterator_intrinsic("[[iterator.arrayRead]]")?;
                let length = self.iterator_intrinsic("[[iterator.length]]")?;
                let finish = self.iterator_intrinsic("[[iterator.arrayFinish]]")?;
                let fail = self.iterator_intrinsic("[[iterator.complete]]")?;
                // No guest call or collection occurs between installing state
                // and the helper frame owning this iterator.
                let ObjectKind::NativeIterator(iterator) =
                    &mut self.get_object_mut(as_id(this.clone()))?.kind
                else {
                    unreachable!()
                };
                iterator.state = State::Executing;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![this, read, length, finish, fail],
                    destination,
                    false,
                    host,
                );
            }
            "StringIterator.prototype.next" => {
                let iterator = self.native_iterator(&this, false)?;
                if iterator.state == State::Executing {
                    return Err(JsException::type_error("iterator is already executing").into());
                }
                if iterator.state == State::Completed {
                    return Ok(InvocationResult::Value(
                        self.iterator_result(JsValue::Undefined, true)?,
                    ));
                }
                let Data::String { text, index } = &iterator.data else {
                    unreachable!()
                };
                let (text, index) = (text.clone(), *index);
                if index == text.len() {
                    self.complete_native_iterator(&this)?;
                    self.iterator_result(JsValue::Undefined, true)?
                } else {
                    let width = if (0xD800..=0xDBFF).contains(&text[index])
                        && text
                            .get(index + 1)
                            .is_some_and(|unit| (0xDC00..=0xDFFF).contains(unit))
                    {
                        2
                    } else {
                        1
                    };
                    self.charge(width as u64)?;
                    self.charge_bytes(width * 2 + 32)?;
                    let value = JsValue::utf16(text[index..index + width].to_vec());
                    let ObjectKind::NativeIterator(iterator) =
                        &mut self.get_object_mut(as_id(this))?.kind
                    else {
                        unreachable!()
                    };
                    let Data::String { index, .. } = &mut iterator.data else {
                        unreachable!()
                    };
                    *index += width;
                    self.iterator_result(value, false)?
                }
            }
            "[[iterator.object]]" => {
                let value = arg(0);
                if !is_object(&value) {
                    return Err(
                        JsException::type_error("iterator method result is not an object").into(),
                    );
                }
                value
            }
            "[[iterator.record]]" => self.object(
                ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                    iterator: arg(0),
                    next: arg(1),
                    current: JsValue::Undefined,
                    done: false,
                    has_value: false,
                })),
                None,
            )?,
            "[[iterator.read]]" => {
                let input = args.first().unwrap_or(&JsValue::Undefined);
                let record = self.record(input)?;
                let value = match args.get(1) {
                    Some(JsValue::Number(0.0)) => {
                        return Ok(InvocationResult::Value(JsValue::Boolean(record.done)));
                    }
                    Some(JsValue::Number(1.0)) => &record.iterator,
                    Some(JsValue::Number(2.0)) => &record.next,
                    _ => {
                        return Err(
                            JsError::Verification("invalid iterator record slot".into()).into()
                        );
                    }
                };
                let bytes = value_bytes(value);
                let work = if let JsValue::HostFunction(name) = value {
                    name.len() as u64 + 1
                } else {
                    1
                };
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                let record = self.record(input)?;
                if args.get(1) == Some(&JsValue::Number(1.0)) {
                    record.iterator.clone()
                } else {
                    record.next.clone()
                }
            }
            "[[iterator.store]]" => {
                let input = arg(0);
                let available = self.store_iterator_value(&input, arg(1).is_truthy(), arg(2))?;
                if args.get(3) == Some(&JsValue::Boolean(false)) {
                    let ObjectKind::IteratorRecord(record) =
                        &mut self.get_object_mut(as_id(input))?.kind
                    else {
                        unreachable!()
                    };
                    record.has_value = false;
                }
                available
            }
            "[[iterator.string]]" => {
                let JsValue::String(text) = arg(0) else {
                    return Err(JsError::Verification(
                        "string iterator input is not normalized".into(),
                    )
                    .into());
                };
                self.object(
                    ObjectKind::NativeIterator(Box::new(NativeIterator {
                        data: Data::String { text, index: 0 },
                        state: State::Suspended,
                    })),
                    Some(self.string_iterator_prototype),
                )?
            }
            "[[iterator.arrayRead]]" => {
                let input = arg(0);
                let iterator = self.native_iterator(&input, true)?;
                let Data::Array {
                    target,
                    index,
                    kind,
                } = &iterator.data
                else {
                    unreachable!()
                };
                match arg(1) {
                    JsValue::Number(0.0) => target.clone(),
                    JsValue::Number(1.0) => JsValue::Number(*index as f64),
                    JsValue::Number(2.0) => JsValue::Boolean(*kind == ArrayKind::Keys),
                    JsValue::Number(3.0) => {
                        if let JsValue::Object(id) = target
                            && self.typed_view(*id)?.is_some()
                        {
                            JsValue::Number(self.typed_validate(target)?.2 as f64)
                        } else {
                            JsValue::Undefined
                        }
                    }
                    _ => {
                        return Err(
                            JsError::Verification("invalid native iterator slot".into()).into()
                        );
                    }
                }
            }
            "[[iterator.length]]" => {
                let JsValue::Number(value) = arg(0) else {
                    return Err(
                        JsError::Verification("iterator length is not normalized".into()).into(),
                    );
                };
                JsValue::Number(if value.is_nan() || value <= 0.0 {
                    0.0
                } else {
                    value.floor().min(9_007_199_254_740_991.0)
                })
            }
            "[[iterator.arrayFinish]]" => {
                let input = arg(0);
                let done = arg(1).is_truthy();
                let iterator = self.native_iterator(&input, true)?;
                let Data::Array { index, kind, .. } = iterator.data else {
                    unreachable!()
                };
                let value = if done {
                    JsValue::Undefined
                } else {
                    match kind {
                        ArrayKind::Keys => JsValue::Number(index as f64),
                        ArrayKind::Values => arg(2),
                        ArrayKind::Entries => {
                            self.array(vec![Some(JsValue::Number(index as f64)), Some(arg(2))])?
                        }
                    }
                };
                let result = self.iterator_result(value, done)?;
                let ObjectKind::NativeIterator(iterator) =
                    &mut self.get_object_mut(as_id(input))?.kind
                else {
                    unreachable!()
                };
                if done {
                    iterator.complete();
                } else {
                    let Data::Array { index, .. } = &mut iterator.data else {
                        unreachable!()
                    };
                    *index += 1;
                    iterator.state = State::Suspended;
                }
                result
            }
            "[[iterator.complete]]" => {
                self.complete_native_iterator(&arg(0))?;
                JsValue::Undefined
            }
            _ => return Err(JsError::Internal("unknown iterator builtin".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }

    fn get_iterator_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[GetIterator]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        c.name(0, "value");
        c.name(1, "validate");
        c.name(2, "record");
        c.constant(3, C::Undefined);
        c.emit(I::WellKnownSymbol {
            dst: 4,
            symbol: JsWellKnownSymbol::Iterator,
        });
        c.get(5, 0, 4);
        c.call(6, 5, 0, &[]);
        c.call(6, 1, 3, &[6]);
        c.constant(4, C::String(key("next").into()));
        c.get(7, 6, 4);
        c.call(8, 2, 3, &[6, 7]);
        c.ret(8);
        self.save_helper(
            name.into(),
            vec!["value".into(), "validate".into(), "record".into()],
            c.0,
            9,
        )
    }
    fn iterator_from_method_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[GetIteratorFromMethod]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        c.name(0, "value");
        c.name(1, "method");
        c.name(2, "validate");
        c.name(3, "record");
        c.constant(4, C::Undefined);
        c.call(5, 1, 0, &[]);
        c.call(5, 2, 4, &[5]);
        c.constant(6, C::String(key("next").into()));
        c.get(6, 5, 6);
        c.call(7, 3, 4, &[5, 6]);
        c.ret(7);
        self.save_helper(
            name.into(),
            vec![
                "value".into(),
                "method".into(),
                "validate".into(),
                "record".into(),
            ],
            c.0,
            8,
        )
    }
    fn iterator_step_helper(&mut self, read_value: bool) -> Result<JsValue, JsError> {
        let name = if read_value {
            "[[IteratorStepValue]]"
        } else {
            "[[IteratorStep]]"
        };
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        c.name(0, "record");
        c.name(1, "read");
        c.name(2, "store");
        c.name(3, "validate");
        c.constant(4, C::Undefined);
        c.constant(5, C::Number(0.0));
        c.call(6, 1, 4, &[0, 5]);
        let active = c.emit(I::JumpIfFalse {
            condition: 6,
            target: 0,
        });
        c.constant(6, C::Boolean(false));
        c.ret(6);
        c.patch(active, c.at());
        c.constant(5, C::Number(1.0));
        c.call(7, 1, 4, &[0, 5]);
        c.constant(5, C::Number(2.0));
        c.call(8, 1, 4, &[0, 5]);
        let catch = c.emit(I::PushCatch {
            target: 0,
            register: 11,
        });
        c.call(9, 8, 7, &[]);
        c.call(9, 3, 4, &[9]);
        c.constant(5, C::String(key("done").into()));
        c.get(6, 9, 5);
        let available = c.emit(I::JumpIfFalse {
            condition: 6,
            target: 0,
        });
        c.constant(6, C::Boolean(true));
        c.call(10, 2, 4, &[0, 6, 4]);
        c.emit(I::PopCatch);
        c.ret(10);
        c.patch(available, c.at());
        if read_value {
            c.constant(5, C::String(key("value").into()));
            c.get(9, 9, 5);
        } else {
            c.constant(9, C::Undefined);
        }
        c.constant(6, C::Boolean(false));
        if read_value {
            c.call(10, 2, 4, &[0, 6, 9]);
        } else {
            c.call(10, 2, 4, &[0, 6, 9, 6]);
        }
        c.emit(I::PopCatch);
        c.ret(10);
        c.patch(catch, c.at());
        c.constant(6, C::Boolean(true));
        c.call(10, 2, 4, &[0, 6, 4]);
        c.emit(I::Rethrow { value: 11 });
        self.save_helper(
            name.into(),
            vec![
                "record".into(),
                "read".into(),
                "store".into(),
                "validate".into(),
            ],
            c.0,
            12,
        )
    }
    pub(super) fn iterator_close_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[IteratorClose]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        c.name(0, "record");
        c.name(1, "throwing");
        c.name(2, "read");
        c.name(3, "store");
        c.name(4, "validate");
        c.constant(5, C::Undefined);
        c.constant(6, C::Number(0.0));
        c.call(7, 2, 5, &[0, 6]);
        let active = c.emit(I::JumpIfFalse {
            condition: 7,
            target: 0,
        });
        c.ret(5);
        c.patch(active, c.at());
        c.constant(6, C::Number(1.0));
        c.call(8, 2, 5, &[0, 6]);
        c.constant(7, C::Boolean(true));
        c.call(7, 3, 5, &[0, 7, 5]);
        let catch = c.emit(I::PushCatch {
            target: 0,
            register: 11,
        });
        c.constant(6, C::String(key("return").into()));
        c.get(9, 8, 6);
        c.constant(6, C::Null);
        c.emit(I::Binary {
            dst: 7,
            op: JsBinaryOp::StrictEqual,
            left: 9,
            right: 6,
        });
        c.emit(I::Binary {
            dst: 10,
            op: JsBinaryOp::StrictEqual,
            left: 9,
            right: 5,
        });
        c.emit(I::Binary {
            dst: 7,
            op: JsBinaryOp::BitOr,
            left: 7,
            right: 10,
        });
        let present = c.emit(I::JumpIfFalse {
            condition: 7,
            target: 0,
        });
        c.emit(I::PopCatch);
        c.ret(5);
        c.patch(present, c.at());
        c.call(10, 9, 8, &[]);
        let validate = c.emit(I::JumpIfFalse {
            condition: 1,
            target: 0,
        });
        c.emit(I::PopCatch);
        c.ret(5);
        c.patch(validate, c.at());
        c.call(10, 4, 5, &[10]);
        c.emit(I::PopCatch);
        c.ret(5);
        c.patch(catch, c.at());
        let rethrow = c.emit(I::JumpIfFalse {
            condition: 1,
            target: 0,
        });
        c.ret(5);
        c.patch(rethrow, c.at());
        c.emit(I::Rethrow { value: 11 });
        self.save_helper(
            name.into(),
            vec![
                "record".into(),
                "throwing".into(),
                "read".into(),
                "store".into(),
                "validate".into(),
            ],
            c.0,
            12,
        )
    }
    fn string_iterator_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[StringIteratorCreate]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        c.name(0, "receiver");
        c.name(1, "create");
        c.constant(2, C::Undefined);
        c.emit(I::RequireObjectCoercible { value: 0 });
        c.emit(I::ToString { dst: 0, value: 0 });
        c.call(0, 1, 2, &[0]);
        c.ret(0);
        self.save_helper(
            name.into(),
            vec!["receiver".into(), "create".into()],
            c.0,
            3,
        )
    }
    fn array_iterator_next_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ArrayIteratorNext]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        c.name(0, "iterator");
        c.name(1, "read");
        c.name(2, "length");
        c.name(3, "finish");
        c.name(4, "fail");
        c.constant(5, C::Undefined);
        let catch = c.emit(I::PushCatch {
            target: 0,
            register: 12,
        });
        c.constant(6, C::Number(0.0));
        c.call(7, 1, 5, &[0, 6]);
        c.constant(6, C::Number(1.0));
        c.call(8, 1, 5, &[0, 6]);
        // CreateArrayIterator uses the internal typed-array length, including
        // detached/OOB rejection, even when Array.prototype.values was borrowed.
        c.constant(6, C::Number(3.0));
        c.call(9, 1, 5, &[0, 6]);
        c.emit(I::Binary {
            dst: 10,
            op: JsBinaryOp::StrictEqual,
            left: 9,
            right: 5,
        });
        let typed_length_ready = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.constant(6, C::String(key("length").into()));
        c.get(9, 7, 6);
        c.emit(I::Unary {
            dst: 9,
            op: JsUnaryOp::Plus,
            value: 9,
        });
        c.call(9, 2, 5, &[9]);
        c.patch(typed_length_ready, c.at());
        c.emit(I::Binary {
            dst: 10,
            op: JsBinaryOp::Less,
            left: 8,
            right: 9,
        });
        let done = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.constant(6, C::Number(2.0));
        c.call(10, 1, 5, &[0, 6]);
        let read_value = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.constant(11, C::Undefined);
        let ready = c.emit(I::Jump { target: 0 });
        c.patch(read_value, c.at());
        c.get(11, 7, 8);
        c.patch(ready, c.at());
        c.constant(10, C::Boolean(false));
        c.call(11, 3, 5, &[0, 10, 11]);
        c.emit(I::PopCatch);
        c.ret(11);
        c.patch(done, c.at());
        c.constant(10, C::Boolean(true));
        c.call(11, 3, 5, &[0, 10, 5]);
        c.emit(I::PopCatch);
        c.ret(11);
        c.patch(catch, c.at());
        c.call(6, 4, 5, &[0]);
        c.emit(I::Rethrow { value: 12 });
        self.save_helper(
            name.into(),
            vec![
                "iterator".into(),
                "read".into(),
                "length".into(),
                "finish".into(),
                "fail".into(),
            ],
            c.0,
            13,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(code: Vec<I>, registers: u16) -> JsProgram {
        JsProgram {
            source_url: "fixture:iterator-vm.js".into(),
            entry: 0,
            functions: vec![JsFunction {
                name: "<script>".into(),
                params: vec![],
                parameter_plan: None,
                locals: vec![],
                lexicals: vec![],
                arrow: false,
                generator: false,
                async_function: false,
                code,
                register_count: registers,
                strict: true,
                locations: vec![],
            }],
        }
    }
    fn finish(vm: &mut JsRuntime) -> Result<JsValue, JsError> {
        loop {
            if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
                return Ok(vm.last_result().clone());
            }
        }
    }
    fn call(vm: &mut JsRuntime, function: JsValue, this: JsValue) -> JsValue {
        vm.enqueue_call(function, this, vec![]).unwrap();
        finish(vm).unwrap()
    }
    fn property(vm: &mut JsRuntime, object: &JsValue, name: &str) -> JsValue {
        vm.read_property(object, name, &mut JsEmptyHost).unwrap()
    }
    #[test]
    fn iterator_opcodes_consume_builtin_values_through_the_shared_protocol() {
        let mut vm = JsRuntime::new(JsLimits::default());
        vm.install(program(
            vec![
                I::Constant {
                    dst: 0,
                    value: C::Number(42.0),
                },
                I::Array {
                    dst: 1,
                    items: vec![Some(0)],
                },
                I::GetIterator { dst: 2, value: 1 },
                I::IteratorStep {
                    dst: 3,
                    iterator: 2,
                },
                I::IteratorValue {
                    dst: 4,
                    iterator: 2,
                },
                I::IteratorStep {
                    dst: 3,
                    iterator: 2,
                },
                I::Return { value: 4 },
            ],
            5,
        ))
        .unwrap();
        assert_eq!(finish(&mut vm).unwrap(), JsValue::Number(42.0));
    }
    #[test]
    fn array_iterators_use_live_safe_integer_lengths_and_sticky_completion() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let target = vm.ordinary().unwrap();
        let id = as_id(target.clone());
        vm.own_set(id, key("length"), JsValue::Number(4_294_967_297.0))
            .unwrap();
        vm.own_set(id, key("0"), JsValue::string("first")).unwrap();
        let prototype = JsValue::Object(vm.array_prototype);
        let values = property(&mut vm, &prototype, "values");
        let iterator = call(&mut vm, values, target.clone());
        vm.retain(iterator.clone());
        let next = property(&mut vm, &iterator, "next");
        let result = call(&mut vm, next.clone(), iterator.clone());
        assert_eq!(
            property(&mut vm, &result, "value"),
            JsValue::string("first")
        );
        assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(false));
        vm.own_set(id, key("length"), JsValue::Number(0.0)).unwrap();
        let completed = call(&mut vm, next.clone(), iterator.clone());
        assert_eq!(
            property(&mut vm, &completed, "done"),
            JsValue::Boolean(true)
        );
        vm.own_set(id, key("length"), JsValue::Number(10.0))
            .unwrap();
        let again = call(&mut vm, next, iterator);
        assert_eq!(property(&mut vm, &again, "done"), JsValue::Boolean(true));
        assert_ne!(again, completed);
    }
    #[test]
    fn string_iterators_preserve_code_points_and_lone_utf16_surrogates() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let method = vm
            .get(
                &JsValue::Object(vm.string_prototype),
                &Key::Symbol(JsWellKnownSymbol::Iterator.symbol()),
                &mut JsEmptyHost,
            )
            .unwrap();
        let iterator = call(
            &mut vm,
            method,
            JsValue::utf16(vec![65, 0xD83D, 0xDE00, 0xD800, 66, 0xDC00]),
        );
        vm.retain(iterator.clone());
        let next = property(&mut vm, &iterator, "next");
        for units in [
            vec![65],
            vec![0xD83D, 0xDE00],
            vec![0xD800],
            vec![66],
            vec![0xDC00],
        ] {
            let result = call(&mut vm, next.clone(), iterator.clone());
            assert_eq!(property(&mut vm, &result, "value"), JsValue::utf16(units));
            assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(false));
        }
        let result = call(&mut vm, next, iterator);
        assert_eq!(property(&mut vm, &result, "value"), JsValue::Undefined);
        assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(true));
    }
    #[test]
    fn new_opcodes_validate_registers_record_brand_and_cleanup_state() {
        for instruction in [
            I::GetIterator { dst: 1, value: 0 },
            I::GetIteratorFromMethod {
                dst: 0,
                value: 0,
                method: 1,
            },
            I::IteratorStep {
                dst: 0,
                iterator: 1,
            },
            I::IteratorValue {
                dst: 0,
                iterator: 1,
            },
            I::IteratorClose { iterator: 1 },
            I::Rethrow { value: 1 },
        ] {
            assert!(verify_js(&program(vec![instruction], 1)).is_err());
        }
        for instruction in [
            I::IteratorStep {
                dst: 0,
                iterator: 0,
            },
            I::IteratorValue {
                dst: 0,
                iterator: 0,
            },
            I::IteratorClose { iterator: 0 },
            I::PopFinally,
            I::Rethrow { value: 0 },
        ] {
            let mut vm = JsRuntime::new(JsLimits::default());
            vm.install(program(vec![instruction, I::Return { value: 0 }], 1))
                .unwrap();
            assert!(matches!(finish(&mut vm), Err(JsError::Verification(_))));
        }
    }
    #[test]
    fn private_records_trace_iterator_cached_next_and_current_values() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let target = vm.ordinary().unwrap();
        let next = vm.ordinary().unwrap();
        let current = vm.ordinary().unwrap();
        let ids = [
            as_id(target.clone()),
            as_id(next.clone()),
            as_id(current.clone()),
        ];
        let record = vm
            .object(
                ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                    iterator: target,
                    next,
                    current,
                    done: false,
                    has_value: true,
                })),
                None,
            )
            .unwrap();
        vm.retain(record);
        vm.collect();
        for id in ids {
            assert!(vm.get_object(id).is_ok());
        }
    }
    #[test]
    fn private_record_reads_admit_owning_payloads_before_copying() {
        for slot in [1.0, 2.0] {
            let mut vm = JsRuntime::new(JsLimits::default());
            let name = "native-callback".repeat(1024);
            let record = vm
                .object(
                    ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                        iterator: JsValue::HostFunction(name.clone()),
                        next: JsValue::HostFunction(name.clone()),
                        current: JsValue::Undefined,
                        done: false,
                        has_value: false,
                    })),
                    None,
                )
                .unwrap();
            vm.retain(record.clone());
            let read = |vm: &mut JsRuntime| {
                vm.call_iterator_builtin(
                    "[[iterator.read]]",
                    JsValue::Undefined,
                    vec![record.clone(), JsValue::Number(slot)],
                    None,
                    &mut JsEmptyHost,
                )
            };
            let owned = vm.stats.owned_heap_bytes;
            vm.limits.fuel = vm.job_fuel + 32;
            assert!(matches!(
                read(&mut vm),
                Err(Fault::Fatal(JsError::Resource(_)))
            ));
            assert_eq!(vm.stats.owned_heap_bytes, owned);
            vm.limits.fuel = JsLimits::default().fuel;
            vm.limits.heap_bytes = owned + 32;
            assert!(matches!(
                read(&mut vm),
                Err(Fault::Fatal(JsError::Resource(_)))
            ));
            assert!(!vm.record(&record).unwrap().done);
            vm.limits.heap_bytes = JsLimits::default().heap_bytes;
            vm.collect();
            let owned = vm.stats.owned_heap_bytes;
            let work = vm.job_fuel;
            let result = read(&mut vm).unwrap();
            let InvocationResult::Value(value) = result else {
                panic!("private record read unexpectedly suspended");
            };
            assert_eq!(value, JsValue::HostFunction(name.clone()));
            assert!(vm.stats.owned_heap_bytes >= owned + name.len());
            assert!(vm.job_fuel - work >= name.len() as u64);
            assert_eq!(vm.record(&record).unwrap().iterator, value);
            assert_eq!(vm.record(&record).unwrap().next, value);
        }
    }
    #[test]
    fn iterator_value_admits_before_cloning_and_charges_destination_only_once() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let program = vm
            .add_program(program(vec![I::Return { value: 1 }], 2))
            .unwrap();
        vm.push_frame(
            program,
            0,
            vm.global_env,
            JsValue::Undefined,
            vec![],
            None,
            None,
            FrameKind::Script,
        )
        .unwrap();
        let name = "iterator-current".repeat(1024);
        let record = vm
            .object(
                ObjectKind::IteratorRecord(Box::new(IteratorRecord {
                    iterator: JsValue::Undefined,
                    next: JsValue::Undefined,
                    current: JsValue::HostFunction(name.clone()),
                    done: false,
                    has_value: true,
                })),
                None,
            )
            .unwrap();
        vm.put(0, record.clone()).unwrap();
        vm.put(1, JsValue::Boolean(true)).unwrap();
        let execute = |vm: &mut JsRuntime| {
            vm.execute(
                I::IteratorValue {
                    dst: 1,
                    iterator: 0,
                },
                &mut JsEmptyHost,
            )
        };
        let owned = vm.stats.owned_heap_bytes;
        vm.limits.fuel = vm.job_fuel + 32;
        assert!(matches!(
            execute(&mut vm),
            Err(Fault::Fatal(JsError::Resource(_)))
        ));
        assert_eq!(vm.stats.owned_heap_bytes, owned);
        assert_eq!(
            vm.frames.last().unwrap().registers[1],
            JsValue::Boolean(true)
        );
        vm.limits.fuel = JsLimits::default().fuel;
        vm.limits.heap_bytes = owned + name.len() - 1;
        assert!(matches!(
            execute(&mut vm),
            Err(Fault::Fatal(JsError::Resource(_)))
        ));
        assert_eq!(
            vm.frames.last().unwrap().registers[1],
            JsValue::Boolean(true)
        );
        assert!(vm.record(&record).unwrap().has_value);
        vm.limits.heap_bytes = JsLimits::default().heap_bytes;
        vm.collect();
        let owned = vm.stats.owned_heap_bytes;
        // Exactly one destination payload fits. A second put fee would fail.
        vm.limits.heap_bytes = owned + name.len();
        execute(&mut vm).unwrap();
        assert_eq!(vm.stats.owned_heap_bytes, owned + name.len());
        assert_eq!(
            vm.frames.last().unwrap().registers[1],
            JsValue::HostFunction(name)
        );
    }
    #[test]
    fn retained_guest_names_cannot_spoof_trusted_iterator_helpers() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let id = vm
            .add_program(program(vec![I::Return { value: 0 }], 1))
            .unwrap();
        let fake = vm.closure(id, 0, vm.global_env).unwrap();
        vm.own_set(
            as_id(fake.clone()),
            key("name"),
            JsValue::string("[[GetIterator]]"),
        )
        .unwrap();
        vm.retain(fake.clone());
        assert!(vm.cached_helper("[[GetIterator]]").is_none());
        let real = vm.get_iterator_helper().unwrap();
        assert_ne!(real, fake);
        assert_eq!(vm.cached_helper("[[GetIterator]]"), Some(real));
    }
}

#[cfg(test)]
#[path = "array_iterator_fast_tests.rs"]
mod fast_tests;
