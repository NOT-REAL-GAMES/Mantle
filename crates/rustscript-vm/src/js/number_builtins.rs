//! ES2025 Number statics and the shared global numeric parser intrinsics.
//!
//! Decimal rounding uses the pinned Rust core `num::imp::dec2flt`: nearest
//! binary64, ties-even, with a fixed 768-digit fallback (Rust 1.99.0 source).
//! Integer rounding is explicit below; no radix uses an approximated integer.
use super::*;
use JsConstant as C;
use JsInstruction as I;

pub(super) const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The Number representation of edition16 ToIntegerOrInfinity's mathematical
/// result. Callers perform observable ToNumber first. Unlike Math.trunc, this
/// operation never preserves -0, including when truncating a negative fraction.
pub(super) fn to_integer_or_infinity(number: f64) -> f64 {
    let integer = number.trunc();
    if integer.is_nan() || integer == 0.0 {
        0.0
    } else {
        integer
    }
}

const PARSER_INTRINSICS: [&str; 2] = ["[[number.parseInt]]", "[[number.parseFloat]]"];

impl JsRuntime {
    pub(super) fn initialize_number_parsers(&mut self) -> Result<(), JsError> {
        let JsValue::Object(number) = self.get_global("Number") else {
            return Err(JsError::Internal("Number intrinsic missing".into()));
        };
        // These are the already-created global intrinsic objects, not wrappers
        // and not dynamic global-name lookups when Number.parse* is called.
        for name in ["parseInt", "parseFloat"] {
            let parser = self.get_global(name);
            if !matches!(parser, JsValue::Object(_)) {
                return Err(JsError::Internal("numeric parser intrinsic missing".into()));
            }
            self.hidden(number, name, parser)?;
        }
        Ok(())
    }

    pub(super) fn call_number_parser(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let input = args.first().cloned().unwrap_or(JsValue::Undefined);
        let radix = args.get(1).cloned().unwrap_or(JsValue::Undefined);
        let integer = matches!(name, "parseInt" | "[[number.parseInt]]");
        if name.starts_with("[[") {
            let JsValue::String(text) = input else {
                return Err(JsError::Verification(
                    "numeric parser requires normalized input".into(),
                )
                .into());
            };
            let value = if integer {
                let radix = self.number_parser_radix(&radix)?;
                self.parse_integer_units(&text, radix)?
            } else {
                self.parse_float_units(&text)?
            };
            return Ok(InvocationResult::Value(JsValue::Number(value)));
        }
        if !is_object(&input)
            && !matches!(input, JsValue::BigInt(_))
            && (!integer || !is_object(&radix))
        {
            // Primitive conversion cannot call guest code. Keep the common
            // string/number case free of helper frames and mutable lookups.
            let text = self.coerce_units(&input)?;
            let value = if integer {
                let radix = self.number_parser_radix(&radix)?;
                self.parse_integer_units(&text, radix)?
            } else {
                self.parse_float_units(&text)?
            };
            return Ok(InvocationResult::Value(JsValue::Number(value)));
        }
        let helper = self.number_parser_helper(integer)?;
        let finish = self.number_parser_intrinsic(usize::from(!integer))?;
        let values = if integer {
            let primitive = self.primitive_function()?;
            vec![input, radix, primitive, finish]
        } else {
            vec![input, finish]
        };
        self.invoke(helper, JsValue::Undefined, values, destination, false, host)
    }

    fn number_parser_intrinsic(&mut self, index: usize) -> Result<JsValue, JsError> {
        if self.number_parse_intrinsics[index] == 0 {
            let JsValue::Object(id) = self.builtin(PARSER_INTRINSICS[index])? else {
                return Err(JsError::Internal("numeric parser is not a function".into()));
            };
            self.number_parse_intrinsics[index] = id;
        }
        Ok(JsValue::Object(self.number_parse_intrinsics[index]))
    }

    fn number_parser_helper(&mut self, integer: bool) -> Result<JsValue, JsError> {
        let name = if integer {
            "[[ParseIntCoercion]]"
        } else {
            "[[ParseFloatCoercion]]"
        };
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        if integer {
            self.save_helper(
                name.into(),
                vec![
                    "input".into(),
                    "radix".into(),
                    "primitive".into(),
                    "finish".into(),
                ],
                vec![
                    I::GetName {
                        dst: 0,
                        name: "input".into(),
                    },
                    I::GetName {
                        dst: 1,
                        name: "radix".into(),
                    },
                    I::GetName {
                        dst: 2,
                        name: "primitive".into(),
                    },
                    I::GetName {
                        dst: 3,
                        name: "finish".into(),
                    },
                    I::Constant {
                        dst: 4,
                        value: C::Undefined,
                    },
                    I::Constant {
                        dst: 5,
                        value: C::String(key("number").into()),
                    },
                    I::ToString { dst: 0, value: 0 },
                    I::Call {
                        dst: 1,
                        callee: 2,
                        this: 4,
                        args: vec![1, 5],
                    },
                    I::Call {
                        dst: 0,
                        callee: 3,
                        this: 4,
                        args: vec![0, 1],
                    },
                    I::Return { value: 0 },
                ],
                6,
            )
        } else {
            self.save_helper(
                name.into(),
                vec!["input".into(), "finish".into()],
                vec![
                    I::GetName {
                        dst: 0,
                        name: "input".into(),
                    },
                    I::GetName {
                        dst: 1,
                        name: "finish".into(),
                    },
                    I::Constant {
                        dst: 2,
                        value: C::Undefined,
                    },
                    I::ToString { dst: 0, value: 0 },
                    I::Call {
                        dst: 0,
                        callee: 1,
                        this: 2,
                        args: vec![0],
                    },
                    I::Return { value: 0 },
                ],
                3,
            )
        }
    }

    fn number_parser_radix(&mut self, value: &JsValue) -> Result<i32, Fault> {
        let number = match value {
            JsValue::Undefined => f64::NAN,
            JsValue::Null => 0.0,
            JsValue::Boolean(value) => f64::from(u8::from(*value)),
            JsValue::Number(value) => *value,
            JsValue::String(text) => self.string_numeric_value(text)?,
            JsValue::Symbol(_) => {
                return Err(JsException::type_error("cannot convert a Symbol to a number").into());
            }
            JsValue::BigInt(_) => {
                return Err(JsException::type_error("cannot convert a BigInt to a number").into());
            }
            _ => {
                return Err(JsError::Verification(
                    "numeric parser radix was not converted to a primitive".into(),
                )
                .into());
            }
        };
        Ok(to_i32(number))
    }

    pub(super) fn string_numeric_value(&mut self, text: &[u16]) -> Result<f64, JsError> {
        self.charge_category(
            (text.len() as u64).saturating_mul(2).saturating_add(16),
            ChargeKind::String,
        )?;
        let start = text
            .iter()
            .position(|unit| !numeric_whitespace(*unit))
            .unwrap_or(text.len());
        let end = text
            .iter()
            .rposition(|unit| !numeric_whitespace(*unit))
            .map_or(start, |i| i + 1);
        let text = &text[start..end];
        if text.is_empty() {
            return Ok(0.0);
        }
        if text.len() >= 2 && text[0] == 48 {
            let radix = match text[1] {
                88 | 120 => 16,
                66 | 98 => 2,
                79 | 111 => 8,
                _ => 0,
            };
            if radix != 0 {
                let digits = &text[2..];
                if digits.is_empty()
                    || digits
                        .iter()
                        .any(|unit| numeric_digit(*unit).is_none_or(|digit| digit >= radix))
                {
                    return Ok(f64::NAN);
                }
                return self.integer_digits(digits, radix);
            }
        }
        let Some(end) = decimal_prefix(text) else {
            return Ok(f64::NAN);
        };
        if end != text.len() {
            return Ok(f64::NAN);
        }
        self.decimal_number(text)
    }

    fn parse_integer_units(&mut self, text: &[u16], mut radix: i32) -> Result<f64, JsError> {
        // Admit linear scanning before touching the input. Multiprecision limb
        // operations are additionally charged before each multiply/add.
        self.charge_category(text.len() as u64 + 8, ChargeKind::String)?;
        let mut start = text
            .iter()
            .position(|unit| !numeric_whitespace(*unit))
            .unwrap_or(text.len());
        let negative = text.get(start) == Some(&45);
        if matches!(text.get(start), Some(43 | 45)) {
            start += 1;
        }
        let strip = radix == 0 || radix == 16;
        if radix == 0 {
            radix = 10;
        }
        if !(2..=36).contains(&radix) {
            return Ok(f64::NAN);
        }
        if strip && text.get(start) == Some(&48) && matches!(text.get(start + 1), Some(88 | 120)) {
            start += 2;
            radix = 16;
        }
        let end = text[start..]
            .iter()
            .position(|unit| numeric_digit(*unit).is_none_or(|digit| digit >= radix as u32))
            .map_or(text.len(), |offset| start + offset);
        if start == end {
            return Ok(f64::NAN);
        }
        let number = self.integer_digits(&text[start..end], radix as u32)?;
        Ok(if negative { -number } else { number })
    }

    fn integer_digits(&mut self, digits: &[u16], radix: u32) -> Result<f64, JsError> {
        // Each digit is inspected once here after the caller's prefix scan.
        self.charge_category(digits.len() as u64 + 1, ChargeKind::String)?;
        let mut integer = BinaryInteger::default();
        for unit in digits {
            let digit = numeric_digit(*unit).ok_or_else(|| {
                JsError::Verification("non-digit in admitted integer prefix".into())
            })?;
            if digit >= radix {
                return Err(JsError::Verification("digit exceeds admitted radix".into()));
            }
            if !integer.overflow {
                self.charge(integer.used as u64 + 1)?;
                integer.push(radix, digit);
            }
        }
        self.charge(integer.rounding_work())?;
        Ok(integer.round())
    }

    fn parse_float_units(&mut self, text: &[u16]) -> Result<f64, JsError> {
        self.charge_category(text.len() as u64 + 8, ChargeKind::String)?;
        let start = text
            .iter()
            .position(|unit| !numeric_whitespace(*unit))
            .unwrap_or(text.len());
        let text = &text[start..];
        let Some(end) = decimal_prefix(text) else {
            return Ok(f64::NAN);
        };
        self.decimal_number(&text[..end])
    }

    fn decimal_number(&mut self, text: &[u16]) -> Result<f64, JsError> {
        // Source was scanned as ASCII decimal syntax before this allocation.
        // Charge its copy and the core parser's scans, plus bounded rounding.
        self.charge_category(
            (text.len() as u64).saturating_mul(3).saturating_add(64),
            ChargeKind::String,
        )?;
        let mut admitted = 0usize;
        let result = (|| {
            admitted = text.len();
            self.charge_bytes(admitted)?;
            let mut ascii = String::new();
            ascii.try_reserve_exact(text.len()).map_err(|_| {
                JsError::Resource("numeric parser storage allocation failed".into())
            })?;
            let extra = ascii.capacity().checked_sub(admitted).ok_or_else(|| {
                JsError::Internal("numeric parser capacity accounting failed".into())
            })?;
            admitted = ascii.capacity();
            self.charge_bytes(extra)?;
            for unit in text {
                if *unit > 127 {
                    return Err(JsError::Verification(
                        "non-ASCII admitted decimal prefix".into(),
                    ));
                }
                ascii.push(*unit as u8 as char);
            }
            ascii.parse::<f64>().map_err(|_| {
                JsError::Internal("validated decimal prefix was rejected by core parser".into())
            })
        })();
        // No guest call, GC, or suspension occurs between admission and release.
        // Keep the high-water mark, but do not leave dead ASCII scratch as debt.
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(admitted)
            .ok_or_else(|| {
                JsError::Internal("numeric parser scratch ownership underflow".into())
            })?;
        self.bytes_since_collection = self
            .bytes_since_collection
            .checked_sub(admitted)
            .ok_or_else(|| JsError::Internal("numeric parser scratch debt underflow".into()))?;
        result
    }
}

fn numeric_whitespace(unit: u16) -> bool {
    matches!(unit, 0x0009..=0x000d | 0x0020 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}
fn numeric_digit(unit: u16) -> Option<u32> {
    match unit {
        48..=57 => Some(u32::from(unit - 48)),
        65..=90 => Some(u32::from(unit - 65 + 10)),
        97..=122 => Some(u32::from(unit - 97 + 10)),
        _ => None,
    }
}
fn decimal_prefix(text: &[u16]) -> Option<usize> {
    let mut index = usize::from(matches!(text.first(), Some(43 | 45)));
    const INFINITY: &[u16] = &[73, 110, 102, 105, 110, 105, 116, 121];
    if text
        .get(index..)
        .is_some_and(|rest| rest.starts_with(INFINITY))
    {
        return Some(index + INFINITY.len());
    }
    let start = index;
    while text.get(index).is_some_and(|unit| (48..=57).contains(unit)) {
        index += 1;
    }
    let mut digits = index - start;
    if text.get(index) == Some(&46) {
        index += 1;
        let start = index;
        while text.get(index).is_some_and(|unit| (48..=57).contains(unit)) {
            index += 1;
        }
        digits += index - start;
    }
    if digits == 0 {
        return None;
    }
    if matches!(text.get(index), Some(69 | 101)) {
        let before_exponent = index;
        index += 1;
        if matches!(text.get(index), Some(43 | 45)) {
            index += 1;
        }
        let start = index;
        while text.get(index).is_some_and(|unit| (48..=57).contains(unit)) {
            index += 1;
        }
        if index == start {
            index = before_exponent;
        }
    }
    Some(index)
}

/// Fixed exact integer storage for binary64 conversion. Any integer >=2^1024
/// necessarily rounds to infinity. An admitted integer below that threshold
/// occupies <=32 limbs; one multiply by a radix <=36 and one digit addition
/// require at most 1030 bits, fitting the 33rd limb before overflow is recorded.
/// Leading zeroes never increase storage. Once overflowed, subsequent positive
/// radix operations cannot restore a finite value, but all digits remain scanned.
struct BinaryInteger {
    words: [u32; 33],
    used: usize,
    overflow: bool,
}
impl Default for BinaryInteger {
    fn default() -> Self {
        Self {
            words: [0; 33],
            used: 0,
            overflow: false,
        }
    }
}
impl BinaryInteger {
    fn push(&mut self, radix: u32, digit: u32) {
        let mut carry = u64::from(digit);
        for word in &mut self.words[..self.used] {
            let value = u64::from(*word) * u64::from(radix) + carry;
            *word = value as u32;
            carry = value >> 32;
        }
        if carry != 0 {
            self.words[self.used] = carry as u32;
            self.used += 1;
        }
        self.overflow = self.used > 32;
    }
    fn bit(&self, index: usize) -> bool {
        self.words[index / 32] & (1u32 << (index % 32)) != 0
    }
    fn rounding_work(&self) -> u64 {
        // Match round's executed branch. Zero/overflow and exact <=53-bit
        // integers do not enter the 53-bit extraction or lower-limb sticky
        // scan. Charging those absent scans on every small parse exhausted
        // jobs containing many otherwise inexpensive two-digit conversions.
        if self.overflow || self.used == 0 {
            1
        } else if self.used == 1 || (self.used == 2 && self.words[1] < (1 << 21)) {
            4
        } else {
            self.used as u64 + 64
        }
    }
    fn round(&self) -> f64 {
        if self.overflow {
            return f64::INFINITY;
        }
        if self.used == 0 {
            return 0.0;
        }
        let mut bits =
            (self.used - 1) * 32 + (32 - self.words[self.used - 1].leading_zeros()) as usize;
        if bits <= 53 {
            return (u64::from(self.words[0]) | (u64::from(self.words[1]) << 32)) as f64;
        }
        let discarded = bits - 53;
        let mut top = 0u64;
        for index in (discarded..bits).rev() {
            top = (top << 1) | u64::from(self.bit(index));
        }
        let half = self.bit(discarded - 1);
        let lower_full_words = (discarded - 1) / 32;
        let lower_bits = (discarded - 1) % 32;
        let sticky = self.words[..lower_full_words].iter().any(|word| *word != 0)
            || self.words[lower_full_words] & ((1u32 << lower_bits) - 1) != 0;
        if half && (sticky || top & 1 != 0) {
            top += 1;
        }
        if top == 1u64 << 53 {
            top >>= 1;
            bits += 1;
        }
        if bits > 1024 {
            return f64::INFINITY;
        }
        f64::from_bits(((bits as u64 + 1022) << 52) | (top & ((1u64 << 52) - 1)))
    }
}

#[cfg(test)]
#[path = "number_builtins_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "integer_normalization_tests.rs"]
mod integer_normalization_tests;
