//! Preserve Rustscript line-comment semantics before CSS tokenization. CSS does
//! not recognize `//`, so braces in such a comment would otherwise terminate a
//! calc block or even its containing rule. Only actual `calc({ ... })` bodies
//! are scanned as Rustscript; ordinary CSS URLs, strings, and comments survive.
use std::borrow::Cow;

pub(crate) fn mask_calc_line_comments(source: &str) -> Cow<'_, str> {
    let bytes = source.as_bytes();
    let mut output = None;
    let mut position = 0;
    while position < bytes.len() {
        match bytes[position] {
            b'\'' | b'"' => position = quoted(bytes, position),
            b'/' if bytes.get(position + 1) == Some(&b'*') => {
                position = block_comment(bytes, position);
            }
            byte if identifier_byte(byte) || byte == b'\\' => {
                let start = position;
                while position < bytes.len() {
                    if bytes[position] == b'\\' {
                        position = css_escape(bytes, position);
                    } else if identifier_byte(bytes[position]) {
                        position += 1;
                    } else {
                        break;
                    }
                }
                if bytes.get(position) != Some(&b'(') {
                    continue;
                }
                let name = &bytes[start..position];
                if name.eq_ignore_ascii_case(b"url") {
                    position = url_end(bytes, position + 1);
                } else if name.eq_ignore_ascii_case(b"calc") {
                    let mut body = position + 1;
                    while bytes.get(body).is_some_and(u8::is_ascii_whitespace) {
                        body += 1;
                    }
                    if bytes.get(body) == Some(&b'{') {
                        position = calc_body(bytes, body, &mut output);
                    }
                }
            }
            _ => position += 1,
        }
    }
    output.map_or(Cow::Borrowed(source), |bytes| {
        // Replacements cover entire line-comment byte ranges, including all
        // bytes of Unicode characters. Everything outside those ranges survives.
        Cow::Owned(String::from_utf8(bytes).expect("comment masking preserves UTF-8"))
    })
}

fn identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') || byte >= 0x80
}

fn css_escape(bytes: &[u8], position: usize) -> usize {
    let mut end = position + 1;
    if bytes.get(end).is_some_and(u8::is_ascii_hexdigit) {
        for _ in 0..6 {
            if !bytes.get(end).is_some_and(u8::is_ascii_hexdigit) {
                break;
            }
            end += 1;
        }
        if bytes.get(end).is_some_and(u8::is_ascii_whitespace) {
            end += 1;
        }
        end
    } else {
        (end + 1).min(bytes.len())
    }
}

fn quoted(bytes: &[u8], position: usize) -> usize {
    let quote = bytes[position];
    let mut end = position + 1;
    while end < bytes.len() {
        match bytes[end] {
            b'\\' => end = (end + 2).min(bytes.len()),
            byte if byte == quote => return end + 1,
            b'\n' | b'\r' => return end,
            _ => end += 1,
        }
    }
    end
}

fn block_comment(bytes: &[u8], position: usize) -> usize {
    let mut end = position + 2;
    while end + 1 < bytes.len() {
        if bytes[end..end + 2] == *b"*/" {
            return end + 2;
        }
        end += 1;
    }
    bytes.len()
}

fn url_end(bytes: &[u8], position: usize) -> usize {
    let mut end = position;
    while end < bytes.len() {
        match bytes[end] {
            b'\\' => end = css_escape(bytes, end),
            b'\'' | b'"' => end = quoted(bytes, end),
            b')' => return end + 1,
            _ => end += 1,
        }
    }
    end
}

fn calc_body(bytes: &[u8], position: usize, output: &mut Option<Vec<u8>>) -> usize {
    let mut depth = 1usize;
    let mut end = position + 1;
    while end < bytes.len() {
        match bytes[end] {
            b'\'' | b'"' => end = quoted(bytes, end),
            b'/' if bytes.get(end + 1) == Some(&b'*') => {
                end = block_comment(bytes, end);
            }
            b'/' if bytes.get(end + 1) == Some(&b'/') => {
                let target = output.get_or_insert_with(|| bytes.to_vec());
                // Match Rustscript's lexer: only LF terminates a line comment.
                // Preserve CR as well so CRLF and all source offsets survive.
                while end < bytes.len() && bytes[end] != b'\n' {
                    if bytes[end] != b'\r' {
                        target[end] = b' ';
                    }
                    end += 1;
                }
            }
            b'{' => {
                depth += 1;
                end += 1;
            }
            b'}' => {
                depth -= 1;
                end += 1;
                if depth == 0 {
                    return end;
                }
            }
            _ => end += 1,
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_calc_block_line_comments_are_masked_and_offsets_survive() {
        let source =
            "p { width: CaLc( { // élève } ); color:red;\r\n return css.px(25); }); height:40px; }";
        let masked = mask_calc_line_comments(source);
        assert_eq!(source.len(), masked.len());
        for (old, new) in source.bytes().zip(masked.bytes()) {
            if old == b'\n' || old == b'\r' {
                assert_eq!(old, new);
            }
        }
        assert!(!masked.contains("élève"));
        assert!(masked.contains("\r\n return css.px(25); }); height:40px; }"));
        assert_eq!(mask_calc_line_comments(&masked), masked);
    }

    #[test]
    fn css_urls_strings_comments_and_nonblock_calc_are_untouched() {
        let source = r#"p { background:url(https://host/calc({//path})); font-family:"calc({ // name })"; /* calc({ // } */ width:calc(100% - 2rem); --other:prefixcalc({ // ordinary }); }"#;
        assert!(matches!(mask_calc_line_comments(source), Cow::Borrowed(_)));
        assert_eq!(mask_calc_line_comments(source), source);
    }

    #[test]
    fn nested_rustscript_braces_block_comments_and_strings_are_preserved() {
        let source = r#"width:calc({
            function choose(n:number):number { // } ); color:red;
                let text = "quote: \" }); https://host/";
                /* }); // This is a block comment. */
                if (n > 0) { return 25; }
                return 10;
            }
            // Another unmatched close } );
            return css.px(choose(1));
        }); color:blue;"#;
        let masked = mask_calc_line_comments(source);
        assert!(!masked.contains("color:red"));
        assert!(!masked.contains("Another unmatched"));
        assert!(masked.contains(r#"let text = "quote: \" }); https://host/";"#));
        assert!(masked.contains("/* }); // This is a block comment. */"));
        assert!(masked.ends_with("}); color:blue;"));
    }

    #[test]
    fn unterminated_line_comment_is_masked_without_inventing_a_close() {
        let source = "width:calc({return css.px(4); // } ); 💻";
        let masked = mask_calc_line_comments(source);
        assert_eq!(masked.len(), source.len());
        assert!(!masked.contains('}'));
        assert!(!masked.contains("💻"));
    }
}
