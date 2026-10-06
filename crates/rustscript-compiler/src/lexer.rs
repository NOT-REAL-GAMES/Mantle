use crate::{CompileLimits, Diagnostic};
use rustscript_vm::bytecode::Span;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Ident(String),
    Number(f64),
    String(String),
    Symbol(String),
    Eof,
}
#[derive(Clone, Debug)]
pub(crate) struct Token {
    pub kind: Kind,
    pub span: Span,
}

pub(crate) fn lex(source: &str, limits: CompileLimits) -> Result<Vec<Token>, Diagnostic> {
    let bytes = source.as_bytes();
    let mut pos = 0;
    let mut tokens = Vec::new();
    while pos < bytes.len() {
        let start = pos;
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if source[pos..].starts_with("//") {
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if source[pos..].starts_with("/*") {
            pos += 2;
            while pos + 1 < bytes.len() && &bytes[pos..pos + 2] != b"*/" {
                pos += 1;
            }
            if pos + 1 >= bytes.len() {
                return Err(Diagnostic::new(
                    Span {
                        start,
                        end: bytes.len(),
                    },
                    "unterminated comment",
                ));
            }
            pos += 2;
            continue;
        }
        let kind = if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_' || bytes[pos] == b'$')
            {
                pos += 1;
            }
            if pos - start > 128 {
                return Err(Diagnostic::new(
                    Span { start, end: pos },
                    "identifier byte limit exceeded",
                ));
            }
            Kind::Ident(source[start..pos].into())
        } else if b.is_ascii_digit() {
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b'.' {
                pos += 1;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
            }
            if pos < bytes.len() && (bytes[pos] == b'e' || bytes[pos] == b'E') {
                pos += 1;
                if pos < bytes.len() && (bytes[pos] == b'+' || bytes[pos] == b'-') {
                    pos += 1;
                }
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
            }
            let number: f64 = source[start..pos]
                .parse()
                .map_err(|_| Diagnostic::new(Span { start, end: pos }, "invalid number literal"))?;
            if !number.is_finite() {
                return Err(Diagnostic::new(
                    Span { start, end: pos },
                    "number literal is not finite",
                ));
            }
            Kind::Number(number)
        } else if b == b'\'' || b == b'"' {
            let quote = b;
            pos += 1;
            let mut value = String::new();
            while pos < bytes.len() && bytes[pos] != quote {
                if bytes[pos] == b'\n' || bytes[pos] == b'\r' {
                    return Err(Diagnostic::new(
                        Span { start, end: pos },
                        "newline in string literal",
                    ));
                }
                if bytes[pos] == b'\\' {
                    pos += 1;
                    if pos == bytes.len() {
                        break;
                    }
                    value.push(match bytes[pos] {
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'\\' => '\\',
                        b'\'' => '\'',
                        b'"' => '"',
                        _ => {
                            return Err(Diagnostic::new(
                                Span {
                                    start: pos - 1,
                                    end: pos
                                        + source[pos..]
                                            .chars()
                                            .next()
                                            .expect("character")
                                            .len_utf8(),
                                },
                                "unsupported string escape",
                            ));
                        }
                    });
                    pos += 1;
                } else {
                    let c = source[pos..]
                        .chars()
                        .next()
                        .expect("in-bounds UTF-8 character");
                    value.push(c);
                    pos += c.len_utf8();
                }
            }
            if pos == bytes.len() {
                return Err(Diagnostic::new(
                    Span { start, end: pos },
                    "unterminated string literal",
                ));
            }
            pos += 1;
            Kind::String(value)
        } else {
            let symbol = [
                "===", "!==", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=",
                "++", "--",
            ]
            .into_iter()
            .find(|s| source[pos..].starts_with(s));
            if let Some(symbol) = symbol {
                pos += symbol.len();
                Kind::Symbol(symbol.into())
            } else if b"(){}[];,:.+-*/%!=<>".contains(&b) {
                pos += 1;
                Kind::Symbol(source[start..pos].into())
            } else {
                let len = source[pos..].chars().next().expect("character").len_utf8();
                return Err(Diagnostic::new(
                    Span {
                        start,
                        end: pos + len,
                    },
                    "unsupported character",
                ));
            }
        };
        if tokens.len() >= limits.max_tokens {
            return Err(Diagnostic::new(
                Span { start, end: pos },
                "token limit exceeded",
            ));
        }
        tokens.push(Token {
            kind,
            span: Span { start, end: pos },
        });
    }
    tokens.push(Token {
        kind: Kind::Eof,
        span: Span {
            start: pos,
            end: pos,
        },
    });
    Ok(tokens)
}
