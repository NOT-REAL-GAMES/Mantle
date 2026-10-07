//! Bounded DOM operations for the document's JavaScript realm. Detached nodes
//! retain identity; navigation destroys the whole arena and invalidates its IDs.
use crate::error::{WEB_CLONE_BYTES, WEB_CLONE_NODES, WEB_DEPTH, WEB_NODES, WEB_SERIALIZATION};
use crate::{Document, dom::Node};
use serde::Serialize;
use std::collections::BTreeMap;
#[path = "web_mutations.rs"]
mod mutations;
#[path = "web_selectors.rs"]
mod selectors;

#[derive(Clone, Debug, Serialize)]
pub struct ScriptResource {
    pub node: u64,
    pub url: Option<String>,
    pub source: String,
    pub module: bool,
    pub deferred: bool,
    pub asynchronous: bool,
}

#[derive(Clone, Debug)]
pub struct DomNode {
    pub id: u64,
    pub tag: String,
    pub text: String,
    pub attributes: BTreeMap<String, String>,
    pub parent: Option<u64>,
    pub children: Vec<u64>,
    pub checked: bool,
}

impl Document {
    pub fn take_web_work_units(&self) -> u64 {
        self.web_work.replace(0)
    }
    pub(crate) fn charge_web_work(&self, visits: usize, bytes: usize) {
        self.web_work.set(
            self.web_work
                .get()
                .saturating_add(visits as u64)
                .saturating_add(bytes.div_ceil(16) as u64),
        );
    }

    /// Expose the parsed prefix through an original parser-blocking script.
    /// Script-created nodes remain visible. This bounded preparse frontier does
    /// not implement document.write or resume html5ever's tokenizer.
    pub fn begin_parser_script(&mut self, id: u64) -> Result<(), String> {
        let script = self.web_index(id)?;
        if script >= self.original_nodes || self.nodes[script].tag != "script" {
            return Err("parser frontier requires an original script".into());
        }
        let mut end = script;
        let mut pending = self.nodes[script].children.clone();
        while let Some(index) = pending.pop() {
            if index < self.original_nodes {
                end = end.max(index);
                pending.extend(self.nodes[index].children.iter().copied());
            }
        }
        for (index, node) in self.nodes[..self.original_nodes].iter_mut().enumerate() {
            node.parser_pending = index > end;
        }
        self.rebuild_rules()?;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn finish_parser(&mut self) -> Result<(), String> {
        for node in &mut self.nodes[..self.original_nodes] {
            node.parser_pending = false;
        }
        self.rebuild_rules()?;
        self.geometry_snapshot = None;
        Ok(())
    }

    pub fn document_url(&self) -> &str {
        self.url.as_str()
    }
    pub fn web_image_size(&mut self, id: u64, width: u32, height: u32) -> Result<(), String> {
        let index = self.web_index(id)?;
        if self.nodes[index].tag != "img" {
            return Err("image metadata requires an image element".into());
        }
        let size = if width == 0 && height == 0 {
            None
        } else {
            if width == 0 || height == 0 {
                return Err("image dimensions must both be positive".into());
            }
            if u64::from(width) * u64::from(height) > 4_000_000 {
                return Err(crate::error::IMAGE_PIXELS.into());
            }
            Some([width, height])
        };
        self.nodes[index].image_size = size;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn web_set_clickable(&mut self, id: u64, clickable: bool) -> Result<(), String> {
        let i = self.web_index(id)?;
        self.nodes[i].clickable = clickable;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub(crate) fn web_connected_index(&self, mut index: usize) -> bool {
        for _ in 0..=128 {
            if self.nodes[index].parser_pending {
                return false;
            }
            if index == 0 {
                return true;
            }
            let Some(parent) = self.nodes[index].parent else {
                return false;
            };
            index = parent;
        }
        false
    }
    pub(crate) fn web_index(&self, id: u64) -> Result<usize, String> {
        if id >> 14 != self.generation {
            return Err("stale or foreign DOM reference".into());
        }
        let index = (id & 0x3fff)
            .checked_sub(1)
            .ok_or("invalid DOM reference")? as usize;
        if !self.nodes.get(index).is_some_and(|n| n.alive) {
            return Err("invalid DOM reference".into());
        }
        Ok(index)
    }
    pub fn web_root(&self) -> u64 {
        self.id(0)
    }
    pub fn web_node(&self, id: u64) -> Result<DomNode, String> {
        let index = self.web_index(id)?;
        let n = &self.nodes[index];
        if n.parser_pending {
            return Err("DOM node is not yet parsed".into());
        }
        self.charge_web_work(
            1 + n.attrs.len() + n.children.len(),
            n.tag.len()
                + n.text.len()
                + n.attrs
                    .iter()
                    .map(|(k, v)| k.len() + v.len())
                    .sum::<usize>(),
        );
        Ok(DomNode {
            id,
            tag: n.tag.clone(),
            text: n.text.clone(),
            attributes: n.attrs.clone(),
            parent: n.parent.map(|i| self.id(i)),
            children: n
                .children
                .iter()
                .filter(|i| !self.nodes[**i].parser_pending)
                .map(|i| self.id(*i))
                .collect(),
            checked: n.is_checked(),
        })
    }
    /// DOM rectangles use CSS pixels relative to the visible viewport. Detached
    /// and non-rendered elements have an empty rectangle, while stale IDs fail.
    /// The JavaScript realm retains detached nodes independently of typed UI IDs.
    pub fn web_bounds(&self, id: u64, viewport: [f32; 4]) -> Result<[f64; 4], String> {
        self.web_index(id)?;
        if !self.web_is_connected(id) {
            return Ok([0.0; 4]);
        }
        if viewport.iter().any(|v| !v.is_finite()) {
            return Err("invalid viewport geometry".into());
        }
        let snapshot = self
            .geometry_snapshot
            .as_ref()
            .ok_or("DOM geometry requires a current layout")?;
        let Some(rect) = snapshot.geometry.element(id) else {
            return Ok([0.0; 4]);
        };
        Ok([
            rect.left - f64::from(viewport[0]),
            rect.top - f64::from(viewport[1]),
            rect.width,
            rect.height,
        ])
    }
    pub fn web_inner_html(&self, id: u64) -> Result<String, String> {
        let root = self.web_index(id)?;
        if self.nodes[root].tag.starts_with('#') {
            return Err("innerHTML requires an element".into());
        }
        self.charge_web_work(self.nodes.len(), 0);
        let mut output = String::new();
        let raw = matches!(self.nodes[root].tag.as_str(), "script" | "style");
        append_html(&mut output, &self.nodes[root].text, false, raw)?;
        let mut pending: Vec<_> = self.nodes[root]
            .children
            .iter()
            .rev()
            .map(|i| (*i, false, raw))
            .collect();
        while let Some((index, closing, raw)) = pending.pop() {
            let node = &self.nodes[index];
            if node.parser_pending {
                continue;
            }
            if closing {
                append_literal(&mut output, &format!("</{}>", node.tag))?;
                continue;
            }
            if node.tag == "#text" {
                append_html(&mut output, &node.text, false, raw)?;
                continue;
            }
            append_literal(&mut output, &format!("<{}", node.tag))?;
            for (name, value) in &node.attrs {
                append_literal(&mut output, &format!(" {name}=\""))?;
                append_html(&mut output, value, true, false)?;
                append_literal(&mut output, "\"")?;
            }
            append_literal(&mut output, ">")?;
            if matches!(
                node.tag.as_str(),
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
            ) {
                continue;
            }
            let raw = matches!(node.tag.as_str(), "script" | "style");
            append_html(&mut output, &node.text, false, raw)?;
            pending.push((index, true, raw));
            pending.extend(node.children.iter().rev().map(|i| (*i, false, raw)));
        }
        self.charge_web_work(0, output.len());
        Ok(output)
    }
    pub fn web_text(&self, id: u64) -> Result<String, String> {
        let mut pending = vec![self.web_index(id)?];
        let mut text = String::new();
        while let Some(index) = pending.pop() {
            let node = &self.nodes[index];
            if !node.alive || node.parser_pending {
                continue;
            }
            self.charge_web_work(1, node.text.len());
            text.push_str(&node.text);
            pending.extend(node.children.iter().rev().copied());
        }
        Ok(text)
    }
    pub fn web_is_connected(&self, id: u64) -> bool {
        self.web_index(id)
            .is_ok_and(|i| self.web_connected_index(i))
    }
    pub fn web_elements(&self, root: u64, tag: &str) -> Result<Vec<u64>, String> {
        let root = self.web_index(root)?;
        let mut pending: Vec<_> = self.nodes[root].children.iter().rev().copied().collect();
        let mut found = vec![];
        while let Some(i) = pending.pop() {
            self.charge_web_work(1, tag.len());
            let n = &self.nodes[i];
            if n.parser_pending {
                continue;
            }
            if n.alive && !n.tag.starts_with('#') && (tag == "*" || n.tag.eq_ignore_ascii_case(tag))
            {
                found.push(self.id(i));
            }
            pending.extend(n.children.iter().rev().copied());
        }
        Ok(found)
    }
    pub fn web_create(&mut self, tag: &str, text: &str) -> Result<u64, String> {
        if self.nodes.len() >= 10_000 {
            return Err(WEB_NODES.into());
        }
        if tag.len() > 128
            || (tag != "#text"
                && (tag.is_empty()
                    || !tag
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-:_".contains(&b))))
        {
            return Err("invalid DOM element name".into());
        }
        if tag != "#text" && !text.is_empty() {
            return Err("element text must be inserted as a text node".into());
        }
        self.check_mutation_size(text)?;
        let index = self.nodes.len();
        self.nodes.push(Node {
            tag: tag.to_ascii_lowercase(),
            text: text.into(),
            attrs: BTreeMap::new(),
            parent: None,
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
        self.retained_dom_bytes += text.len();
        Ok(self.id(index))
    }
    pub fn web_set_attribute(
        &mut self,
        id: u64,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let i = self.web_index(id)?;
        if name.is_empty()
            || name.len() > 128
            || name
                .chars()
                .any(|c| c.is_whitespace() || "\"'<>=/\0".contains(c))
        {
            return Err("invalid attribute name".into());
        }
        if self.nodes[i].tag.starts_with('#') {
            return Err("attributes require an element".into());
        }
        let name = name.to_ascii_lowercase();
        if self.is_text_input(i)
            && value.is_some()
            && matches!(name.as_str(), "pattern" | "minlength" | "maxlength")
        {
            self.diagnose("pattern and length constraint validation are not implemented");
        }
        if self.nodes[i].tag == "input" && matches!(name.as_str(), "type" | "value" | "multiple") {
            return self.input_set_attribute(i, &name, value);
        }
        let affects_sheets =
            name == "style" || matches!(self.nodes[i].tag.as_str(), "style" | "link");
        let released = self.nodes[i]
            .attrs
            .get(&name)
            .map_or(0, |value| name.len() + value.len());
        let added = value.map_or(0, |value| name.len() + value.len());
        if value.is_some() {
            self.check_mutation_bytes(added, released)?;
        }
        if let Some(value) = value {
            self.nodes[i].attrs.insert(name, value.into());
        } else {
            self.nodes[i].attrs.remove(&name);
        }
        self.retained_dom_bytes = self.retained_dom_bytes - released + added;
        self.stylesheets_dirty |= affects_sheets;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn web_set_checked(&mut self, id: u64, checked: bool) -> Result<(), String> {
        let i = self.web_index(id)?;
        if self.nodes[i].tag != "input"
            || !self.nodes[i]
                .attrs
                .get("type")
                .is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
        {
            return Err("checked requires a checkbox".into());
        }
        self.nodes[i].checked = Some(checked);
        self.geometry_snapshot = None;
        Ok(())
    }
    /// Insert before a current child, or append. All validation precedes mutation.
    pub fn web_insert(
        &mut self,
        parent: u64,
        child: u64,
        before: Option<u64>,
    ) -> Result<(), String> {
        let p = self.web_index(parent)?;
        let c = self.web_index(child)?;
        if self.nodes[p].tag == "#text" || c == 0 {
            return Err("invalid DOM hierarchy".into());
        }
        let b = before.map(|id| self.web_index(id)).transpose()?;
        if let Some(b) = b
            && self.nodes[b].parent != Some(p)
        {
            return Err("reference node is not a child".into());
        }
        if b == Some(c) {
            return Ok(());
        }
        let mut ancestor = Some(p);
        let mut depth = 0;
        while let Some(i) = ancestor {
            self.charge_web_work(1, 0);
            if i == c {
                return Err("DOM insertion would create a cycle".into());
            }
            depth += 1;
            ancestor = self.nodes[i].parent;
            if depth > 128 {
                return Err(WEB_DEPTH.into());
            }
        }
        let mut pending = vec![(c, depth)];
        while let Some((i, d)) = pending.pop() {
            self.charge_web_work(1, 0);
            if d > 128 {
                return Err(WEB_DEPTH.into());
            }
            pending.extend(self.nodes[i].children.iter().map(|n| (*n, d + 1)));
        }
        self.charge_web_work(self.nodes[p].children.len(), 0);
        if let Some(old) = self.nodes[c].parent {
            self.charge_web_work(self.nodes[old].children.len(), 0);
            self.nodes[old].children.retain(|n| *n != c);
        }
        let pos = b
            .and_then(|b| self.nodes[p].children.iter().position(|n| *n == b))
            .unwrap_or_else(|| {
                self.nodes[p]
                    .children
                    .iter()
                    .position(|i| self.nodes[*i].parser_pending)
                    .unwrap_or(self.nodes[p].children.len())
            });
        self.nodes[p].children.insert(pos, c);
        self.nodes[c].parent = Some(p);
        self.stylesheets_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn web_remove(&mut self, parent: u64, child: u64) -> Result<(), String> {
        let p = self.web_index(parent)?;
        let c = self.web_index(child)?;
        if self.nodes[c].parent != Some(p) {
            return Err("node is not a child".into());
        }
        self.charge_web_work(self.nodes[p].children.len(), 0);
        self.nodes[p].children.retain(|n| *n != c);
        self.nodes[c].parent = None;
        self.stylesheets_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn web_set_text(&mut self, id: u64, text: &str) -> Result<(), String> {
        let i = self.web_index(id)?;
        let released = self.nodes[i].text.len();
        self.check_mutation_bytes(text.len(), released)?;
        if self.nodes[i].tag == "#document" {
            return Ok(());
        }
        if self.nodes[i].tag == "#text" {
            self.nodes[i].text = text.into();
            self.retained_dom_bytes = self.retained_dom_bytes - released + text.len();
        } else {
            if !text.is_empty() {
                let mut parent = Some(i);
                let mut depth = 0;
                while let Some(index) = parent {
                    depth += 1;
                    parent = self.nodes[index].parent;
                }
                if depth > 128 {
                    return Err(WEB_DEPTH.into());
                }
            }
            // Allocate before detaching so exhausted arenas leave the tree intact.
            let child = if text.is_empty() {
                None
            } else {
                Some(self.web_create("#text", text)?)
            };
            for c in std::mem::take(&mut self.nodes[i].children) {
                if self.nodes[c].parser_pending {
                    self.nodes[i].children.push(c);
                } else {
                    self.nodes[c].parent = None;
                }
            }
            self.nodes[i].text.clear();
            self.retained_dom_bytes -= released;
            if let Some(c) = child {
                self.web_insert(id, c, None)?;
            }
        }
        self.stylesheets_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub fn web_clone(&mut self, id: u64, deep: bool) -> Result<u64, String> {
        let i = self.web_index(id)?;
        if self.nodes[i].tag == "#document" {
            return Err("document cloning is unsupported".into());
        }
        let mut pending = vec![i];
        let mut indices = vec![];
        while let Some(i) = pending.pop() {
            indices.push(i);
            if deep {
                pending.extend(
                    self.nodes[i]
                        .children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|i| !self.nodes[*i].parser_pending),
                );
            }
        }
        if self.nodes.len() + indices.len() > 10_000 {
            return Err(WEB_CLONE_NODES.into());
        }
        let bytes = indices
            .iter()
            .map(|i| self.nodes[*i].retained_bytes() - self.nodes[*i].custom_validity.len())
            .sum::<usize>();
        if bytes > 64 * 1024 {
            return Err(WEB_CLONE_BYTES.into());
        }
        self.check_mutation_bytes(bytes, 0)?;
        let mut map = BTreeMap::new();
        self.charge_web_work(indices.len(), bytes);
        for old in indices {
            let mut node = self.nodes[old].clone();
            node.parent = node.parent.and_then(|p| map.get(&p).copied());
            node.children.clear();
            node.ui_retired = false;
            node.parser_pending = false;
            node.clickable = false;
            node.custom_validity.clear();
            let n = self.nodes.len();
            if let Some(p) = node.parent {
                self.nodes[p].children.push(n);
            }
            self.nodes.push(node);
            map.insert(old, n);
        }
        self.retained_dom_bytes += bytes;
        Ok(self.id(map[&i]))
    }
    /// The shared HTML preparation classifier for initial and dynamic scripts.
    pub fn web_script(&self, id: u64) -> Result<Option<ScriptResource>, String> {
        let index = self.web_index(id)?;
        Ok(self.script_resource(index))
    }
    fn script_resource(&self, index: usize) -> Option<ScriptResource> {
        use crate::script::{ScriptKind, script_kind};
        let n = &self.nodes[index];
        if !n.alive || !self.web_connected_index(index) || n.tag != "script" {
            return None;
        }
        let module = match script_kind(n) {
            ScriptKind::Classic if !n.attrs.contains_key("nomodule") => false,
            ScriptKind::Module => true,
            _ => return None,
        };
        let source = self.text_content(index);
        if !n.attrs.contains_key("src") && source.is_empty() {
            return None;
        }
        Some(ScriptResource {
            node: self.id(index),
            url: n.attrs.get("src").and_then(|s| self.resolve(s)),
            source,
            module,
            deferred: n.attrs.contains_key("defer"),
            asynchronous: n.attrs.contains_key("async"),
        })
    }
    pub fn web_scripts(&self) -> Vec<ScriptResource> {
        (0..self.nodes.len())
            .filter_map(|i| self.script_resource(i))
            .collect()
    }
}

fn append_literal(output: &mut String, value: &str) -> Result<(), String> {
    if output.len().saturating_add(value.len()) > 2 * 1024 * 1024 {
        return Err(WEB_SERIALIZATION.into());
    }
    output.push_str(value);
    Ok(())
}
fn append_html(output: &mut String, value: &str, attribute: bool, raw: bool) -> Result<(), String> {
    if raw {
        return append_literal(output, value);
    }
    for c in value.chars() {
        match c {
            '&' => append_literal(output, "&amp;")?,
            '<' if !attribute => append_literal(output, "&lt;")?,
            '>' if !attribute => append_literal(output, "&gt;")?,
            '"' if attribute => append_literal(output, "&quot;")?,
            '\u{00a0}' => append_literal(output, "&nbsp;")?,
            _ => append_literal(output, c.encode_utf8(&mut [0; 4]))?,
        }
    }
    Ok(())
}
