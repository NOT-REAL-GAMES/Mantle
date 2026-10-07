//! Bounded HTML byte decoding at the trusted native boundary.
//! Encoding precedence and the meta prescan follow the HTML/Encoding standards:
//! https://html.spec.whatwg.org/multipage/parsing.html#determining-the-character-encoding
use encoding_rs::{CoderResult, Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252, X_USER_DEFINED};
use serde_json::json;
use std::ffi::c_char;
use std::panic::catch_unwind;

const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_LABEL_BYTES: usize = 128;
const PRESCAN_BYTES: usize = 1024;

#[derive(Debug)]
struct DecodedHtml {
    source: String,
    encoding: &'static str,
    had_errors: bool,
}

fn label(bytes: &[u8]) -> Option<&'static Encoding> {
    (bytes.len() <= MAX_LABEL_BYTES)
        .then(|| Encoding::for_label(bytes))
        .flatten()
}

fn decode_html(
    bytes: &[u8],
    transport_label: Option<&[u8]>,
    default_label: Option<&[u8]>,
) -> Result<DecodedHtml, String> {
    if bytes.len() > MAX_HTML_BYTES {
        return Err("encoded HTML exceeds the 2 MiB limit".into());
    }
    let (encoding, skip) = if let Some(bom) = Encoding::for_bom(bytes) {
        bom
    } else {
        (
            transport_label
                .and_then(label)
                .or_else(|| prescan_meta(&bytes[..bytes.len().min(PRESCAN_BYTES)]))
                .or_else(|| default_label.and_then(label))
                .unwrap_or(WINDOWS_1252),
            0,
        )
    };
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut offset = skip;
    let mut buffer = [0u8; 8192];
    let mut source = String::with_capacity(bytes.len().min(MAX_HTML_BYTES));
    let mut had_errors = false;
    loop {
        let (result, read, written, errors) =
            decoder.decode_to_utf8(&bytes[offset..], &mut buffer, true);
        offset += read;
        had_errors |= errors;
        let chunk = std::str::from_utf8(&buffer[..written])
            .map_err(|_| "decoder produced invalid UTF-8")?;
        for part in chunk.split_inclusive('\0') {
            let (text, nul) = part
                .strip_suffix('\0')
                .map_or((part, false), |text| (text, true));
            let extra = text.len() + if nul { 3 } else { 0 };
            if extra > MAX_HTML_BYTES.saturating_sub(source.len()) {
                return Err("decoded HTML exceeds the 2 MiB UTF-8 limit".into());
            }
            source.push_str(text);
            if nul {
                source.push('\u{fffd}');
                had_errors = true;
            }
        }
        if result == CoderResult::InputEmpty {
            break;
        }
        if read == 0 && written == 0 {
            return Err("HTML decoder made no progress".into());
        }
    }
    Ok(DecodedHtml {
        source,
        encoding: encoding.name(),
        had_errors,
    })
}

fn space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// Read one HTML-prescan attribute. EOF aborts the prescan, including an
/// encoding declaration truncated by the 1024-byte boundary.
type Attribute = (Vec<u8>, Vec<u8>);

fn attribute(bytes: &[u8], at: &mut usize) -> Result<Option<Attribute>, ()> {
    while bytes.get(*at).is_some_and(|b| space(*b) || *b == b'/') {
        *at += 1;
    }
    if *bytes.get(*at).ok_or(())? == b'>' {
        return Ok(None);
    }
    let mut name = Vec::new();
    loop {
        let byte = *bytes.get(*at).ok_or(())?;
        if byte == b'=' && !name.is_empty() {
            *at += 1;
            break;
        }
        if space(byte) {
            while bytes.get(*at).is_some_and(|b| space(*b)) {
                *at += 1;
            }
            if *bytes.get(*at).ok_or(())? != b'=' {
                return Ok(Some((name, Vec::new())));
            }
            *at += 1;
            break;
        }
        if matches!(byte, b'/' | b'>') {
            return Ok(Some((name, Vec::new())));
        }
        name.push(byte.to_ascii_lowercase());
        *at += 1;
    }
    while bytes.get(*at).is_some_and(|b| space(*b)) {
        *at += 1;
    }
    let first = *bytes.get(*at).ok_or(())?;
    let mut value = Vec::new();
    if matches!(first, b'\'' | b'"') {
        *at += 1;
        loop {
            let byte = *bytes.get(*at).ok_or(())?;
            *at += 1;
            if byte == first {
                break;
            }
            value.push(byte.to_ascii_lowercase());
        }
    } else {
        while let Some(byte) = bytes.get(*at).copied() {
            if space(byte) || byte == b'>' {
                return Ok(Some((name, value)));
            }
            value.push(byte.to_ascii_lowercase());
            *at += 1;
        }
        return Err(());
    }
    Ok(Some((name, value)))
}

fn content_encoding(value: &[u8]) -> Option<&'static Encoding> {
    let mut at = 0;
    loop {
        let found = value[at..].windows(7).position(|w| w == b"charset")?;
        at += found + 7;
        while value.get(at).is_some_and(|b| space(*b)) {
            at += 1;
        }
        if value.get(at) != Some(&b'=') {
            continue;
        }
        at += 1;
        while value.get(at).is_some_and(|b| space(*b)) {
            at += 1;
        }
        let first = *value.get(at)?;
        if matches!(first, b'\'' | b'"') {
            let start = at + 1;
            let end = start + value[start..].iter().position(|b| *b == first)?;
            return label(&value[start..end]);
        }
        let end = at
            + value[at..]
                .iter()
                .position(|b| space(*b) || *b == b';')
                .unwrap_or(value.len() - at);
        return label(&value[at..end]);
    }
}

fn prescan_meta(bytes: &[u8]) -> Option<&'static Encoding> {
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(b"<!--") {
            // The closing '--' may overlap the opening delimiter.
            at += 2 + bytes[at + 2..].windows(3).position(|w| w == b"-->")? + 3;
            continue;
        }
        let meta = bytes
            .get(at..at + 5)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"<meta"))
            && bytes.get(at + 5).is_some_and(|b| space(*b) || *b == b'/');
        if meta {
            at += 5;
            let mut names = Vec::new();
            let mut got_pragma = false;
            let mut need_pragma = None;
            let mut charset = None;
            while let Some((name, value)) = attribute(bytes, &mut at).ok()? {
                if names.contains(&name) {
                    continue;
                }
                match name.as_slice() {
                    b"http-equiv" => got_pragma = value == b"content-type",
                    b"content" if charset.is_none() => {
                        if let Some(found) = content_encoding(&value) {
                            charset = Some(Some(found));
                            need_pragma = Some(true);
                        }
                    }
                    b"charset" => {
                        charset = Some(label(&value));
                        need_pragma = Some(false);
                    }
                    _ => {}
                }
                names.push(name);
            }
            if (need_pragma == Some(false) || (need_pragma == Some(true) && got_pragma))
                && let Some(Some(encoding)) = charset
            {
                return Some(if encoding == UTF_16BE || encoding == UTF_16LE {
                    UTF_8
                } else if encoding == X_USER_DEFINED {
                    WINDOWS_1252
                } else {
                    encoding
                });
            }
        } else if bytes[at] == b'<' {
            let mut tag = at + 1;
            if bytes.get(tag) == Some(&b'/') {
                tag += 1;
            }
            if bytes.get(tag).is_some_and(u8::is_ascii_alphabetic) {
                at = tag;
                while bytes.get(at).is_some_and(|b| !space(*b) && *b != b'>') {
                    at += 1;
                }
                while attribute(bytes, &mut at).ok()?.is_some() {}
            } else if bytes
                .get(at + 1)
                .is_some_and(|b| matches!(b, b'!' | b'/' | b'?'))
            {
                at += bytes[at..].iter().position(|b| *b == b'>')?;
            }
        }
        at += 1;
    }
    None
}

unsafe fn copied_label(pointer: *const c_char) -> Option<Vec<u8>> {
    if pointer.is_null() {
        return None;
    }
    let mut bytes = Vec::new();
    for index in 0..=MAX_LABEL_BYTES {
        // SAFETY: the trusted caller supplies a readable NUL-terminated label;
        // scanning stops at NUL and never inspects more than 129 bytes.
        let byte = unsafe { pointer.add(index).read() } as u8;
        if byte == 0 {
            return Some(bytes);
        }
        bytes.push(byte);
    }
    None
}

/// Decode copied HTML bytes into bounded UTF-8. Returned JSON is freed with
/// `mantle_string_free`; the function retains no caller buffers.
///
/// # Safety
/// `bytes` must be readable for `length` bytes (or null when length is zero).
/// Optional labels must point to readable NUL-terminated C strings. This is a
/// trusted native embedding API, never a guest FFI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_decode_html(
    bytes: *const u8,
    length: usize,
    transport_label: *const c_char,
    default_label: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(|| -> Result<DecodedHtml, String> {
        if length > MAX_HTML_BYTES {
            return Err("encoded HTML exceeds the 2 MiB limit".into());
        }
        if bytes.is_null() && length != 0 {
            return Err("HTML buffer is null".into());
        }
        let bytes = if length == 0 {
            Vec::new()
        } else {
            // SAFETY: validated size/null above; readability is the caller's
            // contract. Copy before decoding and retain no borrowed pointer.
            unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec()
        };
        // SAFETY: labels follow the function's trusted pointer contract.
        let transport = unsafe { copied_label(transport_label) };
        let default = unsafe { copied_label(default_label) };
        decode_html(&bytes, transport.as_deref(), default.as_deref())
    });
    crate::string(match result {
        Ok(Ok(decoded)) => {
            json!({"source":decoded.source,"encoding":decoded.encoding,"had_errors":decoded.had_errors})
        }
        Ok(Err(error)) => json!({"error":error}),
        Err(_) => json!({"error":"HTML decoding failed"}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_wins_over_conflicting_meta_and_whatwg_labels_preserve_icelandic() {
        let decoded = decode_html(
            b"<meta charset=utf-8><p>a\xf0 \x80</p>",
            Some(b"ISO-8859-1"),
            Some(b"utf-8"),
        )
        .unwrap();
        assert_eq!(decoded.encoding, "windows-1252");
        assert!(decoded.source.ends_with("<p>að €</p>"));
        assert!(!decoded.had_errors);
    }

    #[test]
    fn bom_wins_and_is_removed_for_utf8_and_both_utf16_orders() {
        let utf8 = decode_html(b"\xef\xbb\xbf\xc3\xb0", Some(b"windows-1252"), None).unwrap();
        assert_eq!((utf8.encoding, utf8.source.as_str()), ("UTF-8", "ð"));
        for (bytes, name) in [
            (vec![0xff, 0xfe, 0xf0, 0], "UTF-16LE"),
            (vec![0xfe, 0xff, 0, 0xf0], "UTF-16BE"),
        ] {
            let decoded = decode_html(&bytes, Some(b"utf-8"), None).unwrap();
            assert_eq!((decoded.encoding, decoded.source.as_str()), (name, "ð"));
        }
    }

    #[test]
    fn invalid_transport_falls_back_to_attribute_aware_meta() {
        let bytes = b"<!-- <meta charset=windows-1252> --><div title=\"<meta charset=windows-1252>\"></div><META CHARSET='UTF-8'>\xc3\xb0";
        let decoded = decode_html(bytes, Some(b"not-an-encoding"), None).unwrap();
        assert_eq!(decoded.encoding, "UTF-8");
        assert!(decoded.source.ends_with('ð'));
        assert!(!decoded.had_errors);
    }

    #[test]
    fn http_equiv_pragma_can_follow_content_and_quotes_preserve_delimiters() {
        for bytes in [
            b"<meta content=\"text/html; charset='utf-8'; ignored='>'\" http-equiv='Content-Type'>"
                .as_slice(),
            b"<meta http-equiv=content-type content='text/html; charset=utf-8'>",
        ] {
            assert_eq!(decode_html(bytes, None, None).unwrap().encoding, "UTF-8");
        }
        assert_eq!(
            decode_html(b"<meta content='text/html; charset=utf-8'>", None, None)
                .unwrap()
                .encoding,
            "windows-1252"
        );
    }

    #[test]
    fn duplicate_attributes_use_first_value_and_charset_overrides_content() {
        assert_eq!(
            decode_html(b"<meta charset=utf-8 charset=windows-1252>", None, None)
                .unwrap()
                .encoding,
            "UTF-8"
        );
        assert_eq!(
            decode_html(
                b"<meta content='charset=windows-1252' charset=utf-8>",
                None,
                None
            )
            .unwrap()
            .encoding,
            "UTF-8"
        );
        assert_eq!(
            decode_html(
                b"<meta charset=unknown content='charset=utf-8' http-equiv=content-type>",
                None,
                None
            )
            .unwrap()
            .encoding,
            "windows-1252"
        );
    }

    #[test]
    fn meta_normalizes_utf16_and_user_defined_without_changing_transport_labels() {
        assert_eq!(
            decode_html(b"<meta charset=utf-16le>", None, None)
                .unwrap()
                .encoding,
            "UTF-8"
        );
        assert_eq!(
            decode_html(b"<meta charset=x-user-defined>\x80", None, None)
                .unwrap()
                .source,
            "<meta charset=x-user-defined>€"
        );
        assert_eq!(
            decode_html(b"\x80", Some(b"x-user-defined"), None)
                .unwrap()
                .source,
            "\u{f780}"
        );
    }

    #[test]
    fn sniff_is_limited_to_first_1024_bytes_and_requires_complete_tag() {
        let mut bytes = vec![b' '; 1024];
        bytes.extend_from_slice(b"<meta charset=utf-8>");
        assert_eq!(
            decode_html(&bytes, None, None).unwrap().encoding,
            "windows-1252"
        );
        assert_eq!(
            decode_html(b"<meta charset='utf-8'", None, None)
                .unwrap()
                .encoding,
            "windows-1252"
        );
        let mut boundary = vec![b' '; 1010];
        boundary.extend_from_slice(b"<meta charset='utf-8'>");
        assert_eq!(
            decode_html(&boundary, None, None).unwrap().encoding,
            "windows-1252"
        );
    }

    #[test]
    fn malformed_sequences_and_html_nul_are_replaced_and_reported() {
        let decoded = decode_html(b"a\xff\0b", None, Some(b"utf-8")).unwrap();
        assert_eq!(decoded.source, "a��b");
        assert!(decoded.had_errors);
        assert_eq!(
            decode_html("að".as_bytes(), None, Some(b"utf-8"))
                .unwrap()
                .source,
            "að"
        );
        assert_eq!(decode_html(b"a\xf0", None, None).unwrap().source, "að");
    }

    #[test]
    fn encoded_decoded_and_nul_expansion_limits_are_enforced() {
        assert!(decode_html(&vec![b'a'; MAX_HTML_BYTES + 1], None, None).is_err());
        assert!(decode_html(&vec![0x80; MAX_HTML_BYTES / 2], None, None).is_err());
        assert!(decode_html(&vec![0; MAX_HTML_BYTES / 2], None, Some(b"utf-8")).is_err());
        assert_eq!(
            decode_html(&vec![b'a'; MAX_HTML_BYTES], None, None)
                .unwrap()
                .source
                .len(),
            MAX_HTML_BYTES
        );
    }

    #[test]
    fn ffi_copies_source_and_returns_owned_json_without_literal_nul() {
        let mut bytes = b"a\xf0\0".to_vec();
        let result = unsafe {
            mantle_decode_html(
                bytes.as_ptr(),
                bytes.len(),
                c"ISO-8859-1".as_ptr(),
                std::ptr::null(),
            )
        };
        bytes.fill(b'x');
        let json: serde_json::Value =
            unsafe { serde_json::from_slice(std::ffi::CStr::from_ptr(result).to_bytes()).unwrap() };
        unsafe { crate::mantle_string_free(result) };
        assert_eq!(json["source"], "að�");
        assert_eq!(json["encoding"], "windows-1252");
        assert_eq!(json["had_errors"], true);
        let invalid =
            unsafe { mantle_decode_html(std::ptr::null(), 1, std::ptr::null(), std::ptr::null()) };
        let json: serde_json::Value = unsafe {
            serde_json::from_slice(std::ffi::CStr::from_ptr(invalid).to_bytes()).unwrap()
        };
        unsafe { crate::mantle_string_free(invalid) };
        assert_eq!(json["error"], "HTML buffer is null");
    }
}
