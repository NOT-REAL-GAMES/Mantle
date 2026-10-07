use crate::error::{
    CSS_RULES, CSS_TOTAL_BYTES, DOCUMENT_RESOURCES, DOM_CLASS_BYTES, DOM_DEPTH, DOM_FRAGMENT,
    DOM_HTML_BYTES, DOM_MUTATION_BYTES, DOM_PARSER_NODES, DOM_RETAINED_BYTES,
};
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
    collections::{BTreeMap, BTreeSet},
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
};
use url::Url;
#[path = "stylesheets.rs"]
mod stylesheets;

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
    pub ui_retired: bool,
    pub parser_pending: bool,
    pub checked: Option<bool>,
    pub input_value: Option<String>,
    pub input_value_dirty: bool,
    pub custom_validity: String,
    pub clickable: bool,
    pub image_size: Option<[u32; 2]>,
}
impl Node {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.text.len()
            + self.input_value.as_ref().map_or(0, String::len)
            + self.custom_validity.len()
            + self
                .attrs
                .iter()
                .map(|(key, value)| key.len() + value.len())
                .sum::<usize>()
    }
    pub(crate) fn is_checked(&self) -> bool {
        self.checked
            .unwrap_or_else(|| self.attrs.contains_key("checked"))
    }
}
pub(crate) struct Sheet {
    owner: Option<usize>,
    url: Option<String>,
    source: Option<String>,
}
pub struct Document {
    pub(crate) url: Url,
    pub(crate) generation: u64,
    pub(crate) nodes: Vec<Node>,
    pub(crate) original_nodes: usize,
    pub(crate) css_statistics: crate::CssStatistics,
    pub(crate) web_work: Cell<u64>,
    pub(crate) retained_dom_bytes: usize,
    pub(crate) diagnostics: Vec<String>,
    pub(crate) script_blocker: Option<String>,
    pub(crate) rules: Vec<Rule>,
    pub(crate) calc_evaluator: Rc<RefCell<mantle_css_calc::CalcEvaluator>>,
    pub(crate) viewport_references: BTreeMap<String, mantle_css_calc::RelativeRect>,
    pub(crate) geometry_snapshot: Option<crate::geometry::GeometrySnapshot>,
    pub(crate) spatial_budget: RefCell<crate::geometry::SpatialBudget>,
    sheets: Vec<Sheet>,
    resources: Vec<Resource>,
    pub(crate) stylesheets_dirty: bool,
    parsed_stylesheets: Vec<String>,
}
impl Document {
    pub fn parse(url: &str, html: &str) -> Result<Self, String> {
        if html.len() > MAX_HTML {
            return Err(DOM_HTML_BYTES.into());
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
            original_nodes: 0,
            css_statistics: crate::CssStatistics::default(),
            web_work: Cell::new(0),
            retained_dom_bytes: 0,
            diagnostics: sink.diagnostics.into_inner(),
            script_blocker: None,
            rules: vec![],
            calc_evaluator: Rc::new(RefCell::new(mantle_css_calc::CalcEvaluator::new())),
            viewport_references: BTreeMap::new(),
            geometry_snapshot: None,
            spatial_budget: crate::geometry::budget(),
            sheets: vec![],
            resources: vec![],
            stylesheets_dirty: true,
            parsed_stylesheets: vec![],
        };
        let mut pending = vec![(sink.document, None, 0)];
        while let Some((raw, parent, depth)) = pending.pop() {
            if depth > MAX_DEPTH {
                return Err(DOM_DEPTH.into());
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
                ui_retired: false,
                parser_pending: false,
                checked: None,
                input_value: None,
                input_value_dirty: false,
                custom_validity: String::new(),
                clickable: false,
                image_size: None,
            });
            crate::input::validate_initial_input(&document.nodes[index])?;
            document.retained_dom_bytes += document.nodes[index].retained_bytes();
            if document.retained_dom_bytes > MAX_HTML {
                return Err(DOM_RETAINED_BYTES.into());
            }
            if let Some(parent) = parent {
                document.nodes[parent].children.push(index);
            }
            for child in raw.children.borrow().iter().rev() {
                pending.push((child.clone(), Some(index), depth + 1));
            }
        }
        document.original_nodes = document.nodes.len();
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
    fn block_script(&mut self, message: &'static str) {
        // This bounded, fixed-message channel survives the ordinary warning cap.
        if self.script_blocker.is_none() {
            self.script_blocker = Some(message.into());
        }
        self.diagnose(message);
    }
    pub(crate) fn id(&self, index: usize) -> u64 {
        (self.generation << 14) | (index as u64 + 1)
    }
    pub(crate) fn index(&self, id: u64) -> Result<usize, String> {
        if id >> 14 != self.generation {
            return Err("stale or foreign document node ID".into());
        }
        let index = (id & 0x3fff).checked_sub(1).ok_or("invalid node ID")? as usize;
        if !self.nodes.get(index).is_some_and(|n| {
            n.alive && !n.parser_pending && !n.ui_retired && !n.tag.starts_with('#')
        }) {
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
            .enumerate()
            .find(|(index, n)| {
                self.charge_web_work(1, id.len());
                n.alive
                    && self.web_connected_index(*index)
                    && n.attrs.get("id").is_some_and(|value| value == id)
            })
            .map(|(index, _)| index)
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
    pub(crate) fn resolve_image(&self, path: &str) -> Option<String> {
        self.url
            .join(path)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "https" | "mantle")
                    || (url.scheme() == "data"
                        && url.as_str().get(..22).is_some_and(|prefix| {
                            prefix.eq_ignore_ascii_case("data:image/png;base64,")
                        }))
            })
            .map(Into::into)
    }
    pub(crate) fn text_content(&self, index: usize) -> String {
        let mut text = String::new();
        let mut pending = vec![index];
        while let Some(index) = pending.pop() {
            let node = &self.nodes[index];
            if !node.alive || node.parser_pending {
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
    pub(crate) fn check_mutation_size(&self, value: &str) -> Result<(), String> {
        self.check_mutation_bytes(value.len(), 0)
    }
    pub(crate) fn check_mutation_bytes(&self, added: usize, released: usize) -> Result<(), String> {
        self.charge_web_work(0, added);
        if added > 64 * 1024 {
            return Err(DOM_MUTATION_BYTES.into());
        }
        self.check_retained_dom_bytes(added, released)
    }
    pub(crate) fn check_retained_dom_bytes(
        &self,
        added: usize,
        released: usize,
    ) -> Result<(), String> {
        if self
            .retained_dom_bytes
            .saturating_sub(released)
            .saturating_add(added)
            > MAX_HTML
        {
            return Err(DOM_RETAINED_BYTES.into());
        }
        Ok(())
    }
    pub fn retained_dom_bytes(&self) -> usize {
        self.retained_dom_bytes
    }
    pub fn set_text(&mut self, id: u64, value: &str) -> Result<(), String> {
        let index = self.index(id)?;
        let released = self.nodes[index].text.len();
        self.check_mutation_bytes(value.len(), released)?;
        if matches!(
            self.nodes[index].tag.as_str(),
            "script" | "style" | "link" | "html" | "head" | "input" | "img"
        ) {
            return Err("setText requires a content element".into());
        }
        let children = std::mem::take(&mut self.nodes[index].children);
        for child in &children {
            self.nodes[*child].parent = None;
        }
        let mut pending = children;
        while let Some(child) = pending.pop() {
            self.nodes[child].ui_retired = true;
            pending.extend(self.nodes[child].children.iter().copied());
        }
        self.nodes[index].text = value.into();
        self.retained_dom_bytes = self.retained_dom_bytes - released + value.len();
        self.stylesheets_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn set_class(&mut self, id: u64, value: &str) -> Result<(), String> {
        let index = self.index(id)?;
        if value.len() > 4096 {
            return Err(DOM_CLASS_BYTES.into());
        }
        let released = self.nodes[index]
            .attrs
            .get("class")
            .map_or(0, |value| 5 + value.len());
        self.check_mutation_bytes(5 + value.len(), released)?;
        self.nodes[index].attrs.insert("class".into(), value.into());
        self.retained_dom_bytes = self.retained_dom_bytes - released + 5 + value.len();
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn set_value(&mut self, id: u64, value: &str) -> Result<(), String> {
        if !self.is_text_input(self.index(id)?) {
            return Err("value is supported only for text-like inputs".into());
        }
        self.web_set_input_value(id, value)
    }
    pub fn get_value(&self, id: u64) -> Result<String, String> {
        if !self.is_text_input(self.index(id)?) {
            return Err("value is supported only for text-like inputs".into());
        }
        self.web_input_value(id)
    }
    pub(crate) fn is_text_input(&self, index: usize) -> bool {
        let n = &self.nodes[index];
        n.tag == "input" && crate::input::text_type_supported(n)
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
        let inline_bytes: usize = self
            .nodes
            .iter()
            .filter(|n| n.alive)
            .map(|n| n.attrs.get("style").map_or(0, String::len))
            .sum();
        self.charge_web_work(self.nodes.len(), inline_bytes);
        let bytes: usize = inline_bytes
            + self
                .sheets
                .iter()
                .filter_map(|s| s.source.as_ref())
                .map(String::len)
                .sum::<usize>();
        if bytes.saturating_add(source.len()) > MAX_CSS {
            return Err(CSS_TOTAL_BYTES.into());
        }
        let mut diagnostics = vec![];
        parse_stylesheet(source, &mut diagnostics)?;
        if let Some(slot) = slot {
            self.sheets[slot].source = Some(source.into());
        } else {
            self.sheets.push(Sheet {
                owner: None,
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
    fn scan_resources(&mut self) -> Result<(), String> {
        let mut scripts = vec![];
        let mut module_urls = BTreeSet::new();
        for index in 0..self.nodes.len() {
            let node = &self.nodes[index];
            let tag = node.tag.clone();
            if !(tag == "script"
                && crate::script::script_kind(node) == crate::script::ScriptKind::Data)
                && node.attrs.keys().any(|name| name.starts_with("on"))
            {
                self.diagnose("HTML JavaScript event-handler attributes are unsupported and were not executed");
            }
            if self.is_text_input(index)
                && ["pattern", "minlength", "maxlength"]
                    .iter()
                    .any(|name| self.nodes[index].attrs.contains_key(*name))
            {
                self.diagnose("pattern and length constraint validation are not implemented");
            }
            match tag.as_str() {
                // Inline sheets are read from the current tree when rules are
                // reconciled, including sheets created after initial parsing.
                "style"=>{},
                "link" if self.nodes[index].attrs.get("rel").is_some_and(|r|r.split_ascii_whitespace().any(|w|w.eq_ignore_ascii_case("stylesheet")))=>{
                    if let Some(url)=self.nodes[index].attrs.get("href").and_then(|s|self.resolve(s)) {
                        self.sheets.push(Sheet {owner:Some(index),url:Some(url.clone()),source:None});self.resources.push(Resource {url,kind:"stylesheet".into(),node:self.id(index),request:0});
                    }else{self.diagnose("stylesheet URL is missing or unsupported");}
                }
                "script" => {
                    use crate::script::{ScriptKind, script_kind};
                    match script_kind(&self.nodes[index]) {
                        ScriptKind::Rustscript => {
                            if let Some(url) = self.nodes[index].attrs.get("src").and_then(|s| self.resolve(s)) {
                                scripts.push(Resource { url, kind: "rustscript".into(), node: self.id(index), request: 0 });
                            } else {
                                self.diagnose("Rustscript requires an external src URL; inline scripts are unsupported");
                            }
                        }
                        ScriptKind::Classic if self.nodes[index].attrs.contains_key("nomodule") => {},
                        ScriptKind::Classic => {
                            if let Some(url) = self.nodes[index].attrs.get("src").and_then(|s| self.resolve(s)) {
                                self.resources.push(Resource { url, kind: "javascript".into(), node: self.id(index), request: 0 });
                            }
                        }
                        // HTML preparation stops before script-kind handling when
                        // there is neither a src attribute nor any source text.
                        ScriptKind::Module | ScriptKind::ImportMap | ScriptKind::SpeculationRules
                            if !self.nodes[index].attrs.contains_key("src") && self.text_content(index).is_empty() => {},
                        ScriptKind::Module => {
                            if let Some(src) = self.nodes[index].attrs.get("src")
                                && !src.is_empty() && let Some(url) = self.resolve(src) && module_urls.insert(url.clone()) {
                                self.resources.push(Resource { url, kind: "javascript-module".into(), node: self.id(index), request: 0 });
                            }
                        },
                        ScriptKind::ImportMap => self.block_script("JavaScript import maps are not supported; module resolution rules were not applied"),
                        ScriptKind::SpeculationRules => self.diagnose("Speculation rules are not supported; prefetch rules were not applied"),
                        ScriptKind::Data => {},
                    }
                }
                "img"=>{
                    if let Some(url)=self.nodes[index].attrs.get("src").and_then(|s|self.resolve_image(s)) {self.resources.push(Resource {url,kind:"image".into(),node:self.id(index),request:0});}
                    else {self.diagnose("image URL is missing or unsupported");}
                }
                "input" if !self.is_text_input(index) && !self.nodes[index].attrs.get("type").is_some_and(|t|t.eq_ignore_ascii_case("checkbox"))=>self.diagnose("only text/search/tel/url/email inputs and checkbox are supported"),
                "#document"|"#text"|"html"|"head"|"title"|"meta"|"link"|"noscript"|"body"|"main"|"header"|"footer"|"section"|"article"|"nav"|"div"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"p"|"span"|"a"|"button"|"label"|"input"|"br"|"strong"|"b"|"em"|"small"|"form"|"ul"|"ol"|"li"|"table"|"thead"|"tbody"|"tfoot"|"tr"|"th"|"td"=>{},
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
            return Err(DOCUMENT_RESOURCES.into());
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
            *self.failure.borrow_mut() = Some(DOM_PARSER_NODES.into());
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
                *self.failure.borrow_mut() = Some(DOM_DEPTH.into());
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

impl Document {
    /// Parse inert innerHTML in the target element's actual HTML context. Scripts
    /// created by this API are not implicitly evaluated.
    pub fn web_set_inner_html(&mut self, id: u64, html: &str) -> Result<(), String> {
        let target = self.web_index(id)?;
        if self.nodes[target].tag.starts_with('#') {
            return Err("innerHTML requires an element".into());
        }
        if html.len() > 64 * 1024 {
            return Err(DOM_MUTATION_BYTES.into());
        }
        self.charge_web_work(0, html.len().saturating_mul(4));
        let context = QualName::new(
            None,
            html5ever::ns!(html),
            self.nodes[target].tag.as_str().into(),
        );
        let mut parser =
            html5ever::parse_fragment(Sink::new(), Default::default(), context, vec![], false);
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
        // html5ever fragment output is under its synthetic html root.
        let roots = sink
            .document
            .children
            .borrow()
            .first()
            .map(|root| root.children.borrow().clone())
            .unwrap_or_default();
        let start = self.nodes.len();
        let mut additions: Vec<Node> = vec![];
        let mut top = vec![];
        let mut pending: Vec<_> = roots
            .into_iter()
            .rev()
            .map(|r| (r, None::<usize>, 1usize))
            .collect();
        let mut ancestors = 1;
        let mut parent = self.nodes[target].parent;
        while let Some(i) = parent {
            ancestors += 1;
            parent = self.nodes[i].parent;
        }
        while let Some((raw, parent, depth)) = pending.pop() {
            self.charge_web_work(1, 0);
            if depth + ancestors > 128 || start + additions.len() >= 10_000 {
                return Err(DOM_FRAGMENT.into());
            }
            let (tag, text) = match &raw.kind {
                RawKind::Element(name) => (name.local.to_string(), String::new()),
                RawKind::Text(text) => ("#text".into(), text.borrow().clone()),
                _ => continue,
            };
            let local = additions.len();
            if let Some(p) = parent {
                additions[p].children.push(start + local);
            } else {
                top.push(start + local);
            }
            additions.push(Node {
                tag,
                text,
                attrs: raw
                    .attrs
                    .borrow()
                    .iter()
                    .map(|a| (a.name.local.to_string(), a.value.to_string()))
                    .collect(),
                parent: Some(parent.map(|p| start + p).unwrap_or(target)),
                children: vec![],
                alive: true,
                ui_retired: false,
                parser_pending: false,
                checked: None,
                input_value: None,
                input_value_dirty: false,
                custom_validity: String::new(),
                clickable: false,
                image_size: None,
            });
            crate::input::validate_initial_input(additions.last().expect("fragment node"))?;
            pending.extend(
                raw.children
                    .borrow()
                    .iter()
                    .rev()
                    .map(|r| (r.clone(), Some(local), depth + 1)),
            );
        }
        let added = additions.iter().map(Node::retained_bytes).sum::<usize>();
        let released = self.nodes[target].text.len();
        self.charge_web_work(additions.iter().map(|node| node.attrs.len()).sum(), added);
        self.check_retained_dom_bytes(added, released)?;
        for old in std::mem::take(&mut self.nodes[target].children) {
            if self.nodes[old].parser_pending {
                top.push(old);
            } else {
                self.nodes[old].parent = None;
            }
        }
        self.nodes[target].text.clear();
        self.nodes[target].children = top;
        self.nodes.extend(additions);
        self.retained_dom_bytes = self.retained_dom_bytes - released + added;
        self.stylesheets_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
}
