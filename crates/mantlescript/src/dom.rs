//! Lightweight DOM tree shared by the HTML parser, serializer and Mantlescript runtime.

use std::fmt::Write as _;

/// Index of a node inside [`Document::nodes`]. Node 0 is always the document root.
pub type NodeId = usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Element {
        name: String,
        attrs: Vec<(String, String)>,
    },
    Text(String),
    Comment(String),
    Doctype(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub nodes: Vec<Node>,
}

/// Elements that never have children or a closing tag.
pub const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                kind: NodeKind::Document,
                parent: None,
                children: Vec::new(),
            }],
        }
    }

    pub fn create_element(&mut self, name: &str) -> NodeId {
        self.nodes.push(Node {
            kind: NodeKind::Element {
                name: name.to_ascii_lowercase(),
                attrs: Vec::new(),
            },
            parent: None,
            children: Vec::new(),
        });
        self.nodes.len() - 1
    }

    pub fn create_text(&mut self, text: &str) -> NodeId {
        self.nodes.push(Node {
            kind: NodeKind::Text(text.to_owned()),
            parent: None,
            children: Vec::new(),
        });
        self.nodes.len() - 1
    }

    pub(crate) fn push_detached(&mut self, kind: NodeKind) -> NodeId {
        self.nodes.push(Node {
            kind,
            parent: None,
            children: Vec::new(),
        });
        self.nodes.len() - 1
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        self.detach(child);
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
    }

    pub fn detach(&mut self, node: NodeId) {
        if let Some(parent) = self.nodes[node].parent.take() {
            self.nodes[parent].children.retain(|&child| child != node);
        }
    }

    pub fn remove_children(&mut self, node: NodeId) {
        let children = std::mem::take(&mut self.nodes[node].children);
        for child in children {
            self.nodes[child].parent = None;
        }
    }

    pub fn tag_name(&self, node: NodeId) -> Option<&str> {
        match &self.nodes[node].kind {
            NodeKind::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn is_void(&self, node: NodeId) -> bool {
        self.tag_name(node)
            .is_some_and(|name| VOID_ELEMENTS.contains(&name))
    }

    pub fn attribute(&self, node: NodeId, name: &str) -> Option<&str> {
        match &self.nodes[node].kind {
            NodeKind::Element { attrs, .. } => attrs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str()),
            _ => None,
        }
    }

    pub fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
        if let NodeKind::Element { attrs, .. } = &mut self.nodes[node].kind {
            let name = name.to_ascii_lowercase();
            match attrs.iter_mut().find(|(key, _)| *key == name) {
                Some(entry) => entry.1 = value.to_owned(),
                None => attrs.push((name, value.to_owned())),
            }
        }
    }

    pub fn remove_attribute(&mut self, node: NodeId, name: &str) {
        if let NodeKind::Element { attrs, .. } = &mut self.nodes[node].kind {
            attrs.retain(|(key, _)| key != name);
        }
    }

    pub fn has_class(&self, node: NodeId, class: &str) -> bool {
        self.attribute(node, "class")
            .is_some_and(|classes| classes.split_whitespace().any(|c| c == class))
    }

    /// Depth-first pre-order traversal of `node` and its descendants.
    pub fn descendants(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            out.push(current);
            stack.extend(self.nodes[current].children.iter().rev().copied());
        }
        out
    }

    pub fn descendants_where(&self, node: NodeId, tag: &str) -> Vec<NodeId> {
        self.descendants(node)
            .into_iter()
            .filter(|&id| self.tag_name(id) == Some(tag))
            .collect()
    }

    pub fn text_content(&self, node: NodeId) -> String {
        let mut out = String::new();
        for id in self.descendants(node) {
            if let NodeKind::Text(text) = &self.nodes[id].kind {
                out.push_str(text);
            }
        }
        out
    }

    pub fn set_text_content(&mut self, node: NodeId, text: &str) {
        self.remove_children(node);
        if !text.is_empty() {
            let child = self.create_text(text);
            self.append_child(node, child);
        }
    }

    pub fn get_element_by_id(&self, id: &str) -> Option<NodeId> {
        (1..self.nodes.len()).find(|&node| self.attribute(node, "id") == Some(id))
    }

    pub fn query_selector_all(&self, selector: &str) -> Result<Vec<NodeId>, String> {
        let selector = CompoundSelector::parse(selector)?;
        Ok((1..self.nodes.len())
            .filter(|&node| selector.matches(self, node))
            .collect())
    }

    pub fn query_selector(&self, selector: &str) -> Result<Option<NodeId>, String> {
        Ok(self.query_selector_all(selector)?.first().copied())
    }

    pub fn inner_html(&self, node: NodeId) -> String {
        let mut out = String::new();
        for &child in &self.nodes[node].children {
            serialize_node(self, child, &mut out);
        }
        out
    }

    /// Serialize the whole document, including doctype.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        for &child in &self.nodes[0].children {
            serialize_node(self, child, &mut out);
        }
        out
    }
}

fn escape_text(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

fn serialize_node(document: &Document, node: NodeId, out: &mut String) {
    match &document.nodes[node].kind {
        NodeKind::Document => {}
        NodeKind::Text(text) => {
            let raw = document.nodes[node]
                .parent
                .and_then(|parent| document.tag_name(parent))
                .is_some_and(|tag| matches!(tag, "script" | "style"));
            if raw {
                out.push_str(text);
            } else {
                escape_text(text, out);
            }
        }
        NodeKind::Comment(text) => {
            let _ = write!(out, "<!--{text}-->");
        }
        NodeKind::Doctype(text) => {
            let _ = write!(out, "<!DOCTYPE {text}>");
        }
        NodeKind::Element { name, attrs } => {
            out.push('<');
            out.push_str(name);
            for (key, value) in attrs {
                let _ = write!(
                    out,
                    " {key}=\"{}\"",
                    value.replace('&', "&amp;").replace('"', "&quot;")
                );
            }
            out.push('>');
            if VOID_ELEMENTS.contains(&name.as_str()) {
                return;
            }
            for &child in &document.nodes[node].children {
                serialize_node(document, child, out);
            }
            let _ = write!(out, "</{name}>");
        }
    }
}

/// A single compound selector: optional tag, `#id`, `.class` parts and
/// `[attr]` / `[attr=value]` parts. Comma lists match any alternative.
/// Combinators (descendant, child, sibling) and pseudo-classes are rejected
/// explicitly instead of being approximated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompoundSelector {
    alternatives: Vec<Compound>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Compound {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
}

impl CompoundSelector {
    fn parse(selector: &str) -> Result<Self, String> {
        let mut alternatives = Vec::new();
        for part in selector.split(',') {
            alternatives.push(parse_compound(part.trim())?);
        }
        Ok(Self { alternatives })
    }

    fn matches(&self, document: &Document, node: NodeId) -> bool {
        self.alternatives
            .iter()
            .any(|compound| compound.matches(document, node))
    }
}

fn parse_compound(part: &str) -> Result<Compound, String> {
    if part.is_empty() {
        return Err("empty selector".into());
    }
    let mut compound = Compound::default();
    let chars: Vec<char> = part.chars().collect();
    let mut i = 0;
    let ident = |chars: &[char], i: &mut usize| -> String {
        let start = *i;
        while *i < chars.len() && (chars[*i].is_alphanumeric() || matches!(chars[*i], '-' | '_')) {
            *i += 1;
        }
        chars[start..*i].iter().collect()
    };
    if chars[0].is_alphanumeric() || chars[0] == '*' {
        if chars[0] == '*' {
            i = 1;
        } else {
            compound.tag = Some(ident(&chars, &mut i).to_ascii_lowercase());
        }
    }
    while i < chars.len() {
        match chars[i] {
            '#' => {
                i += 1;
                let id = ident(&chars, &mut i);
                if id.is_empty() {
                    return Err(format!("invalid selector '{part}'"));
                }
                compound.ids.push(id);
            }
            '.' => {
                i += 1;
                let class = ident(&chars, &mut i);
                if class.is_empty() {
                    return Err(format!("invalid selector '{part}'"));
                }
                compound.classes.push(class);
            }
            '[' => {
                i += 1;
                let name = ident(&chars, &mut i).to_ascii_lowercase();
                if name.is_empty() {
                    return Err(format!("invalid selector '{part}'"));
                }
                let mut value = None;
                if i < chars.len() && chars[i] == '=' {
                    i += 1;
                    let quote = chars.get(i).copied().filter(|c| *c == '"' || *c == '\'');
                    if quote.is_some() {
                        i += 1;
                    }
                    let start = i;
                    while i < chars.len() && chars[i] != ']' && Some(chars[i]) != quote {
                        i += 1;
                    }
                    value = Some(chars[start..i].iter().collect::<String>());
                    if quote.is_some() && chars.get(i).copied() == quote {
                        i += 1;
                    }
                }
                if chars.get(i) != Some(&']') {
                    return Err(format!("unsupported attribute selector '{part}'"));
                }
                i += 1;
                compound.attrs.push((name, value));
            }
            other => {
                return Err(format!(
                    "unsupported selector syntax '{other}' in '{part}' (only tag, #id, .class, [attr] and comma lists are emulated)"
                ));
            }
        }
    }
    Ok(compound)
}

impl Compound {
    fn matches(&self, document: &Document, node: NodeId) -> bool {
        let Some(tag) = document.tag_name(node) else {
            return false;
        };
        if self.tag.as_deref().is_some_and(|wanted| wanted != tag) {
            return false;
        }
        if self
            .ids
            .iter()
            .any(|id| document.attribute(node, "id") != Some(id.as_str()))
        {
            return false;
        }
        if self
            .classes
            .iter()
            .any(|class| !document.has_class(node, class))
        {
            return false;
        }
        self.attrs.iter().all(|(name, value)| {
            document
                .attribute(node, name)
                .is_some_and(|actual| value.as_deref().is_none_or(|wanted| wanted == actual))
        })
    }
}
