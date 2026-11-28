//! Allocation-free Number and 64-bit BigInt codecs for ECMA-262 edition 16, 25.1.3.15–16.
//! The caller supplies already range-checked bytes; no host alignment or byte
//! order is observable. Float16 is rounded directly from binary64.

use crate::js::{JsBigInt, JsValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ViewElement {
    Int8,
    Uint8,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float16,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl ViewElement {
    pub(crate) const ALL: [Self; 11] = [
        Self::Int8,
        Self::Uint8,
        Self::Int16,
        Self::Uint16,
        Self::Int32,
        Self::Uint32,
        Self::Float16,
        Self::Float32,
        Self::Float64,
        Self::BigInt64,
        Self::BigUint64,
    ];

    pub(crate) const fn width(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 => 1,
            Self::Int16 | Self::Uint16 | Self::Float16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }

    pub(crate) const fn is_bigint(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }

    fn read_bits(self, bytes: &[u8], little_endian: bool) -> u64 {
        let mut bits = 0u64;
        let bytes = &bytes[..self.width()];
        if little_endian {
            for (i, byte) in bytes.iter().enumerate() {
                bits |= u64::from(*byte) << (i * 8);
            }
        } else {
            for byte in bytes {
                bits = (bits << 8) | u64::from(*byte);
            }
        }
        bits
    }

    /// All decoded BigInts fit the allocation-free small representation.
    pub(crate) fn read_value(self, bytes: &[u8], little_endian: bool) -> JsValue {
        match self {
            Self::BigInt64 => JsValue::BigInt(JsBigInt::from_i64(
                self.read_bits(bytes, little_endian) as i64,
            )),
            Self::BigUint64 => {
                JsValue::BigInt(JsBigInt::from_u64(self.read_bits(bytes, little_endian)))
            }
            _ => JsValue::Number(self.read(bytes, little_endian)),
        }
    }

    pub(crate) fn read(self, bytes: &[u8], little_endian: bool) -> f64 {
        let bits = self.read_bits(bytes, little_endian);
        match self {
            Self::Int8 => f64::from(bits as i8),
            Self::Uint8 => f64::from(bits as u8),
            Self::Int16 => f64::from(bits as i16),
            Self::Uint16 => f64::from(bits as u16),
            Self::Int32 => f64::from(bits as i32),
            Self::Uint32 => f64::from(bits as u32),
            Self::Float16 => half_to_f64(bits as u16),
            Self::Float32 => f64::from(f32::from_bits(bits as u32)),
            Self::Float64 => f64::from_bits(bits),
            Self::BigInt64 | Self::BigUint64 => unreachable!("BigInt codec requires read_value"),
        }
    }

    /// Only normalized values of the element content type are accepted. In
    /// particular, no Number-to-BigInt conversion or floating-point roundtrip.
    pub(crate) fn write_value(
        self,
        value: &JsValue,
        little_endian: bool,
    ) -> Option<([u8; 8], usize)> {
        match value {
            JsValue::BigInt(value) if self.is_bigint() => {
                Some(self.write_bits(value.low_u64(), little_endian))
            }
            JsValue::Number(value) if !self.is_bigint() => Some(self.write(*value, little_endian)),
            _ => None,
        }
    }

    pub(crate) fn write(self, value: f64, little_endian: bool) -> ([u8; 8], usize) {
        let bits = match self {
            Self::Int8 | Self::Uint8 | Self::Int16 | Self::Uint16 | Self::Int32 | Self::Uint32 => {
                u64::from(to_uint32(value))
            }
            Self::Float16 => u64::from(f64_to_half(value)),
            Self::Float32 => u64::from((value as f32).to_bits()),
            Self::Float64 => value.to_bits(),
            Self::BigInt64 | Self::BigUint64 => unreachable!("BigInt codec requires write_value"),
        };
        self.write_bits(bits, little_endian)
    }

    fn write_bits(self, bits: u64, little_endian: bool) -> ([u8; 8], usize) {
        let width = self.width();
        let mut bytes = [0; 8];
        for (i, byte) in bytes[..width].iter_mut().enumerate() {
            let shift = if little_endian { i } else { width - i - 1 };
            *byte = (bits >> (shift * 8)) as u8;
        }
        (bytes, width)
    }
}

fn to_uint32(value: f64) -> u32 {
    if !value.is_finite() || value == 0.0 {
        return 0;
    }
    value.trunc().rem_euclid(4_294_967_296.0) as u32
}

fn half_to_f64(bits: u16) -> f64 {
    let sign = u64::from(bits & 0x8000) << 48;
    let exponent = (bits >> 10) & 0x1f;
    let fraction = bits & 0x3ff;
    match exponent {
        0 => {
            let magnitude = f64::from(fraction) / 16_777_216.0;
            f64::from_bits(magnitude.to_bits() | sign)
        }
        31 => f64::from_bits(sign | (0x7ffu64 << 52) | (u64::from(fraction) << 42)),
        _ => {
            f64::from_bits(sign | (u64::from(exponent + 1008) << 52) | (u64::from(fraction) << 42))
        }
    }
}

fn round_right_even(value: u64, shift: u32) -> u64 {
    let result = value >> shift;
    let remainder = value & ((1u64 << shift) - 1);
    let midpoint = 1u64 << (shift - 1);
    result + u64::from(remainder > midpoint || (remainder == midpoint && result & 1 != 0))
}

/// Math.f16round: the binary64 value of the nearest binary16, ties to even.
pub(in crate::js) fn round_to_half(value: f64) -> f64 {
    if value.is_nan() {
        f64::NAN
    } else {
        half_to_f64(f64_to_half(value))
    }
}

fn f64_to_half(value: f64) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 48) & 0x8000) as u16;
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    if exponent == 0x7ff {
        // NaN encoding is implementation-defined; choose a quiet payload.
        return sign | if fraction == 0 { 0x7c00 } else { 0x7e00 };
    }
    let unbiased = exponent - 1023;
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    if unbiased < -25 {
        return sign;
    }
    let significand = fraction | (1u64 << 52);
    if unbiased < -14 {
        // A subnormal half's least significant unit is 2^-24. Rounding may
        // carry into 0x0400, the smallest normal, without a separate branch.
        return sign | round_right_even(significand, (28 - unbiased) as u32) as u16;
    }
    let rounded = round_right_even(significand, 42);
    // 1024 <= rounded <= 2048. Addition propagates its carry into the exponent,
    // including the finite-to-infinity boundary at the midpoint 65520.
    sign | ((((unbiased + 14) as u16) << 10) + rounded as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_binary16_values_and_ieee_specials() {
        for (bits, expected) in [
            (0x0000, 0.0),
            (0x8000, -0.0),
            (0x0001, 2f64.powi(-24)),
            (0x03ff, 1023.0 * 2f64.powi(-24)),
            (0x0400, 2f64.powi(-14)),
            (0x3555, 0.333251953125),
            (0x3c00, 1.0),
            (0xbc00, -1.0),
            (0x3c01, 1.0009765625),
            (0x7bff, 65504.0),
            (0xfbff, -65504.0),
            (0x7c00, f64::INFINITY),
            (0xfc00, f64::NEG_INFINITY),
        ] {
            assert_eq!(
                half_to_f64(bits).to_bits(),
                expected.to_bits(),
                "{bits:04x}"
            );
            assert_eq!(f64_to_half(expected), bits);
        }
        for bits in [0x7c01, 0x7dff, 0x7e00, 0x7fff, 0xfc01, 0xfe00] {
            assert!(half_to_f64(bits).is_nan());
        }
        assert!(half_to_f64(f64_to_half(f64::NAN)).is_nan());
    }

    #[test]
    fn every_binary16_encoding_roundtrips_except_nan_payloads() {
        for bits in 0u16..=u16::MAX {
            let number = half_to_f64(bits);
            let actual = f64_to_half(number);
            if number.is_nan() {
                assert_eq!(actual & 0x7c00, 0x7c00);
                assert_ne!(actual & 0x03ff, 0);
            } else {
                assert_eq!(actual, bits, "{bits:04x}");
            }
        }
    }

    #[test]
    fn every_finite_binary16_midpoint_rounds_even_directly_from_binary64() {
        // Test the exact midpoint and adjacent binary64 values between every
        // finite positive pair, plus negative mirrors. These neighbors expose
        // the double-rounding bug caused by an intermediate binary32 value.
        for lower in 0u16..0x7bff {
            let upper = lower + 1;
            let midpoint = (half_to_f64(lower) + half_to_f64(upper)) * 0.5;
            let below = f64::from_bits(midpoint.to_bits() - 1);
            let above = f64::from_bits(midpoint.to_bits() + 1);
            let tie = if lower & 1 == 0 { lower } else { upper };
            for (value, expected) in [(below, lower), (midpoint, tie), (above, upper)] {
                assert_eq!(
                    f64_to_half(value),
                    expected,
                    "lower={lower:04x} value={value:?}"
                );
                assert_eq!(f64_to_half(-value), expected | 0x8000);
            }
        }
        let midpoint: f64 = 65_520.0;
        assert_eq!(f64_to_half(f64::from_bits(midpoint.to_bits() - 1)), 0x7bff);
        assert_eq!(f64_to_half(midpoint), 0x7c00);
        assert_eq!(f64_to_half(-midpoint), 0xfc00);
        assert_eq!(f64_to_half(f64::from_bits(midpoint.to_bits() + 1)), 0x7c00);
        assert_eq!(f64_to_half(f64::MIN_POSITIVE), 0);
        assert_eq!(f64_to_half(-f64::from_bits(1)), 0x8000);
        assert_eq!(f64_to_half(f64::MAX), 0x7c00);
    }

    #[test]
    fn codecs_use_explicit_endianness_and_unaligned_byte_slices() {
        use ViewElement::*;
        for (element, number, big_endian) in [
            (Int8, -42.0, vec![0xd6]),
            (Uint8, 214.0, vec![0xd6]),
            (Int16, -12345.0, vec![0xcf, 0xc7]),
            (Uint16, 53191.0, vec![0xcf, 0xc7]),
            (Int32, -2147483647.0, vec![0x80, 0, 0, 1]),
            (Uint32, 2147483649.0, vec![0x80, 0, 0, 1]),
            (Float16, -1.5, vec![0xbe, 0]),
            (Float32, -1.5, vec![0xbf, 0xc0, 0, 0]),
            (Float64, -1.5, vec![0xbf, 0xf8, 0, 0, 0, 0, 0, 0]),
        ] {
            for little in [false, true] {
                let mut expected = big_endian.clone();
                if little {
                    expected.reverse();
                }
                let (actual, width) = element.write(number, little);
                assert_eq!(&actual[..width], expected);
                let mut unaligned = vec![0xff];
                unaligned.extend_from_slice(&expected);
                assert_eq!(element.read(&unaligned[1..], little), number);
            }
        }
    }

    #[test]
    fn integer_stores_truncate_and_wrap_instead_of_saturating() {
        for (value, expected) in [
            (f64::NAN, 0),
            (f64::INFINITY, 0),
            (f64::NEG_INFINITY, 0),
            (-0.0, 0),
            (-0.999, 0),
            (1.999, 1),
            (-1.999, u32::MAX),
            (4_294_967_297.0, 1),
            (-4_294_967_297.0, u32::MAX),
            (4_294_967_295.0, u32::MAX),
            (f64::MAX, 0),
        ] {
            for element in ViewElement::ALL[..6].iter().copied() {
                let (bytes, width) = element.write(value, true);
                assert_eq!(&bytes[..width], &expected.to_le_bytes()[..width]);
            }
        }
    }
}
