//! Edition-16 generic Array methods. Logical indices are exact Number integers
//! through 2^53-1, never host pointers or dense-allocation sizes. Observable
//! operations use ordinary VM instructions and yield between iterations.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use number_builtins::to_integer_or_infinity as integer;

pub(super) const MAX_LENGTH: u64 = 9_007_199_254_740_991;
pub(super) fn to_length(number: f64) -> u64 {
    if number.is_nan() || number <= 0.0 {
        0
    } else {
        number.floor().min(MAX_LENGTH as f64) as u64
    }
}
pub(super) fn safe_index(units: &[u16]) -> Option<u64> {
    if units.is_empty() || units.len() > 16 || (units.len() > 1 && units[0] == 48) {
        return None;
    }
    let mut value = 0u64;
    for unit in units {
        if !(48..=57).contains(unit) {
            return None;
        }
        value = value * 10 + u64::from(*unit - 48);
    }
    (value <= MAX_LENGTH).then_some(value)
}
fn relative(number: f64, length: f64) -> f64 {
    let number = integer(number);
    if number < 0.0 {
        (length + number).max(0.0)
    } else {
        number.min(length)
    }
}

// Registers 0..2 are object, intrinsic arguments Array, private operation.
// Constants: 3 undefined, 4 "length", 5 zero, 6 one, 7 maximum safe length.
// 8 is snapshotted length, 9 argument count; 45 is the private operation name.
pub(super) struct Code(pub(super) Vec<I>);
impl Code {
    pub(super) fn new() -> Self {
        let mut c = Self(Vec::new());
        for (dst, name) in ["object", "argumentsList", "intrinsic"].iter().enumerate() {
            c.emit(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        c.constant(3, C::Undefined);
        c.constant(4, C::String(key("length").into()));
        c.constant(5, C::Number(0.0));
        c.constant(6, C::Number(1.0));
        c.constant(7, C::Number(MAX_LENGTH as f64));
        c.get(9, 1, 4);
        c
    }
    pub(super) fn emit(&mut self, instruction: I) -> usize {
        let i = self.0.len();
        self.0.push(instruction);
        i
    }
    pub(super) fn at(&self) -> usize {
        self.0.len()
    }
    pub(super) fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: t }
            | I::JumpIfFalse { target: t, .. }
            | I::PushFinally { target: t } => *t = target,
            _ => unreachable!("array-like helper branch"),
        }
    }
    pub(super) fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    pub(super) fn mov(&mut self, dst: u16, src: u16) {
        self.emit(I::Move { dst, src });
    }
    pub(super) fn get(&mut self, dst: u16, object: u16, key: u16) {
        self.emit(I::GetProperty { dst, object, key });
    }
    pub(super) fn set(&mut self, object: u16, key: u16, value: u16) {
        self.emit(I::SetProperty { object, key, value });
    }
    pub(super) fn delete(&mut self, object: u16, key: u16) {
        self.emit(I::DeleteProperty {
            dst: 44,
            object,
            key,
        });
    }
    pub(super) fn binary(&mut self, dst: u16, op: B, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op,
            left,
            right,
        });
    }
    pub(super) fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
    }
    pub(super) fn native(&mut self, dst: u16, name: &str, args: &[u16]) {
        self.constant(45, C::String(key(name).into()));
        let mut inputs = vec![45];
        inputs.extend_from_slice(args);
        self.call(dst, 2, 3, &inputs);
    }
    pub(super) fn arg(&mut self, dst: u16, index: u32) {
        // The internal Array retains only present actual arguments. A missing
        // argument is undefined even if Array.prototype has an indexed getter.
        self.constant(43, C::Number(f64::from(index)));
        self.binary(42, B::Less, 43, 9);
        let missing = self.unless(42);
        self.get(dst, 1, 43);
        let done = self.jump();
        self.patch(missing, self.at());
        self.mov(dst, 3);
        self.patch(done, self.at());
    }
    pub(super) fn number(&mut self, dst: u16, value: u16) {
        self.emit(I::Unary {
            dst,
            op: JsUnaryOp::Plus,
            value,
        });
    }
    pub(super) fn length(&mut self) {
        self.get(8, 0, 4);
        self.number(8, 8);
        self.native(8, "length", &[8]);
    }
    pub(super) fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    pub(super) fn jump(&mut self) -> usize {
        self.emit(I::Jump { target: 0 })
    }
    pub(super) fn unless(&mut self, condition: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition,
            target: 0,
        })
    }
    pub(super) fn loop_if_less(&mut self, index: u16, length: u16) -> (usize, usize) {
        let start = self.at();
        self.binary(42, B::Less, index, length);
        let done = self.unless(42);
        (start, done)
    }
    pub(super) fn back(&mut self, start: usize) {
        self.emit(I::Jump { target: start });
    }
    pub(super) fn increment(&mut self, index: u16) {
        self.binary(index, B::Add, index, 6);
    }
    pub(super) fn decrement(&mut self, index: u16) {
        self.binary(index, B::Subtract, index, 6);
    }
    pub(super) fn define(&mut self, target: u16, index: u16, value: u16) {
        self.native(44, "define", &[target, index, value]);
    }
    fn move_property(&mut self, source: u16, target: u16) {
        self.binary(40, B::In, source, 0);
        let absent = self.unless(40);
        self.get(41, 0, source);
        self.set(0, target, 41);
        let after = self.jump();
        self.patch(absent, self.at());
        self.delete(0, target);
        self.patch(after, self.at());
    }
    fn check_growth(&mut self, base: u16, added: u16) {
        self.native(44, "growth", &[base, added]);
    }
    fn species(&mut self, dst: u16, length: u16) {
        self.native(dst, "species", &[0, length]);
    }
}

impl JsRuntime {
    pub(super) fn array_like_function(&mut self) -> Result<JsValue, JsError> {
        if self.array_like_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[arrayLike]]")? else {
                return Err(JsError::Internal(
                    "array-like intrinsic is not a function".into(),
                ));
            };
            self.array_like_intrinsic = id;
        }
        Ok(JsValue::Object(self.array_like_intrinsic))
    }

    pub(super) fn call_array_like(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let object = if name == "Function.prototype.apply" {
            if !self.is_callable(&this) {
                return Err(JsException::type_error("apply receiver is not callable").into());
            }
            this
        } else {
            if matches!(this, JsValue::Null | JsValue::Undefined) {
                return Err(
                    JsException::type_error("array method receiver is null or undefined").into(),
                );
            }
            self.box_value(this)?
        };
        let helper = self.array_like_helper(name)?;
        let arguments = self.fresh_array_values(args.into_iter().map(Some))?;
        let intrinsic = self.array_like_function()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![object, arguments, intrinsic],
            destination,
            false,
            host,
        )
    }
    /// String.raw ignores its receiver; Gets and ToString run as VM instructions.
    pub(super) fn call_string_raw(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.array_like_helper("String.raw")?;
        let arguments = self.fresh_array_values(args.into_iter().map(Some))?;
        let intrinsic = self.array_like_function()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![JsValue::Undefined, arguments, intrinsic],
            destination,
            false,
            host,
        )
    }
    // https://262.ecma-international.org/16.0/#sec-string.raw
    fn build_string_raw(c: &mut Code) {
        c.arg(10, 0);
        c.native(10, "toObject", &[10]);
        c.constant(11, C::String(key("raw").into()));
        c.get(11, 10, 11);
        c.native(11, "toObject", &[11]);
        c.get(8, 11, 4);
        c.number(8, 8);
        c.native(8, "length", &[8]);
        c.constant(12, C::String(key("").into()));
        c.binary(40, B::Less, 5, 8);
        let empty = c.unless(40);
        c.mov(13, 5);
        let start = c.at();
        c.get(14, 11, 13);
        c.emit(I::ToString { dst: 14, value: 14 });
        c.binary(12, B::Add, 12, 14);
        c.binary(15, B::Add, 13, 6);
        c.binary(40, B::StrictEqual, 15, 8);
        let more = c.unless(40);
        c.ret(12);
        c.patch(more, c.at());
        // Substitution i is actual argument i + 1; absent ones add nothing.
        c.binary(40, B::Less, 15, 9);
        let absent = c.unless(40);
        c.get(14, 1, 15);
        c.emit(I::ToString { dst: 14, value: 14 });
        c.binary(12, B::Add, 12, 14);
        c.patch(absent, c.at());
        c.mov(13, 15);
        c.back(start);
        c.patch(empty, c.at());
        c.ret(12);
    }
    pub(super) fn call_array_like_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(operation) = arg(0) else {
            return Err(JsError::Verification("array-like operation is absent".into()).into());
        };
        // Only trusted helper code can obtain this intrinsic. Names are short,
        // fixed ASCII constants, and malformed internal invocations still fail.
        let operation = String::from_utf16(&operation)
            .map_err(|_| JsError::Verification("invalid array-like operation".into()))?;
        let numeric = |value: JsValue| -> Result<f64, Fault> {
            if let JsValue::Number(number) = value {
                Ok(number)
            } else {
                Err(JsError::Verification("array-like number is not normalized".into()).into())
            }
        };
        let value = match operation.as_str() {
            "length" => JsValue::Number(to_length(numeric(arg(1))?) as f64),
            "integer" => JsValue::Number(integer(numeric(arg(1))?)),
            "relative" => JsValue::Number(relative(numeric(arg(1))?, numeric(arg(2))?)),
            "min" => JsValue::Number(numeric(arg(1))?.min(numeric(arg(2))?)),
            "max" => JsValue::Number(numeric(arg(1))?.max(numeric(arg(2))?)),
            "growth" => {
                let base = numeric(arg(1))?;
                let added = numeric(arg(2))?;
                if base > MAX_LENGTH as f64 - added {
                    return Err(JsException::type_error(
                        "array-like length exceeds maximum safe integer",
                    )
                    .into());
                }
                JsValue::Undefined
            }
            "species" => return self.array_species_create(arg(1), arg(2), destination, host),
            "create" => {
                let length = numeric(arg(1))?;
                if !(0.0..=f64::from(u32::MAX)).contains(&length) || length.fract() != 0.0 {
                    return Err(JsException::new("RangeError", "invalid array length").into());
                }
                self.object(ObjectKind::Array(length as u32), Some(self.array_prototype))?
            }
            "define" => {
                let index = numeric(arg(2))?;
                if !(0.0..=MAX_LENGTH as f64).contains(&index) || index.fract() != 0.0 {
                    return Err(JsError::Verification("array-like index is invalid".into()).into());
                }
                let name = pkey(&number_string(index));
                if let Some(result) =
                    self.typed_create_data(arg(1), &name, arg(3), destination, host)?
                {
                    return Ok(result);
                }
                self.array_from_define(arg(1), name, arg(3))?;
                JsValue::Undefined
            }
            "spreadable" => return self.array_concat_spreadable(arg(1), destination, host),
            "same" => {
                let left = arg(1);
                let right = arg(2);
                if let (JsValue::String(a), JsValue::String(b)) = (&left, &right)
                    && !Arc::ptr_eq(a, b)
                {
                    self.charge_category(a.len().min(b.len()) as u64, ChargeKind::String)?;
                }
                if matches!((&left, &right), (JsValue::BigInt(_), JsValue::BigInt(_))) {
                    self.charge_same_value(&left, &right)?;
                }
                JsValue::Boolean(
                    strict_equal(&left, &right)
                        || matches!((&left,&right),(JsValue::Number(a),JsValue::Number(b))if a.is_nan()&&b.is_nan()),
                )
            }
            "callable" => JsValue::Boolean(self.is_callable(&arg(1))),
            "toObject" => {
                if matches!(arg(1), JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to an object",
                    )
                    .into());
                }
                self.box_value(arg(1))?
            }
            "object" => {
                if !is_object(&arg(1)) {
                    return Err(
                        JsException::type_error("apply argument list is not an object").into(),
                    );
                }
                arg(1)
            }
            "objectString" => {
                return self.call_builtin(
                    "Object.prototype.toString",
                    arg(1),
                    Vec::new(),
                    destination,
                    false,
                    host,
                );
            }
            "joinFinish" => {
                let pieces = self.arguments_take(&arg(1))?;
                let mut length = 0usize;
                self.charge(pieces.len() as u64)?;
                for piece in &pieces {
                    let JsValue::String(units) = piece else {
                        return Err(JsError::Verification("join piece is not text".into()).into());
                    };
                    length = length
                        .checked_add(units.len())
                        .ok_or_else(|| JsError::Resource("joined string size exhausted".into()))?;
                }
                // The immutable Arc conversion allocates while the Vec is
                // still live. Keep all input pieces admitted as well, and
                // reserve both output payloads plus the Arc reference counts.
                let bytes = length
                    .checked_mul(4)
                    .and_then(|bytes| bytes.checked_add(2 * std::mem::size_of::<usize>()))
                    .ok_or_else(|| JsError::Resource("joined string size exhausted".into()))?;
                self.charge_category(length as u64, ChargeKind::String)?;
                self.charge_bytes(bytes)?;
                let mut output = Vec::new();
                output
                    .try_reserve_exact(length)
                    .map_err(|_| JsError::Resource("joined string allocation failed".into()))?;
                if output.capacity() > length {
                    self.charge_bytes((output.capacity() - length) * 2)?;
                }
                for piece in &pieces {
                    let JsValue::String(units) = piece else {
                        unreachable!()
                    };
                    output.extend_from_slice(units);
                }
                JsValue::utf16(output)
            }
            _ => return Err(JsError::Verification("unknown array-like operation".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn array_like_helper(&mut self, method: &str) -> Result<JsValue, JsError> {
        let name = format!("[[Modern:{method}]]");
        if let Some(value) = self.cached_helper(&name) {
            return Ok(value);
        }
        let mut c = Code::new();
        match method {
            "Array.prototype.toString" => {
                c.constant(10, C::String(key("join").into()));
                c.get(11, 0, 10);
                c.native(12, "callable", &[11]);
                let fallback = c.unless(12);
                c.call(12, 11, 0, &[]);
                c.ret(12);
                c.patch(fallback, c.at());
                c.native(12, "objectString", &[0]);
                c.ret(12);
            }
            "String.raw" => Self::build_string_raw(&mut c),
            "Function.prototype.apply" => self.build_apply(&mut c),
            "Array.prototype.concat" => self.build_concat(&mut c),
            _ => {
                c.length();
                match method {
                    "Array.prototype.push" => {
                        c.check_growth(8, 9);
                        c.mov(10, 5);
                        let (start, done) = c.loop_if_less(10, 9);
                        c.get(11, 1, 10);
                        c.set(0, 8, 11);
                        c.increment(8);
                        c.increment(10);
                        c.back(start);
                        c.patch(done, c.at());
                        c.set(0, 4, 8);
                        c.ret(8);
                    }
                    "Array.prototype.pop" => {
                        c.binary(10, B::StrictEqual, 8, 5);
                        let nonempty = c.unless(10);
                        c.set(0, 4, 5);
                        c.ret(3);
                        c.patch(nonempty, c.at());
                        c.decrement(8);
                        c.get(11, 0, 8);
                        c.delete(0, 8);
                        c.set(0, 4, 8);
                        c.ret(11);
                    }
                    "Array.prototype.shift" => {
                        c.binary(10, B::StrictEqual, 8, 5);
                        let nonempty = c.unless(10);
                        c.set(0, 4, 5);
                        c.ret(3);
                        c.patch(nonempty, c.at());
                        c.get(11, 0, 5);
                        c.mov(10, 6);
                        let (start, done) = c.loop_if_less(10, 8);
                        c.binary(12, B::Subtract, 10, 6);
                        c.move_property(10, 12);
                        c.increment(10);
                        c.back(start);
                        c.patch(done, c.at());
                        c.decrement(8);
                        c.delete(0, 8);
                        c.set(0, 4, 8);
                        c.ret(11);
                    }
                    "Array.prototype.unshift" => {
                        c.check_growth(8, 9);
                        c.binary(10, B::StrictEqual, 9, 5);
                        let nonempty = c.unless(10);
                        c.set(0, 4, 8);
                        c.ret(8);
                        c.patch(nonempty, c.at());
                        c.mov(10, 8);
                        let start = c.at();
                        c.binary(12, B::Greater, 10, 5);
                        let done = c.unless(12);
                        c.decrement(10);
                        c.binary(12, B::Add, 10, 9);
                        c.move_property(10, 12);
                        c.back(start);
                        c.patch(done, c.at());
                        c.mov(10, 5);
                        let (start, done) = c.loop_if_less(10, 9);
                        c.get(11, 1, 10);
                        c.set(0, 10, 11);
                        c.increment(10);
                        c.back(start);
                        c.patch(done, c.at());
                        c.binary(8, B::Add, 8, 9);
                        c.set(0, 4, 8);
                        c.ret(8);
                    }
                    "Array.prototype.includes" => self.build_includes(&mut c),
                    "Array.prototype.reverse" => self.build_reverse(&mut c),
                    "Array.prototype.slice" => self.build_slice(&mut c),
                    "Array.prototype.splice" => self.build_splice(&mut c),
                    "Array.prototype.join" => self.build_join(&mut c),
                    _ => {
                        return Err(JsError::Internal(format!(
                            "unknown modern Array method {method}"
                        )));
                    }
                }
            }
        }
        self.save_helper(
            name,
            vec!["object".into(), "argumentsList".into(), "intrinsic".into()],
            c.0,
            46,
        )
    }
    fn build_includes(&self, c: &mut Code) {
        c.binary(10, B::StrictEqual, 8, 5);
        let nonempty = c.unless(10);
        c.constant(10, C::Boolean(false));
        c.ret(10);
        c.patch(nonempty, c.at());
        c.arg(11, 0);
        c.arg(12, 1);
        c.number(12, 12);
        c.native(12, "relative", &[12, 8]);
        let (start, done) = c.loop_if_less(12, 8);
        c.get(13, 0, 12);
        c.native(14, "same", &[13, 11]);
        let next = c.unless(14);
        c.ret(14);
        c.patch(next, c.at());
        c.increment(12);
        c.back(start);
        c.patch(done, c.at());
        c.constant(14, C::Boolean(false));
        c.ret(14);
    }
    fn build_reverse(&self, c: &mut Code) {
        c.mov(10, 5);
        let start = c.at();
        c.binary(15, B::Subtract, 8, 10);
        c.decrement(15);
        c.binary(11, B::Less, 10, 15);
        let done = c.unless(11);
        c.binary(11, B::In, 10, 0);
        let no_lower = c.unless(11);
        c.get(13, 0, 10);
        c.patch(no_lower, c.at());
        c.binary(12, B::In, 15, 0);
        let no_upper = c.unless(12);
        c.get(14, 0, 15);
        c.patch(no_upper, c.at());
        let lower_absent = c.unless(11);
        let upper_absent = c.unless(12);
        c.set(0, 10, 14);
        c.set(0, 15, 13);
        let both_done = c.jump();
        c.patch(upper_absent, c.at());
        c.delete(0, 10);
        c.set(0, 15, 13);
        let lower_done = c.jump();
        c.patch(lower_absent, c.at());
        let neither = c.unless(12);
        c.set(0, 10, 14);
        c.delete(0, 15);
        c.patch(both_done, c.at());
        c.patch(lower_done, c.at());
        c.patch(neither, c.at());
        c.increment(10);
        c.back(start);
        c.patch(done, c.at());
        c.ret(0);
    }
    fn build_slice(&self, c: &mut Code) {
        c.arg(10, 0);
        c.number(10, 10);
        c.native(10, "relative", &[10, 8]);
        c.arg(11, 1);
        c.binary(12, B::StrictEqual, 11, 3);
        let explicit = c.unless(12);
        c.mov(11, 8);
        let normalized = c.jump();
        c.patch(explicit, c.at());
        c.number(11, 11);
        c.native(11, "relative", &[11, 8]);
        c.patch(normalized, c.at());
        c.binary(12, B::Subtract, 11, 10);
        c.native(12, "max", &[12, 5]);
        c.species(13, 12);
        c.mov(14, 5);
        let (start, done) = c.loop_if_less(10, 11);
        c.binary(15, B::In, 10, 0);
        let absent = c.unless(15);
        c.get(16, 0, 10);
        c.define(13, 14, 16);
        c.patch(absent, c.at());
        c.increment(10);
        c.increment(14);
        c.back(start);
        c.patch(done, c.at());
        c.set(13, 4, 14);
        c.ret(13);
    }
    fn build_splice(&self, c: &mut Code) {
        // 10 start,11 deleteCount,12 itemCount,13 newLength,14 removed Array.
        c.arg(10, 0);
        c.number(10, 10);
        c.native(10, "relative", &[10, 8]);
        c.constant(15, C::Number(2.0));
        c.binary(12, B::Subtract, 9, 15);
        c.native(12, "max", &[12, 5]);
        c.binary(15, B::StrictEqual, 9, 5);
        let has_start = c.unless(15);
        c.mov(11, 5);
        let no_args = c.jump();
        c.patch(has_start, c.at());
        c.binary(15, B::StrictEqual, 9, 6);
        let has_delete = c.unless(15);
        c.binary(11, B::Subtract, 8, 10);
        let one_arg = c.jump();
        c.patch(has_delete, c.at());
        c.arg(11, 1);
        c.number(11, 11);
        c.native(11, "integer", &[11]);
        c.native(11, "max", &[11, 5]);
        c.binary(15, B::Subtract, 8, 10);
        c.native(11, "min", &[11, 15]);
        c.patch(no_args, c.at());
        c.patch(one_arg, c.at());
        c.binary(13, B::Subtract, 8, 11);
        c.check_growth(13, 12);
        c.binary(13, B::Add, 13, 12);
        c.species(14, 11);
        c.mov(15, 5);
        let (start, done) = c.loop_if_less(15, 11);
        c.binary(16, B::Add, 10, 15);
        c.binary(17, B::In, 16, 0);
        let absent = c.unless(17);
        c.get(18, 0, 16);
        c.define(14, 15, 18);
        c.patch(absent, c.at());
        c.increment(15);
        c.back(start);
        c.patch(done, c.at());
        c.set(14, 4, 11);
        c.binary(15, B::Less, 12, 11);
        let not_left = c.unless(15);
        c.mov(15, 10);
        c.binary(16, B::Subtract, 8, 11);
        let (start, done) = c.loop_if_less(15, 16);
        c.binary(17, B::Add, 15, 11);
        c.binary(18, B::Add, 15, 12);
        c.move_property(17, 18);
        c.increment(15);
        c.back(start);
        c.patch(done, c.at());
        c.mov(15, 8);
        let start = c.at();
        c.binary(16, B::Greater, 15, 13);
        let deleted = c.unless(16);
        c.decrement(15);
        c.delete(0, 15);
        c.back(start);
        c.patch(deleted, c.at());
        let moved_left = c.jump();
        c.patch(not_left, c.at());
        c.binary(15, B::Greater, 12, 11);
        let same_size = c.unless(15);
        c.binary(15, B::Subtract, 8, 11);
        let start = c.at();
        c.binary(16, B::Greater, 15, 10);
        let done = c.unless(16);
        c.decrement(15);
        c.binary(17, B::Add, 15, 11);
        c.binary(18, B::Add, 15, 12);
        c.move_property(17, 18);
        c.back(start);
        c.patch(done, c.at());
        c.patch(moved_left, c.at());
        c.patch(same_size, c.at());
        c.mov(15, 5);
        let (start, done) = c.loop_if_less(15, 12);
        c.constant(16, C::Number(2.0));
        c.binary(16, B::Add, 15, 16);
        c.get(17, 1, 16);
        c.binary(18, B::Add, 10, 15);
        c.set(0, 18, 17);
        c.increment(15);
        c.back(start);
        c.patch(done, c.at());
        c.set(0, 4, 13);
        c.ret(14);
    }
    fn build_concat(&self, c: &mut Code) {
        // Concat does not read this.length until after species creation and
        // IsConcatSpreadable. Non-array receivers contribute one element.
        c.species(10, 5);
        c.mov(11, 5);
        c.constant(12, C::Number(-1.0));
        let start = c.at();
        c.binary(13, B::Less, 12, 9);
        let done = c.unless(13);
        c.binary(13, B::Less, 12, 5);
        let from_args = c.unless(13);
        c.mov(14, 0);
        let captured = c.jump();
        c.patch(from_args, c.at());
        c.get(14, 1, 12);
        c.patch(captured, c.at());
        c.native(13, "spreadable", &[14]);
        let scalar = c.unless(13);
        c.get(15, 14, 4);
        c.number(15, 15);
        c.native(15, "length", &[15]);
        c.check_growth(11, 15);
        c.mov(16, 5);
        let (inner, exhausted) = c.loop_if_less(16, 15);
        c.binary(17, B::In, 16, 14);
        let hole = c.unless(17);
        c.get(18, 14, 16);
        c.define(10, 11, 18);
        c.patch(hole, c.at());
        c.increment(16);
        c.increment(11);
        c.back(inner);
        c.patch(exhausted, c.at());
        let spread_done = c.jump();
        c.patch(scalar, c.at());
        c.check_growth(11, 6);
        c.define(10, 11, 14);
        c.increment(11);
        c.patch(spread_done, c.at());
        c.increment(12);
        c.back(start);
        c.patch(done, c.at());
        c.set(10, 4, 11);
        c.ret(10);
    }
    fn build_join(&self, c: &mut Code) {
        c.arg(10, 0);
        c.binary(11, B::StrictEqual, 10, 3);
        let explicit = c.unless(11);
        c.constant(10, C::String(key(",").into()));
        let separator = c.jump();
        c.patch(explicit, c.at());
        c.emit(I::ToString { dst: 10, value: 10 });
        c.patch(separator, c.at());
        c.emit(I::ArgumentsNew { dst: 11 });
        let cleanup = c.emit(I::PushFinally { target: 0 });
        c.mov(12, 5);
        let (start, done) = c.loop_if_less(12, 8);
        c.binary(13, B::Greater, 12, 5);
        let first = c.unless(13);
        c.emit(I::ArgumentsAppend {
            list: 11,
            value: 10,
        });
        c.patch(first, c.at());
        c.get(14, 0, 12);
        c.binary(13, B::StrictEqual, 14, 3);
        let defined = c.unless(13);
        let skip_undefined = c.jump();
        c.patch(defined, c.at());
        c.constant(15, C::Null);
        c.binary(13, B::StrictEqual, 14, 15);
        let present = c.unless(13);
        let skip_null = c.jump();
        c.patch(present, c.at());
        c.emit(I::ToString { dst: 14, value: 14 });
        c.emit(I::ArgumentsAppend {
            list: 11,
            value: 14,
        });
        c.patch(skip_undefined, c.at());
        c.patch(skip_null, c.at());
        c.increment(12);
        c.back(start);
        c.patch(done, c.at());
        c.emit(I::PopFinally);
        c.native(14, "joinFinish", &[11]);
        c.ret(14);
        c.patch(cleanup, c.at());
        c.emit(I::ArgumentsDrop { list: 11 });
        c.emit(I::EndFinally);
    }
    fn build_apply(&self, c: &mut Code) {
        c.arg(10, 0);
        c.arg(11, 1);
        c.emit(I::ArgumentsNew { dst: 12 });
        let cleanup = c.emit(I::PushFinally { target: 0 });
        c.binary(13, B::StrictEqual, 11, 3);
        let defined = c.unless(13);
        let empty_undefined = c.jump();
        c.patch(defined, c.at());
        c.constant(13, C::Null);
        c.binary(13, B::StrictEqual, 11, 13);
        let present = c.unless(13);
        let empty_null = c.jump();
        c.patch(present, c.at());
        c.native(11, "object", &[11]);
        c.get(15, 11, 4);
        c.number(15, 15);
        c.native(15, "length", &[15]);
        c.mov(14, 5);
        let (start, done) = c.loop_if_less(14, 15);
        c.get(16, 11, 14);
        c.emit(I::ArgumentsAppend {
            list: 12,
            value: 16,
        });
        c.increment(14);
        c.back(start);
        c.patch(done, c.at());
        c.patch(empty_undefined, c.at());
        c.patch(empty_null, c.at());
        c.emit(I::PopFinally);
        c.emit(I::CallArguments {
            dst: 16,
            callee: 0,
            this: 10,
            list: 12,
        });
        c.ret(16);
        c.patch(cleanup, c.at());
        c.emit(I::ArgumentsDrop { list: 12 });
        c.emit(I::EndFinally);
    }
}

#[cfg(test)]
#[path = "array_like_tests.rs"]
mod tests;
