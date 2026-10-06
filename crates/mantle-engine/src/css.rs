use crate::{
    calc::{CalcPass, is_calc},
    dom::Node,
};
use cssparser::{Parser, Token, parse_important};
use mantle_css_calc::CalcValue;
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
    pub font_weight: f32,
    pub font_variations: Vec<crate::FontVariation>,
    pub spatial_weight: Option<std::sync::Arc<mantle_css_calc::CalcProgram>>,
    pub text_align: String,
    pub direction: String,
    pub font_family: Vec<String>,
    line_height: LineHeight,
}
#[derive(Clone, Copy)]
enum LineHeight {
    Normal,
    Number(f32),
    Pixels(f32),
}
impl Computed {
    pub fn used_line_height(&self) -> f32 {
        match self.line_height {
            LineHeight::Normal => -1.0,
            LineHeight::Number(n) => n * self.font_size,
            LineHeight::Pixels(n) => n,
        }
    }
    pub fn text_style(&self) -> crate::TextStyle {
        crate::TextStyle {
            font_size: self.font_size,
            bold: self.bold,
            font_weight: self.font_weight,
            font_variations: self.font_variations.clone(),
            text_align: self.text_align.clone(),
            direction: self.direction.clone(),
            font_family: self.font_family.clone(),
            line_height: self.used_line_height(),
        }
    }
}
#[derive(Clone, Copy)]
struct LengthContext<'a> {
    font: f32,
    root: f32,
    width: f32,
    height: f32,
    validating: bool,
    node: u64,
    calc: Option<&'a CalcPass<'a>>,
}
impl Default for LengthContext<'_> {
    fn default() -> Self {
        Self {
            font: 16.0,
            root: 16.0,
            width: 800.0,
            height: 600.0,
            validating: false,
            node: 0,
            calc: None,
        }
    }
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
            font_weight: 400.0,
            font_variations: vec![],
            spatial_weight: None,
            text_align: "start".into(),
            direction: "ltr".into(),
            font_family: vec!["system-ui".into()],
            line_height: LineHeight::Normal,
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
    let source = crate::css_source::mask_calc_line_comments(source);
    let mut parser = Parser::new(&source);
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
    let source = crate::css_source::mask_calc_line_comments(source);
    let mut parser = Parser::new(&source);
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
            match parser.next_including_whitespace().cloned() {
                Ok(Token::Semicolon) => {
                    end = position;
                    break;
                }
                Ok(
                    Token::Function(_)
                    | Token::ParenthesisBlock
                    | Token::SquareBracketBlock
                    | Token::CurlyBracketBlock,
                ) => {
                    skip_nested(&mut parser);
                }
                _ => {}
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
        if apply(
            &mut trial,
            &name,
            value,
            LengthContext {
                validating: true,
                ..Default::default()
            },
            &Computed::default(),
        ) {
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
            Ok(
                Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock,
            ) => {
                start.get_or_insert(position);
                skip_nested(&mut parser);
                end = parser.position();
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

fn skip_nested(parser: &mut Parser<'_>) {
    let _: Result<(), cssparser::ParseError<()>> = parser.parse_nested_block(|body| {
        while body.next_including_whitespace_and_comments().is_ok() {}
        Ok(())
    });
}
fn components(value: &str) -> Vec<&str> {
    let mut parser = Parser::new(value);
    let mut result = vec![];
    while !parser.is_exhausted() {
        parser.skip_whitespace();
        let start = parser.position();
        let token = parser.next().cloned();
        if matches!(
            token,
            Ok(Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock)
        ) {
            skip_nested(&mut parser);
        }
        if token.is_err() {
            break;
        }
        result.push(parser.slice(start..parser.position()));
    }
    result
}

fn cascade(
    style: &mut Computed,
    declarations: &[Declaration],
    important: bool,
    budget: &mut usize,
    context: LengthContext<'_>,
    parent: &Computed,
    font_pass: bool,
) -> Result<(), String> {
    for declaration in declarations
        .iter()
        .filter(|d| d.important == important && (d.name == "font-size") == font_pass)
    {
        *budget = budget
            .checked_sub(1 + declaration.name.len() + declaration.value.len())
            .ok_or("CSS cascade complexity limit exceeded")?;
        // Invalid declarations are atomic, including shorthands and values that
        // exceed resource bounds after relative-unit resolution.
        let mut candidate = style.clone();
        if let Some(calc) = context.calc {
            calc.begin_declaration();
        }
        if apply(
            &mut candidate,
            &declaration.name,
            &declaration.value,
            context,
            parent,
        ) {
            *style = candidate;
            if let Some(calc) = context.calc {
                calc.applied(context.node, &declaration.name, &declaration.value);
            }
        } else if declaration.value.to_ascii_lowercase().contains("calc(")
            && let Some(calc) = context.calc
            && !calc.deferred_declaration()
        {
            calc.diagnose(format!(
                "CSS calc value is invalid for {}; previous value retained",
                declaration.name
            ));
        }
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
    width: f32,
    height: f32,
    calc: &CalcPass<'_>,
    generation: u64,
    diagnostics: &mut Vec<String>,
) -> Result<Vec<Computed>, String> {
    calc.begin_cascade();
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
    let initial = Computed::default();
    let mut root_font = 16.0;
    for (index, node) in nodes.iter().enumerate() {
        let parent = node.parent.map_or(&initial, |parent| &styles[parent]);
        let mut style = Computed::default();
        if let Some(parent) = node.parent {
            style.font_size = styles[parent].font_size;
            style.bold = styles[parent].bold;
            style.font_weight = styles[parent].font_weight;
            style
                .font_variations
                .clone_from(&styles[parent].font_variations);
            style
                .spatial_weight
                .clone_from(&styles[parent].spatial_weight);
            style.color = styles[parent].color;
            style.text_align.clone_from(&styles[parent].text_align);
            style.direction.clone_from(&styles[parent].direction);
            style.font_family.clone_from(&styles[parent].font_family);
            style.line_height = styles[parent].line_height;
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
                style.font_weight = 700.0;
                style.spatial_weight = None;
                style.layout.margin.top = length(16.0);
                style.layout.margin.bottom = length(10.0);
            }
            "strong" | "b" => {
                style.bold = true;
                style.font_weight = 700.0;
                style.spatial_weight = None;
            }
            "small" => style.font_size *= 0.8,
            "button" => {
                // Preserve the platform button presentation as a UA default;
                // author declarations and explicit inheritance override it.
                style.text_align = "center".into();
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
            // Font size is computed first regardless of declaration order.
            // Its em/% basis is the parent; every other em basis is this node.
            for font_pass in [true, false] {
                let context = LengthContext {
                    font: if font_pass {
                        parent.font_size
                    } else {
                        style.font_size
                    },
                    root: if node.tag == "html" && font_pass {
                        16.0
                    } else if node.tag == "html" {
                        style.font_size
                    } else {
                        root_font
                    },
                    width,
                    height,
                    validating: false,
                    node: (generation << 14) | (index as u64 + 1),
                    calc: Some(calc),
                };
                for important in [false, true] {
                    for (_, _, rule) in &matching {
                        cascade(
                            &mut style,
                            &rule.declarations,
                            important,
                            &mut budget,
                            context,
                            parent,
                            font_pass,
                        )?;
                    }
                    cascade(
                        &mut style,
                        &inline,
                        important,
                        &mut budget,
                        context,
                        parent,
                        font_pass,
                    )?;
                }
            }
            if node.attrs.contains_key("hidden") {
                style.layout.display = Display::None;
            }
        }
        if node.tag == "html" {
            root_font = style.font_size;
        }
        // Unitless line heights inherit as a multiplier; guard the final used
        // value after the descendant's font-size has been computed.
        if style.used_line_height() > 100_000.0 {
            note(
                diagnostics,
                "computed line-height exceeds 100000px limit; using normal",
            );
            style.line_height = LineHeight::Normal;
        }
        styles.push(style);
    }
    Ok(styles)
}

fn dimension(value: &str, context: LengthContext<'_>) -> Option<Dimension> {
    if is_calc(value) {
        let (px, percent) = calc_coefficients(value, context)?;
        return Some(if percent == 0.0 {
            length(px.max(0.0) as f32)
        } else {
            Dimension::calc(context.calc?.arena.insert(px, percent, true))
        });
    }
    if value == "auto" {
        return Some(auto());
    }
    if let Some(n) = percentage(value, false) {
        return Some(percent(n));
    }
    px(value, context).map(length)
}
fn spacing(value: &str, context: LengthContext<'_>) -> Option<LengthPercentageAuto> {
    if is_calc(value) {
        let (px, percent) = calc_coefficients(value, context)?;
        return Some(if percent == 0.0 {
            length(px as f32)
        } else {
            LengthPercentageAuto::calc(context.calc?.arena.insert(px, percent, false))
        });
    }
    if value == "auto" {
        return Some(auto());
    }
    if let Some(n) = percentage(value, true) {
        return Some(percent(n));
    }
    signed_px(value, context).map(length)
}
fn size_constraint(value: &str, context: LengthContext<'_>) -> Option<LengthPercentageAuto> {
    if is_calc(value) {
        let (px, percent) = calc_coefficients(value, context)?;
        return Some(if percent == 0.0 {
            length(px.max(0.0) as f32)
        } else {
            LengthPercentageAuto::calc(context.calc?.arena.insert(px, percent, true))
        });
    }
    spacing(value, context)
}
fn padding(value: &str, context: LengthContext<'_>) -> Option<LengthPercentage> {
    if is_calc(value) {
        let (px, percent) = calc_coefficients(value, context)?;
        return Some(if percent == 0.0 {
            length(px.max(0.0) as f32)
        } else {
            LengthPercentage::calc(context.calc?.arena.insert(px, percent, true))
        });
    }
    if let Some(n) = percentage(value, false) {
        return Some(percent(n));
    }
    px(value, context).map(length)
}
fn calc_value(value: &str, context: LengthContext<'_>) -> Option<CalcValue> {
    context.calc?.evaluate(
        value,
        context.font,
        context.root,
        context.width,
        context.height,
        context.node,
    )
}
fn calc_coefficients(value: &str, context: LengthContext<'_>) -> Option<(f64, f64)> {
    // Validation never executes guest code or puts a dummy handle into Taffy.
    if context.validating {
        return Some((16.0, 0.0));
    }
    let CalcValue::Length { px, percent } = calc_value(value, context)? else {
        return None;
    };
    Some((px, percent))
}
fn scalar(value: &str, context: LengthContext<'_>) -> Option<f32> {
    if is_calc(value) {
        if context.validating {
            return Some(1.0);
        }
        if let CalcValue::Number(number) = calc_value(value, context)? {
            return Some(number as f32);
        }
        return None;
    }
    value.parse::<f32>().ok().filter(|n| n.is_finite())
}
fn font_length(value: &str, context: LengthContext<'_>) -> Option<f32> {
    if is_calc(value) {
        if context.validating {
            return Some(16.0);
        }
        let CalcValue::Length { px, percent } = calc_value(value, context)? else {
            return None;
        };
        let used = px + percent * f64::from(context.font);
        return (used.is_finite() && (0.0..=100_000.0).contains(&used)).then_some(used as f32);
    }
    percentage(value, false)
        .map(|n| {
            if context.validating {
                n
            } else {
                n * context.font
            }
        })
        .or_else(|| px(value, context))
}
fn percentage(value: &str, signed: bool) -> Option<f32> {
    let n = value.strip_suffix('%')?.parse::<f32>().ok()?;
    (n.is_finite() && n.abs() <= 10_000.0 && (signed || n >= 0.0)).then_some(n / 100.0)
}
fn signed_px(value: &str, context: LengthContext<'_>) -> Option<f32> {
    if is_calc(value) {
        if context.validating {
            return Some(16.0);
        }
        let CalcValue::Length { px, percent } = calc_value(value, context)? else {
            return None;
        };
        return (percent == 0.0).then_some(px as f32);
    }
    let mut parser = Parser::new(value);
    let (number, unit) = match parser.next().ok()? {
        Token::Dimension { value, unit, .. } => (*value, unit.to_ascii_lowercase()),
        Token::Number { value, .. } if *value == 0.0 => (0.0, "px".into()),
        _ => return None,
    };
    parser.expect_exhausted().ok()?;
    if !number.is_finite() || number.abs() > 100_000.0 {
        return None;
    }
    let multiplier = match unit.as_str() {
        "px" => 1.0,
        "em" => context.font,
        "rem" => context.root,
        "vw" => context.width / 100.0,
        "vh" => context.height / 100.0,
        "vmin" => context.width.min(context.height) / 100.0,
        "vmax" => context.width.max(context.height) / 100.0,
        _ => return None,
    };
    let result = if context.validating && unit != "px" {
        number
    } else {
        number * multiplier
    };
    (result.is_finite() && result.abs() <= 100_000.0).then_some(result)
}
fn px(value: &str, context: LengthContext<'_>) -> Option<f32> {
    signed_px(value, context).filter(|v| *v >= 0.0)
}
fn families(value: &str) -> Option<Vec<String>> {
    let mut parser = Parser::new(value);
    let mut result = vec![];
    let mut words = vec![];
    let mut quoted = false;
    loop {
        let token = parser.next().cloned();
        let comma = matches!(token, Ok(Token::Comma));
        match token {
            Ok(Token::Ident(word)) if !quoted => words.push(word.to_string()),
            Ok(Token::QuotedString(word)) if words.is_empty() => {
                words.push(word.to_string());
                quoted = true;
            }
            Ok(Token::Comma) | Err(_) => {
                let family = words.join(" ");
                if family.is_empty()
                    || family.len() > 128
                    || family.chars().any(char::is_control)
                    || (!quoted
                        && matches!(
                            family.to_ascii_lowercase().as_str(),
                            "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "default"
                        ))
                {
                    return None;
                }
                result.push(family);
                if result.len() > 8 {
                    return None;
                }
                words.clear();
                quoted = false;
                if !comma {
                    break;
                }
                // A trailing comma is invalid, even with trailing whitespace.
                if parser.is_exhausted() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(result)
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
fn apply(
    style: &mut Computed,
    name: &str,
    value: &str,
    context: LengthContext<'_>,
    parent: &Computed,
) -> bool {
    macro_rules! val {
        ($expr:expr) => {
            match $expr {
                Some(v) => v,
                None => return false,
            }
        };
    }
    let value = value.trim();
    let keyword = value.to_ascii_lowercase();
    if matches!(keyword.as_str(), "inherit" | "initial" | "unset") {
        let initial = Computed::default();
        let inherited = if keyword == "initial" {
            &initial
        } else {
            parent
        };
        match name {
            "font-size" => style.font_size = inherited.font_size,
            "font-weight" => {
                style.bold = inherited.bold;
                style.font_weight = inherited.font_weight;
                style.spatial_weight.clone_from(&inherited.spatial_weight);
            }
            "font-variation-settings" => {
                style.font_variations.clone_from(&inherited.font_variations)
            }
            "text-align" => style.text_align.clone_from(&inherited.text_align),
            "direction" => style.direction.clone_from(&inherited.direction),
            "font-family" => style.font_family.clone_from(&inherited.font_family),
            "line-height" => style.line_height = inherited.line_height,
            _ => return false,
        }
        return true;
    }
    match name {
        "display" => {
            style.layout.display = match value {
                "block" => Display::Block,
                "flex" => Display::Flex,
                "none" => Display::None,
                _ => return false,
            }
        }
        "width" => style.layout.size.width = val!(dimension(value, context)),
        "height" => style.layout.size.height = val!(dimension(value, context)),
        "min-width" => style.layout.min_size.width = val!(size_constraint(value, context)),
        "min-height" => style.layout.min_size.height = val!(size_constraint(value, context)),
        "max-width" => style.layout.max_size.width = val!(size_constraint(value, context)),
        "max-height" => style.layout.max_size.height = val!(size_constraint(value, context)),
        "margin" => {
            style.layout.margin = val!(
                components(value)
                    .into_iter()
                    .map(|part| spacing(part, context))
                    .collect::<Option<Vec<_>>>()
                    .and_then(rect)
            )
        }
        "margin-top" => style.layout.margin.top = val!(spacing(value, context)),
        "margin-right" => style.layout.margin.right = val!(spacing(value, context)),
        "margin-bottom" => style.layout.margin.bottom = val!(spacing(value, context)),
        "margin-left" => style.layout.margin.left = val!(spacing(value, context)),
        "padding" => {
            style.layout.padding = val!(
                components(value)
                    .into_iter()
                    .map(|part| padding(part, context))
                    .collect::<Option<Vec<_>>>()
                    .and_then(rect)
            )
        }
        "padding-top" => style.layout.padding.top = val!(padding(value, context)),
        "padding-right" => style.layout.padding.right = val!(padding(value, context)),
        "padding-bottom" => style.layout.padding.bottom = val!(padding(value, context)),
        "padding-left" => style.layout.padding.left = val!(padding(value, context)),
        "background" | "background-color" => style.background = val!(color(value)),
        "color" => style.color = val!(color(value)),
        "border-color" => style.border_color = val!(color(value)),
        "border-width" => {
            style.border_width = val!(px(value, context));
            style.layout.border = Rect::length(style.border_width);
        }
        "border-radius" => style.radius = val!(px(value, context)),
        "border" => {
            let tokens = components(value);
            if tokens.len() != 3 || tokens[1] != "solid" {
                return false;
            }
            style.border_width = val!(px(tokens[0], context));
            style.border_color = val!(color(tokens[2]));
            style.layout.border = Rect::length(style.border_width);
        }
        "font-size" => {
            let size = val!(font_length(value, context));
            if (!context.validating || keyword.ends_with("px") || size == 0.0)
                && !(1.0..=512.0).contains(&size)
            {
                return false;
            }
            style.font_size = size;
        }
        "text-align" => {
            if !matches!(
                keyword.as_str(),
                "left" | "right" | "center" | "start" | "end" | "justify"
            ) {
                return false;
            }
            style.text_align = keyword;
        }
        "direction" => {
            if !matches!(keyword.as_str(), "ltr" | "rtl") {
                return false;
            }
            style.direction = keyword;
        }
        "font-family" => style.font_family = val!(families(value)),
        "line-height" => {
            style.line_height = if keyword == "normal" {
                LineHeight::Normal
            } else if let Some(number) = scalar(value, context) {
                if !number.is_finite()
                    || !(0.0..=100_000.0).contains(&number)
                    || (!context.validating && number * context.font > 100_000.0)
                {
                    return false;
                }
                LineHeight::Number(number)
            } else {
                let pixels = val!(font_length(value, context));
                if pixels > 100_000.0 {
                    return false;
                }
                LineHeight::Pixels(pixels)
            };
        }
        "font-weight" => {
            if is_calc(value) && context.validating {
                return true;
            }
            if is_calc(value) {
                let program = val!(context.calc.and_then(|calc| calc.compile(value)));
                if program.uses_geometry() || program.uses_time() {
                    if program.kind() != mantle_css_calc::CalcKind::Number {
                        return false;
                    }
                    if !context
                        .calc
                        .is_some_and(|calc| calc.retain_spatial(&program))
                    {
                        return false;
                    }
                    style.spatial_weight = Some(program);
                    return true;
                }
            }
            let weight = match keyword.as_str() {
                "normal" => 400.0,
                "bold" => 700.0,
                "bolder" => {
                    if parent.font_weight < 350.0 {
                        400.0
                    } else if parent.font_weight < 550.0 {
                        700.0
                    } else {
                        900.0
                    }
                }
                "lighter" => {
                    if parent.font_weight < 550.0 {
                        100.0
                    } else if parent.font_weight < 750.0 {
                        400.0
                    } else {
                        700.0
                    }
                }
                _ => val!(scalar(value, context)),
            };
            if !(1.0..=1000.0).contains(&weight) {
                return false;
            }
            style.font_weight = weight;
            style.bold = weight >= 600.0;
            style.spatial_weight = None;
        }
        "font-variation-settings" => style.font_variations = val!(font_variations(value)),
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
            let n = val!(scalar(value, context).filter(|n| (0.0..=1000.0).contains(n)));
            if name == "flex-grow" {
                style.layout.flex_grow = n;
            } else {
                style.layout.flex_shrink = n;
            }
        }
        "flex-basis" => style.layout.flex_basis = val!(dimension(value, context)),
        "gap" => {
            let parts = val!(
                components(value)
                    .into_iter()
                    .map(|part| padding(part, context))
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

fn font_variations(value: &str) -> Option<Vec<crate::FontVariation>> {
    if value.eq_ignore_ascii_case("normal") {
        return Some(vec![]);
    }
    let mut parser = Parser::new(value);
    let mut values = vec![];
    loop {
        let tag = match parser.next().ok()? {
            Token::QuotedString(tag)
                if tag.len() == 4 && tag.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) =>
            {
                tag.to_string()
            }
            _ => return None,
        };
        let value = match parser.next().ok()? {
            Token::Number { value, .. } if value.is_finite() && value.abs() <= 100_000.0 => *value,
            _ => return None,
        };
        if let Some(previous) = values
            .iter_mut()
            .find(|previous: &&mut crate::FontVariation| previous.tag == tag)
        {
            previous.value = value;
        } else {
            values.push(crate::FontVariation { tag, value });
        }
        if values.len() > 16 {
            return None;
        }
        if parser.is_exhausted() {
            break;
        }
        parser.expect_comma().ok()?;
    }
    Some(values)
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
