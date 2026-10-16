//! Resumable integer work. Every transition performs at most one limb operation;
//! the trusted helper returns to the ordinary interpreter after 256 transitions.
use super::*;
use crate::js::bigint::JsBigInt;
use std::cmp::Ordering;

#[path = "bigint_code.rs"]
mod code;
#[cfg(test)]
#[path = "bigint_operations_tests.rs"]
mod tests;

#[derive(Clone, Debug)]
pub(super) enum BigIntRequest {
    Binary {
        op: JsBinaryOp,
        left: JsBigInt,
        right: JsBigInt,
    },
    Unary {
        op: JsUnaryOp,
        value: JsBigInt,
    },
    Parse {
        source: Arc<[u16]>,
        invalid_is_undefined: bool,
    },
    Format {
        value: JsBigInt,
        radix: u32,
    },
    Truncate {
        value: JsBigInt,
        bits: u64,
        signed: bool,
    },
}
#[derive(Clone, Copy, Debug)]
enum Mode {
    Add,
    Subtract,
    Multiply,
    Divide,
    Bitwise,
    Shift,
    Truncate,
    Parse,
    Format,
    Copy,
    Compare,
    Ready,
    Complete,
}
#[derive(Clone, Debug)]
struct Power {
    factor: JsBigInt,
    accumulator: JsBigInt,
    exponent: u64,
    phase: u8,
}
#[derive(Clone, Debug)]
pub(super) struct BigIntOperation {
    mode: Mode,
    op: JsBinaryOp,
    a: JsBigInt,
    b: JsBigInt,
    power: Option<Power>,
    digits: Vec<u32>,
    work: Vec<u32>,
    quotient: Vec<u32>,
    text: Vec<u16>,
    source: Option<Arc<[u16]>>,
    result: Option<JsValue>,
    negative: bool,
    phase: u8,
    i: usize,
    j: usize,
    end: usize,
    length: usize,
    shift: u64,
    carry: u64,
    other_carry: u64,
    radix: u32,
    flag: bool,
    signed: bool,
    invalid_is_undefined: bool,
}
#[derive(Clone, Copy)]
enum Step {
    Continue,
    Grow(u8, usize),
    Publish,
    Complete,
}
fn invalid() -> JsError {
    JsError::Verification("invalid BigInt continuation".into())
}
fn storage() -> JsError {
    JsError::Resource("BigInt storage exhausted".into())
}
fn zero() -> JsBigInt {
    JsBigInt::from_u64(0)
}
fn payload(v: &JsValue) -> usize {
    value_bytes(v).saturating_sub(std::mem::size_of::<JsValue>())
}
fn whitespace(c: u16) -> bool {
    matches!(c, 0x0009..=0x000d | 0x0020 | 0x00a0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}
fn digit(c: u16) -> Option<u32> {
    match c {
        48..=57 => Some(u32::from(c - 48)),
        65..=90 => Some(u32::from(c - 65) + 10),
        97..=122 => Some(u32::from(c - 97) + 10),
        _ => None,
    }
}
impl BigIntOperation {
    fn empty() -> Self {
        Self {
            mode: Mode::Ready,
            op: JsBinaryOp::Add,
            a: zero(),
            b: zero(),
            power: None,
            digits: Vec::new(),
            work: Vec::new(),
            quotient: Vec::new(),
            text: Vec::new(),
            source: None,
            result: None,
            negative: false,
            phase: 0,
            i: 0,
            j: 0,
            end: 0,
            length: 0,
            shift: 0,
            carry: 0,
            other_carry: 0,
            radix: 10,
            flag: false,
            signed: false,
            invalid_is_undefined: false,
        }
    }
    fn new(request: BigIntRequest) -> Result<Self, Fault> {
        let mut s = Self::empty();
        match request {
            BigIntRequest::Binary { op, left, right } => {
                s.a = left;
                s.b = right;
                s.op = op;
                s.binary()?;
            }
            BigIntRequest::Unary { op, value } => {
                s.a = value;
                match op {
                    JsUnaryOp::Negate => {
                        s.negative = !s.a.negative();
                        s.mode = Mode::Copy;
                    }
                    JsUnaryOp::BitNot => {
                        s.negative = !s.a.negative();
                        s.b = JsBigInt::from_u64(1);
                        s.mode = if s.a.negative() {
                            Mode::Subtract
                        } else {
                            Mode::Add
                        };
                    }
                    JsUnaryOp::Increment | JsUnaryOp::Decrement => {
                        s.b = JsBigInt::from_u64(1);
                        s.op = if matches!(op, JsUnaryOp::Increment) {
                            JsBinaryOp::Add
                        } else {
                            JsBinaryOp::Subtract
                        };
                        s.binary()?;
                    }
                    _ => {
                        return Err(JsException::type_error(
                            "BigInt cannot be converted to Number",
                        )
                        .into());
                    }
                }
            }
            BigIntRequest::Parse {
                source,
                invalid_is_undefined,
            } => {
                s.end = source.len();
                s.source = Some(source);
                s.mode = Mode::Parse;
                s.invalid_is_undefined = invalid_is_undefined;
            }
            BigIntRequest::Format { value, radix } => {
                if !(2..=36).contains(&radix) {
                    return Err(JsException::new("RangeError", "invalid BigInt radix").into());
                }
                s.a = value;
                s.radix = radix;
                s.mode = Mode::Format;
            }
            BigIntRequest::Truncate {
                value,
                bits,
                signed,
            } => {
                s.a = value;
                s.shift = bits;
                s.signed = signed;
                s.mode = Mode::Truncate;
                // Both forms preserve an already representable value, including
                // enormous logical widths, without allocating that width.
                if bits == 0 {
                    s.mode = Mode::Ready;
                } else if (!signed && !s.a.negative() && s.a.bit_len() <= bits)
                    || (signed && s.a.bit_len() < bits)
                {
                    s.result = Some(JsValue::BigInt(s.a.clone()));
                    s.mode = Mode::Complete;
                }
            }
        }
        Ok(s)
    }
    fn binary(&mut self) -> Result<(), Fault> {
        use JsBinaryOp as B;
        self.phase = 0;
        self.i = 0;
        self.j = 0;
        self.carry = 0;
        self.other_carry = 0;
        match self.op {
            B::Add | B::Subtract => {
                let right_negative = self.b.negative() ^ matches!(self.op, B::Subtract);
                self.negative = self.a.negative();
                if self.a.negative() == right_negative {
                    self.mode = Mode::Add;
                } else {
                    self.mode = Mode::Compare;
                    self.flag = right_negative;
                    self.i = self.a.limb_len().max(self.b.limb_len());
                }
            }
            B::Multiply => {
                self.negative = self.a.negative() ^ self.b.negative();
                self.mode = Mode::Multiply;
            }
            B::Divide | B::Remainder => {
                if self.b.limb_len() == 0 {
                    return Err(JsException::new("RangeError", "BigInt division by zero").into());
                }
                self.negative = if matches!(self.op, B::Remainder) {
                    self.a.negative()
                } else {
                    self.a.negative() ^ self.b.negative()
                };
                self.mode = Mode::Divide;
            }
            B::BitAnd | B::BitOr | B::BitXor => {
                self.mode = Mode::Bitwise;
                self.carry = u64::from(self.a.negative());
                self.other_carry = u64::from(self.b.negative());
            }
            B::LeftShift | B::RightShift => {
                self.mode = Mode::Shift;
                self.negative = self.a.negative();
                self.flag = matches!(self.op, B::LeftShift) ^ self.b.negative();
                self.shift = self.b.magnitude_u64().unwrap_or(u64::MAX);
                if self.a.limb_len() == 0 {
                    self.mode = Mode::Ready;
                } else if !self.flag && self.shift >= self.a.bit_len() {
                    self.result = Some(JsValue::BigInt(JsBigInt::from_i64(if self.a.negative() {
                        -1
                    } else {
                        0
                    })));
                    self.mode = Mode::Complete;
                }
            }
            B::UnsignedRightShift => {
                return Err(JsException::type_error(
                    "unsigned right shift is not defined for BigInt",
                )
                .into());
            }
            B::Exponent => {
                if self.b.negative() {
                    return Err(JsException::new("RangeError", "negative BigInt exponent").into());
                }
                if self.b.limb_len() == 0 {
                    self.result = Some(JsValue::BigInt(JsBigInt::from_u64(1)));
                    self.mode = Mode::Complete;
                } else if self.a.limb_len() == 0 {
                    self.mode = Mode::Ready;
                } else if self.a.magnitude_u64() == Some(1) {
                    self.result = Some(JsValue::BigInt(JsBigInt::from_i64(
                        if self.a.negative() && self.b.limb(0) & 1 != 0 {
                            -1
                        } else {
                            1
                        },
                    )));
                    self.mode = Mode::Complete;
                } else {
                    let exponent = self.b.magnitude_u64().ok_or_else(storage)?;
                    let bound = self
                        .a
                        .bit_len()
                        .saturating_sub(1)
                        .checked_mul(exponent)
                        .and_then(|n| n.checked_add(1))
                        .ok_or_else(storage)?;
                    // This is a representability check, not a guest precision cap.
                    usize::try_from(bound.div_ceil(32)).map_err(|_| storage())?;
                    self.power = Some(Power {
                        factor: self.a.clone(),
                        accumulator: JsBigInt::from_u64(1),
                        exponent,
                        phase: 0,
                    });
                    self.mode = Mode::Ready; // runtime starts the first submultiply
                }
            }
            B::StrictEqual
            | B::StrictNotEqual
            | B::Equal
            | B::NotEqual
            | B::Less
            | B::LessEqual
            | B::Greater
            | B::GreaterEqual => {
                self.mode = Mode::Compare;
                self.i = self.a.limb_len().max(self.b.limb_len());
                self.phase = 1;
            }
            _ => return Err(invalid().into()),
        }
        Ok(())
    }
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        if let Some(value) = &self.result {
            pending.value(value);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.a.owned_bytes()
            + self.b.owned_bytes()
            + self
                .power
                .as_ref()
                .map_or(0, |p| p.factor.owned_bytes() + p.accumulator.owned_bytes())
            + (self.digits.capacity() + self.work.capacity() + self.quotient.capacity()) * 4
            + self.text.capacity() * 2
            + self
                .source
                .as_ref()
                .map_or(0, |s| s.len() * 2 + 2 * std::mem::size_of::<usize>())
            + self.result.as_ref().map_or(0, payload)
    }
    fn buffer(&mut self, which: u8) -> Result<&mut Vec<u32>, JsError> {
        match which {
            0 => Ok(&mut self.digits),
            1 => Ok(&mut self.work),
            2 => Ok(&mut self.quotient),
            _ => Err(invalid()),
        }
    }
    fn ready(&mut self) {
        self.mode = Mode::Ready;
        self.phase = 0;
    }
    fn invalid_parse(&mut self) -> Result<Step, Fault> {
        if self.invalid_is_undefined {
            self.result = Some(JsValue::Undefined);
            self.mode = Mode::Complete;
            Ok(Step::Complete)
        } else {
            Err(JsException::syntax_error("invalid BigInt string").into())
        }
    }
    fn step(&mut self) -> Result<Step, Fault> {
        match self.mode {
            Mode::Complete => Ok(Step::Complete),
            Mode::Ready => {
                if self.digits.last() == Some(&0) {
                    self.digits.pop();
                    return Ok(Step::Continue);
                }
                Ok(Step::Publish)
            }
            Mode::Compare => self.compare_step(),
            Mode::Copy => {
                if self.i < self.a.limb_len() {
                    if self.digits.len() == self.digits.capacity() {
                        return Ok(Step::Grow(0, self.a.limb_len()));
                    }
                    self.digits.push(self.a.limb(self.i));
                    self.i += 1;
                } else {
                    self.ready();
                }
                Ok(Step::Continue)
            }
            Mode::Add | Mode::Subtract => self.add_step(),
            Mode::Multiply => self.multiply_step(),
            Mode::Divide => self.divide_step(),
            Mode::Bitwise => self.bitwise_step(),
            Mode::Shift => self.shift_step(),
            Mode::Truncate => self.truncate_step(),
            Mode::Parse => self.parse_step(),
            Mode::Format => self.format_step(),
        }
    }
    fn compare_step(&mut self) -> Result<Step, Fault> {
        if self.phase == 1
            && (self.a.negative() != self.b.negative() || self.a.same_allocation(&self.b))
        {
            self.i = 0;
        }
        let order = if (self.phase == 1 && self.a.negative() != self.b.negative())
            || self.a.same_allocation(&self.b)
        {
            Some(Ordering::Equal)
        } else if self.a.limb_len() != self.b.limb_len() {
            Some(self.a.limb_len().cmp(&self.b.limb_len()))
        } else if self.i == 0 {
            Some(Ordering::Equal)
        } else {
            self.i -= 1;
            let c = self.a.limb(self.i).cmp(&self.b.limb(self.i));
            (c != Ordering::Equal).then_some(c)
        };
        let Some(mut order) = order else {
            return Ok(Step::Continue);
        };
        if self.phase == 0 {
            if order == Ordering::Equal {
                self.ready();
            } else {
                if order == Ordering::Less {
                    std::mem::swap(&mut self.a, &mut self.b);
                    self.negative = self.flag;
                }
                self.mode = Mode::Subtract;
                self.i = 0;
                self.carry = 0;
            }
        } else {
            if self.a.negative() != self.b.negative() {
                order = if self.a.negative() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            } else if self.a.negative() {
                order = order.reverse();
            }
            use JsBinaryOp as B;
            let result = match self.op {
                B::StrictEqual | B::Equal => order == Ordering::Equal,
                B::StrictNotEqual | B::NotEqual => order != Ordering::Equal,
                B::Less => order == Ordering::Less,
                B::LessEqual => order != Ordering::Greater,
                B::Greater => order == Ordering::Greater,
                B::GreaterEqual => order != Ordering::Less,
                _ => return Err(invalid().into()),
            };
            self.result = Some(JsValue::Boolean(result));
            self.mode = Mode::Complete;
        }
        Ok(Step::Continue)
    }
    fn add_step(&mut self) -> Result<Step, Fault> {
        let length = self.a.limb_len().max(self.b.limb_len());
        if self.i < length {
            if self.digits.len() == self.digits.capacity() {
                return Ok(Step::Grow(0, length.checked_add(1).ok_or_else(storage)?));
            }
            let a = u64::from(self.a.limb(self.i));
            let b = u64::from(self.b.limb(self.i));
            let next = if matches!(self.mode, Mode::Add) {
                let n = a + b + self.carry;
                self.carry = n >> 32;
                n as u32
            } else {
                let n = a.wrapping_sub(b + self.carry);
                self.carry = u64::from(a < b + self.carry);
                n as u32
            };
            self.digits.push(next);
            self.i += 1;
        } else if matches!(self.mode, Mode::Add) && self.carry != 0 {
            if self.digits.len() == self.digits.capacity() {
                return Ok(Step::Grow(0, length.checked_add(1).ok_or_else(storage)?));
            }
            self.digits.push(self.carry as u32);
            self.carry = 0;
        } else {
            self.ready();
        }
        Ok(Step::Continue)
    }
    fn multiply_step(&mut self) -> Result<Step, Fault> {
        if self.a.limb_len() == 0 || self.b.limb_len() == 0 {
            self.ready();
            return Ok(Step::Continue);
        }
        let length = self
            .a
            .limb_len()
            .checked_add(self.b.limb_len())
            .ok_or_else(storage)?;
        if self.digits.capacity() < length {
            return Ok(Step::Grow(0, length));
        }
        if self.digits.len() < length {
            self.digits.push(0);
            return Ok(Step::Continue);
        }
        if self.i == self.a.limb_len() {
            self.ready();
            return Ok(Step::Continue);
        }
        if self.j < self.b.limb_len() {
            let at = self.i + self.j;
            let n = u64::from(self.a.limb(self.i)) * u64::from(self.b.limb(self.j))
                + u64::from(self.digits[at])
                + self.carry;
            self.digits[at] = n as u32;
            self.carry = n >> 32;
            self.j += 1;
        } else {
            self.digits[self.i + self.j] = self.carry as u32;
            self.i += 1;
            self.j = 0;
            self.carry = 0;
        }
        Ok(Step::Continue)
    }
    fn shifted_b(&self, at: usize) -> u32 {
        let words = (self.shift / 32) as usize;
        let bits = (self.shift % 32) as u32;
        if at < words {
            return 0;
        }
        let i = at - words;
        (self.b.limb(i) << bits)
            | if bits != 0 && i != 0 {
                self.b.limb(i - 1) >> (32 - bits)
            } else {
                0
            }
    }
    fn divide_step(&mut self) -> Result<Step, Fault> {
        if self.phase == 0 {
            if self.work.capacity() < self.a.limb_len() {
                return Ok(Step::Grow(1, self.a.limb_len()));
            }
            if self.work.len() < self.a.limb_len() {
                self.work.push(self.a.limb(self.work.len()));
                return Ok(Step::Continue);
            }
            if self.a.bit_len() < self.b.bit_len() {
                self.phase = 5;
                return Ok(Step::Continue);
            }
            self.shift = self.a.bit_len() - self.b.bit_len();
            self.length = usize::try_from(self.shift / 32 + 1).map_err(|_| storage())?;
            self.phase = 1;
        } else if self.phase == 1 {
            if self.quotient.capacity() < self.length {
                return Ok(Step::Grow(2, self.length));
            }
            if self.quotient.len() < self.length {
                self.quotient.push(0);
                return Ok(Step::Continue);
            }
            self.i = self.work.len();
            self.phase = 2;
        } else if self.phase == 2 {
            if self.i == 0 {
                self.phase = 3;
                self.i = 0;
                self.carry = 0;
            } else {
                self.i -= 1;
                match self.work[self.i].cmp(&self.shifted_b(self.i)) {
                    Ordering::Greater => {
                        self.phase = 3;
                        self.i = 0;
                        self.carry = 0;
                    }
                    Ordering::Less => self.phase = 4,
                    Ordering::Equal => {}
                }
            }
        } else if self.phase == 3 {
            if self.i < self.work.len() {
                let a = u64::from(self.work[self.i]);
                let b = u64::from(self.shifted_b(self.i)) + self.carry;
                self.work[self.i] = a.wrapping_sub(b) as u32;
                self.carry = u64::from(a < b);
                self.i += 1;
            } else {
                self.quotient[(self.shift / 32) as usize] |= 1u32 << (self.shift % 32);
                self.phase = 4;
            }
        } else if self.phase == 4 {
            if self.shift == 0 {
                self.phase = 5;
            } else {
                self.shift -= 1;
                self.i = self.work.len();
                self.phase = 2;
            }
        } else {
            self.digits = if matches!(self.op, JsBinaryOp::Divide) {
                std::mem::take(&mut self.quotient)
            } else {
                std::mem::take(&mut self.work)
            };
            self.ready();
        }
        Ok(Step::Continue)
    }
    fn bitwise_step(&mut self) -> Result<Step, Fault> {
        if self.phase == 0 {
            let length = self
                .a
                .limb_len()
                .max(self.b.limb_len())
                .checked_add(1)
                .ok_or_else(storage)?;
            if self.digits.capacity() < length {
                return Ok(Step::Grow(0, length));
            }
            if self.i < length {
                let mut a = self.a.limb(self.i);
                let mut b = self.b.limb(self.i);
                if self.a.negative() {
                    let n = u64::from(!a) + self.carry;
                    a = n as u32;
                    self.carry = n >> 32;
                }
                if self.b.negative() {
                    let n = u64::from(!b) + self.other_carry;
                    b = n as u32;
                    self.other_carry = n >> 32;
                }
                self.digits.push(match self.op {
                    JsBinaryOp::BitAnd => a & b,
                    JsBinaryOp::BitOr => a | b,
                    JsBinaryOp::BitXor => a ^ b,
                    _ => return Err(invalid().into()),
                });
                self.i += 1;
            } else {
                self.negative = self.digits.last().is_some_and(|n| n & 0x8000_0000 != 0);
                self.phase = 1;
                self.i = 0;
                self.carry = 1;
            }
        } else if self.negative && self.i < self.digits.len() {
            let n = u64::from(!self.digits[self.i]) + self.carry;
            self.digits[self.i] = n as u32;
            self.carry = n >> 32;
            self.i += 1;
        } else {
            self.ready();
        }
        Ok(Step::Continue)
    }
    fn shift_step(&mut self) -> Result<Step, Fault> {
        if self.flag {
            let words = usize::try_from(self.shift / 32).map_err(|_| storage())?;
            let length = self
                .a
                .limb_len()
                .checked_add(words)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(storage)?;
            if self.digits.capacity() < length {
                return Ok(Step::Grow(0, length));
            }
            if self.i < length {
                let bits = (self.shift % 32) as u32;
                let n = if self.i < words {
                    0
                } else {
                    let at = self.i - words;
                    (self.a.limb(at) << bits)
                        | if bits != 0 && at != 0 {
                            self.a.limb(at - 1) >> (32 - bits)
                        } else {
                            0
                        }
                };
                self.digits.push(n);
                self.i += 1;
            } else {
                self.ready();
            }
        } else {
            let words = (self.shift / 32) as usize;
            let bits = (self.shift % 32) as u32;
            let length = self.a.limb_len() - words;
            if self.digits.capacity() < length + 1 {
                return Ok(Step::Grow(0, length + 1));
            }
            if self.phase == 0 {
                if self.i < words {
                    self.signed |= self.a.limb(self.i) != 0;
                    self.i += 1;
                } else {
                    if bits != 0 {
                        self.signed |= self.a.limb(words) & ((1u32 << bits) - 1) != 0;
                    }
                    self.phase = 1;
                    self.i = 0;
                }
            } else if self.phase == 1 {
                if self.i < length {
                    self.digits.push(
                        (self.a.limb(self.i + words) >> bits)
                            | if bits != 0 {
                                self.a.limb(self.i + words + 1) << (32 - bits)
                            } else {
                                0
                            },
                    );
                    self.i += 1;
                } else {
                    self.phase = 2;
                    self.i = 0;
                    self.carry = u64::from(self.negative && self.signed);
                }
            } else if self.carry != 0 {
                if self.i == self.digits.len() {
                    self.digits.push(1);
                    self.carry = 0;
                } else {
                    let n = u64::from(self.digits[self.i]) + self.carry;
                    self.digits[self.i] = n as u32;
                    self.carry = n >> 32;
                    self.i += 1;
                }
            } else {
                self.ready();
            }
        }
        Ok(Step::Continue)
    }
    fn truncate_step(&mut self) -> Result<Step, Fault> {
        let length = usize::try_from(self.shift.div_ceil(32)).map_err(|_| storage())?;
        if self.digits.capacity() < length {
            return Ok(Step::Grow(0, length));
        }
        if self.phase == 0 {
            if self.i == 0 {
                self.carry = u64::from(self.a.negative());
            }
            if self.i < length {
                let mut n = self.a.limb(self.i);
                if self.a.negative() {
                    let sum = u64::from(!n) + self.carry;
                    n = sum as u32;
                    self.carry = sum >> 32;
                }
                if self.i + 1 == length && !self.shift.is_multiple_of(32) {
                    n &= (1u32 << (self.shift % 32)) - 1;
                }
                self.digits.push(n);
                self.i += 1;
            } else {
                self.negative = self.signed
                    && (self.digits[length - 1] & (1u32 << ((self.shift - 1) % 32)) != 0);
                self.phase = 1;
                self.i = 0;
                self.carry = 1;
            }
        } else if self.negative && self.i < length {
            let mut n = !self.digits[self.i];
            if self.i + 1 == length && !self.shift.is_multiple_of(32) {
                n &= (1u32 << (self.shift % 32)) - 1;
            }
            let sum = u64::from(n) + self.carry;
            self.digits[self.i] = sum as u32;
            self.carry = sum >> 32;
            self.i += 1;
        } else {
            self.ready();
        }
        Ok(Step::Continue)
    }
    fn parse_step(&mut self) -> Result<Step, Fault> {
        let source = self.source.as_ref().ok_or_else(invalid)?;
        match self.phase {
            0 => {
                if self.i < self.end && whitespace(source[self.i]) {
                    self.i += 1;
                } else {
                    self.phase = 1;
                }
            }
            1 => {
                if self.end > self.i && whitespace(source[self.end - 1]) {
                    self.end -= 1;
                } else {
                    self.phase = 2;
                }
            }
            2 => {
                if self.i == self.end {
                    self.ready();
                    return Ok(Step::Continue);
                }
                if source[self.i] == 43 || source[self.i] == 45 {
                    self.negative = source[self.i] == 45;
                    self.flag = true;
                    self.i += 1;
                }
                if self.i == self.end {
                    return self.invalid_parse();
                }
                if self.i + 1 < self.end && source[self.i] == 48 {
                    self.radix = match source[self.i + 1] {
                        98 | 66 => 2,
                        111 | 79 => 8,
                        120 | 88 => 16,
                        _ => 10,
                    };
                    if self.radix != 10 {
                        if self.flag {
                            return self.invalid_parse();
                        }
                        self.i += 2;
                    }
                }
                if self.i == self.end {
                    return self.invalid_parse();
                }
                self.j = self.i;
                self.length = self.end;
                self.phase = 3;
            }
            3 => {
                if self.i < self.end {
                    let Some(n) = digit(source[self.i]) else {
                        return self.invalid_parse();
                    };
                    if n >= self.radix {
                        return self.invalid_parse();
                    }
                    if n != 0 && self.length == self.end {
                        self.length = self.i;
                    }
                    self.i += 1;
                } else {
                    self.i = self.length;
                    self.phase = 4;
                }
            }
            4 => {
                if self.i == self.end {
                    self.ready();
                } else {
                    self.carry = u64::from(digit(source[self.i]).ok_or_else(invalid)?);
                    self.j = 0;
                    self.phase = 5;
                }
            }
            _ => {
                if self.j < self.digits.len() {
                    let n = u64::from(self.digits[self.j]) * u64::from(self.radix) + self.carry;
                    self.digits[self.j] = n as u32;
                    self.carry = n >> 32;
                    self.j += 1;
                } else if self.carry != 0 {
                    if self.digits.len() == self.digits.capacity() {
                        return Ok(Step::Grow(
                            0,
                            self.digits.len().checked_add(1).ok_or_else(storage)?,
                        ));
                    }
                    self.digits.push(self.carry as u32);
                    self.carry = 0;
                    self.j += 1;
                } else {
                    self.i += 1;
                    self.phase = 4;
                }
            }
        }
        Ok(Step::Continue)
    }
    fn format_step(&mut self) -> Result<Step, Fault> {
        match self.phase {
            0 => {
                if self.work.capacity() < self.a.limb_len() {
                    return Ok(Step::Grow(1, self.a.limb_len()));
                }
                if self.work.len() < self.a.limb_len() {
                    self.work.push(self.a.limb(self.work.len()));
                } else {
                    self.i = self.work.len();
                    self.carry = 0;
                    self.phase = 1;
                }
            }
            1 => {
                if self.i != 0 {
                    self.i -= 1;
                    let n = (self.carry << 32) | u64::from(self.work[self.i]);
                    self.work[self.i] = (n / u64::from(self.radix)) as u32;
                    self.carry = n % u64::from(self.radix);
                } else {
                    if self.text.len() == self.text.capacity() {
                        return Ok(Step::Grow(
                            3,
                            self.text.len().checked_add(1).ok_or_else(storage)?,
                        ));
                    }
                    self.text.push(u16::from(
                        b"0123456789abcdefghijklmnopqrstuvwxyz"[self.carry as usize],
                    ));
                    self.phase = 2;
                }
            }
            2 => {
                if self.work.last() == Some(&0) {
                    self.work.pop();
                } else if self.work.is_empty() {
                    self.phase = 3;
                } else {
                    self.phase = 1;
                    self.i = self.work.len();
                    self.carry = 0;
                }
            }
            3 => {
                if self.a.negative() {
                    if self.text.len() == self.text.capacity() {
                        return Ok(Step::Grow(3, self.text.len() + 1));
                    }
                    self.text.push(45);
                }
                self.i = 0;
                self.phase = 4;
            }
            _ => {
                if self.i < self.text.len() / 2 {
                    let at = self.text.len() - 1 - self.i;
                    self.text.swap(self.i, at);
                    self.i += 1;
                } else {
                    return Ok(Step::Publish);
                }
            }
        }
        Ok(Step::Continue)
    }
}

impl JsRuntime {
    fn bigint_state(&self, id: u64) -> Result<&BigIntOperation, JsError> {
        match &self.get_object(id)?.kind {
            ObjectKind::BigIntOperation(s) => Ok(s),
            _ => Err(invalid()),
        }
    }
    fn bigint_state_mut(&mut self, id: u64) -> Result<&mut BigIntOperation, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::BigIntOperation(s) => Ok(s),
            _ => Err(invalid()),
        }
    }
    fn bigint_admit(&mut self, bytes: usize) -> Result<(), JsError> {
        if self
            .stats
            .owned_heap_bytes
            .checked_add(bytes)
            .is_none_or(|n| n > self.limits.heap_bytes)
        {
            return Err(storage());
        }
        self.charge_bytes(bytes)
    }
    fn bigint_release_bytes(&mut self, bytes: usize) -> Result<(), JsError> {
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        Ok(())
    }
    pub(super) fn release_bigint_scratch(&mut self, id: u64) {
        let result = (|| {
            let before = self.bigint_state(id)?.heap_bytes();
            *self.bigint_state_mut(id)? = BigIntOperation::empty();
            let after = self.bigint_state(id)?.heap_bytes();
            self.bigint_release_bytes(before.saturating_sub(after))
        })();
        if let Err(error) = result {
            self.deferred_fault = Some(error);
        }
    }
    fn bigint_grow(&mut self, id: u64, which: u8, needed: usize) -> Result<(), JsError> {
        let (length, capacity, unit) = {
            let s = self.bigint_state_mut(id)?;
            if which == 3 {
                (s.text.len(), s.text.capacity(), 2)
            } else {
                let b = s.buffer(which)?;
                (b.len(), b.capacity(), 4)
            }
        };
        if capacity >= needed {
            return Ok(());
        }
        let next = needed
            .max(capacity.checked_mul(2).ok_or_else(storage)?)
            .max(4);
        let bytes = next.checked_mul(unit).ok_or_else(storage)?;
        self.charge(length as u64 + 1)?;
        self.bigint_admit(bytes)?;
        let reserve = {
            let s = self.bigint_state_mut(id)?;
            if which == 3 {
                s.text.try_reserve_exact(next - length)
            } else {
                s.buffer(which)?.try_reserve_exact(next - length)
            }
        };
        if reserve.is_err() {
            self.bigint_release_bytes(bytes)?;
            return Err(storage());
        }
        let actual = {
            let s = self.bigint_state_mut(id)?;
            if which == 3 {
                s.text.capacity()
            } else {
                s.buffer(which)?.capacity()
            }
        };
        self.bigint_release_bytes(capacity * unit)?;
        if actual > next {
            self.charge_bytes((actual - next) * unit)?;
        }
        Ok(())
    }
    fn bigint_publish(&mut self, id: u64) -> Result<(), Fault> {
        if self
            .bigint_state(id)?
            .power
            .as_ref()
            .is_some_and(|p| p.phase == 0)
        {
            return self.bigint_power_continue(id);
        }
        if matches!(self.bigint_state(id)?.mode, Mode::Format) {
            let length = self.bigint_state(id)?.text.len();
            self.charge(length as u64 + 1)?;
            let bytes = length
                .checked_mul(2)
                .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
                .ok_or_else(storage)?;
            self.bigint_admit(bytes)?;
            let before = self.bigint_state(id)?.heap_bytes();
            let text = std::mem::take(&mut self.bigint_state_mut(id)?.text);
            self.bigint_state_mut(id)?.result = Some(JsValue::utf16(text));
            self.bigint_state_mut(id)?.mode = Mode::Complete;
            let after = self.bigint_state(id)?.heap_bytes();
            self.bigint_release_bytes(
                before
                    .checked_add(bytes)
                    .and_then(|n| n.checked_sub(after))
                    .ok_or_else(invalid)?,
            )?;
            return Ok(());
        }
        let large = self.bigint_state(id)?.digits.len() > 2;
        let extra = if large {
            JsBigInt::allocation_bytes(0)
        } else {
            0
        };
        self.bigint_admit(extra)?;
        let before = self.bigint_state(id)?.heap_bytes();
        let state = self.bigint_state_mut(id)?;
        let value =
            JsBigInt::from_normalized_parts(state.negative, std::mem::take(&mut state.digits));
        state.result = Some(JsValue::BigInt(value));
        state.mode = Mode::Complete;
        let after = self.bigint_state(id)?.heap_bytes();
        self.bigint_release_bytes(
            before
                .checked_add(extra)
                .and_then(|n| n.checked_sub(after))
                .ok_or_else(invalid)?,
        )?;
        if self.bigint_state(id)?.power.is_some() {
            self.bigint_power_continue(id)?;
        }
        Ok(())
    }
    fn bigint_power_continue(&mut self, id: u64) -> Result<(), Fault> {
        let s = self.bigint_state(id)?;
        let p = s.power.as_ref().ok_or_else(invalid)?;
        let incoming = match s.result.as_ref() {
            Some(JsValue::BigInt(value)) => value.owned_bytes(),
            None if p.phase == 0 => 0,
            _ => return Err(invalid().into()),
        };
        let extra = p
            .factor
            .owned_bytes()
            .max(p.accumulator.owned_bytes())
            .max(incoming)
            .checked_mul(2)
            .ok_or_else(storage)?;
        let admitted = s.heap_bytes().checked_add(extra).ok_or_else(storage)?;
        // Keep the published value in the scratch owner through every fallible
        // admission, so failure cleanup releases its existing payload receipt.
        self.bigint_admit(extra)?;
        let s = self.bigint_state_mut(id)?;
        let value = match s.result.take() {
            Some(JsValue::BigInt(value)) => Some(value),
            None => None,
            _ => return Err(invalid().into()),
        };
        let p = s.power.as_mut().ok_or_else(invalid)?;
        if p.phase == 1 {
            p.accumulator = value.ok_or_else(invalid)?;
            p.exponent >>= 1;
        } else if p.phase == 2 {
            p.factor = value.ok_or_else(invalid)?;
        }
        if p.exponent == 0 {
            let p = s.power.take().ok_or_else(invalid)?;
            s.result = Some(JsValue::BigInt(p.accumulator));
            s.mode = Mode::Complete;
        } else {
            let square = if p.phase == 1 {
                true
            } else {
                p.exponent & 1 == 0
            };
            if square {
                if p.phase != 1 {
                    p.exponent >>= 1;
                }
                s.a = p.factor.clone();
                s.b = p.factor.clone();
                p.phase = 2;
            } else {
                s.a = p.accumulator.clone();
                s.b = p.factor.clone();
                p.phase = 1;
            }
            s.op = JsBinaryOp::Multiply;
            s.negative = s.a.negative() ^ s.b.negative();
            s.mode = Mode::Multiply;
            s.phase = 0;
            s.i = 0;
            s.j = 0;
            s.carry = 0;
        }
        let after = self.bigint_state(id)?.heap_bytes();
        self.bigint_release_bytes(admitted.checked_sub(after).ok_or_else(invalid)?)?;
        Ok(())
    }
    pub(super) fn bigint_operation(
        &mut self,
        request: BigIntRequest,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if let Some(result) = self.bigint_small_request(&request) {
            return result.map(InvocationResult::Value);
        }
        let state = BigIntOperation::new(request)?;
        // Heap feasibility is derived from the actual profile, never a second
        // public precision limit. Constant-result exponent/shift cases were
        // already handled above before this lower-bound check.
        if let Some(p) = &state.power {
            let minimum = state
                .a
                .bit_len()
                .saturating_sub(1)
                .checked_mul(p.exponent)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(storage)?;
            if minimum.div_ceil(8) > self.limits.heap_bytes as u64 {
                return Err(storage().into());
            }
        }
        if matches!(state.mode, Mode::Complete) {
            return Ok(InvocationResult::Value(state.result.ok_or_else(invalid)?));
        }
        let helper = self.bigint_helper()?;
        if self.bigint_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[bigint]]")? else {
                return Err(invalid().into());
            };
            self.bigint_intrinsic = id;
        }
        let size = std::mem::size_of::<BigIntOperation>();
        let owned_before = self.stats.owned_heap_bytes;
        let debt_before = self.bytes_since_collection;
        self.bigint_admit(size)?;
        let result = self.object(ObjectKind::BigIntOperation(Box::new(state)), None);
        // Allocation has no callback or collection. A failed admission/identity
        // allocation drops the unpublished Box, so none of its receipt remains.
        let state = match result {
            Ok(value) => {
                self.bigint_release_bytes(size)?;
                self.bytes_since_collection = self.bytes_since_collection.saturating_sub(size);
                value
            }
            Err(error) => {
                self.stats.owned_heap_bytes = owned_before;
                self.bytes_since_collection = debt_before;
                return Err(error.into());
            }
        };
        let JsValue::Object(id) = state else {
            return Err(invalid().into());
        };
        let invoked = self.invoke(
            helper,
            JsValue::Undefined,
            vec![state, JsValue::Object(self.bigint_intrinsic)],
            destination,
            false,
            host,
        );
        match invoked {
            Ok(InvocationResult::Frame) => {
                self.frames.last_mut().ok_or_else(invalid)?.bigint_scratch = Some(id);
                Ok(InvocationResult::Frame)
            }
            Ok(_) => {
                self.release_bigint_scratch(id);
                Err(invalid().into())
            }
            Err(error) => {
                self.release_bigint_scratch(id);
                Err(error)
            }
        }
    }
    pub(super) fn call_bigint_operation_builtin(
        &mut self,
        _name: &str,
        _this: JsValue,
        args: Vec<JsValue>,
        _destination: Option<u16>,
        _host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let (Some(JsValue::Object(id)), Some(JsValue::Boolean(finish))) =
            (args.first(), args.get(1))
        else {
            return Err(invalid().into());
        };
        let id = *id;
        if *finish {
            let value = self
                .bigint_state(id)?
                .result
                .as_ref()
                .ok_or_else(invalid)?
                .clone();
            return Ok(InvocationResult::Value(value));
        }
        for _ in 0..256 {
            self.charge(1)?;
            let before = self.bigint_state(id)?.heap_bytes();
            let step = self.bigint_state_mut(id)?.step();
            let after = self.bigint_state(id)?.heap_bytes();
            if after < before {
                self.bigint_release_bytes(before - after)?;
            }
            match step? {
                Step::Continue => {}
                Step::Grow(which, needed) => self.bigint_grow(id, which, needed)?,
                Step::Publish => self.bigint_publish(id)?,
                Step::Complete => return Ok(InvocationResult::Value(JsValue::Boolean(true))),
            }
        }
        Ok(InvocationResult::Value(JsValue::Boolean(false)))
    }
}

fn inline_integer(value: i128) -> Option<JsBigInt> {
    let magnitude = u64::try_from(value.unsigned_abs()).ok()?;
    Some(JsBigInt::from_sign_magnitude(value < 0, magnitude))
}
impl JsRuntime {
    fn bigint_small_request(&mut self, request: &BigIntRequest) -> Option<ResultValue> {
        let signed = |v: &JsBigInt| {
            v.magnitude_u64().map(|n| {
                if v.negative() {
                    -i128::from(n)
                } else {
                    i128::from(n)
                }
            })
        };
        match request {
            BigIntRequest::Parse { source, .. } if !source.is_empty() && source.len() <= 20 => {
                if let Err(e) = self.charge(source.len() as u64 + 1) {
                    return Some(Err(e.into()));
                }
                let mut n = 0u64;
                for unit in source.iter() {
                    if !(48..=57).contains(unit) {
                        return None;
                    }
                    n = n.checked_mul(10)?.checked_add(u64::from(*unit - 48))?;
                }
                Some(Ok(JsValue::BigInt(JsBigInt::from_u64(n))))
            }
            BigIntRequest::Format { value, radix } if (2..=36).contains(radix) => {
                let mut n = value.magnitude_u64()?;
                if let Err(e) = self.charge(66) {
                    return Some(Err(e.into()));
                }
                let mut buffer = [0u16; 65];
                let mut at = buffer.len();
                loop {
                    at -= 1;
                    buffer[at] = u16::from(
                        b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % u64::from(*radix)) as usize],
                    );
                    n /= u64::from(*radix);
                    if n == 0 {
                        break;
                    }
                }
                if value.negative() {
                    at -= 1;
                    buffer[at] = 45;
                }
                let length = buffer.len() - at;
                if let Err(e) = self.bigint_admit(length * 2 + 2 * std::mem::size_of::<usize>()) {
                    return Some(Err(e.into()));
                }
                Some(Ok(JsValue::String(Arc::from(&buffer[at..]))))
            }
            BigIntRequest::Binary { op, left, right } => {
                let a = signed(left)?;
                let b = signed(right)?;
                if let Err(e) = self.charge(4) {
                    return Some(Err(e.into()));
                }
                use JsBinaryOp as B;
                let n = match op {
                    B::Add => a.checked_add(b)?,
                    B::Subtract => a.checked_sub(b)?,
                    B::Multiply => a.checked_mul(b)?,
                    B::Divide if b != 0 => a / b,
                    B::Remainder if b != 0 => a % b,
                    B::BitAnd => a & b,
                    B::BitOr => a | b,
                    B::BitXor => a ^ b,
                    B::StrictEqual | B::Equal => return Some(Ok(JsValue::Boolean(a == b))),
                    B::StrictNotEqual | B::NotEqual => return Some(Ok(JsValue::Boolean(a != b))),
                    B::Less => return Some(Ok(JsValue::Boolean(a < b))),
                    B::LessEqual => return Some(Ok(JsValue::Boolean(a <= b))),
                    B::Greater => return Some(Ok(JsValue::Boolean(a > b))),
                    B::GreaterEqual => return Some(Ok(JsValue::Boolean(a >= b))),
                    _ => return None,
                };
                Some(Ok(JsValue::BigInt(inline_integer(n)?)))
            }
            BigIntRequest::Unary { op, value } => {
                let n = signed(value)?;
                if let Err(e) = self.charge(2) {
                    return Some(Err(e.into()));
                }
                let result = match op {
                    JsUnaryOp::Negate => -n,
                    JsUnaryOp::BitNot => !n,
                    JsUnaryOp::Increment => n + 1,
                    JsUnaryOp::Decrement => n - 1,
                    _ => return None,
                };
                Some(Ok(JsValue::BigInt(inline_integer(result)?)))
            }
            _ => None,
        }
    }
}
