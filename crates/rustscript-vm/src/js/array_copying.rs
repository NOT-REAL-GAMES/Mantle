//! Edition-16 copying and flattening Array methods. Observable operations use
//! verified helper frames. Dense sort buffers and the iterative flattening stack
//! have one frame owner, including on exceptional/fatal/cancelled completion.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use number_builtins::to_integer_or_infinity as integer;

#[cfg(test)]
#[path = "array_copying_tests.rs"]
mod tests;

#[derive(Clone, Debug)]
struct FlatFrame {
    source: JsValue,
    length: u64,
    next: u64,
    depth: f64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ArrayCopyScratch {
    values: Vec<JsValue>,
    merge: Vec<JsValue>,
    stack: Vec<FlatFrame>,
    payload_bytes: usize,
}
impl ArrayCopyScratch {
    pub(super) fn trace(&self, pending: &mut Vec<u64>) {
        for value in self
            .values
            .iter()
            .chain(&self.merge)
            .chain(self.stack.iter().map(|f| &f.source))
        {
            if let JsValue::Object(id) = value {
                pending.push(*id);
            }
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + (self.values.capacity() + self.merge.capacity()) * std::mem::size_of::<JsValue>()
            + self.stack.capacity() * std::mem::size_of::<FlatFrame>()
            + self.payload_bytes
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid Array copying continuation".into())
}
fn storage() -> JsError {
    JsError::Resource("Array copying storage exhausted".into())
}
fn oid(value: &JsValue) -> Result<u64, JsError> {
    if let JsValue::Object(id) = value {
        Ok(*id)
    } else {
        Err(invalid())
    }
}
fn number(value: &JsValue) -> Result<f64, JsError> {
    if let JsValue::Number(n) = value {
        Ok(*n)
    } else {
        Err(invalid())
    }
}
fn index(value: &JsValue) -> Result<u64, JsError> {
    let n = number(value)?;
    if (0.0..=array_like::MAX_LENGTH as f64).contains(&n) && n.fract() == 0.0 {
        Ok(n as u64)
    } else {
        Err(invalid())
    }
}
fn payload(value: &JsValue) -> usize {
    value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>())
}
fn relative(n: f64, len: f64) -> f64 {
    let n = integer(n);
    if n < 0.0 {
        (len + n).max(0.0)
    } else {
        n.min(len)
    }
}

// Params 0..9; constants 10 undefined, 11 zero, 12 one, 13 length, 14 two.
// 15 snapshotted length, 16 result, 17 scratch (sort/flat). 48..50 temporary.
struct Code(Vec<I>);
impl Code {
    fn new(params: &[&str]) -> Self {
        let mut c = Self(Vec::new());
        for (i, name) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: i as u16,
                name: (*name).into(),
            });
        }
        for (dst, value) in [
            (10, C::Undefined),
            (11, C::Number(0.0)),
            (12, C::Number(1.0)),
            (13, C::String(key("length").into())),
            (14, C::Number(2.0)),
        ] {
            c.constant(dst, value);
        }
        c
    }
    fn emit(&mut self, op: I) -> usize {
        let at = self.0.len();
        self.0.push(op);
        at
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: t } | I::JumpIfFalse { target: t, .. } => *t = target,
            _ => unreachable!("Array copying branch"),
        }
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn mov(&mut self, dst: u16, src: u16) {
        self.emit(I::Move { dst, src });
    }
    fn binary(&mut self, dst: u16, op: B, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op,
            left,
            right,
        });
    }
    fn get(&mut self, dst: u16, object: u16, key: u16) {
        self.emit(I::GetProperty { dst, object, key });
    }
    fn number(&mut self, dst: u16, value: u16) {
        self.emit(I::Unary {
            dst,
            op: JsUnaryOp::Plus,
            value,
        });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
    }
    fn native(&mut self, dst: u16, op: &str, args: &[u16]) {
        self.constant(50, C::String(key(op).into()));
        let mut inputs = vec![50];
        inputs.extend_from_slice(args);
        self.call(dst, 5, 10, &inputs);
    }
    fn species(&mut self, dst: u16, op: &str, args: &[u16]) {
        self.constant(50, C::String(key(op).into()));
        let mut inputs = vec![50];
        inputs.extend_from_slice(args);
        self.call(dst, 6, 10, &inputs);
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
    fn back(&mut self, target: usize) {
        self.emit(I::Jump { target });
    }
    fn inc(&mut self, register: u16) {
        self.binary(register, B::Add, register, 12);
    }
    fn loop_less(&mut self, cursor: u16, end: u16) -> (usize, usize) {
        let at = self.at();
        self.binary(48, B::Less, cursor, end);
        (at, self.unless(48))
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
}

impl JsRuntime {
    pub(super) fn call_array_copying(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let method = name.strip_prefix("Array.prototype.").ok_or_else(invalid)?;
        let first = args.first().cloned().unwrap_or(JsValue::Undefined);
        if method == "toSorted"
            && !matches!(first, JsValue::Undefined)
            && self.type_of(&first) != "function"
        {
            return Err(JsException::type_error("array comparator is not callable").into());
        }
        let object = self.box_value(this)?;
        let second = args.get(1).cloned().unwrap_or(JsValue::Undefined);
        let count = args.len();
        let helper = self.array_copy_helper(method)?;
        let intrinsic = self.array_copy_function()?;
        let species = if matches!(method, "flat" | "flatMap") {
            self.array_species_intrinsic()?
        } else {
            JsValue::Undefined
        };
        let (compare, native_compare, converter) = if method == "toSorted" {
            (
                self.sort_compare_helper()?,
                self.builtin("[[array.sortCompare]]")?,
                self.primitive_function()?,
            )
        } else {
            (JsValue::Undefined, JsValue::Undefined, JsValue::Undefined)
        };
        let list = if method == "toSpliced" {
            self.arguments_adopt(args)?
        } else {
            JsValue::Undefined
        };
        let result = self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                object,
                first,
                second,
                list.clone(),
                JsValue::Number(count as f64),
                intrinsic,
                species,
                compare,
                native_compare,
                converter,
            ],
            destination,
            false,
            host,
        );
        if method == "toSpliced" {
            self.claim_constructor_list(result, list)
        } else {
            result
        }
    }
    fn array_copy_function(&mut self) -> Result<JsValue, JsError> {
        if self.array_copy_intrinsic == 0 {
            self.array_copy_intrinsic = oid(&self.builtin("[[arrayCopy]]")?)?;
        }
        Ok(JsValue::Object(self.array_copy_intrinsic))
    }
    fn copy_scratch(&self, value: &JsValue) -> Result<&ArrayCopyScratch, JsError> {
        match &self.get_object(oid(value)?)?.kind {
            ObjectKind::ArrayCopyScratch(s) => Ok(s),
            _ => Err(invalid()),
        }
    }
    fn copy_scratch_mut(&mut self, value: &JsValue) -> Result<&mut ArrayCopyScratch, JsError> {
        match &mut self.get_object_mut(oid(value)?)?.kind {
            ObjectKind::ArrayCopyScratch(s) => Ok(s),
            _ => Err(invalid()),
        }
    }
    fn copy_scratch_new(&mut self) -> Result<JsValue, JsError> {
        if self
            .frames
            .last()
            .is_none_or(|f| f.array_copy_scratch.is_some())
        {
            return Err(invalid());
        }
        let value = self.object(ObjectKind::ArrayCopyScratch(Box::default()), None)?;
        let id = oid(&value)?;
        self.frames
            .last_mut()
            .expect("validated copying owner")
            .array_copy_scratch = Some(id);
        Ok(value)
    }
    pub(super) fn release_array_copy_scratch(&mut self, id: u64) {
        let released = match self.copy_scratch_mut(&JsValue::Object(id)) {
            Ok(s) => {
                let bytes = s.heap_bytes() - std::mem::size_of::<ArrayCopyScratch>();
                *s = ArrayCopyScratch::default();
                bytes
            }
            Err(error) => {
                self.deferred_fault = Some(error);
                return;
            }
        };
        if let Err(error) = self.copy_release(released) {
            self.deferred_fault = Some(error);
        }
    }
    fn copy_admit(&mut self, bytes: usize) -> Result<(), JsError> {
        if self
            .stats
            .owned_heap_bytes
            .checked_add(bytes)
            .is_none_or(|n| n > self.limits.heap_bytes)
        {
            return Err(JsError::Resource("accounted heap exhausted".into()));
        }
        self.charge_bytes(bytes)
    }
    fn copy_release(&mut self, bytes: usize) -> Result<(), JsError> {
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(|| JsError::Internal("Array copying ownership underflow".into()))?;
        Ok(())
    }
    // The full next buffer is admitted while the old allocation is live. The
    // owner already roots the state; no collection occurs inside this operation.
    fn copy_reserve(&mut self, value: &JsValue, which: u8) -> Result<(), JsError> {
        let s = self.copy_scratch(value)?;
        let (len, cap, unit) = match which {
            0 => (
                s.values.len(),
                s.values.capacity(),
                std::mem::size_of::<JsValue>(),
            ),
            1 => (
                s.merge.len(),
                s.merge.capacity(),
                std::mem::size_of::<JsValue>(),
            ),
            2 => (
                s.stack.len(),
                s.stack.capacity(),
                std::mem::size_of::<FlatFrame>(),
            ),
            _ => return Err(invalid()),
        };
        if len < cap {
            return Ok(());
        }
        let next = cap.checked_mul(2).ok_or_else(storage)?.max(4);
        let bytes = next.checked_mul(unit).ok_or_else(storage)?;
        self.charge(len as u64)?;
        self.copy_admit(bytes)?;
        let s = self.copy_scratch_mut(value)?;
        let (result, actual) = match which {
            0 => {
                let result = s.values.try_reserve_exact(next - len);
                (result, s.values.capacity())
            }
            1 => {
                let result = s.merge.try_reserve_exact(next - len);
                (result, s.merge.capacity())
            }
            2 => {
                let result = s.stack.try_reserve_exact(next - len);
                (result, s.stack.capacity())
            }
            _ => unreachable!(),
        };
        if result.is_err() {
            self.copy_release(bytes)?;
            return Err(storage());
        }
        self.copy_release(cap * unit)?;
        if actual > next {
            self.charge_bytes((actual - next).checked_mul(unit).ok_or_else(storage)?)?;
        }
        Ok(())
    }
    fn copy_store(
        &mut self,
        state: &JsValue,
        which: bool,
        at: usize,
        value: JsValue,
    ) -> Result<(), JsError> {
        let s = self.copy_scratch(state)?;
        let values = if which { &s.merge } else { &s.values };
        let len = values.len();
        if at > len {
            return Err(invalid());
        }
        let old = values.get(at).map_or(0, payload);
        let new = payload(&value);
        let payload_bytes = s
            .payload_bytes
            .checked_sub(old)
            .and_then(|n| n.checked_add(new))
            .ok_or_else(storage)?;
        self.charge(1)?;
        if at == len {
            self.copy_reserve(state, u8::from(which))?;
        }
        if new > old {
            self.copy_admit(new - old)?;
        } else {
            self.copy_release(old - new)?;
        }
        let s = self.copy_scratch_mut(state)?;
        s.payload_bytes = payload_bytes;
        let values = if which { &mut s.merge } else { &mut s.values };
        if at == len {
            values.push(value);
        } else {
            values[at] = value;
        }
        Ok(())
    }
    fn copy_read(&mut self, state: &JsValue, which: bool, at: usize) -> Result<JsValue, JsError> {
        let s = self.copy_scratch(state)?;
        let value = (if which { &s.merge } else { &s.values })
            .get(at)
            .ok_or_else(invalid)?;
        let bytes = value_bytes(value);
        let work = match value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        let s = self.copy_scratch(state)?;
        Ok((if which { &s.merge } else { &s.values })[at].clone())
    }
    fn flat_push(
        &mut self,
        state: &JsValue,
        source: JsValue,
        length: u64,
        depth: f64,
    ) -> Result<(), JsError> {
        if !is_object(&source) || length > array_like::MAX_LENGTH || depth.is_nan() || depth < 0.0 {
            return Err(invalid());
        }
        let extra = payload(&source);
        let payload_bytes = self
            .copy_scratch(state)?
            .payload_bytes
            .checked_add(extra)
            .ok_or_else(storage)?;
        self.charge(1)?;
        self.copy_reserve(state, 2)?;
        self.copy_admit(extra)?;
        let s = self.copy_scratch_mut(state)?;
        s.payload_bytes = payload_bytes;
        s.stack.push(FlatFrame {
            source,
            length,
            next: 0,
            depth,
        });
        Ok(())
    }
    // At most one frame is retired per instruction, including a deeply nested
    // chain of empty arrays. Returning 1 asks the helper to take another turn.
    fn flat_ready(&mut self, state: &JsValue) -> Result<f64, JsError> {
        self.charge(1)?;
        let Some(top) = self.copy_scratch(state)?.stack.last() else {
            return Ok(0.0);
        };
        if top.next < top.length {
            return Ok(2.0);
        }
        let extra = payload(&top.source);
        self.copy_release(extra)?;
        let s = self.copy_scratch_mut(state)?;
        s.payload_bytes = s.payload_bytes.checked_sub(extra).ok_or_else(invalid)?;
        s.stack.pop();
        Ok(1.0)
    }
    pub(super) fn call_array_copy_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(op) = arg(0) else {
            return Err(invalid().into());
        };
        let op = String::from_utf16(&op).map_err(|_| invalid())?;
        let result = match op.as_str() {
            "length" => JsValue::Number(array_like::to_length(number(&arg(1))?) as f64),
            "relative" => JsValue::Number(relative(number(&arg(1))?, number(&arg(2))?)),
            "integer" => JsValue::Number(integer(number(&arg(1))?)),
            "positive" => JsValue::Number(number(&arg(1))?.max(0.0)),
            "min" => JsValue::Number(number(&arg(1))?.min(number(&arg(2))?)),
            "create" => {
                let len = index(&arg(1))?;
                if len > u64::from(u32::MAX) {
                    return Err(JsException::new("RangeError", "invalid array length").into());
                }
                self.object(ObjectKind::Array(len as u32), Some(self.array_prototype))?
            }
            "define" => {
                let at = index(&arg(2))?;
                if at >= array_like::MAX_LENGTH {
                    return Err(JsException::type_error(
                        "flattened array exceeds maximum safe index",
                    )
                    .into());
                }
                let key = pkey(&at.to_string());
                if let Some(result) =
                    self.typed_create_data(arg(1), &key, arg(3), destination, host)?
                {
                    return Ok(result);
                }
                self.array_from_define(arg(1), key, arg(3))?;
                JsValue::Undefined
            }
            "replaceIndex" => {
                let len = number(&arg(2))?;
                let n = integer(number(&arg(1))?);
                let at = if n < 0.0 { len + n } else { n };
                if !(0.0..len).contains(&at) {
                    return Err(
                        JsException::new("RangeError", "Array.with index is out of range").into(),
                    );
                }
                JsValue::Number(at)
            }
            "spliceLength" => {
                let len = index(&arg(1))?;
                let removed = index(&arg(2))?;
                let inserted = index(&arg(3))?;
                let next = len
                    .checked_sub(removed)
                    .and_then(|n| n.checked_add(inserted))
                    .ok_or_else(invalid)?;
                if next > array_like::MAX_LENGTH {
                    return Err(JsException::type_error("array exceeds maximum safe length").into());
                }
                JsValue::Number(next as f64)
            }
            "item" => {
                let at = usize::try_from(index(&arg(2))?).map_err(|_| invalid())?;
                let list = arg(1);
                let value = self.arguments_value_ref(&list, at)?;
                let bytes = value_bytes(value);
                let work = match value {
                    JsValue::HostFunction(name) => name.len() as u64 + 1,
                    _ => 1,
                };
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                self.arguments_value_ref(&list, at)?.clone()
            }
            "callable" => {
                if self.type_of(&arg(1)) != "function" {
                    return Err(JsException::type_error("array callback is not callable").into());
                }
                JsValue::Undefined
            }
            "isArray" => JsValue::Boolean(match arg(1) {
                JsValue::Object(id) => matches!(self.get_object(id)?.kind, ObjectKind::Array(_)),
                _ => false,
            }),
            "present" => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(JsException::unsupported(
                        "native array HasProperty requires an exact capability",
                    )
                    .into());
                };
                let at = index(&arg(2))?;
                self.charge(16)?;
                self.charge_bytes(32)?;
                JsValue::Boolean(self.reflect_has(id, &pkey(&at.to_string()))?)
            }
            "scratch" => self.copy_scratch_new()?,
            "append" => {
                let at = self.copy_scratch(&arg(1))?.values.len();
                self.copy_store(&arg(1), false, at, arg(2))?;
                JsValue::Undefined
            }
            "read" => self.copy_read(
                &arg(1),
                arg(2).is_truthy(),
                usize::try_from(index(&arg(3))?).map_err(|_| invalid())?,
            )?,
            "write" => {
                self.copy_store(
                    &arg(1),
                    true,
                    usize::try_from(index(&arg(2))?).map_err(|_| invalid())?,
                    arg(3),
                )?;
                JsValue::Undefined
            }
            "swap" => {
                let s = self.copy_scratch_mut(&arg(1))?;
                std::mem::swap(&mut s.values, &mut s.merge);
                JsValue::Undefined
            }
            "flatPush" => {
                self.flat_push(&arg(1), arg(2), index(&arg(3))?, number(&arg(4))?)?;
                JsValue::Undefined
            }
            "flatReady" => JsValue::Number(self.flat_ready(&arg(1))?),
            "flatSource" => {
                let state = arg(1);
                let source = &self
                    .copy_scratch(&state)?
                    .stack
                    .last()
                    .ok_or_else(invalid)?
                    .source;
                let bytes = value_bytes(source);
                let work = match source {
                    JsValue::HostFunction(name) => name.len() as u64 + 1,
                    _ => 1,
                };
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                self.copy_scratch(&state)?
                    .stack
                    .last()
                    .ok_or_else(invalid)?
                    .source
                    .clone()
            }
            "flatDepth" => JsValue::Number(
                self.copy_scratch(&arg(1))?
                    .stack
                    .last()
                    .ok_or_else(invalid)?
                    .depth,
            ),
            "flatOuter" => JsValue::Boolean(self.copy_scratch(&arg(1))?.stack.len() == 1),
            "flatIndex" => {
                let top = self
                    .copy_scratch_mut(&arg(1))?
                    .stack
                    .last_mut()
                    .ok_or_else(invalid)?;
                if top.next >= top.length {
                    return Err(invalid().into());
                }
                let at = top.next;
                top.next += 1;
                JsValue::Number(at as f64)
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }

    fn array_copy_helper(&mut self, method: &str) -> Result<JsValue, JsError> {
        let name = format!("[[ArrayCopy:{method}]]");
        if let Some(value) = self.cached_helper(&name) {
            return Ok(value);
        }
        let params = [
            "object",
            "first",
            "second",
            "items",
            "count",
            "intrinsic",
            "species",
            "compare",
            "nativeCompare",
            "converter",
        ];
        let mut c = Code::new(&params);
        c.get(15, 0, 13);
        c.number(15, 15);
        c.native(15, "length", &[15]);
        match method {
            "toReversed" => {
                c.native(16, "create", &[15]);
                c.mov(18, 11);
                let (start, done) = c.loop_less(18, 15);
                c.binary(19, B::Subtract, 15, 12);
                c.binary(19, B::Subtract, 19, 18);
                c.get(21, 0, 19);
                c.native(49, "define", &[16, 18, 21]);
                c.inc(18);
                c.back(start);
                c.patch(done, c.at());
                c.ret(16);
            }
            "with" => {
                c.number(17, 1);
                c.native(17, "replaceIndex", &[17, 15]);
                c.native(16, "create", &[15]);
                c.mov(18, 11);
                let (start, done) = c.loop_less(18, 15);
                c.binary(48, B::StrictEqual, 18, 17);
                let ordinary = c.unless(48);
                c.mov(21, 2);
                let define = c.jump();
                c.patch(ordinary, c.at());
                c.get(21, 0, 18);
                c.patch(define, c.at());
                c.native(49, "define", &[16, 18, 21]);
                c.inc(18);
                c.back(start);
                c.patch(done, c.at());
                c.ret(16);
            }
            "toSpliced" => Self::copy_spliced_code(&mut c),
            "toSorted" => Self::copy_sorted_code(&mut c),
            "flat" | "flatMap" => Self::copy_flat_code(&mut c, method == "flatMap"),
            _ => return Err(invalid()),
        }
        self.save_helper(name, params.map(str::to_owned).into(), c.0, 51)
    }
    fn copy_spliced_code(c: &mut Code) {
        c.number(17, 1);
        c.native(17, "relative", &[17, 15]); // actualStart
        c.mov(19, 11);
        c.mov(22, 11); // skipCount, insertCount
        c.binary(48, B::StrictEqual, 4, 11);
        let has_start = c.unless(48);
        let normalized_empty = c.jump();
        c.patch(has_start, c.at());
        c.binary(48, B::StrictEqual, 4, 12);
        let has_delete = c.unless(48);
        c.binary(19, B::Subtract, 15, 17);
        let normalized_one = c.jump();
        c.patch(has_delete, c.at());
        c.number(19, 2);
        c.native(19, "integer", &[19]);
        c.native(19, "positive", &[19]);
        c.binary(20, B::Subtract, 15, 17);
        c.native(19, "min", &[19, 20]);
        c.binary(22, B::Subtract, 4, 14);
        c.patch(normalized_empty, c.at());
        c.patch(normalized_one, c.at());
        c.native(20, "spliceLength", &[15, 19, 22]);
        c.native(16, "create", &[20]);
        c.mov(18, 11);
        let (prefix, prefixed) = c.loop_less(18, 17);
        c.get(21, 0, 18);
        c.native(49, "define", &[16, 18, 21]);
        c.inc(18);
        c.back(prefix);
        c.patch(prefixed, c.at());
        c.mov(23, 11);
        let (insert, inserted) = c.loop_less(23, 22);
        c.binary(24, B::Add, 23, 14);
        c.native(21, "item", &[3, 24]);
        c.native(49, "define", &[16, 18, 21]);
        c.inc(18);
        c.inc(23);
        c.back(insert);
        c.patch(inserted, c.at());
        c.binary(23, B::Add, 17, 19);
        let (suffix, done) = c.loop_less(23, 15);
        c.get(21, 0, 23);
        c.native(49, "define", &[16, 18, 21]);
        c.inc(18);
        c.inc(23);
        c.back(suffix);
        c.patch(done, c.at());
        c.ret(16);
    }
    fn copy_sorted_code(c: &mut Code) {
        c.native(16, "create", &[15]);
        c.native(17, "scratch", &[]);
        c.mov(18, 11);
        let (gather, gathered) = c.loop_less(18, 15);
        c.get(21, 0, 18);
        c.native(49, "append", &[17, 21]);
        c.inc(18);
        c.back(gather);
        c.patch(gathered, c.at());
        c.mov(19, 12); // width
        let (pass, sorted) = c.loop_less(19, 15);
        c.mov(20, 11); // batch start
        let (batch, pass_done) = c.loop_less(20, 15);
        c.binary(21, B::Add, 20, 19);
        c.native(21, "min", &[21, 15]); // middle
        c.binary(22, B::Add, 21, 19);
        c.native(22, "min", &[22, 15]); // end
        c.mov(23, 20);
        c.mov(24, 21);
        c.mov(25, 20); // left, right, output
        let (merge, merged) = c.loop_less(25, 22);
        c.binary(48, B::Less, 23, 21);
        let no_left = c.unless(48);
        c.binary(48, B::Less, 24, 22);
        let no_right = c.unless(48);
        c.native(26, "read", &[17, 11, 23]);
        c.native(27, "read", &[17, 11, 24]);
        c.call(28, 7, 10, &[26, 27, 1, 9, 8]);
        let take_left = c.unless(28);
        c.patch(no_left, c.at());
        c.native(28, "read", &[17, 11, 24]);
        c.native(49, "write", &[17, 25, 28]);
        c.inc(24);
        let advance = c.jump();
        c.patch(no_right, c.at());
        c.patch(take_left, c.at());
        c.native(28, "read", &[17, 11, 23]);
        c.native(49, "write", &[17, 25, 28]);
        c.inc(23);
        c.patch(advance, c.at());
        c.inc(25);
        c.back(merge);
        c.patch(merged, c.at());
        c.mov(20, 22);
        c.back(batch);
        c.patch(pass_done, c.at());
        c.native(49, "swap", &[17]);
        c.binary(19, B::Multiply, 19, 14);
        c.back(pass);
        c.patch(sorted, c.at());
        c.mov(18, 11);
        let (write, done) = c.loop_less(18, 15);
        c.native(21, "read", &[17, 11, 18]);
        c.native(49, "define", &[16, 18, 21]);
        c.inc(18);
        c.back(write);
        c.patch(done, c.at());
        c.ret(16);
    }
    fn copy_flat_code(c: &mut Code, mapped: bool) {
        c.mov(20, 12); // depth
        if mapped {
            c.native(49, "callable", &[1]);
        } else {
            c.binary(48, B::StrictEqual, 1, 10);
            let supplied = c.unless(48);
            let ready = c.jump();
            c.patch(supplied, c.at());
            c.number(20, 1);
            c.native(20, "integer", &[20]);
            c.native(20, "positive", &[20]);
            c.patch(ready, c.at());
        }
        c.species(16, "species", &[0, 11]);
        c.native(17, "scratch", &[]);
        c.native(49, "flatPush", &[17, 0, 15, 20]);
        c.mov(24, 11); // targetIndex survives across every stack frame
        let step = c.at();
        c.native(48, "flatReady", &[17]);
        c.binary(49, B::StrictEqual, 48, 11);
        let unfinished = c.unless(49);
        c.ret(16);
        c.patch(unfinished, c.at());
        c.binary(49, B::StrictEqual, 48, 12);
        let ready = c.unless(49);
        c.back(step);
        c.patch(ready, c.at());
        c.native(25, "flatSource", &[17]);
        c.native(18, "flatIndex", &[17]);
        c.native(20, "flatDepth", &[17]);
        c.native(48, "present", &[25, 18]);
        let hole = c.unless(48);
        c.get(21, 25, 18);
        if mapped {
            c.native(48, "flatOuter", &[17]);
            let inner = c.unless(48);
            c.call(21, 1, 2, &[21, 18, 25]);
            c.patch(inner, c.at());
        }
        c.binary(48, B::Greater, 20, 11);
        let leaf = c.unless(48);
        c.native(48, "isArray", &[21]);
        let not_array = c.unless(48);
        c.get(22, 21, 13);
        c.number(22, 22);
        c.native(22, "length", &[22]);
        c.binary(20, B::Subtract, 20, 12);
        c.native(49, "flatPush", &[17, 21, 22, 20]);
        c.back(step);
        c.patch(leaf, c.at());
        c.patch(not_array, c.at());
        c.native(49, "define", &[16, 24, 21]);
        c.inc(24);
        c.patch(hole, c.at());
        c.back(step);
    }
}
