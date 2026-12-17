//! Dynamic source text that contains unpaired surrogates.
//!
//! `eval` receives UTF-16 code units, and an unpaired surrogate is legal
//! inside a string, a template, a regular expression or a comment. The parser
//! takes UTF-8, which cannot spell one. Each unpaired surrogate is therefore
//! carried through the frontend as one private-use code point and turned back
//! into its code unit wherever source characters become a JavaScript value.
//! Outside those places the placeholder is no identifier, white space or
//! punctuator, so the parser rejects it exactly as it would the surrogate.
//!
//! The encoding is only used when it is reversible. Source that already
//! contains one of the placeholder code points, or an escape sequence that
//! could spell one, is not converted and stays an explicit limitation.
use std::cell::Cell;

/// U+FD800 to U+FDFFF stand for the code units 0xD800 to 0xDFFF.
const BASE: u32 = 0xF_0000;

thread_local! {
    /// True while the source being compiled on this thread uses placeholders.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

struct Restore(bool);
impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.set(self.0));
    }
}
fn enter(value: bool) -> Restore {
    Restore(ACTIVE.with(|active| active.replace(value)))
}

fn placeholder(unit: u16) -> char {
    char::from_u32(BASE + u32::from(unit)).expect("plane 15 private-use code point")
}
fn surrogate(ch: char) -> Option<u16> {
    let unit = (ch as u32).checked_sub(BASE)?;
    (0xd800..=0xdfff).contains(&unit).then_some(unit as u16)
}

/// True when an escape sequence in `text` could denote a placeholder code
/// point: `\u{FD8..}` to `\u{FDF..}`, or the surrogate pair that encodes one,
/// whose lead is 0xDBB6 or 0xDBB7. A false positive only keeps the source
/// unsupported.
fn spells_placeholder(text: &str) -> bool {
    let bytes = text.as_bytes();
    let hex = |at: usize, digits: &[u8]| {
        bytes
            .get(at..at + digits.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(digits))
    };
    bytes.windows(2).enumerate().any(|(at, pair)| {
        if pair != b"\\u" {
            return false;
        }
        let mut digits = at + 2;
        if bytes.get(digits) == Some(&b'{') {
            digits += 1;
            while bytes.get(digits) == Some(&b'0') {
                digits += 1;
            }
        }
        hex(digits, b"dbb6")
            || hex(digits, b"dbb7")
            || (hex(digits, b"fd")
                && bytes.get(digits + 2).is_some_and(
                    |digit| matches!(digit.to_ascii_lowercase(), b'8'..=b'9' | b'a'..=b'f'),
                ))
    })
}

/// Runs `compile` on the text of `units`. Unpaired surrogates are carried as
/// placeholders for the duration of the call, which must compile on this
/// thread's behalf through one of this crate's compile functions. None means
/// the text has unpaired surrogates and cannot be carried reversibly.
pub fn with_dynamic_source<R>(units: &[u16], compile: impl FnOnce(&str) -> R) -> Option<R> {
    if let Ok(text) = String::from_utf16(units) {
        let _restore = enter(false);
        return Some(compile(&text));
    }
    let mut text = String::with_capacity(units.len().saturating_mul(2));
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(ch) if surrogate(ch).is_some() => return None,
            Ok(ch) => text.push(ch),
            Err(error) => text.push(placeholder(error.unpaired_surrogate())),
        }
    }
    if spells_placeholder(&text) {
        return None;
    }
    let _restore = enter(true);
    Some(compile(&text))
}

/// Whether the caller is compiling placeholder-carrying source.
pub(crate) fn active() -> bool {
    ACTIVE.with(Cell::get)
}

/// Marks the compiler worker thread for the lifetime of the returned guard.
pub(crate) fn on_worker(active: bool) -> impl Drop {
    enter(active)
}

/// The JavaScript code units of source characters.
pub(crate) fn units(text: &str) -> Vec<u16> {
    if !active() {
        return text.encode_utf16().collect();
    }
    let mut result = Vec::with_capacity(text.len());
    for ch in text.chars() {
        push(&mut result, ch);
    }
    result
}

/// Appends one source character as code units.
pub(crate) fn push(result: &mut Vec<u16>, ch: char) {
    match surrogate(ch) {
        Some(unit) if active() => result.push(unit),
        _ => result.extend_from_slice(ch.encode_utf16(&mut [0; 2])),
    }
}

/// A diagnostic names an offending character by quoting it. A quoted
/// placeholder is shown as the escape of the code unit it stands for.
pub(crate) fn readable(mut diagnostic: crate::Diagnostic) -> crate::Diagnostic {
    if active() && diagnostic.message.chars().any(|ch| surrogate(ch).is_some()) {
        let mut message = String::with_capacity(diagnostic.message.len() + 8);
        for ch in diagnostic.message.chars() {
            match surrogate(ch) {
                Some(unit) => message.push_str(&format!("\\u{unit:04X}")),
                None => message.push(ch),
            }
        }
        diagnostic.message = message;
    }
    diagnostic
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpaired_surrogates_round_trip_and_ambiguous_text_is_refused() {
        let source = [0x22, 0xd801, 0x61, 0xdca4, 0x22];
        let seen = with_dynamic_source(&source, |text| {
            assert!(active());
            assert_eq!(text.chars().count(), 5);
            units(text)
        });
        assert_eq!(seen.as_deref(), Some(&source[..]));
        assert!(!active());

        let paired = "\"\u{1f600}\u{fd800}\"".encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            with_dynamic_source(&paired, |text| (active(), units(text))),
            Some((false, paired.clone()))
        );

        // A placeholder code point or an escape for one beside a real
        // unpaired surrogate cannot be told apart afterwards.
        for extra in [
            "\u{fd800}",
            "\\u{FD9ab}",
            "\\u{00fdfff}",
            "\\uDBB6\\uDC00",
            "\\u{dbb7}",
        ] {
            let mut units = vec![0xd800];
            units.extend(extra.encode_utf16());
            assert_eq!(with_dynamic_source(&units, |_| ()), None, "{extra}");
        }
        for harmless in ["\\u{fd7ff}", "\\ud800", "\\u{1fd800}", "\\udbb5"] {
            let mut units = vec![0xd800];
            units.extend(harmless.encode_utf16());
            assert_eq!(with_dynamic_source(&units, |_| ()), Some(()), "{harmless}");
        }
    }
}
