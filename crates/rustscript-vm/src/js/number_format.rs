//! ES2025 Number.prototype.toFixed/toExponential/toPrecision and non-decimal
//! toString, plus the Number operations Math shares with the `**` operator.
//!
//! Rounding works on the exact decimal expansion of the binary64 value, so a
//! tie exists only when the value itself is exactly halfway. The specification
//! then selects the larger `n`, which is round-half-up on the magnitude.
//! https://262.ecma-international.org/16.0/#sec-number.prototype.tofixed

/// A finite binary64 has at most 767 significant decimal digits.
const EXACT_DIGITS: usize = 770;

/// Exact significant digits of a positive finite value, without trailing
/// zeros, and the decimal exponent of the first digit.
fn exact_digits(value: f64) -> (Vec<u8>, i32) {
    let text = format!("{value:.EXACT_DIGITS$e}");
    let (mantissa, exponent) = text.split_once('e').expect("exponent form");
    let mut digits: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|digit| digit - b'0')
        .collect();
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    (digits, exponent.parse().expect("decimal exponent"))
}

/// Shortest digits that round-trip, as Number::toString uses for radix 10.
fn shortest_digits(value: f64) -> (Vec<u8>, i32) {
    let text = format!("{value:e}");
    let (mantissa, exponent) = text.split_once('e').expect("exponent form");
    let digits = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|digit| digit - b'0')
        .collect();
    (digits, exponent.parse().expect("decimal exponent"))
}

/// Rounds half-up to exactly `keep` significant digits; a carry out of the
/// first digit raises the exponent.
fn round_digits(mut digits: Vec<u8>, mut exponent: i32, keep: usize) -> (Vec<u8>, i32) {
    if digits.len() <= keep {
        digits.resize(keep, 0);
        return (digits, exponent);
    }
    let up = digits[keep] >= 5;
    digits.truncate(keep);
    if up {
        let mut index = keep;
        loop {
            if index == 0 {
                digits.insert(0, 1);
                digits.truncate(keep);
                exponent += 1;
                break;
            }
            index -= 1;
            if digits[index] == 9 {
                digits[index] = 0;
            } else {
                digits[index] += 1;
                break;
            }
        }
    }
    (digits, exponent)
}

fn ascii(digits: &[u8]) -> String {
    digits
        .iter()
        .map(|digit| char::from(b'0' + digit))
        .collect()
}

fn exponential(digits: &[u8], exponent: i32, sign: &str) -> String {
    let mut text = format!("{sign}{}", ascii(&digits[..1]));
    if digits.len() > 1 {
        text.push('.');
        text.push_str(&ascii(&digits[1..]));
    }
    text.push('e');
    text.push(if exponent < 0 { '-' } else { '+' });
    text.push_str(&exponent.unsigned_abs().to_string());
    text
}

/// `fraction` is already validated to 0..=100 and `value` is finite with a
/// magnitude below 1e21.
pub(super) fn to_fixed(value: f64, fraction: usize) -> String {
    let sign = if value < 0.0 { "-" } else { "" };
    let value = value.abs();
    // n is the integer nearest value * 10^fraction, larger on a tie.
    let mut n = if value == 0.0 {
        vec![0]
    } else {
        let (digits, exponent) = exact_digits(value);
        let keep = i64::from(exponent) + fraction as i64 + 1;
        if keep < 0 {
            vec![0]
        } else if keep == 0 {
            vec![u8::from(digits[0] >= 5)]
        } else {
            let (rounded, raised) = round_digits(digits, exponent, keep as usize);
            if raised > exponent {
                let mut carried = rounded;
                carried.push(0);
                carried
            } else {
                rounded
            }
        }
    };
    if n.len() <= fraction {
        let mut padded = vec![0; fraction + 1 - n.len()];
        padded.append(&mut n);
        n = padded;
    }
    let split = n.len() - fraction;
    let mut text = format!("{sign}{}", ascii(&n[..split]));
    if fraction > 0 {
        text.push('.');
        text.push_str(&ascii(&n[split..]));
    }
    text
}

/// `fraction` of None requests as many digits as uniquely identify the value.
pub(super) fn to_exponential(value: f64, fraction: Option<usize>) -> String {
    let sign = if value < 0.0 { "-" } else { "" };
    let value = value.abs();
    let (digits, exponent) = match fraction {
        _ if value == 0.0 => (vec![0; fraction.unwrap_or(0) + 1], 0),
        None => shortest_digits(value),
        Some(fraction) => {
            let (digits, exponent) = exact_digits(value);
            round_digits(digits, exponent, fraction + 1)
        }
    };
    exponential(&digits, exponent, sign)
}

/// `precision` is already validated to 1..=100 and `value` is finite.
pub(super) fn to_precision(value: f64, precision: usize) -> String {
    let sign = if value < 0.0 { "-" } else { "" };
    let value = value.abs();
    let (digits, exponent) = if value == 0.0 {
        (vec![0; precision], 0)
    } else {
        let (digits, exponent) = exact_digits(value);
        round_digits(digits, exponent, precision)
    };
    if exponent < -6 || exponent >= precision as i32 {
        return exponential(&digits, exponent, sign);
    }
    if exponent == precision as i32 - 1 {
        return format!("{sign}{}", ascii(&digits));
    }
    if exponent >= 0 {
        let split = exponent as usize + 1;
        return format!(
            "{sign}{}.{}",
            ascii(&digits[..split]),
            ascii(&digits[split..])
        );
    }
    format!(
        "{sign}0.{}{}",
        "0".repeat((-(exponent + 1)) as usize),
        ascii(&digits)
    )
}

fn radix_digit(digit: u32) -> u8 {
    char::from_digit(digit, 36).expect("radix digit") as u8
}

/// Number::toString for a finite value and a radix in 2..=36 other than 10.
/// The specification leaves the precise digits to the implementation. The
/// integer part here is exact, and the fraction has the fewest digits that
/// still identify the value, the rule the major engines share for fractions.
pub(super) fn to_radix_string(value: f64, radix: u32) -> String {
    let negative = value < 0.0;
    let value = value.abs();
    let base = f64::from(radix);
    let mut integer = value.floor();
    let mut fraction = value - integer;
    let mut fraction_digits: Vec<u8> = Vec::new();
    // Half the distance to the next representable value.
    let next = f64::from_bits(value.to_bits() + 1);
    let mut delta = (0.5 * (next - value)).max(f64::from_bits(1));
    if fraction >= delta {
        loop {
            fraction *= base;
            delta *= base;
            let digit = fraction as u32;
            fraction_digits.push(radix_digit(digit));
            fraction -= f64::from(digit);
            if (fraction > 0.5 || (fraction == 0.5 && digit & 1 == 1)) && fraction + delta > 1.0 {
                // Round up, carrying into the integer part when every
                // emitted digit was the largest one.
                loop {
                    let Some(last) = fraction_digits.pop() else {
                        integer += 1.0;
                        break;
                    };
                    let digit = char::from(last).to_digit(36).expect("radix digit");
                    if digit + 1 < radix {
                        fraction_digits.push(radix_digit(digit + 1));
                        break;
                    }
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }
    // The integer part is exact. At or above 2^53 it is a multiple of a power
    // of two, so repeated division runs over base 2^32 limbs.
    let bits = integer.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1075;
    let mantissa = if integer == 0.0 {
        0
    } else {
        (bits & ((1u64 << 52) - 1)) | (1u64 << 52)
    };
    let mut limbs: Vec<u32> = if exponent <= 0 {
        let whole = mantissa >> (-exponent).min(63);
        vec![whole as u32, (whole >> 32) as u32]
    } else {
        let shift = exponent as usize;
        let mut limbs = vec![0u32; shift / 32 + 3];
        let shifted = u128::from(mantissa) << (shift % 32);
        for (index, limb) in limbs.iter_mut().skip(shift / 32).take(3).enumerate() {
            *limb = (shifted >> (32 * index)) as u32;
        }
        limbs
    };
    let mut integer_digits = Vec::new();
    loop {
        while limbs.len() > 1 && limbs.last() == Some(&0) {
            limbs.pop();
        }
        if limbs == [0] {
            break;
        }
        let mut remainder = 0u64;
        for limb in limbs.iter_mut().rev() {
            let current = (remainder << 32) | u64::from(*limb);
            *limb = (current / u64::from(radix)) as u32;
            remainder = current % u64::from(radix);
        }
        integer_digits.push(radix_digit(remainder as u32));
    }
    if integer_digits.is_empty() {
        integer_digits.push(b'0');
    }
    if negative {
        integer_digits.push(b'-');
    }
    integer_digits.reverse();
    if !fraction_digits.is_empty() {
        integer_digits.push(b'.');
        integer_digits.append(&mut fraction_digits);
    }
    String::from_utf8(integer_digits).expect("ASCII digits")
}

/// Number::exponentiate. Unlike IEEE 754 pow, a NaN exponent always yields
/// NaN, and so does a base of magnitude one with an infinite exponent.
pub(super) fn exponentiate(base: f64, exponent: f64) -> f64 {
    if exponent.is_nan() || (base.abs() == 1.0 && exponent.is_infinite()) {
        f64::NAN
    } else {
        base.powf(exponent)
    }
}

/// Math.round: the integer nearest to the value, rounding ties toward
/// positive infinity and keeping the sign of zero results.
pub(super) fn round_half_up(value: f64) -> f64 {
    if !value.is_finite() || value == value.trunc() {
        value
    } else if value > 0.0 && value < 0.5 {
        0.0
    } else if (-0.5..0.0).contains(&value) {
        -0.0
    } else {
        // A non-integer has magnitude below 2^52, so the difference is exact.
        let floor = value.floor();
        if value - floor >= 0.5 {
            floor + 1.0
        } else {
            floor
        }
    }
}

/// Math.hypot over already converted arguments: an infinity wins over NaN.
pub(super) fn hypot(values: &[f64]) -> f64 {
    if values.iter().any(|value| value.is_infinite()) {
        return f64::INFINITY;
    }
    if values.iter().any(|value| value.is_nan()) {
        return f64::NAN;
    }
    let largest = values.iter().fold(0.0f64, |a, b| a.max(b.abs()));
    if largest == 0.0 {
        return 0.0;
    }
    // Scale only when squaring could overflow or underflow.
    if (1e-150..1e150).contains(&largest) {
        return values.iter().map(|value| value * value).sum::<f64>().sqrt();
    }
    let sum: f64 = values
        .iter()
        .map(|value| (value / largest) * (value / largest))
        .sum();
    largest * sum.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_rounds_exact_ties_up_and_keeps_inexact_values_below() {
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(-2.5, 0), "-3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(1.45, 1), "1.4");
        assert_eq!(to_fixed(0.000001, 7), "0.0000010");
        assert_eq!(to_fixed(0.0, 2), "0.00");
        assert_eq!(to_fixed(-0.0000001, 2), "-0.00");
        assert_eq!(to_fixed(999.995, 2), "1000.00");
        assert_eq!(to_fixed(123.456, 0), "123");
        assert_eq!(to_fixed(1e20, 2), "100000000000000000000.00");
        assert_eq!(to_fixed(0.04, 1), "0.0");
        assert_eq!(to_fixed(0.05, 0), "0");
    }
    #[test]
    fn exponential_and_precision_follow_the_specified_notation() {
        assert_eq!(to_exponential(123456.0, Some(2)), "1.23e+5");
        assert_eq!(to_exponential(123456.0, None), "1.23456e+5");
        assert_eq!(to_exponential(0.00015, Some(0)), "1e-4");
        assert_eq!(to_exponential(25.0, Some(0)), "3e+1");
        assert_eq!(to_exponential(-9.99, Some(1)), "-1.0e+1");
        assert_eq!(to_exponential(0.0, Some(2)), "0.00e+0");
        assert_eq!(to_exponential(0.0, None), "0e+0");
        assert_eq!(to_precision(123.456, 4), "123.5");
        assert_eq!(to_precision(0.000123, 2), "0.00012");
        assert_eq!(to_precision(0.0000001234, 2), "1.2e-7");
        assert_eq!(to_precision(123456.0, 2), "1.2e+5");
        assert_eq!(to_precision(99.99, 3), "100");
        assert_eq!(to_precision(0.0, 3), "0.00");
        assert_eq!(to_precision(-1.5, 1), "-2");
        assert_eq!(to_precision(1e21, 3), "1.00e+21");
    }
    #[test]
    fn radix_strings_are_exact_for_integers_and_shortest_for_fractions() {
        assert_eq!(to_radix_string(255.0, 16), "ff");
        assert_eq!(to_radix_string(-255.0, 2), "-11111111");
        assert_eq!(to_radix_string(0.5, 2), "0.1");
        assert_eq!(
            to_radix_string(0.1, 3),
            "0.0022002200220022002200220022002201"
        );
        assert_eq!(to_radix_string(-0.75, 4), "-0.3");
        assert_eq!(to_radix_string(2f64.powi(70), 16), "400000000000000000");
        assert_eq!(to_radix_string(1e21, 36), "5v1j4f4ds79m9s");
        assert_eq!(to_radix_string(123.456, 36), "3f.gez4w97ry");
        assert_eq!(to_radix_string(0.000001, 36), "0.0001ogs5wo29m8");
        assert_eq!(to_radix_string(255.255, 16), "ff.4147ae147ae");
        assert_eq!(to_radix_string(1.0 / 3.0, 7), "0.2222222222222222222");
        assert_eq!(to_radix_string(1e-7, 2).len(), 75);
        assert_eq!(to_radix_string(35.0, 36), "z");
        assert_eq!(to_radix_string(288230376151711936.0, 36), "26u152ugy75s");
        assert_eq!(to_radix_string(f64::MAX, 2).len(), 1024);
        assert_eq!(to_radix_string(0.0, 7), "0");
    }
    #[test]
    fn shared_number_operations_keep_specified_edge_results() {
        assert!(exponentiate(1.0, f64::NAN).is_nan());
        assert!(exponentiate(-1.0, f64::INFINITY).is_nan());
        assert_eq!(exponentiate(2.0, 10.0), 1024.0);
        assert!(round_half_up(-0.0).is_sign_negative());
        assert!(round_half_up(-0.5).is_sign_negative());
        assert_eq!(round_half_up(0.49999999999999994), 0.0);
        assert_eq!(round_half_up(2.5), 3.0);
        assert_eq!(round_half_up(-2.5), -2.0);
        assert_eq!(hypot(&[3.0, 4.0]), 5.0);
        assert_eq!(hypot(&[f64::NAN, f64::INFINITY]), f64::INFINITY);
        assert_eq!(hypot(&[1e200, 1e200]), 1.414213562373095e200);
        assert_eq!(hypot(&[]), 0.0);
    }
}
