//! Calendar fields for Date's native accessors. UTC arithmetic remains portable;
//! local fields use the same platform timezone rules as local construction.
use super::*;

pub(super) fn get(value: f64, field: &str) -> Result<f64, JsException> {
    if !value.is_finite() {
        return Ok(f64::NAN);
    }
    let utc = field.starts_with("getUTC");
    let wall = if utc { value } else { local_wall(value)? };
    if field == "getTimezoneOffset" {
        return Ok((value - wall) / 60_000.0);
    }
    let field = field
        .strip_prefix("getUTC")
        .or_else(|| field.strip_prefix("get"));
    let (year, month, day, hour, minute, second, millis) = components(wall);
    Ok(match field {
        Some("FullYear") => year as f64,
        Some("Year") => (year - 1900) as f64,
        Some("Month") => f64::from(month - 1),
        Some("Date") => f64::from(day),
        Some("Day") => ((wall / DAY).floor() + 4.0).rem_euclid(7.0),
        Some("Hours") => f64::from(hour),
        Some("Minutes") => f64::from(minute),
        Some("Seconds") => f64::from(second),
        Some("Milliseconds") => f64::from(millis),
        _ => return Err(JsException::type_error("unknown Date calendar field")),
    })
}

pub(super) fn set(value: f64, field: &str, args: &[f64]) -> Result<f64, JsException> {
    let first = args.first().copied().unwrap_or(f64::NAN);
    if field == "setTime" {
        return Ok(clip(first));
    }
    let utc = field.starts_with("setUTC");
    let field = field
        .strip_prefix("setUTC")
        .or_else(|| field.strip_prefix("set"));
    let wall = if value.is_nan() && matches!(field, Some("FullYear" | "Year")) {
        0.0
    } else if !value.is_finite() {
        return Ok(f64::NAN);
    } else if utc {
        value
    } else {
        local_wall(value)?
    };
    set_wall(wall, field, utc, args)
}

/// A setFullYear wall-time snapshot is captured before optional conversions.
pub(super) fn full_year_base(value: f64) -> Result<f64, JsException> {
    if value.is_nan() {
        Ok(0.0)
    } else {
        local_wall(value)
    }
}
pub(super) fn set_full_year_prepared(wall: f64, args: &[f64]) -> Result<f64, JsException> {
    set_wall(wall, Some("FullYear"), false, args)
}
fn set_wall(wall: f64, field: Option<&str>, utc: bool, args: &[f64]) -> Result<f64, JsException> {
    let first = args.first().copied().unwrap_or(f64::NAN);
    let (year, month, day, hour, minute, second, millis) = components(wall);
    let mut parts = [
        year as f64,
        f64::from(month - 1),
        f64::from(day),
        f64::from(hour),
        f64::from(minute),
        f64::from(second),
        f64::from(millis),
    ];
    let start = match field {
        Some("FullYear" | "Year") => 0,
        Some("Month") => 1,
        Some("Date") => 2,
        Some("Hours") => 3,
        Some("Minutes") => 4,
        Some("Seconds") => 5,
        Some("Milliseconds") => 6,
        _ => return Err(JsException::type_error("unknown Date calendar field")),
    };
    let count = match field {
        Some("FullYear") => 3,
        Some("Month") => 2,
        Some("Date" | "Year") => 1,
        _ => 7 - start,
    };
    parts[start] = first;
    for (target, argument) in parts[start..start + count].iter_mut().zip(args) {
        *target = *argument;
    }
    if field == Some("Year") && (0.0..=99.0).contains(&first.trunc()) {
        parts[0] = first.trunc() + 1900.0;
    }
    if parts.iter().any(|part| !part.is_finite()) {
        return Ok(f64::NAN);
    }
    let [year, month, day, hour, minute, second, millis] = parts.map(f64::trunc);
    let normalized_year = year + (month / 12.0).floor();
    if normalized_year.abs() > 1_000_000.0 {
        return Ok(f64::NAN);
    }
    let month = month.rem_euclid(12.0) as u32 + 1;
    let wall = (days_from_civil(normalized_year as i64, month, 1) as f64 + day - 1.0) * DAY
        + hour * 3_600_000.0
        + minute * 60_000.0
        + second * 1000.0
        + millis;
    if !wall.is_finite() || wall.abs() > 8_640_000_086_400_000.0 {
        return Ok(f64::NAN);
    }
    Ok(clip(if utc { wall } else { local_from_wall(wall)? }))
}

#[cfg(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios", target_os = "linux")
))]
pub(super) fn local_wall(value: f64) -> Result<f64, JsException> {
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
        fn localtime_r(seconds: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let seconds = (value / 1000.0).floor() as i64;
    let mut result = Tm {
        second: 0,
        minute: 0,
        hour: 0,
        day: 0,
        month: 0,
        year: 0,
        weekday: 0,
        yearday: 0,
        isdst: 0,
        offset: 0,
        zone: std::ptr::null(),
    };
    // SAFETY: The supported 64-bit Apple/glibc targets use this POSIX tm layout
    // and i64 time_t. Both pointers stay valid and localtime_r retains neither.
    if unsafe { localtime_r(&seconds, &mut result) }.is_null() {
        return Err(JsException::type_error(
            "platform local calendar conversion failed",
        ));
    }
    Ok(value + result.offset as f64 * 1000.0)
}

#[cfg(not(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios", target_os = "linux")
)))]
pub(super) fn local_wall(_value: f64) -> Result<f64, JsException> {
    Err(JsException::type_error(
        "local calendar conversion is unavailable on this target",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_fields_cover_negative_epochs_leap_days_and_invalid_dates() {
        assert_eq!(get(-1.0, "getUTCFullYear").unwrap(), 1969.0);
        assert_eq!(get(-1.0, "getUTCMonth").unwrap(), 11.0);
        assert_eq!(get(-1.0, "getUTCMilliseconds").unwrap(), 999.0);
        assert_eq!(get(0.0, "getUTCDay").unwrap(), 4.0);
        assert_eq!(
            get(parse("2000-02-29").unwrap(), "getUTCDate").unwrap(),
            29.0
        );
        assert!(get(f64::NAN, "getUTCFullYear").unwrap().is_nan());
    }

    #[test]
    fn setters_normalize_and_preserve_years_below_one_hundred() {
        assert_eq!(
            iso(set(0.0, "setUTCFullYear", &[1.0]).unwrap()).unwrap(),
            "0001-01-01T00:00:00.000Z"
        );
        assert_eq!(set(0.0, "setUTCSeconds", &[-1.0]).unwrap(), -1000.0);
        assert_eq!(
            set(f64::NAN, "setUTCFullYear", &[2000.0]).unwrap(),
            parse("2000-01-01").unwrap()
        );
        assert!(set(f64::NAN, "setUTCMonth", &[0.0]).unwrap().is_nan());
        assert!(set(0.0, "setUTCMonth", &[]).unwrap().is_nan());
    }
}
