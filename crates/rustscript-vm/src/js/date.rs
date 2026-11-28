//! Date arithmetic uses proleptic Gregorian civil dates. Local construction
//! delegates timezone/DST interpretation to the operating system, not UTC.
use super::JsException;
#[path = "date_accessors.rs"]
mod accessors;
#[path = "date_utc.rs"]
mod utc_format;

pub(super) use utc_format::LocalPart;

pub(super) fn utc(value: f64) -> String {
    utc_format::format(value)
}

/// Local-time presentation used by toString, toDateString and toTimeString.
pub(super) fn local(value: f64, part: LocalPart) -> Result<String, JsException> {
    if !value.is_finite() {
        return Ok("Invalid Date".into());
    }
    Ok(utc_format::local(
        value,
        accessors::local_wall(value)?,
        part,
    ))
}

pub(super) fn get(value: f64, field: &str) -> Result<f64, JsException> {
    accessors::get(value, field)
}
pub(super) fn set(value: f64, field: &str, args: &[f64]) -> Result<f64, JsException> {
    accessors::set(value, field, args)
}
pub(super) fn full_year_base(value: f64) -> Result<f64, JsException> {
    accessors::full_year_base(value)
}
pub(super) fn set_full_year_prepared(wall: f64, args: &[f64]) -> Result<f64, JsException> {
    accessors::set_full_year_prepared(wall, args)
}
const DAY: f64 = 86_400_000.0;
pub(super) fn clip(value: f64) -> f64 {
    if !value.is_finite() || value.abs() > 8_640_000_000_000_000.0 {
        f64::NAN
    } else {
        let result = value.trunc();
        if result == 0.0 { 0.0 } else { result }
    }
}
pub(super) fn construct(parts: &[f64], local: bool) -> Result<f64, JsException> {
    if parts.is_empty() || parts.iter().any(|p| !p.is_finite()) {
        return Ok(f64::NAN);
    }
    let mut year = parts.first().copied().unwrap_or(f64::NAN).trunc();
    if (0.0..=99.0).contains(&year) {
        year += 1900.0
    }
    let month = parts.get(1).copied().unwrap_or(0.0).trunc();
    let day = parts.get(2).copied().unwrap_or(1.0).trunc();
    let hour = parts.get(3).copied().unwrap_or(0.0).trunc();
    let minute = parts.get(4).copied().unwrap_or(0.0).trunc();
    let second = parts.get(5).copied().unwrap_or(0.0).trunc();
    let millis = parts.get(6).copied().unwrap_or(0.0).trunc();
    let normalized_year = year + (month / 12.0).floor();
    if normalized_year.abs() > 1_000_000.0 {
        return Ok(f64::NAN);
    }
    let month = month.rem_euclid(12.0) as u32 + 1;
    let value = (days_from_civil(normalized_year as i64, month, 1) as f64 + day - 1.0) * DAY
        + hour * 3_600_000.0
        + minute * 60_000.0
        + second * 1000.0
        + millis;
    if !value.is_finite() || value.abs() > 8_640_000_086_400_000.0 {
        return Ok(f64::NAN);
    }
    if local {
        local_from_wall(value).map(clip)
    } else {
        Ok(clip(value))
    }
}
pub(super) fn parse(text: &str) -> Result<f64, JsException> {
    if let Some(value) = utc_format::parse(text).or_else(|| utc_format::parse_local(text)) {
        return Ok(value);
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    let sign = if bytes.first() == Some(&b'+') {
        i = 1;
        1
    } else if bytes.first() == Some(&b'-') {
        i = 1;
        -1
    } else {
        1
    };
    let count = if i == 1 { 6 } else { 4 };
    let Some(mut year) = digits(bytes, &mut i, count) else {
        return Ok(f64::NAN);
    };
    if sign < 0 && year == 0 {
        return Ok(f64::NAN);
    }
    year *= sign;
    let mut month = 1;
    let mut day = 1;
    let mut hour = 0;
    let mut minute = 0;
    let mut second = 0;
    let mut millis = 0;
    let mut time = false;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
        let Some(value) = digits(bytes, &mut i, 2) else {
            return Ok(f64::NAN);
        };
        month = value;
        if bytes.get(i) == Some(&b'-') {
            i += 1;
            let Some(value) = digits(bytes, &mut i, 2) else {
                return Ok(f64::NAN);
            };
            day = value;
        }
    }
    if bytes.get(i) == Some(&b'T') {
        time = true;
        i += 1;
        let Some(value) = digits(bytes, &mut i, 2) else {
            return Ok(f64::NAN);
        };
        hour = value;
        if bytes.get(i) != Some(&b':') {
            return Ok(f64::NAN);
        }
        i += 1;
        let Some(value) = digits(bytes, &mut i, 2) else {
            return Ok(f64::NAN);
        };
        minute = value;
        if bytes.get(i) == Some(&b':') {
            i += 1;
            let Some(value) = digits(bytes, &mut i, 2) else {
                return Ok(f64::NAN);
            };
            second = value;
            if bytes.get(i) == Some(&b'.') {
                i += 1;
                let start = i;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    if i - start < 3 {
                        millis = millis * 10 + i64::from(bytes[i] - b'0')
                    }
                    i += 1
                }
                if i == start {
                    return Ok(f64::NAN);
                }
                for _ in i - start..3 {
                    millis *= 10
                }
            }
        }
    }
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=24).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
        || hour == 24 && (minute != 0 || second != 0 || millis != 0)
    {
        return Ok(f64::NAN);
    }
    let wall = days_from_civil(year, month as u32, day as u32) as f64 * DAY
        + (hour * 3_600_000 + minute * 60_000 + second * 1000 + millis) as f64;
    let value = match bytes.get(i) {
        Some(b'Z') => {
            i += 1;
            wall
        }
        Some(b'+') | Some(b'-') if time => {
            let sign = if bytes[i] == b'+' { 1 } else { -1 };
            i += 1;
            let Some(hours) = digits(bytes, &mut i, 2) else {
                return Ok(f64::NAN);
            };
            if bytes.get(i) != Some(&b':') {
                return Ok(f64::NAN);
            }
            i += 1;
            let Some(minutes) = digits(bytes, &mut i, 2) else {
                return Ok(f64::NAN);
            };
            if hours > 23 || minutes > 59 {
                return Ok(f64::NAN);
            }
            wall - (sign * (hours * 60 + minutes) * 60_000) as f64
        }
        None if time => local_from_wall(wall)?,
        None => wall,
        _ => return Ok(f64::NAN),
    };
    if i != bytes.len() {
        return Ok(f64::NAN);
    }
    Ok(clip(value))
}
pub(super) fn iso(value: f64) -> Result<String, JsException> {
    if !value.is_finite() {
        return Err(JsException::new("RangeError", "invalid time value"));
    }
    let (year, month, day, hour, minute, second, millis) = components(value);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!(
            "{}{value:06}",
            if year < 0 { "-" } else { "+" },
            value = year.abs()
        )
    };
    Ok(format!(
        "{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}
fn digits(bytes: &[u8], index: &mut usize, count: usize) -> Option<i64> {
    let mut value = 0;
    for _ in 0..count {
        let digit = *bytes.get(*index)?;
        if !digit.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(digit - b'0');
        *index += 1
    }
    Some(value)
}
fn components(value: f64) -> (i64, u32, u32, i32, i32, i32, i32) {
    let days = (value / DAY).floor() as i64;
    let remainder = (value - days as f64 * DAY) as i64;
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        (remainder / 3_600_000) as i32,
        (remainder / 60_000 % 60) as i32,
        (remainder / 1000 % 60) as i32,
        (remainder % 1000) as i32,
    )
}
// March-based eras keep the leap-year arithmetic valid for negative years.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let month = i64::from(month);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}
#[cfg(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios", target_os = "linux")
))]
fn local_from_wall(value: f64) -> Result<f64, JsException> {
    use std::ffi::{c_char, c_int, c_long};
    #[repr(C)]
    struct Tm {
        second: c_int,
        minute: c_int,
        hour: c_int,
        day: c_int,
        month: c_int,
        year: c_int,
        weekday: c_int,
        yearday: c_int,
        isdst: c_int,
        offset: c_long,
        zone: *const c_char,
    }
    unsafe extern "C" {
        fn mktime(time: *mut Tm) -> i64;
    }
    let (year, month, day, hour, minute, second, millis) = components(value);
    let Ok(year) = i32::try_from(year - 1900) else {
        return Ok(f64::NAN);
    };
    let mut time = Tm {
        second,
        minute,
        hour,
        day: day as i32,
        month: month as i32 - 1,
        year,
        weekday: 0,
        yearday: 0,
        isdst: -1,
        offset: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: Tm is the documented 64-bit Apple/glibc POSIX tm layout, the
    // pointer references writable initialized storage for the entire call,
    // and mktime retains no pointer. The supported platforms use i64 time_t.
    let seconds = unsafe { mktime(&mut time) };
    let result = seconds as f64 * 1000.0 + f64::from(millis);
    // -1 is both mktime's failure sentinel and a valid instant. Darwin rejects
    // some ancient civil years which localtime_r can still represent. Verify
    // the inverse before accepting the sentinel as a real 1969 timestamp.
    if seconds != -1 || accessors::local_wall(result)? == value {
        return Ok(result);
    }
    let mut candidate = value;
    for _ in 0..3 {
        candidate += value - accessors::local_wall(candidate)?;
        if accessors::local_wall(candidate)? == value {
            return Ok(candidate);
        }
    }
    Err(JsException::type_error(
        "platform cannot resolve this local calendar time",
    ))
}
#[cfg(not(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios", target_os = "linux")
)))]
fn local_from_wall(_value: f64) -> Result<f64, JsException> {
    Err(JsException::type_error(
        "local calendar conversion is unavailable on this target",
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_clip_normalizes_zero_after_truncation() {
        for value in [-0.0, -0.5, 0.0, 0.5] {
            assert_eq!(clip(value).to_bits(), 0.0f64.to_bits());
        }
    }
    #[cfg(all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios", target_os = "linux")
    ))]
    #[test]
    fn ancient_local_times_do_not_alias_mktime_failure_to_1969() {
        for wall in [-62_135_596_800_000.0, -62_167_219_200_000.0, -1000.0, -1.0] {
            let instant = local_from_wall(wall).unwrap();
            assert_eq!(accessors::local_wall(instant).unwrap(), wall);
        }
    }
    #[test]
    fn iso_round_trips_boundaries() {
        for timestamp in [
            -8_640_000_000_000_000.0,
            -62167219200000.0,
            -1.0,
            0.0,
            1.0,
            1_365_746_797_307.0,
            8_640_000_000_000_000.0,
        ] {
            let text = iso(timestamp).unwrap();
            assert_eq!(parse(&text).unwrap(), timestamp, "{text}");
        }
    }
    #[test]
    fn normalizes_calendar_components() {
        assert_eq!(
            construct(&[2010.0, 0.0, 1.0], false).unwrap(),
            1_262_304_000_000.0
        );
        assert_eq!(
            construct(&[2000.0, 1.0, 30.0], false).unwrap(),
            construct(&[2000.0, 2.0, 1.0], false).unwrap()
        );
        assert_eq!(
            construct(&[99.0, 0.0, 1.0], false).unwrap(),
            construct(&[1999.0, 0.0, 1.0], false).unwrap()
        );
    }
    #[test]
    fn explicit_offset_is_applied() {
        assert_eq!(parse("1970-01-01T02:30:00+02:30").unwrap(), 0.0);
        assert!(parse("1970-01-01T25:00:00Z").unwrap().is_nan());
    }
}
