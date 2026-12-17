//! Small, forgiving HTML tokenizer and tree builder.
//!
//! This is deliberately not a spec-complete HTML5 parser: it tokenizes tags,
//! attributes, text, comments and doctypes, decodes common entities, and applies
//! a few implied-end-tag rules. It never executes anything.

use crate::dom::{Document, NodeId, NodeKind, VOID_ELEMENTS};

const RAW_TEXT: &[&str] = &["script", "style"];

/// Parse an HTML document into a DOM tree.
pub fn parse_html(source: &str) -> Document {
    let mut builder = Builder {
        document: Document::new(),
        stack: vec![0],
    };
    builder.parse(source);
    builder.document
}

/// Parse an HTML fragment (used for emulated `innerHTML` assignment).
pub fn parse_fragment(source: &str) -> (Document, Vec<NodeId>) {
    let document = parse_html(source);
    // Fragment nodes live under <body> when the builder synthesized html/body,
    // otherwise directly under the document root.
    let body = document
        .descendants_where(0, "body")
        .first()
        .copied()
        .unwrap_or(0);
    let children = document.nodes[body].children.clone();
    (document, children)
}

struct Builder {
    document: Document,
    stack: Vec<NodeId>,
}

impl Builder {
    fn current(&self) -> NodeId {
        *self.stack.last().expect("stack never empty")
    }

    fn current_tag(&self) -> Option<&str> {
        self.document.tag_name(self.current())
    }

    fn has_ancestor(&self, tag: &str) -> Option<usize> {
        self.stack
            .iter()
            .rposition(|&node| self.document.tag_name(node) == Some(tag))
    }

    fn parse(&mut self, source: &str) {
        let chars: Vec<char> = source.chars().collect();
        let mut i = 0;
        let mut text = String::new();
        while i < chars.len() {
            if chars[i] != '<' {
                text.push(chars[i]);
                i += 1;
                continue;
            }
            let rest: String = chars[i..chars.len().min(i + 9)].iter().collect();
            if rest.starts_with("<!--") {
                self.flush_text(&mut text);
                let end = find(&chars, i + 4, "-->").unwrap_or(chars.len());
                let comment: String = chars[i + 4..end].iter().collect();
                let node = self.document.push_detached(NodeKind::Comment(comment));
                let parent = self.current();
                self.document.append_child(parent, node);
                i = (end + 3).min(chars.len());
                continue;
            }
            if rest.starts_with("<!") {
                self.flush_text(&mut text);
                let end = find(&chars, i + 2, ">").unwrap_or(chars.len());
                let body: String = chars[i + 2..end].iter().collect();
                let body = body.trim();
                if body.len() >= 7 && body[..7].eq_ignore_ascii_case("doctype") {
                    let node = self
                        .document
                        .push_detached(NodeKind::Doctype(body[7..].trim().to_owned()));
                    let parent = self.current();
                    self.document.append_child(parent, node);
                }
                i = (end + 1).min(chars.len());
                continue;
            }
            if rest.starts_with("</") {
                self.flush_text(&mut text);
                let end = find(&chars, i + 2, ">").unwrap_or(chars.len());
                let name: String = chars[i + 2..end].iter().collect();
                self.close_element(name.trim().to_ascii_lowercase().as_str());
                i = (end + 1).min(chars.len());
                continue;
            }
            if chars.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
                self.flush_text(&mut text);
                let (name, attrs, self_closing, next) = parse_tag(&chars, i + 1);
                self.open_element(&name, attrs, self_closing);
                i = next;
                if RAW_TEXT.contains(&name.as_str()) && !self_closing {
                    let close = format!("</{name}");
                    let end = find_ignore_case(&chars, i, &close).unwrap_or(chars.len());
                    let raw: String = chars[i..end].iter().collect();
                    if !raw.is_empty() {
                        let node = self.document.create_text(&raw);
                        let parent = self.current();
                        self.document.append_child(parent, node);
                    }
                    let after = find(&chars, end, ">").map_or(chars.len(), |e| e + 1);
                    self.close_element(&name);
                    i = after;
                }
                continue;
            }
            text.push('<');
            i += 1;
        }
        self.flush_text(&mut text);
    }

    fn flush_text(&mut self, text: &mut String) {
        if text.is_empty() {
            return;
        }
        let decoded = decode_entities(text);
        text.clear();
        let parent = self.current();
        // Merge with a preceding text node.
        if let Some(&last) = self.document.nodes[parent].children.last()
            && let NodeKind::Text(existing) = &mut self.document.nodes[last].kind
        {
            existing.push_str(&decoded);
            return;
        }
        let node = self.document.create_text(&decoded);
        self.document.append_child(parent, node);
    }

    fn implied_end(&mut self, name: &str) {
        loop {
            let Some(current) = self.current_tag() else {
                return;
            };
            let close = match name {
                "li" => current == "li",
                "p" => matches!(current, "p"),
                "dt" | "dd" => matches!(current, "dt" | "dd"),
                "tr" => matches!(current, "td" | "th" | "tr"),
                "td" | "th" => matches!(current, "td" | "th"),
                "option" => current == "option",
                "thead" | "tbody" | "tfoot" => matches!(current, "thead" | "tbody" | "tfoot"),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    matches!(current, "p")
                }
                "div" | "ul" | "ol" | "table" | "section" | "article" | "header" | "footer"
                | "blockquote" | "pre" | "hr" | "form" | "nav" | "main" | "aside" => current == "p",
                _ => false,
            };
            // Headings close an open heading of any level.
            let close = close
                || (matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
                    && matches!(current, "h1" | "h2" | "h3" | "h4" | "h5" | "h6"));
            if close && self.stack.len() > 1 {
                self.stack.pop();
            } else {
                return;
            }
        }
    }

    fn open_element(&mut self, name: &str, attrs: Vec<(String, String)>, self_closing: bool) {
        if name == "body"
            && let Some(index) = self.has_ancestor("body")
        {
            // A second <body> only contributes attributes.
            let body = self.stack[index];
            for (key, value) in attrs {
                if self.document.attribute(body, &key).is_none() {
                    self.document.set_attribute(body, &key, &value);
                }
            }
            return;
        }
        self.implied_end(name);
        let node = self.document.create_element(name);
        for (key, value) in attrs {
            if self.document.attribute(node, &key).is_none() {
                self.document.set_attribute(node, &key, &value);
            }
        }
        let parent = self.current();
        self.document.append_child(parent, node);
        if !self_closing && !VOID_ELEMENTS.contains(&name) {
            self.stack.push(node);
        }
    }

    fn close_element(&mut self, name: &str) {
        if let Some(index) = self.has_ancestor(name)
            && index > 0
        {
            self.stack.truncate(index);
        }
    }
}

type ParsedTag = (String, Vec<(String, String)>, bool, usize);

fn parse_tag(chars: &[char], mut i: usize) -> ParsedTag {
    let start = i;
    while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '>' && chars[i] != '/' {
        i += 1;
    }
    let name: String = chars[start..i]
        .iter()
        .collect::<String>()
        .to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '>' {
            i += 1;
            break;
        }
        if chars[i] == '/' {
            self_closing = chars.get(i + 1) == Some(&'>');
            i += 1;
            continue;
        }
        let key_start = i;
        while i < chars.len()
            && !chars[i].is_whitespace()
            && chars[i] != '='
            && chars[i] != '>'
            && chars[i] != '/'
        {
            i += 1;
        }
        let key: String = chars[key_start..i]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if chars.get(i) == Some(&'=') {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if let Some(&quote) = chars.get(i).filter(|c| **c == '"' || **c == '\'') {
                i += 1;
                let value_start = i;
                while i < chars.len() && chars[i] != quote {
                    i += 1;
                }
                value = chars[value_start..i].iter().collect();
                i = (i + 1).min(chars.len());
            } else {
                let value_start = i;
                while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '>' {
                    i += 1;
                }
                value = chars[value_start..i].iter().collect();
            }
        }
        if !key.is_empty() {
            attrs.push((key, decode_entities(&value)));
        }
    }
    (name, attrs, self_closing, i)
}

fn find(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let needle: Vec<char> = needle.chars().collect();
    (from..chars.len()).find(|&i| chars[i..].starts_with(&needle))
}

fn find_ignore_case(chars: &[char], from: usize, needle: &str) -> Option<usize> {
    let needle: Vec<char> = needle.to_ascii_lowercase().chars().collect();
    (from..chars.len()).find(|&i| {
        chars.len() - i >= needle.len()
            && chars[i..i + needle.len()]
                .iter()
                .map(|c| c.to_ascii_lowercase())
                .eq(needle.iter().copied())
    })
}

/// Decode the common named entities and numeric character references.
pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest[1..].find(';').map(|p| p + 1).filter(|&p| p <= 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            "copy" => Some('©'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            _ => entity.strip_prefix('#').and_then(|number| {
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => number.parse::<u32>().ok(),
                }?;
                char::from_u32(code)
            }),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
