//! Reconcile document-owned CSS with the live tree. Detached nodes retain their
//! identity and text, but cannot contribute rules until reattached.
use super::*;

impl Document {
    pub(crate) fn rebuild_rules(&mut self) -> Result<(), String> {
        let inline_bytes = self
            .nodes
            .iter()
            .filter(|n| n.alive)
            .map(|n| n.attrs.get("style").map_or(0, String::len))
            .sum::<usize>();
        let mut bytes = inline_bytes
            + self
                .sheets
                .iter()
                .filter_map(|s| s.source.as_ref())
                .map(String::len)
                .sum::<usize>();
        if bytes > MAX_CSS {
            return Err(CSS_TOTAL_BYTES.into());
        }
        self.charge_web_work(self.nodes.len(), bytes);
        let mut inline = BTreeMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if !node.alive || node.tag != "style" || !css_type(node) {
                continue;
            }
            // HTML's child text content excludes nested elements and the
            // parser's not-yet-visible text. Check size before copying bytes.
            let length = node
                .children
                .iter()
                .filter_map(|&i| {
                    let n = &self.nodes[i];
                    (n.alive && !n.parser_pending && n.tag == "#text").then_some(n.text.len())
                })
                .sum::<usize>();
            bytes = bytes.saturating_add(length);
            if bytes > MAX_CSS {
                return Err(CSS_TOTAL_BYTES.into());
            }
            self.charge_web_work(node.children.len(), length);
            let mut source = String::with_capacity(length);
            for &i in &node.children {
                let n = &self.nodes[i];
                if n.alive && !n.parser_pending && n.tag == "#text" {
                    source.push_str(&n.text);
                }
            }
            inline.insert(index, source);
        }
        let external: BTreeMap<_, _> = self
            .sheets
            .iter()
            .filter_map(|s| s.owner.map(|i| (i, s)))
            .collect();
        let mut active = vec![];
        let mut media_diagnostics = vec![];
        let mut pending = vec![0];
        while let Some(index) = pending.pop() {
            let node = &self.nodes[index];
            if !node.alive || node.parser_pending {
                continue;
            }
            self.charge_web_work(1, 0);
            pending.extend(node.children.iter().rev().copied());
            let source = if let Some(source) = inline.remove(&index) {
                Some(source)
            } else if let Some(sheet) = external.get(&index) {
                let matches_link = node.tag == "link"
                    && css_link_type(node)
                    && node.attrs.get("rel").is_some_and(|v| {
                        v.split_ascii_whitespace()
                            .any(|t| t.eq_ignore_ascii_case("stylesheet"))
                    })
                    && node.attrs.get("href").and_then(|v| self.resolve(v)) == sheet.url;
                if matches_link {
                    sheet.source.clone()
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(mut source) = source {
                if let Some(media) = node.attrs.get("media").filter(|m| !m.trim().is_empty()) {
                    if !crate::css::supports_width_media(media) {
                        if media_diagnostics.len() < 100 {
                            media_diagnostics.push(format!(
                                "unsupported stylesheet media attribute: {}",
                                media.chars().take(512).collect::<String>()
                            ));
                        }
                        continue;
                    }
                    let overhead = media.len().saturating_add(12);
                    bytes = bytes.saturating_add(overhead);
                    if bytes > MAX_CSS {
                        return Err(CSS_TOTAL_BYTES.into());
                    }
                    self.charge_web_work(0, source.len() + overhead);
                    source = format!("@media {media} {{\n{source}\n}}");
                }
                active.push(source);
            }
        }
        for sheet in &self.sheets {
            if sheet.owner.is_none()
                && let Some(source) = &sheet.source
            {
                active.push(source.clone());
            }
        }
        for diagnostic in media_diagnostics {
            self.diagnose(diagnostic);
        }
        if active != self.parsed_stylesheets {
            // Even a rejected replacement invalidates the native layout
            // transaction; rollback must obtain fresh relative geometry.
            self.geometry_snapshot = None;
            let mut rules = vec![];
            let mut diagnostics = vec![];
            for source in &active {
                self.charge_web_work(0, source.len());
                rules.extend(parse_stylesheet(source, &mut diagnostics)?);
                if rules.len() > 1024 {
                    return Err(CSS_RULES.into());
                }
            }
            self.rules = rules;
            self.parsed_stylesheets = active;
            for diagnostic in diagnostics {
                self.diagnose(diagnostic);
            }
        }
        self.stylesheets_dirty = false;
        Ok(())
    }
}

fn css_type(node: &Node) -> bool {
    node.attrs
        .get("type")
        .is_none_or(|value| value.is_empty() || value.eq_ignore_ascii_case("text/css"))
}

fn css_link_type(node: &Node) -> bool {
    // A link type is a MIME hint; unlike inline style's type keyword, it may
    // include MIME parameters. The native response remains the fetched source.
    node.attrs.get("type").is_none_or(|value| {
        value.is_empty()
            || value
                .split(';')
                .next()
                .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("text/css"))
    })
}
