//! Selector queries are strict (no discarded selector-list members), bounded,
//! and independent of layout. Results are snapshots in current tree order.
use crate::{
    Document,
    error::{CSS_MATCHING_WORK, CSS_SELECTOR_BYTES, CSS_SELECTOR_PARTS},
};
use cssparser::{Parser, Token};
use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
enum Relation {
    #[default]
    Descendant,
    Child,
    Adjacent,
    Sibling,
}
#[derive(Default)]
struct Compound {
    relation: Relation,
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
    attributes: Vec<Attribute>,
    pseudos: Vec<String>,
}
struct Attribute {
    name: String,
    operator: char,
    value: String,
    insensitive: bool,
}
fn invalid() -> String {
    "invalid or unsupported DOM selector".into()
}
fn attribute(parser: &mut Parser<'_>) -> Result<Attribute, cssparser::ParseError<()>> {
    let name = parser.expect_ident_cloned()?.to_ascii_lowercase();
    if parser.is_exhausted() {
        return Ok(Attribute {
            name,
            operator: '?',
            value: String::new(),
            insensitive: false,
        });
    }
    let operator = match parser.next()? {
        Token::Delim('=') => '=',
        Token::IncludeMatch => '~',
        Token::DashMatch => '|',
        Token::PrefixMatch => '^',
        Token::SuffixMatch => '$',
        Token::SubstringMatch => '*',
        _ => return Err(cssparser::ParseError::custom(())),
    };
    let value = match parser.next()? {
        Token::Ident(s) | Token::QuotedString(s) => s.to_string(),
        _ => return Err(cssparser::ParseError::custom(())),
    };
    let insensitive = if parser.is_exhausted() {
        matches!(
            name.as_str(),
            "type"
                | "dir"
                | "rel"
                | "lang"
                | "align"
                | "autocomplete"
                | "method"
                | "target"
                | "enctype"
                | "crossorigin"
        )
    } else {
        match parser.expect_ident_cloned()?.to_ascii_lowercase().as_str() {
            "i" => true,
            "s" => false,
            _ => return Err(cssparser::ParseError::custom(())),
        }
    };
    parser.expect_exhausted()?;
    Ok(Attribute {
        name,
        operator,
        value,
        insensitive,
    })
}
fn parse(source: &str) -> Result<Vec<Vec<Compound>>, String> {
    if source.len() > 1024 {
        return Err(CSS_SELECTOR_BYTES.into());
    }
    // cssparser intentionally recovers unclosed blocks at EOF for stylesheet
    // parsing. Selector APIs must reject those instead of returning matches.
    let bytes = source.as_bytes();
    let mut cursor = 0;
    let mut quote = None;
    let mut brackets = 0usize;
    while cursor < bytes.len() {
        let c = bytes[cursor];
        if c == b'\\' {
            cursor += 2;
            if cursor > bytes.len() {
                return Err(invalid());
            }
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == b'\'' || c == b'"' {
            quote = Some(c);
        } else if c == b'/' && bytes.get(cursor + 1) == Some(&b'*') {
            cursor += 2;
            while cursor + 1 < bytes.len() && &bytes[cursor..cursor + 2] != b"*/" {
                cursor += 1;
            }
            if cursor + 1 >= bytes.len() {
                return Err(invalid());
            }
            cursor += 2;
            continue;
        } else if c == b'[' {
            brackets += 1;
        } else if c == b']' {
            brackets = brackets.checked_sub(1).ok_or_else(invalid)?;
        }
        cursor += 1;
    }
    if quote.is_some() || brackets != 0 {
        return Err(invalid());
    }
    let mut parser = Parser::new(source);
    let mut groups = vec![];
    let mut parts = vec![];
    let mut part = Compound::default();
    let mut used = false;
    let mut required = false;
    let mut relation = Relation::Descendant;
    let mut terms = 0;
    while let Ok(token) = parser.next_including_whitespace().cloned() {
        match token {
            Token::Comment(_) => continue,
            Token::WhiteSpace(_) => {
                if used {
                    parts.push(std::mem::take(&mut part));
                    used = false;
                    relation = Relation::Descendant;
                }
                continue;
            }
            Token::Comma => {
                if required {
                    return Err(invalid());
                }
                if used {
                    parts.push(std::mem::take(&mut part));
                    used = false;
                }
                if parts.is_empty() {
                    return Err(invalid());
                }
                groups.push(std::mem::take(&mut parts));
                required = true;
                relation = Relation::Descendant;
                continue;
            }
            Token::Delim(c @ ('>' | '+' | '~')) => {
                if required {
                    return Err(invalid());
                }
                if used {
                    parts.push(std::mem::take(&mut part));
                    used = false;
                }
                if parts.is_empty() {
                    return Err(invalid());
                }
                relation = match c {
                    '>' => Relation::Child,
                    '+' => Relation::Adjacent,
                    _ => Relation::Sibling,
                };
                required = true;
                continue;
            }
            _ => {}
        }
        if !used {
            part.relation = relation;
        }
        match token {
            Token::Ident(name) if !used => part.tag = Some(name.to_ascii_lowercase()),
            Token::Delim('*') if !used => {}
            Token::IDHash(id) => part.ids.push(id.to_string()),
            Token::Delim('.') => part.classes.push(
                parser
                    .expect_ident_cloned()
                    .map_err(|_| invalid())?
                    .to_string(),
            ),
            Token::SquareBracketBlock => part.attributes.push(
                parser
                    .parse_nested_block(attribute)
                    .map_err(|_| invalid())?,
            ),
            Token::Colon => {
                let pseudo_element = parser.try_parse(|p| p.expect_colon()).is_ok();
                let name = parser
                    .expect_ident_cloned()
                    .map_err(|_| invalid())?
                    .to_ascii_lowercase();
                if pseudo_element
                    && matches!(
                        name.as_str(),
                        "before"
                            | "after"
                            | "first-line"
                            | "first-letter"
                            | "marker"
                            | "selection"
                            | "placeholder"
                            | "backdrop"
                            | "file-selector-button"
                    )
                {
                    part.pseudos.push("never".into());
                } else if !pseudo_element
                    && matches!(
                        name.as_str(),
                        "scope"
                            | "root"
                            | "checked"
                            | "empty"
                            | "first-child"
                            | "last-child"
                            | "only-child"
                    )
                {
                    part.pseudos.push(name);
                } else {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        terms += 1;
        if parts.len() >= 8 || groups.len() >= 32 || terms > 128 {
            return Err(CSS_SELECTOR_PARTS.into());
        }
        used = true;
        required = false;
    }
    if required {
        return Err(invalid());
    }
    if used {
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(invalid());
    }
    groups.push(parts);
    Ok(groups)
}
struct Matcher<'a> {
    document: &'a Document,
    scope: usize,
    groups: Vec<Vec<Compound>>,
    previous: Vec<Option<usize>>,
    next: Vec<Option<usize>>,
    remaining: usize,
    cache: HashMap<(usize, usize, usize), bool>,
}
impl<'a> Matcher<'a> {
    fn new(document: &'a Document, root: usize, source: &str) -> Result<Self, String> {
        document.charge_web_work(1, source.len());
        let groups = parse(source)?;
        let mut previous = vec![None; document.nodes.len()];
        let mut next = previous.clone();
        for node in &document.nodes {
            let mut prev = None;
            for &i in &node.children {
                document.charge_web_work(1, 0);
                if !document.nodes[i].alive
                    || document.nodes[i].parser_pending
                    || document.nodes[i].tag.starts_with('#')
                {
                    continue;
                }
                previous[i] = prev;
                if let Some(prev) = prev {
                    next[prev] = Some(i);
                }
                prev = Some(i);
            }
        }
        let scope = if root == 0 {
            document.nodes[0]
                .children
                .iter()
                .copied()
                .find(|&i| document.nodes[i].tag == "html")
                .unwrap_or(root)
        } else {
            root
        };
        Ok(Self {
            document,
            scope,
            groups,
            previous,
            next,
            remaining: 2_000_000,
            cache: HashMap::new(),
        })
    }
    fn charge(&mut self, bytes: usize) -> Result<(), String> {
        let units = 1 + bytes.div_ceil(16);
        self.document.charge_web_work(1, bytes);
        self.remaining = self.remaining.checked_sub(units).ok_or(CSS_MATCHING_WORK)?;
        Ok(())
    }
    fn compound(&mut self, group: usize, part: usize, index: usize) -> Result<bool, String> {
        let node = &self.document.nodes[index];
        // Charge the actual attribute bytes scanned by class/attribute comparisons.
        let compound = &self.groups[group][part];
        self.charge(
            node.tag.len()
                + (1 + compound.attributes.len() + compound.classes.len())
                    * node
                        .attrs
                        .iter()
                        .map(|(k, v)| k.len() + v.len())
                        .sum::<usize>(),
        )?;
        let node = &self.document.nodes[index];
        let c = &self.groups[group][part];
        if !node.alive
            || node.parser_pending
            || node.tag.starts_with('#')
            || c.tag.as_ref().is_some_and(|t| t != &node.tag)
            || c.ids.iter().any(|id| node.attrs.get("id") != Some(id))
            || c.classes.iter().any(|class| {
                !node
                    .attrs
                    .get("class")
                    .is_some_and(|v| v.split_ascii_whitespace().any(|v| v == class))
            })
        {
            return Ok(false);
        }
        for attribute in &c.attributes {
            let Some(value) = node.attrs.get(&attribute.name) else {
                return Ok(false);
            };
            let (value, expected) = if attribute.insensitive {
                (
                    value.to_ascii_lowercase(),
                    attribute.value.to_ascii_lowercase(),
                )
            } else {
                (value.clone(), attribute.value.clone())
            };
            let matched = match attribute.operator {
                '?' => true,
                '=' => value == expected,
                '~' => {
                    !expected.is_empty() && value.split_ascii_whitespace().any(|v| v == expected)
                }
                '|' => {
                    value == expected
                        || value
                            .strip_prefix(&expected)
                            .is_some_and(|v| v.starts_with('-'))
                }
                '^' => !expected.is_empty() && value.starts_with(&expected),
                '$' => !expected.is_empty() && value.ends_with(&expected),
                '*' => !expected.is_empty() && value.contains(&expected),
                _ => unreachable!(),
            };
            if !matched {
                return Ok(false);
            }
        }
        for pseudo in &c.pseudos {
            let matches = match pseudo.as_str() {
                "scope" => index == self.scope,
                "root" => node.parent == Some(0),
                "checked" => {
                    node.tag == "input"
                        && node.attrs.get("type").is_some_and(|t| {
                            t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio")
                        })
                        && node.is_checked()
                }
                "empty" => {
                    node.text.is_empty()
                        && node.children.iter().all(|&i| {
                            let n = &self.document.nodes[i];
                            n.parser_pending || (n.tag == "#text" && n.text.is_empty())
                        })
                }
                "first-child" => self.previous[index].is_none(),
                "last-child" => self.next[index].is_none(),
                "only-child" => self.previous[index].is_none() && self.next[index].is_none(),
                "never" => false,
                _ => unreachable!(),
            };
            if !matches {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn part(&mut self, group: usize, part: usize, index: usize) -> Result<bool, String> {
        self.charge(0)?;
        if let Some(value) = self.cache.get(&(group, part, index)) {
            return Ok(*value);
        }
        let result = if !self.compound(group, part, index)? {
            false
        } else if part == 0 {
            true
        } else {
            let relation = self.groups[group][part].relation;
            let sibling = matches!(relation, Relation::Adjacent | Relation::Sibling);
            let mut candidate = if sibling {
                self.previous[index]
            } else {
                self.document.nodes[index].parent
            };
            let mut found = false;
            while let Some(i) = candidate {
                if self.part(group, part - 1, i)? {
                    found = true;
                    break;
                }
                if matches!(relation, Relation::Adjacent | Relation::Child) {
                    break;
                }
                candidate = if sibling {
                    self.previous[i]
                } else {
                    self.document.nodes[i].parent
                };
            }
            found
        };
        if self.cache.len() < 32_768 {
            self.cache.insert((group, part, index), result);
        }
        Ok(result)
    }
    fn matches(&mut self, index: usize) -> Result<bool, String> {
        for group in 0..self.groups.len() {
            if self.part(group, self.groups[group].len() - 1, index)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
impl Document {
    pub fn web_query_selector(
        &self,
        root: u64,
        selector: &str,
        first_only: bool,
    ) -> Result<Vec<u64>, String> {
        let root = self.web_index(root)?;
        if self.nodes[root].tag == "#text" {
            return Err("selector query requires an element or document".into());
        }
        let mut matcher = Matcher::new(self, root, selector)?;
        let mut pending: Vec<_> = self.nodes[root].children.iter().rev().copied().collect();
        let mut found = vec![];
        while let Some(i) = pending.pop() {
            matcher.charge(0)?;
            if self.nodes[i].parser_pending {
                continue;
            }
            if matcher.matches(i)? {
                found.push(self.id(i));
                if first_only {
                    break;
                }
            }
            pending.extend(self.nodes[i].children.iter().rev().copied());
        }
        Ok(found)
    }
    pub fn web_matches_selector(
        &self,
        node: u64,
        selector: &str,
        closest: bool,
    ) -> Result<Option<u64>, String> {
        let index = self.web_index(node)?;
        if self.nodes[index].tag.starts_with('#') {
            return Err("selector matching requires an element".into());
        }
        let mut matcher = Matcher::new(self, index, selector)?;
        let mut current = Some(index);
        while let Some(i) = current {
            if matcher.matches(i)? {
                return Ok(Some(self.id(i)));
            }
            if !closest {
                break;
            }
            current = self.nodes[i].parent;
        }
        Ok(None)
    }
}
