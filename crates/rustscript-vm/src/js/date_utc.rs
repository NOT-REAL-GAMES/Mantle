//! UTC formatting shared by toUTCString and its toGMTString alias.
//! ES5 leaves presentation implementation-defined; use the interoperable English
//! GMT form specified by current ECMA-262, including signed proleptic years.
use super::{DAY, clip, components, days_from_civil};
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(super) fn format(value: f64) -> String {
    if !value.is_finite() {
        return "Invalid Date".into();
    }
    let (year, month, day, hour, minute, second, _) = components(value);
    let weekday = ((value / DAY).floor() as i64 + 4).rem_euclid(7) as usize;
    let year = if year < 0 {
        format!("-{:04}", year.unsigned_abs())
    } else {
        format!("{year:04}")
    };
    format!(
        "{}, {day:02} {} {year} {hour:02}:{minute:02}:{second:02} GMT",
        DAYS[weekday],
        MONTHS[month as usize - 1]
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::js) enum LocalPart {
    Date,
    Time,
    Both,
}

fn signed_year(year: i64) -> String {
    if year < 0 {
        format!("-{:04}", year.unsigned_abs())
    } else {
        format!("{year:04}")
    }
}

/// DateString, TimeString and TimeZoneString of ECMA-262 for a time value
/// whose local wall-clock time value is `wall`. The optional zone name is
/// implementation-defined and left empty.
pub(super) fn local(value: f64, wall: f64, part: LocalPart) -> String {
    if !value.is_finite() || !wall.is_finite() {
        return "Invalid Date".into();
    }
    let (year, month, day, hour, minute, second, _) = components(wall);
    let weekday = ((wall / DAY).floor() as i64 + 4).rem_euclid(7) as usize;
    let date = format!(
        "{} {} {day:02} {}",
        DAYS[weekday],
        MONTHS[month as usize - 1],
        signed_year(year)
    );
    let offset = ((wall - value) / 60_000.0).trunc() as i64;
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs();
    let time = format!(
        "{hour:02}:{minute:02}:{second:02} GMT{sign}{:02}{:02}",
        offset / 60,
        offset % 60
    );
    match part {
        LocalPart::Date => date,
        LocalPart::Time => time,
        LocalPart::Both => format!("{date} {time}"),
    }
}

// Accept exactly the Date.prototype.toString form produced above, so that
// Date.parse round-trips it as the specification requires.
pub(super) fn parse_local(text: &str) -> Option<f64> {
    if text.len() > 48 || !text.is_ascii() {
        return None;
    }
    let mut parts = text.split(' ');
    let fields = [
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    let weekday = DAYS.iter().position(|name| *name == fields[0])?;
    let month = MONTHS.iter().position(|name| *name == fields[1])? as u32 + 1;
    let pair = |text: &[u8]| {
        (text.len() == 2 && text.iter().all(u8::is_ascii_digit))
            .then(|| i64::from(text[0] - b'0') * 10 + i64::from(text[1] - b'0'))
    };
    let day = pair(fields[2].as_bytes())?;
    let year = fields[3].parse::<i64>().ok()?;
    if fields[3].starts_with('+') || signed_year(year) != fields[3] || year.abs() > 1_000_000 {
        return None;
    }
    let time = fields[4].as_bytes();
    if time.len() != 8 || time[2] != b':' || time[5] != b':' {
        return None;
    }
    let hour = pair(&time[0..2])?;
    let minute = pair(&time[3..5])?;
    let second = pair(&time[6..8])?;
    let zone = fields[5].as_bytes();
    if zone.len() != 8 || &zone[..3] != b"GMT" || !matches!(zone[3], b'+' | b'-') {
        return None;
    }
    let offset = pair(&zone[4..6])? * 60 + pair(&zone[6..8])?;
    let offset = if zone[3] == b'-' { -offset } else { offset };
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day as u32);
    if (days + 4).rem_euclid(7) as usize != weekday || civil_day(days) != day as u32 {
        return None;
    }
    let wall = days as f64 * DAY + (hour * 3600 + minute * 60 + second) as f64 * 1000.0;
    let value = clip(wall - offset as f64 * 60_000.0);
    value.is_finite().then_some(value)
}

fn civil_day(days: i64) -> u32 {
    super::civil_from_days(days).2
}

// Accept exactly our canonical output, preserving the engine's existing ISO
// parser for everything else. This preserves the Date.parse own-output
// roundtrip without guessing locale-dependent date syntax.
pub(super) fn parse(text: &str) -> Option<f64> {
    if text.len() > 40 || !text.is_ascii() {
        return None;
    }
    let mut parts = text.split(' ');
    let fields = [
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    ];
    if parts.next().is_some() || fields[5] != "GMT" {
        return None;
    }
    if fields[0].len() != 4 || !fields[0].ends_with(',') {
        return None;
    }
    let weekday = DAYS.iter().position(|name| *name == &fields[0][..3])?;
    let month = MONTHS.iter().position(|name| *name == fields[2])? as u32 + 1;
    if fields[1].len() != 2 || !fields[1].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day = fields[1].parse::<u32>().ok()?;
    let year = fields[3].parse::<i64>().ok()?;
    if year.unsigned_abs() > 1_000_000 {
        return None;
    }
    let time = fields[4].as_bytes();
    if time.len() != 8 || time[2] != b':' || time[5] != b':' {
        return None;
    }
    let pair = |a: u8, b: u8| {
        (a.is_ascii_digit() && b.is_ascii_digit())
            .then(|| i64::from(a - b'0') * 10 + i64::from(b - b'0'))
    };
    let hour = pair(time[0], time[1])?;
    let minute = pair(time[3], time[4])?;
    let second = pair(time[6], time[7])?;
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if (days + 4).rem_euclid(7) as usize != weekday {
        return None;
    }
    let value = clip(days as f64 * DAY + (hour * 3600 + minute * 60 + second) as f64 * 1000.0);
    (format(value) == text).then_some(value)
}
