use crate::dom::Node;
use cssparser::{Parser, Token, parse_important};
use std::{collections::HashSet, rc::Rc};
use taffy::{
    geometry::Point,
    prelude::*,
    style::{BoxSizing, Overflow},
};
type Specificity = (u16, u16, u16);

#[derive(Clone)]
pub(crate) struct Rule {
    selector: Vec<Compound>,
    specificity: (u16, u16, u16),
    // Selector lists share one declaration block instead of expanding its text
    // once for every comma-separated selector.
    declarations: Rc<[Declaration]>,
}
pub(crate) struct Declaration {
    name: String,
    value: String,
    important: bool,
}
#[derive(Clone, Default)]
struct Compound {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
}
#[derive(Clone)]
pub(crate) struct Computed {
    pub layout: Style,
    pub color: [f32; 4],
    pub background: [f32; 4],
    pub border_color: [f32; 4],
    pub border_width: f32,
    pub radius: f32,
    pub font_size: f32,
    pub bold: bool,
}
impl Default for Computed {
    fn default() -> Self {
        Self {
            layout: Style {
                display: Display::Block,
                box_sizing: BoxSizing::ContentBox,
                ..Default::default()
            },
            color: [0.08, 0.09, 0.12, 1.0],
            background: [0.0; 4],
            border_color: [0.0, 0.0, 0.0, 1.0],
            border_width: 0.0,
            radius: 0.0,
            font_size: 16.0,
            bold: false,
        }
    }
}
fn note(diagnostics: &mut Vec<String>, message: impl Into<String>) {
    let message: String = message.into().chars().take(512).collect();
    if diagnostics.len() < 100 && !diagnostics.contains(&message) {
        diagnostics.push(message);
    }
}

pub(crate) fn parse_stylesheet(
    source: &str,
    diagnostics: &mut Vec<String>,
) -> Result<Vec<Rule>, String> {
    if source.len() > 256 * 1024 {
        return Err("stylesheet exceeds 256 KiB limit".into());
    }
    let mut parser = Parser::new(source);
    let mut rules = vec![];
    while !parser.is_exhausted() {
        let start = parser.position();
        let mut found = false;
        while !parser.is_exhausted() {
            let end = parser.position();
            match parser.next_including_whitespace().cloned() {
                Ok(Token::CurlyBracketBlock) => {
                    let selector = parser.slice(start..end).trim().to_string();
                    let body: Result<String, cssparser::ParseError<()>> = parser
                        .parse_nested_block(|body| {
                            let start = body.position();
                            while body.next_including_whitespace().is_ok() {}
                            Ok(body.slice_from(start).to_string())
                        });
                    let body = body.map_err(|_| "malformed CSS rule")?;
                    if selector.starts_with('@') {
                        note(
                            diagnostics,
                            format!(
                                "unsupported CSS at-rule: {}",
                                selector.split_whitespace().next().unwrap_or("@")
                            ),
                        );
                    } else {
                        let declarations: Rc<[Declaration]> =
                            parse_declarations(&body, diagnostics)?.into();
                        for selector in selector.split(',') {
                            if rules.len() >= 1024 {
                                return Err("stylesheet rule limit 1024 exceeded".into());
                            }
                            match parse_selector(selector.trim()) {
                                Ok((selector, specificity)) => rules.push(Rule {
                                    selector,
                                    specificity,
                                    declarations: declarations.clone(),
                                }),
                                Err(e) => note(diagnostics, e),
                            }
                        }
                    }
                    found = true;
                    break;
                }
                Ok(Token::Semicolon) => {
                    note(diagnostics, "unsupported CSS statement or at-rule");
                    found = true;
                    break;
                }
                Err(_) => break,
                _ => {}
            }
        }
        if !found {
            note(diagnostics, "ignored incomplete CSS rule");
            break;
        }
    }
    Ok(rules)
}
pub(crate) fn parse_declarations(
    source: &str,
    diagnostics: &mut Vec<String>,
) -> Result<Vec<Declaration>, String> {
    let mut parser = Parser::new(source);
    let mut result = vec![];
    while !parser.is_exhausted() {
        let name = match parser.next().cloned() {
            Ok(Token::Ident(name)) => name.to_ascii_lowercase(),
            Ok(Token::Semicolon) => continue,
            _ => {
                note(diagnostics, "ignored malformed CSS declaration");
                break;
            }
        };
        if parser.expect_colon().is_err() {
            note(diagnostics, "CSS declaration is missing ':'");
            break;
        }
        let start = parser.position();
        let mut end = start;
        while !parser.is_exhausted() {
            let position = parser.position();
            if matches!(parser.next_including_whitespace(), Ok(Token::Semicolon)) {
                end = position;
                break;
            }
            end = parser.position();
        }
        let value = parser.slice(start..end).trim();
        if name.len() > 128 || value.len() > 1024 {
            note(
                diagnostics,
                "CSS declaration name/value exceeds 128/1024 byte limit; declaration ignored",
            );
            continue;
        }
        let Some((value, important)) = declaration_priority(value) else {
            note(diagnostics, "malformed CSS !important; declaration ignored");
            continue;
        };
        let mut trial = Computed::default();
        if apply(&mut trial, &name, value) {
            result.push(Declaration {
                name,
                value: value.into(),
                important,
            });
        } else {
            note(
                diagnostics,
                format!("unsupported CSS declaration: {name}: {value}"),
            );
        }
        if result.len() > 128 {
            return Err("CSS declarations per rule exceed 128".into());
        }
    }
    Ok(result)
}

// Only a trailing top-level `!` followed by the identifier `important` changes
// priority. Tokenization keeps comments and quoted exclamation marks from being
// mistaken for the marker, and accepts CSS identifier escapes/case folding.
fn declaration_priority(value: &str) -> Option<(&str, bool)> {
    let mut parser = Parser::new(value);
    let mut start = None;
    let mut end = parser.position();
    loop {
        let state = parser.state();
        let position = parser.position();
        match parser.next_including_whitespace_and_comments() {
            Ok(Token::WhiteSpace(_) | Token::Comment(_)) => {}
            Ok(Token::Delim('!')) => {
                parser.reset(&state);
                parse_important(&mut parser).ok()?;
                parser.expect_exhausted().ok()?;
                return Some((parser.slice(start?..end), true));
            }
            Ok(_) => {
                start.get_or_insert(position);
                end = parser.position();
            }
            Err(_) => break,
        }
    }
    Some((parser.slice(start?..end), false))
}

fn cascade(
    style: &mut Computed,
    declarations: &[Declaration],
    important: bool,
    budget: &mut usize,
) -> Result<(), String> {
    for declaration in declarations.iter().filter(|d| d.important == important) {
        *budget = budget
            .checked_sub(1 + declaration.name.len() + declaration.value.len())
            .ok_or("CSS cascade complexity limit exceeded")?;
        apply(style, &declaration.name, &declaration.value);
    }
    Ok(())
}
fn parse_selector(source: &str) -> Result<(Vec<Compound>, Specificity), String> {
    if source.len() > 1024 {
        return Err("CSS selector exceeds 1024 bytes".into());
    }
    let mut parser = Parser::new(source);
    let mut parts = vec![];
    let mut part = Compound::default();
    let mut used = false;
    let mut specificity = (0, 0, 0);
    while let Ok(token) = parser.next_including_whitespace().cloned() {
        match token {
            Token::WhiteSpace(_) => {
                if used {
                    parts.push(std::mem::take(&mut part));
                    used = false;
                }
            }
            Token::Ident(name) if part.tag.is_none() => {
                part.tag = Some(name.to_ascii_lowercase());
                specificity.2 += 1;
                used = true;
            }
            Token::Delim('*') if part.tag.is_none() => {
                used = true;
            }
            Token::IDHash(id) => {
                part.ids.push(id.to_string());
                specificity.0 += 1;
                used = true;
            }
            Token::Delim('.') => {
                part.classes.push(
                    parser
                        .expect_ident()
                        .map_err(|_| "invalid CSS class selector")?
                        .to_string(),
                );
                specificity.1 += 1;
                used = true;
            }
            _ => return Err(format!("unsupported CSS selector: {source}")),
        }
        if parts.len() > 8 || specificity.0 + specificity.1 + specificity.2 > 32 {
            return Err("CSS selector complexity limit exceeded".into());
        }
    }
    if used {
        parts.push(part);
    }
    if parts.is_empty() {
        return Err("empty CSS selector ignored".into());
    }
    Ok((parts, specificity))
}
fn compound_matches(compound: &Compound, node: &Node, classes: &HashSet<&str>) -> bool {
    compound.tag.as_ref().is_none_or(|tag| tag == &node.tag)
        && compound
            .ids
            .iter()
            .all(|id| node.attrs.get("id") == Some(id))
        && compound
            .classes
            .iter()
            .all(|class| classes.contains(class.as_str()))
}
fn matches(
    rule: &Rule,
    nodes: &[Node],
    classes: &[HashSet<&str>],
    index: usize,
    budget: &mut usize,
) -> Result<bool, String> {
    let mut index = Some(index);
    for (part, compound) in rule.selector.iter().rev().enumerate() {
        let mut matched = false;
        while let Some(current) = index {
            *budget = budget
                .checked_sub(
                    1 + compound.tag.as_ref().map_or(0, String::len)
                        + compound.ids.iter().map(String::len).sum::<usize>()
                        + compound.classes.iter().map(String::len).sum::<usize>(),
                )
                .ok_or("CSS matching complexity limit exceeded")?;
            let node = &nodes[current];
            index = node.parent;
            if compound_matches(compound, node, &classes[current]) {
                matched = true;
                break;
            }
            if part == 0 {
                return Ok(false);
            }
        }
        if !matched {
            return Ok(false);
        }
    }
    Ok(true)
}
pub(crate) fn compute(
    nodes: &[Node],
    rules: &[Rule],
    diagnostics: &mut Vec<String>,
) -> Result<Vec<Computed>, String> {
    let mut styles: Vec<Computed> = vec![];
    let mut budget = 2_000_000usize;
    // Hash each class token only once per layout, borrowing the DOM attribute.
    // A long class attribute must not be rescanned once per selector/rule.
    let mut classes = Vec::with_capacity(nodes.len());
    for node in nodes {
        let value = if node.alive {
            node.attrs.get("class").map(String::as_str).unwrap_or("")
        } else {
            ""
        };
        budget = budget
            .checked_sub(value.len())
            .ok_or("CSS class indexing complexity limit exceeded")?;
        classes.push(value.split_ascii_whitespace().collect::<HashSet<_>>());
    }
    for (index, node) in nodes.iter().enumerate() {
        let mut style = Computed::default();
        if let Some(parent) = node.parent {
            style.font_size = styles[parent].font_size;
            style.bold = styles[parent].bold;
            style.color = styles[parent].color;
        }
        match node.tag.as_str() {
            "head" | "title" | "style" | "script" | "link" | "meta" | "template" => {
                style.layout.display = Display::None
            }
            "body" => style.layout.margin = Rect::length(8.0),
            "p" => {
                style.layout.margin.top = length(12.0);
                style.layout.margin.bottom = length(12.0);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                style.font_size = match node.tag.as_str() {
                    "h1" => 32.0,
                    "h2" => 26.0,
                    "h3" => 22.0,
                    _ => 18.0,
                };
                style.bold = true;
                style.layout.margin.top = length(16.0);
                style.layout.margin.bottom = length(10.0);
            }
            "strong" | "b" => style.bold = true,
            "small" => style.font_size *= 0.8,
            "button" => {
                style.background = [0.91, 0.92, 0.95, 1.0];
                style.radius = 6.0;
                style.layout.padding = Rect {
                    left: length(12.0),
                    right: length(12.0),
                    top: length(6.0),
                    bottom: length(6.0),
                };
            }
            "input" => {
                style.background = [1.0; 4];
                style.border_color = [0.65, 0.65, 0.7, 1.0];
                style.border_width = 1.0;
                style.layout.border = Rect::length(1.0);
                style.radius = 4.0;
                style.layout.size.width = length(240.0);
                style.layout.size.height = length(32.0);
            }
            "a" => style.color = [0.08, 0.3, 0.85, 1.0],
            _ => {}
        }
        if !node.tag.starts_with('#') && node.alive {
            let mut matching = vec![];
            for (order, rule) in rules.iter().enumerate() {
                if matches(rule, nodes, &classes, index, &mut budget)? {
                    matching.push((rule.specificity, order, rule));
                }
            }
            matching.sort_by_key(|(specificity, order, _)| (*specificity, *order));
            let inline = node
                .attrs
                .get("style")
                .map(|source| parse_declarations(source, diagnostics))
                .transpose()?
                .unwrap_or_default();
            // Each priority tier follows specificity/source order, with inline
            // declarations last. Applying the important tier second also gives
            // shorthands and their longhands the correct relative priority.
            for important in [false, true] {
                for (_, _, rule) in &matching {
                    cascade(&mut style, &rule.declarations, important, &mut budget)?;
                }
                cascade(&mut style, &inline, important, &mut budget)?;
            }
            if node.attrs.contains_key("hidden") {
                style.layout.display = Display::None;
            }
        }
        styles.push(style);
    }
    Ok(styles)
}

fn dimension(value: &str) -> Option<Dimension> {
    if value == "auto" {
        return Some(auto());
    }
    if let Some(n) = value.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()) {
        return (n.is_finite() && (0.0..=10_000.0).contains(&n)).then(|| percent(n / 100.0));
    }
    px(value).map(length)
}
fn spacing(value: &str) -> Option<LengthPercentageAuto> {
    if value == "auto" {
        return Some(auto());
    }
    if let Some(n) = value.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()) {
        return (n.is_finite() && n.abs() <= 10_000.0).then(|| percent(n / 100.0));
    }
    signed_px(value).map(length)
}
fn padding(value: &str) -> Option<LengthPercentage> {
    if let Some(n) = value.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()) {
        return (n.is_finite() && (0.0..=10_000.0).contains(&n)).then(|| percent(n / 100.0));
    }
    px(value).map(length)
}
fn signed_px(value: &str) -> Option<f32> {
    let text = value
        .strip_suffix("px")
        .or_else(|| (value == "0").then_some(value))?;
    text.parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && v.abs() <= 100_000.0)
}
fn px(value: &str) -> Option<f32> {
    signed_px(value).filter(|v| *v >= 0.0)
}
fn rect<T: Copy>(values: Vec<T>) -> Option<Rect<T>> {
    let (top, right, bottom, left) = match values.as_slice() {
        [a] => (*a, *a, *a, *a),
        [a, b] => (*a, *b, *a, *b),
        [a, b, c] => (*a, *b, *c, *b),
        [a, b, c, d] => (*a, *b, *c, *d),
        _ => return None,
    };
    Some(Rect {
        top,
        right,
        bottom,
        left,
    })
}
pub(crate) fn color(value: &str) -> Option<[f32; 4]> {
    let value = value.trim().to_ascii_lowercase();
    let rgb = match value.as_str() {
        "black" => [0.0, 0.0, 0.0, 1.0],
        "white" => [1.0, 1.0, 1.0, 1.0],
        "red" => [1.0, 0.0, 0.0, 1.0],
        "green" => [0.0, 0.5, 0.0, 1.0],
        "blue" => [0.0, 0.0, 1.0, 1.0],
        "gray" | "grey" => [0.5, 0.5, 0.5, 1.0],
        "transparent" => [0.0; 4],
        _ => {
            let hex = value.strip_prefix('#')?;
            let expanded = if hex.len() == 3 || hex.len() == 4 {
                hex.chars().flat_map(|c| [c, c]).collect::<String>()
            } else {
                hex.into()
            };
            if !matches!(expanded.len(), 6 | 8) || !expanded.is_ascii() {
                return None;
            }
            let mut result = [0.0, 0.0, 0.0, 1.0];
            for (i, component) in result.iter_mut().enumerate().take(expanded.len() / 2) {
                *component =
                    f32::from(u8::from_str_radix(&expanded[i * 2..i * 2 + 2], 16).ok()?) / 255.0;
            }
            result
        }
    };
    Some(rgb)
}
fn apply(style: &mut Computed, name: &str, value: &str) -> bool {
    macro_rules! val {
        ($expr:expr) => {
            match $expr {
                Some(v) => v,
                None => return false,
            }
        };
    }
    let value = value.trim();
    match name {
        "display" => {
            style.layout.display = match value {
                "block" => Display::Block,
                "flex" => Display::Flex,
                "none" => Display::None,
                _ => return false,
            }
        }
        "width" => style.layout.size.width = val!(dimension(value)),
        "height" => style.layout.size.height = val!(dimension(value)),
        "min-width" => style.layout.min_size.width = val!(spacing(value)),
        "min-height" => style.layout.min_size.height = val!(spacing(value)),
        "max-width" => style.layout.max_size.width = val!(spacing(value)),
        "max-height" => style.layout.max_size.height = val!(spacing(value)),
        "margin" => {
            style.layout.margin = val!(
                value
                    .split_whitespace()
                    .map(spacing)
                    .collect::<Option<Vec<_>>>()
                    .and_then(rect)
            )
        }
        "margin-top" => style.layout.margin.top = val!(spacing(value)),
        "margin-right" => style.layout.margin.right = val!(spacing(value)),
        "margin-bottom" => style.layout.margin.bottom = val!(spacing(value)),
        "margin-left" => style.layout.margin.left = val!(spacing(value)),
        "padding" => {
            style.layout.padding = val!(
                value
                    .split_whitespace()
                    .map(padding)
                    .collect::<Option<Vec<_>>>()
                    .and_then(rect)
            )
        }
        "padding-top" => style.layout.padding.top = val!(padding(value)),
        "padding-right" => style.layout.padding.right = val!(padding(value)),
        "padding-bottom" => style.layout.padding.bottom = val!(padding(value)),
        "padding-left" => style.layout.padding.left = val!(padding(value)),
        "background" | "background-color" => style.background = val!(color(value)),
        "color" => style.color = val!(color(value)),
        "border-color" => style.border_color = val!(color(value)),
        "border-width" => {
            style.border_width = val!(px(value));
            style.layout.border = Rect::length(style.border_width);
        }
        "border-radius" => style.radius = val!(px(value)),
        "border" => {
            let tokens: Vec<_> = value.split_whitespace().collect();
            if tokens.len() != 3 || tokens[1] != "solid" {
                return false;
            }
            style.border_width = val!(px(tokens[0]));
            style.border_color = val!(color(tokens[2]));
            style.layout.border = Rect::length(style.border_width);
        }
        "font-size" => {
            style.font_size = val!(px(value));
            if !(1.0..=512.0).contains(&style.font_size) {
                return false;
            }
        }
        "font-weight" => {
            style.bold = match value {
                "normal" | "400" => false,
                "bold" | "600" | "700" | "800" | "900" => true,
                _ => return false,
            }
        }
        "box-sizing" => {
            style.layout.box_sizing = match value {
                "border-box" => BoxSizing::BorderBox,
                "content-box" => BoxSizing::ContentBox,
                _ => return false,
            }
        }
        "overflow" => {
            let overflow = match value {
                "visible" => Overflow::Visible,
                "hidden" => Overflow::Hidden,
                "scroll" => Overflow::Scroll,
                "auto" => Overflow::Scroll,
                _ => return false,
            };
            style.layout.overflow = Point {
                x: overflow,
                y: overflow,
            };
        }
        "flex-direction" => {
            style.layout.flex_direction = match value {
                "row" => FlexDirection::Row,
                "column" => FlexDirection::Column,
                "row-reverse" => FlexDirection::RowReverse,
                "column-reverse" => FlexDirection::ColumnReverse,
                _ => return false,
            }
        }
        "flex-wrap" => {
            style.layout.flex_wrap = match value {
                "nowrap" => FlexWrap::NoWrap,
                "wrap" => FlexWrap::Wrap,
                _ => return false,
            }
        }
        "flex-grow" | "flex-shrink" => {
            let n = val!(
                value
                    .parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite() && (0.0..=1000.0).contains(n))
            );
            if name == "flex-grow" {
                style.layout.flex_grow = n;
            } else {
                style.layout.flex_shrink = n;
            }
        }
        "flex-basis" => style.layout.flex_basis = val!(dimension(value)),
        "gap" => {
            let parts = val!(
                value
                    .split_whitespace()
                    .map(padding)
                    .collect::<Option<Vec<_>>>()
            );
            match parts.as_slice() {
                [a] => {
                    style.layout.gap = Size {
                        width: *a,
                        height: *a,
                    }
                }
                [a, b] => {
                    style.layout.gap = Size {
                        width: *b,
                        height: *a,
                    }
                }
                _ => return false,
            }
        }
        "align-items" => {
            style.layout.align_items = Some(match value {
                "start" | "flex-start" => AlignItems::START,
                "end" | "flex-end" => AlignItems::END,
                "center" => AlignItems::CENTER,
                "stretch" => AlignItems::STRETCH,
                _ => return false,
            })
        }
        "justify-content" => {
            style.layout.justify_content = Some(match value {
                "start" | "flex-start" => JustifyContent::START,
                "end" | "flex-end" => JustifyContent::END,
                "center" => JustifyContent::CENTER,
                "space-between" => JustifyContent::SPACE_BETWEEN,
                "space-around" => JustifyContent::SPACE_AROUND,
                "space-evenly" => JustifyContent::SPACE_EVENLY,
                _ => return false,
            })
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_lists_share_declaration_storage() {
        // Valid but verbose values must not multiply their allocations by the
        // selector count. This exercises the largest accepted value boundary.
        let selectors = vec!["p"; 1024].join(",");
        let value = format!("{}1px", "0".repeat(1021));
        let css = format!("{selectors} {{width:{value}}}");
        let rules = parse_stylesheet(&css, &mut vec![]).unwrap();
        assert_eq!(rules.len(), 1024);
        assert_eq!(rules[0].declarations[0].value.len(), 1024);
        assert!(
            rules
                .iter()
                .all(|rule| Rc::ptr_eq(&rule.declarations, &rules[0].declarations))
        );
    }
}
