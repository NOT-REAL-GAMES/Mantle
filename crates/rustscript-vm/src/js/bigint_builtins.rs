//! BigInt primitive integration (ECMA-262 edition 16, §§6.1.6.2, 7.1, 21.2).
//! Potentially unbounded parsing, arithmetic and formatting use the ordinary
//! resumable integer worker. Binary64 conversion inspects at most 32 limbs.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use JsUnaryOp as U;
use std::cmp::Ordering as Cmp;

fn as_id(value: JsValue) -> u64 {
    if let JsValue::Object(id) = value {
        id
    } else {
        unreachable!("fresh intrinsic")
    }
}

impl JsRuntime {
    pub(super) fn initialize_bigint(&mut self) -> Result<(), JsError> {
        self.bigint_prototype =
            as_id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
        let constructor = self.builtin("BigInt")?;
        let id = as_id(constructor.clone());
        self.intrinsic_property(
            id,
            "prototype",
            JsValue::Object(self.bigint_prototype),
            false,
            false,
        )?;
        self.intrinsic_property(
            self.bigint_prototype,
            "constructor",
            constructor.clone(),
            true,
            true,
        )?;
        self.define_global("BigInt", constructor);
        for method in ["valueOf", "toString", "toLocaleString"] {
            self.method(
                self.bigint_prototype,
                method,
                &format!("BigInt.prototype.{method}"),
            )?;
        }
        for method in ["asIntN", "asUintN"] {
            self.method(id, method, &format!("BigInt.{method}"))?;
        }
        self.literal_data(
            self.bigint_prototype,
            Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            JsValue::string("BigInt"),
            false,
        )?;
        let tag = self
            .get_object_mut(self.bigint_prototype)?
            .properties
            .last_mut()
            .expect("BigInt tag");
        tag.writable = false;
        Ok(())
    }

    pub(super) fn is_bigint_builtin(name: &str) -> bool {
        matches!(
            name,
            "BigInt"
                | "BigInt.asIntN"
                | "BigInt.asUintN"
                | "BigInt.prototype.valueOf"
                | "BigInt.prototype.toString"
                | "BigInt.prototype.toLocaleString"
                | "[[BigInt.asIntN]]"
                | "[[BigInt.asUintN]]"
                | "[[BigInt.format]]"
        )
    }

    fn bigint_receiver(&self, value: JsValue) -> Result<JsBigInt, Fault> {
        match value {
            JsValue::BigInt(value) => Ok(value),
            JsValue::Object(id) => match &self.get_object(id)?.kind {
                ObjectKind::Boxed(JsValue::BigInt(value)) => Ok(value.clone()),
                _ => Err(JsException::type_error("incompatible BigInt receiver").into()),
            },
            _ => Err(JsException::type_error("incompatible BigInt receiver").into()),
        }
    }

    pub(super) fn call_bigint_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if construct {
            return Err(JsException::type_error("BigInt is not a constructor").into());
        }
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        match name {
            "BigInt" => self.bigint_convert(arg(0), true, destination, host),
            "BigInt.prototype.valueOf" => Ok(InvocationResult::Value(JsValue::BigInt(
                self.bigint_receiver(this)?,
            ))),
            "BigInt.prototype.toString" | "BigInt.prototype.toLocaleString" => {
                // The brand check precedes observable radix conversion. Locale
                // formatting follows this engine's existing locale-free path.
                let value = self.bigint_receiver(this)?;
                let radix = if name.ends_with("toLocaleString") {
                    JsValue::Undefined
                } else {
                    arg(0)
                };
                if is_object(&radix) {
                    let finish = self.builtin("[[BigInt.format]]")?;
                    let helper = self.bigint_builtin_helper(false, false)?;
                    return self.invoke(
                        helper,
                        JsValue::Undefined,
                        vec![JsValue::BigInt(value), radix, finish],
                        destination,
                        false,
                        host,
                    );
                }
                let radix = self.bigint_radix(radix)?;
                self.bigint_operation(BigIntRequest::Format { value, radix }, destination, host)
            }
            "[[BigInt.format]]" => {
                let value = self.bigint_receiver(arg(0))?;
                let radix = self.bigint_radix(arg(1))?;
                self.bigint_operation(BigIntRequest::Format { value, radix }, destination, host)
            }
            "BigInt.asIntN" | "BigInt.asUintN" => {
                let helper = self.bigint_builtin_helper(true, name.ends_with("asIntN"))?;
                let finish = self.builtin(if name.ends_with("asIntN") {
                    "[[BigInt.asIntN]]"
                } else {
                    "[[BigInt.asUintN]]"
                })?;
                self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![arg(0), arg(1), finish],
                    destination,
                    false,
                    host,
                )
            }
            "[[BigInt.asIntN]]" | "[[BigInt.asUintN]]" => {
                let n = self.number_value(&arg(0))?;
                let integer = number_builtins::to_integer_or_infinity(n);
                if !(0.0..=number_builtins::MAX_SAFE_INTEGER).contains(&integer) {
                    return Err(JsException::new("RangeError", "invalid BigInt bit count").into());
                }
                let value = self.bigint_receiver(arg(1))?;
                self.bigint_operation(
                    BigIntRequest::Truncate {
                        value,
                        bits: integer as u64,
                        signed: name.ends_with("asIntN]]"),
                    },
                    destination,
                    host,
                )
            }
            _ => Err(JsError::Verification("unknown BigInt builtin".into()).into()),
        }
    }

    fn bigint_radix(&mut self, value: JsValue) -> Result<u32, Fault> {
        let n = if matches!(value, JsValue::Undefined) {
            10.0
        } else {
            self.number_value(&value)?
        };
        let n = number_builtins::to_integer_or_infinity(n);
        if !(2.0..=36.0).contains(&n) {
            return Err(JsException::new("RangeError", "invalid BigInt radix").into());
        }
        Ok(n as u32)
    }

    fn bigint_builtin_helper(&mut self, truncate: bool, signed: bool) -> Result<JsValue, JsError> {
        let name = format!("[[BigIntBuiltin:{truncate}:{signed}]]");
        if let Some(value) = self.cached_helper(&name) {
            return Ok(value);
        }
        let mut code = vec![
            I::GetName {
                dst: 0,
                name: "a".into(),
            },
            I::GetName {
                dst: 1,
                name: "b".into(),
            },
            I::GetName {
                dst: 2,
                name: "finish".into(),
            },
            I::Constant {
                dst: 3,
                value: C::Undefined,
            },
        ];
        if truncate {
            code.push(I::Unary {
                dst: 0,
                op: U::Plus,
                value: 0,
            });
            // Reject invalid widths before touching the value.
            code.push(I::Unary {
                dst: 0,
                op: U::BigIntIndex,
                value: 0,
            });
            code.push(I::Unary {
                dst: 1,
                op: U::ToBigInt,
                value: 1,
            });
        } else {
            code.push(I::Unary {
                dst: 1,
                op: U::Plus,
                value: 1,
            });
        }
        code.push(I::Call {
            dst: 0,
            callee: 2,
            this: 3,
            args: vec![0, 1],
        });
        code.push(I::Return { value: 0 });
        self.save_helper(name, vec!["a".into(), "b".into(), "finish".into()], code, 6)
    }

    pub(super) fn bigint_convert(
        &mut self,
        value: JsValue,
        number_allowed: bool,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let result = match value {
            JsValue::BigInt(value) => JsValue::BigInt(value),
            JsValue::Boolean(value) => JsValue::BigInt(JsBigInt::from_u64(u64::from(value))),
            JsValue::String(source) => {
                return self.bigint_operation(
                    BigIntRequest::Parse {
                        source,
                        invalid_is_undefined: false,
                    },
                    destination,
                    host,
                );
            }
            JsValue::Number(value) if number_allowed => {
                JsValue::BigInt(self.bigint_from_number(value)?)
            }
            value if is_object(&value) => {
                let converter = self.primitive_function()?;
                let function = self.coercion_function(
                    None,
                    Some(if number_allowed {
                        U::BigIntConvert
                    } else {
                        U::ToBigInt
                    }),
                    false,
                    false,
                )?;
                return self.invoke(
                    function,
                    JsValue::Undefined,
                    vec![
                        value,
                        JsValue::Undefined,
                        converter,
                        JsValue::string("number"),
                    ],
                    destination,
                    false,
                    host,
                );
            }
            _ => return Err(JsException::type_error("value cannot be converted to BigInt").into()),
        };
        Ok(InvocationResult::Value(result))
    }

    fn bigint_from_number(&mut self, value: f64) -> Result<JsBigInt, Fault> {
        if !value.is_finite() || value.trunc() != value {
            return Err(
                JsException::new("RangeError", "BigInt requires an integral Number").into(),
            );
        }
        if value == 0.0 {
            return Ok(JsBigInt::from_u64(0));
        }
        let bits = value.abs().to_bits();
        let exponent = ((bits >> 52) & 2047) as i32 - 1023;
        let significand = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        if exponent < 64 {
            let magnitude = if exponent <= 52 {
                significand >> (52 - exponent)
            } else {
                significand << (exponent - 52)
            };
            if !value.is_sign_negative() {
                return Ok(JsBigInt::from_u64(magnitude));
            }
            // Inline signed magnitude can represent -2^63 and less as well.
            return Ok(JsBigInt::from_sign_magnitude(
                value.is_sign_negative(),
                magnitude,
            ));
        }
        let length = exponent as usize / 32 + 1;
        self.charge(length as u64 + 53)?;
        self.charge_bytes(JsBigInt::allocation_bytes(length))?;
        let mut limbs = vec![0; length];
        let shift = (exponent - 52) as usize;
        for bit in 0..53 {
            if significand & (1u64 << bit) != 0 {
                let at = shift + bit;
                limbs[at / 32] |= 1u32 << (at % 32);
            }
        }
        Ok(JsBigInt::from_normalized_parts(
            value.is_sign_negative(),
            limbs,
        ))
    }

    pub(super) fn bigint_to_number(&mut self, value: &JsBigInt) -> Result<f64, JsError> {
        let bits = value.bit_len();
        if bits == 0 {
            return Ok(0.0);
        }
        if bits > 1024 {
            return Ok(if value.negative() {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            });
        }
        self.charge(value.limb_len() as u64 + 64)?;
        let shift = bits.saturating_sub(53);
        let mut leading = 0u64;
        for bit in (shift..bits).rev() {
            leading = (leading << 1) | u64::from((value.limb(bit as usize / 32) >> (bit % 32)) & 1);
        }
        if shift > 0 {
            let guard_at = shift - 1;
            let guard = value.limb(guard_at as usize / 32) & (1 << (guard_at % 32)) != 0;
            let full = (guard_at / 32) as usize;
            let sticky = (0..full).any(|i| value.limb(i) != 0)
                || (!guard_at.is_multiple_of(32)
                    && value.limb(full) & ((1u32 << (guard_at % 32)) - 1) != 0);
            if guard && (sticky || leading & 1 != 0) {
                leading += 1;
            }
        }
        let number = (leading as f64) * 2f64.powi(shift as i32);
        Ok(if value.negative() { -number } else { number })
    }

    /// Small synchronous callers have a fixed 21-character formatting bound.
    /// Larger integers must enter the resumable ToString instruction path.
    pub(super) fn bigint_small_units(&mut self, value: &JsBigInt) -> Result<Arc<[u16]>, Fault> {
        let Some(magnitude) = value.magnitude_u64() else {
            return Err(JsException::unsupported(
                "large BigInt conversion in this synchronous builtin requires yielding conversion",
            )
            .into());
        };
        self.charge(21)?;
        let mut units = [0u16; 21];
        let mut at = units.len();
        let mut n = magnitude;
        loop {
            at -= 1;
            units[at] = 48 + (n % 10) as u16;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        if value.negative() {
            at -= 1;
            units[at] = 45;
        }
        self.charge_bytes(constant_string_bytes(units.len() - at))?;
        Ok(Arc::from(&units[at..]))
    }

    pub(super) fn bigint_binary(
        &mut self,
        op: B,
        left: JsValue,
        right: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if let (JsValue::BigInt(a), JsValue::BigInt(b)) = (&left, &right) {
            return self.bigint_operation(
                BigIntRequest::Binary {
                    op,
                    left: a.clone(),
                    right: b.clone(),
                },
                destination,
                host,
            );
        }
        if matches!(op, B::Add)
            && (matches!(left, JsValue::String(_)) || matches!(right, JsValue::String(_)))
        {
            let name = "[[BigIntStringAdd]]";
            let helper = if let Some(v) = self.cached_helper(name) {
                v
            } else {
                self.save_helper(
                    name.into(),
                    vec!["a".into(), "b".into()],
                    vec![
                        I::GetName {
                            dst: 0,
                            name: "a".into(),
                        },
                        I::GetName {
                            dst: 1,
                            name: "b".into(),
                        },
                        I::ToString { dst: 0, value: 0 },
                        I::ToString { dst: 1, value: 1 },
                        I::Binary {
                            dst: 0,
                            op: B::Add,
                            left: 0,
                            right: 1,
                        },
                        I::Return { value: 0 },
                    ],
                    2,
                )?
            };
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![left, right],
                destination,
                false,
                host,
            );
        }
        if matches!(op, B::StrictEqual | B::StrictNotEqual) {
            return Ok(InvocationResult::Value(JsValue::Boolean(matches!(
                op,
                B::StrictNotEqual
            ))));
        }
        let equality = matches!(op, B::Equal | B::NotEqual);
        let relation = matches!(op, B::Less | B::LessEqual | B::Greater | B::GreaterEqual);
        if !equality && !relation {
            // Complete ToNumeric on the other primitive before the type check,
            // retaining String conversion's work/error accounting.
            if !matches!(left, JsValue::BigInt(_)) {
                self.number_value(&left)?;
            }
            if !matches!(right, JsValue::BigInt(_)) {
                self.number_value(&right)?;
            }
            return Err(
                JsException::type_error("cannot mix BigInt and other numeric types").into(),
            );
        }
        let (integer, other, reverse) = match (&left, &right) {
            (JsValue::BigInt(a), b) => (a.clone(), b.clone(), false),
            (a, JsValue::BigInt(b)) => (b.clone(), a.clone(), true),
            _ => return Err(JsError::Verification("BigInt binary without integer".into()).into()),
        };
        if matches!(other, JsValue::String(_)) {
            let name = format!("[[BigIntStringCompare:{op:?}:{reverse}]]");
            let helper = if let Some(v) = self.cached_helper(&name) {
                v
            } else {
                let converted = if reverse { 0 } else { 1 };
                self.save_helper(
                    name,
                    vec!["a".into(), "b".into()],
                    vec![
                        I::GetName {
                            dst: 0,
                            name: "a".into(),
                        },
                        I::GetName {
                            dst: 1,
                            name: "b".into(),
                        },
                        I::Unary {
                            dst: converted,
                            op: U::ParseBigIntOrUndefined,
                            value: converted,
                        },
                        I::Binary {
                            dst: 0,
                            op,
                            left: 0,
                            right: 1,
                        },
                        I::Return { value: 0 },
                    ],
                    2,
                )?
            };
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![left, right],
                destination,
                false,
                host,
            );
        }
        let order = if equality
            && matches!(
                other,
                JsValue::Null
                    | JsValue::Undefined
                    | JsValue::Symbol(_)
                    | JsValue::Object(_)
                    | JsValue::HostObject(_)
                    | JsValue::HostFunction(_)
            ) {
            None
        } else {
            let number = self.number_value(&other)?;
            self.charge(integer.bit_len().min(1024) + 1)?;
            bigint_number_compare(&integer, number).map(|v| if reverse { v.reverse() } else { v })
        };
        let result = match op {
            B::Equal => order == Some(Cmp::Equal),
            B::NotEqual => order != Some(Cmp::Equal),
            B::Less => order == Some(Cmp::Less),
            B::LessEqual => matches!(order, Some(Cmp::Less | Cmp::Equal)),
            B::Greater => order == Some(Cmp::Greater),
            B::GreaterEqual => matches!(order, Some(Cmp::Greater | Cmp::Equal)),
            _ => unreachable!(),
        };
        Ok(InvocationResult::Value(JsValue::Boolean(result)))
    }
}

/// Exact comparison with a binary64 rational. At most 32 magnitude limbs are
/// examined (at most 1,024 individual bits), even for an enormous integer.
fn bigint_number_compare(integer: &JsBigInt, number: f64) -> Option<Cmp> {
    if number.is_nan() {
        return None;
    }
    if number == f64::INFINITY {
        return Some(Cmp::Less);
    }
    if number == f64::NEG_INFINITY {
        return Some(Cmp::Greater);
    }
    if number == 0.0 {
        return Some(if integer.bit_len() == 0 {
            Cmp::Equal
        } else if integer.negative() {
            Cmp::Less
        } else {
            Cmp::Greater
        });
    }
    if integer.negative() != number.is_sign_negative() {
        return Some(if integer.negative() {
            Cmp::Less
        } else {
            Cmp::Greater
        });
    }
    let bits = number.abs().to_bits();
    let exponent = ((bits >> 52) & 2047) as i32 - 1023;
    let significand = (bits & ((1u64 << 52) - 1)) | if exponent == -1023 { 0 } else { 1u64 << 52 };
    let magnitude = if exponent < 0 {
        if integer.bit_len() == 0 {
            Cmp::Less
        } else {
            Cmp::Greater
        }
    } else {
        let length = exponent as u64 + 1;
        integer.bit_len().cmp(&length).then_with(|| {
            for bit in (0..length).rev() {
                let rhsbit = bit as i32 - (exponent - 52);
                let rhs = if (0..53).contains(&rhsbit) {
                    (significand >> rhsbit) & 1
                } else {
                    0
                };
                let lhs = u64::from((integer.limb(bit as usize / 32) >> (bit % 32)) & 1);
                let cmp = lhs.cmp(&rhs);
                if cmp != Cmp::Equal {
                    return cmp;
                }
            }
            if exponent < 52 && significand & ((1u64 << (52 - exponent)) - 1) != 0 {
                Cmp::Less
            } else {
                Cmp::Equal
            }
        })
    };
    Some(if integer.negative() {
        magnitude.reverse()
    } else {
        magnitude
    })
}
