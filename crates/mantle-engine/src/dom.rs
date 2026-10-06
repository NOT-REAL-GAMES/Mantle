use crate::{
    Resource,
    css::{Rule, parse_stylesheet},
};
use html5ever::{
    Attribute, ExpandedName, QualName, parse_document,
    tendril::{StrTendril, TendrilSink},
    tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink},
};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
};
use url::Url;

const MAX_HTML: usize = 2 * 1024 * 1024;
const MAX_NODES: usize = 10_000;
const MAX_DEPTH: usize = 128;
const MAX_CSS: usize = 256 * 1024;
static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub(crate) struct Node {
    pub tag: String,
    pub text: String,
    pub attrs: BTreeMap<String, String>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub alive: bool,
}
pub(crate) struct Sheet {
    url: Option<String>,
    source: Option<String>,
}
pub struct Document {
    pub(crate) url: Url,
    pub(crate) generation: u64,
    pub(crate) nodes: Vec<Node>,
    pub(crate) diagnostics: Vec<String>,
    pub(crate) rules: Vec<Rule>,
    pub(crate) calc_evaluator: Rc<RefCell<mantle_css_calc::CalcEvaluator>>,
    pub(crate) viewport_references: BTreeMap<String, mantle_css_calc::RelativeRect>,
    pub(crate) geometry_snapshot: Option<crate::geometry::GeometrySnapshot>,
    pub(crate) spatial_budget: RefCell<crate::geometry::SpatialBudget>,
    sheets: Vec<Sheet>,
    resources: Vec<Resource>,
    inline_css_bytes: usize,
}
impl Document {
    pub fn parse(url: &str, html: &str) -> Result<Self, String> {
        if html.len() > MAX_HTML {
            return Err("HTML exceeds 2 MiB document limit".into());
        }
        let url = Url::parse(url).map_err(|e| format!("invalid document URL: {e}"))?;
        // Feed bounded chunks so a sink quota failure stops the parser promptly,
        // rather than continuing to allocate handles for the remaining input.
        let mut parser = parse_document(Sink::new(), Default::default());
        let mut offset = 0;
        while offset < html.len() {
            let mut end = (offset + 2048).min(html.len());
            while !html.is_char_boundary(end) {
                end -= 1;
            }
            parser.process(StrTendril::from_slice(&html[offset..end]));
            if let Some(error) = parser.tokenizer.sink.sink.failure.borrow().as_ref() {
                return Err(error.clone());
            }
            offset = end;
        }
        let sink = parser.finish();
        if let Some(error) = sink.failure.borrow().as_ref() {
            return Err(error.clone());
        }
        let generation = NEXT_DOCUMENT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < (1 << 39) - 1).then_some(n + 1)
            })
            .map_err(|_| "document identity exhausted")?;
        let mut document = Self {
            url,
            generation,
            nodes: vec![],
            diagnostics: sink.diagnostics.into_inner(),
            rules: vec![],
            calc_evaluator: Rc::new(RefCell::new(mantle_css_calc::CalcEvaluator::new())),
            viewport_references: BTreeMap::new(),
            geometry_snapshot: None,
            spatial_budget: crate::geometry::budget(),
            sheets: vec![],
            resources: vec![],
            inline_css_bytes: 0,
        };
        let mut pending = vec![(sink.document, None, 0)];
        while let Some((raw, parent, depth)) = pending.pop() {
            if depth > MAX_DEPTH {
                return Err("DOM exceeds depth limit 128".into());
            }
            let (tag, text) = match &raw.kind {
                RawKind::Element(name) => (name.local.to_string(), String::new()),
                RawKind::Text(text) => ("#text".into(), text.borrow().clone()),
                RawKind::Document => ("#document".into(), String::new()),
                RawKind::Comment => continue,
            };
            let index = document.nodes.len();
            document.nodes.push(Node {
                tag,
                text,
                attrs: raw
                    .attrs
                    .borrow()
                    .iter()
                    .map(|a| (a.name.local.to_string(), a.value.to_string()))
                    .collect(),
                parent,
                children: vec![],
                alive: true,
            });
            if let Some(parent) = parent {
                document.nodes[parent].children.push(index);
            }
            for child in raw.children.borrow().iter().rev() {
                pending.push((child.clone(), Some(index), depth + 1));
            }
        }
        document.scan_resources()?;
        document.rebuild_rules()?;
        Ok(document)
    }
    pub(crate) fn diagnose(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.diagnostics.len() < 100 && !self.diagnostics.contains(&message) {
            self.diagnostics.push(message);
        }
    }
    pub(crate) fn id(&self, index: usize) -> u64 {
        (self.generation << 14) | (index as u64 + 1)
    }
    pub(crate) fn index(&self, id: u64) -> Result<usize, String> {
        if id >> 14 != self.generation {
            return Err("stale or foreign document node ID".into());
        }
        let index = (id & 0x3fff).checked_sub(1).ok_or("invalid node ID")? as usize;
        if !self
            .nodes
            .get(index)
            .is_some_and(|n| n.alive && !n.tag.starts_with('#'))
        {
            return Err("node no longer exists or is not an element".into());
        }
        Ok(index)
    }
    pub fn element_exists(&self, id: u64) -> bool {
        self.index(id).is_ok()
    }
    pub fn find(&self, id: &str) -> Option<u64> {
        self.nodes
            .iter()
            .position(|n| n.alive && n.attrs.get("id").is_some_and(|value| value == id))
            .map(|index| self.id(index))
    }
    pub fn resources(&self) -> Vec<Resource> {
        self.resources.clone()
    }
    pub(crate) fn resolve(&self, path: &str) -> Option<String> {
        self.url
            .join(path)
            .ok()
            .filter(|url| matches!(url.scheme(), "https" | "mantle"))
            .map(Into::into)
    }
    pub(crate) fn text_content(&self, index: usize) -> String {
        let mut text = String::new();
        let mut pending = vec![index];
        while let Some(index) = pending.pop() {
            let node = &self.nodes[index];
            if !node.alive {
                continue;
            }
            if node.tag == "br" {
                text.push('\n');
            } else {
                text.push_str(&node.text);
            }
            for child in node.children.iter().rev() {
                pending.push(*child);
            }
        }
        text
    }
    fn check_mutation_size(&self, value: &str) -> Result<(), String> {
        if value.len() > 64 * 1024 {
            return Err("DOM mutation exceeds 64 KiB value limit".into());
        }
        let live_bytes: usize = self
            .nodes
            .iter()
            .filter(|n| n.alive)
            .map(|n| {
                n.text.len()
                    + n.attrs
                        .iter()
                        .map(|(k, v)| k.len() + v.len())
                        .sum::<usize>()
            })
            .sum();
        if live_bytes.saturating_add(value.len()) > MAX_HTML {
            return Err("DOM text and attributes exceed 2 MiB limit".into());
        }
        Ok(())
    }
    pub fn set_text(&mut self, id: u64, value: &str) -> Result<(), String> {
        let index = self.index(id)?;
        self.check_mutation_size(value)?;
        if matches!(
            self.nodes[index].tag.as_str(),
            "script" | "style" | "link" | "html" | "head" | "input" | "img"
        ) {
            return Err("setText requires a content element".into());
        }
        let mut pending = std::mem::take(&mut self.nodes[index].children);
        while let Some(child) = pending.pop() {
            self.nodes[child].alive = false;
            pending.extend(std::mem::take(&mut self.nodes[child].children));
        }
        self.nodes[index].text = value.into();
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn set_class(&mut self, id: u64, value: &str) -> Result<(), String> {
        let index = self.index(id)?;
        if value.len() > 4096 {
            return Err("class value exceeds 4096 bytes".into());
        }
        self.check_mutation_size(value)?;
        self.nodes[index].attrs.insert("class".into(), value.into());
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn set_value(&mut self, id: u64, value: &str) -> Result<(), String> {
        let index = self.index(id)?;
        self.check_mutation_size(value)?;
        if !self.is_text_input(index) {
            return Err("value is supported only for input type=text".into());
        }
        self.nodes[index].attrs.insert("value".into(), value.into());
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn get_value(&self, id: u64) -> Result<String, String> {
        let index = self.index(id)?;
        if !self.is_text_input(index) {
            return Err("value is supported only for input type=text".into());
        }
        Ok(self.nodes[index]
            .attrs
            .get("value")
            .cloned()
            .unwrap_or_default())
    }
    pub(crate) fn is_text_input(&self, index: usize) -> bool {
        let n = &self.nodes[index];
        n.tag == "input"
            && n.attrs
                .get("type")
                .is_none_or(|t| t.eq_ignore_ascii_case("text"))
    }
    pub fn add_stylesheet(&mut self, source: &str) -> Result<(), String> {
        let slot = self.sheets.iter().position(|s| s.source.is_none());
        self.install_sheet(slot, source)
    }
    pub fn add_stylesheet_for(&mut self, url: &str, source: &str) -> Result<(), String> {
        let slot = self
            .sheets
            .iter()
            .position(|s| s.url.as_deref() == Some(url) && s.source.is_none())
            .ok_or("stylesheet URL has no pending document resource")?;
        self.install_sheet(Some(slot), source)
    }
    fn install_sheet(&mut self, slot: Option<usize>, source: &str) -> Result<(), String> {
        let bytes: usize = self.inline_css_bytes
            + self
                .sheets
                .iter()
                .filter_map(|s| s.source.as_ref())
                .map(String::len)
                .sum::<usize>();
        if bytes.saturating_add(source.len()) > MAX_CSS {
            return Err("stylesheets exceed 256 KiB total limit".into());
        }
        let mut diagnostics = vec![];
        parse_stylesheet(source, &mut diagnostics)?;
        if let Some(slot) = slot {
            self.sheets[slot].source = Some(source.into());
        } else {
            self.sheets.push(Sheet {
                url: None,
                source: Some(source.into()),
            });
        }
        if let Err(error) = self.rebuild_rules() {
            if let Some(slot) = slot {
                self.sheets[slot].source = None;
            } else {
                self.sheets.pop();
            }
            self.rebuild_rules()?;
            return Err(error);
        }
        Ok(())
    }
    fn rebuild_rules(&mut self) -> Result<(), String> {
        let mut rules = vec![];
        let mut diagnostics = vec![];
        let mut bytes = self.inline_css_bytes;
        if bytes > MAX_CSS {
            return Err("stylesheets exceed 256 KiB total limit".into());
        }
        for sheet in &self.sheets {
            if let Some(source) = &sheet.source {
                bytes += source.len();
                if bytes > MAX_CSS {
                    return Err("stylesheets exceed 256 KiB total limit".into());
                }
                rules.extend(parse_stylesheet(source, &mut diagnostics)?);
            }
        }
        if rules.len() > 1024 {
            return Err("stylesheet rule limit 1024 exceeded".into());
        }
        self.rules = rules;
        self.geometry_snapshot = None;
        for diagnostic in diagnostics {
            self.diagnose(diagnostic);
        }
        Ok(())
    }
    fn scan_resources(&mut self) -> Result<(), String> {
        let mut scripts = vec![];
        for index in 0..self.nodes.len() {
            let node = &self.nodes[index];
            let tag = node.tag.clone();
            self.inline_css_bytes += node.attrs.get("style").map_or(0, String::len);
            if node.attrs.keys().any(|name| name.starts_with("on")) {
                self.diagnose("HTML JavaScript event-handler attributes are unsupported and were not executed");
            }
            match tag.as_str() {
                "style"=>self.sheets.push(Sheet {url:None,source:Some(self.text_content(index))}),
                "link" if self.nodes[index].attrs.get("rel").is_some_and(|r|r.split_ascii_whitespace().any(|w|w.eq_ignore_ascii_case("stylesheet")))=>{
                    if let Some(url)=self.nodes[index].attrs.get("href").and_then(|s|self.resolve(s)) {
                        self.sheets.push(Sheet {url:Some(url.clone()),source:None});self.resources.push(Resource {url,kind:"stylesheet".into(),node:self.id(index)});
                    }else{self.diagnose("stylesheet URL is missing or unsupported");}
                }
                "script"=>{
                    if self.nodes[index].attrs.get("type").is_some_and(|t|t.eq_ignore_ascii_case("application/rustscript")) {
                        if let Some(url)=self.nodes[index].attrs.get("src").and_then(|s|self.resolve(s)) {scripts.push(Resource {url,kind:"rustscript".into(),node:self.id(index)});}
                        else {self.diagnose("Rustscript requires an external src URL; inline scripts are unsupported");}
                    }else{self.diagnose("JavaScript script elements are unsupported and were not executed");}
                }
                "img"=>{
                    if let Some(url)=self.nodes[index].attrs.get("src").and_then(|s|self.resolve(s)) {self.resources.push(Resource {url,kind:"image".into(),node:self.id(index)});}
                    else {self.diagnose("image URL is missing or unsupported");}
                }
                "input" if !self.is_text_input(index)=>self.diagnose("only input type=text is supported"),
                "#document"|"#text"|"html"|"head"|"title"|"meta"|"link"|"body"|"main"|"header"|"footer"|"section"|"article"|"nav"|"div"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"p"|"span"|"a"|"button"|"label"|"input"|"br"|"strong"|"b"|"em"|"small"|"form"|"ul"|"ol"|"li"=>{},
                _=>self.diagnose(format!("HTML <{tag}> has only generic block fallback; specialized behavior is unsupported")),
            }
        }
        if scripts.len() == 1 {
            self.resources.extend(scripts);
        } else if scripts.len() > 1 {
            self.diagnose(
                "multiple external Rustscript scripts are unsupported; none were selected",
            );
        }
        if self.resources.len() > 256 {
            return Err("document resource limit 256 exceeded".into());
        }
        Ok(())
    }
}

enum RawKind {
    Document,
    Element(QualName),
    Text(RefCell<String>),
    Comment,
}
struct Raw {
    kind: RawKind,
    attrs: RefCell<Vec<Attribute>>,
    parent: RefCell<Weak<Raw>>,
    // Template contents are parentless DOM fragments, but their ownership edge
    // still counts toward our parser/deallocation nesting budget.
    template_host: RefCell<Weak<Raw>>,
    children: RefCell<Vec<Rc<Raw>>>,
    template: RefCell<Option<Rc<Raw>>>,
}
impl Raw {
    fn new(kind: RawKind) -> Rc<Self> {
        Rc::new(Self {
            kind,
            attrs: RefCell::new(vec![]),
            parent: RefCell::new(Weak::new()),
            template_host: RefCell::new(Weak::new()),
            children: RefCell::new(vec![]),
            template: RefCell::new(None),
        })
    }
}
struct Sink {
    document: Rc<Raw>,
    count: Cell<usize>,
    failure: RefCell<Option<String>>,
    diagnostics: RefCell<Vec<String>>,
}
impl Sink {
    fn new() -> Self {
        Self {
            document: Raw::new(RawKind::Document),
            count: Cell::new(1),
            failure: RefCell::new(None),
            diagnostics: RefCell::new(vec![]),
        }
    }
    fn allocate(&self, kind: RawKind) -> Rc<Raw> {
        self.count.set(self.count.get() + 1);
        if self.count.get() > MAX_NODES {
            *self.failure.borrow_mut() = Some("DOM node limit 10000 exceeded".into());
        }
        Raw::new(kind)
    }
    fn insert(&self, parent: &Rc<Raw>, child: NodeOrText<Rc<Raw>>, before: Option<&Rc<Raw>>) {
        if self.failure.borrow().is_some() {
            return;
        }
        let mut cursor = Some(parent.clone());
        let mut depth = 0;
        while let Some(node) = cursor {
            if let NodeOrText::AppendNode(child) = &child
                && Rc::ptr_eq(child, &node)
            {
                *self.failure.borrow_mut() = Some("cyclic DOM insertion rejected".into());
                return;
            }
            depth += 1;
            if depth > MAX_DEPTH {
                *self.failure.borrow_mut() = Some("DOM exceeds depth limit 128".into());
                return;
            }
            cursor = node
                .parent
                .borrow()
                .upgrade()
                .or_else(|| node.template_host.borrow().upgrade());
        }
        let mut index = before
            .and_then(|sibling| {
                parent
                    .children
                    .borrow()
                    .iter()
                    .position(|child| Rc::ptr_eq(child, sibling))
            })
            .unwrap_or(parent.children.borrow().len());
        let child = match child {
            NodeOrText::AppendNode(child) => {
                if before.is_some_and(|before| Rc::ptr_eq(&child, before)) {
                    return;
                }
                self.remove_from_parent(&child);
                index = before
                    .and_then(|sibling| {
                        parent
                            .children
                            .borrow()
                            .iter()
                            .position(|child| Rc::ptr_eq(child, sibling))
                    })
                    .unwrap_or(parent.children.borrow().len());
                child
            }
            NodeOrText::AppendText(text) => {
                if index > 0
                    && let RawKind::Text(previous) = &parent.children.borrow()[index - 1].kind
                {
                    previous.borrow_mut().push_str(&text);
                    return;
                }
                self.allocate(RawKind::Text(RefCell::new(text.to_string())))
            }
        };
        *child.parent.borrow_mut() = Rc::downgrade(parent);
        parent.children.borrow_mut().insert(index, child);
    }
}
impl TreeSink for Sink {
    type Handle = Rc<Raw>;
    type Output = Self;
    type ElemName<'a> = ExpandedName<'a>;
    fn finish(self) -> Self {
        self
    }
    fn parse_error(&self, msg: Cow<'static, str>) {
        let mut d = self.diagnostics.borrow_mut();
        if d.len() < 20 {
            d.push(format!("HTML recovery: {msg}"));
        }
    }
    fn get_document(&self) -> Rc<Raw> {
        self.document.clone()
    }
    fn elem_name<'a>(&'a self, target: &'a Rc<Raw>) -> ExpandedName<'a> {
        if let RawKind::Element(name) = &target.kind {
            name.expanded()
        } else {
            unreachable!("HTML tree builder requested element name for non-element")
        }
    }
    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Rc<Raw> {
        let node = self.allocate(RawKind::Element(name));
        *node.attrs.borrow_mut() = attrs;
        if flags.template {
            let fragment = self.allocate(RawKind::Document);
            *fragment.template_host.borrow_mut() = Rc::downgrade(&node);
            *node.template.borrow_mut() = Some(fragment);
        }
        node
    }
    fn create_comment(&self, _: StrTendril) -> Rc<Raw> {
        self.allocate(RawKind::Comment)
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Rc<Raw> {
        self.allocate(RawKind::Comment)
    }
    fn append(&self, parent: &Rc<Raw>, child: NodeOrText<Rc<Raw>>) {
        self.insert(parent, child, None)
    }
    fn append_based_on_parent_node(
        &self,
        element: &Rc<Raw>,
        previous: &Rc<Raw>,
        child: NodeOrText<Rc<Raw>>,
    ) {
        if element.parent.borrow().upgrade().is_some() {
            self.append_before_sibling(element, child)
        } else {
            self.append(previous, child)
        }
    }
    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}
    fn get_template_contents(&self, target: &Rc<Raw>) -> Rc<Raw> {
        target
            .template
            .borrow()
            .as_ref()
            .expect("template contents")
            .clone()
    }
    fn same_node(&self, a: &Rc<Raw>, b: &Rc<Raw>) -> bool {
        Rc::ptr_eq(a, b)
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_before_sibling(&self, sibling: &Rc<Raw>, child: NodeOrText<Rc<Raw>>) {
        let parent = sibling.parent.borrow().upgrade();
        if let Some(parent) = parent {
            self.insert(&parent, child, Some(sibling));
        }
    }
    fn add_attrs_if_missing(&self, target: &Rc<Raw>, attrs: Vec<Attribute>) {
        let mut existing = target.attrs.borrow_mut();
        for attr in attrs {
            if !existing.iter().any(|a| a.name == attr.name) {
                existing.push(attr);
            }
        }
    }
    fn remove_from_parent(&self, target: &Rc<Raw>) {
        if let Some(parent) = target.parent.borrow_mut().upgrade() {
            parent
                .children
                .borrow_mut()
                .retain(|child| !Rc::ptr_eq(child, target));
        }
        *target.parent.borrow_mut() = Weak::new();
    }
    fn reparent_children(&self, node: &Rc<Raw>, parent: &Rc<Raw>) {
        let children = std::mem::take(&mut *node.children.borrow_mut());
        for child in children {
            *child.parent.borrow_mut() = Weak::new();
            self.append(parent, NodeOrText::AppendNode(child));
        }
    }
}
