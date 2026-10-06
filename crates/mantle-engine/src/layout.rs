use crate::{
    PaintItem, Scene,
    css::{self, Computed},
    dom::Document,
};
use std::collections::HashMap;
use taffy::{prelude::*, style::Overflow};

struct Measure {
    text: String,
    text_style: crate::TextStyle,
    image: bool,
}
struct Render {
    node: usize,
    layout: NodeId,
    kind: &'static str,
    text: String,
    label: String,
    children: Vec<Render>,
}
fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Document {
    pub fn layout(
        &mut self,
        width: f32,
        height: f32,
        measure: &mut crate::TextMeasurer<'_>,
    ) -> Result<Scene, String> {
        self.layout_styled(width, height, &mut |text, style, available| {
            measure(text, style.font_size, style.bold, available)
        })
    }

    pub fn layout_styled(
        &mut self,
        width: f32,
        height: f32,
        measure: &mut crate::StyledTextMeasurer<'_>,
    ) -> Result<Scene, String> {
        self.geometry_snapshot = None;
        let (scene, needs_reference) = self.layout_pass(width, height, measure, None)?;
        if !needs_reference {
            return Ok(scene);
        }
        let reference = self
            .geometry_snapshot
            .take()
            .expect("completed reference layout")
            .geometry;
        let (mut final_scene, _) = self.layout_pass(width, height, measure, Some(&reference))?;
        final_scene.calc_statistics.evaluations += scene.calc_statistics.evaluations;
        final_scene.calc_statistics.cache_hits += scene.calc_statistics.cache_hits;
        final_scene.calc_statistics.errors += scene.calc_statistics.errors;
        Ok(final_scene)
    }

    fn layout_pass(
        &mut self,
        width: f32,
        height: f32,
        measure: &mut crate::StyledTextMeasurer<'_>,
        reference: Option<&mantle_css_calc::RelativeGeometry>,
    ) -> Result<(Scene, bool), String> {
        if !width.is_finite()
            || !height.is_finite()
            || !(1.0..=16384.0).contains(&width)
            || !(1.0..=16384.0).contains(&height)
        {
            return Err("viewport dimensions must be finite and between 1 and 16384".into());
        }
        let evaluator = self.calc_evaluator.clone();
        let calc = crate::calc::CalcPass::new(&evaluator, reference);
        let mut styles = css::compute(
            &self.nodes,
            &self.rules,
            width,
            height,
            &calc,
            self.generation,
            &mut self.diagnostics,
        )?;
        if calc.reject_feedback_loops(&self.nodes, &styles, self.generation) {
            styles = css::compute(
                &self.nodes,
                &self.rules,
                width,
                height,
                &calc,
                self.generation,
                &mut self.diagnostics,
            )?;
            if calc.reject_feedback_loops(&self.nodes, &styles, self.generation) {
                calc.disable_relative_layout();
                styles = css::compute(
                    &self.nodes,
                    &self.rules,
                    width,
                    height,
                    &calc,
                    self.generation,
                    &mut self.diagnostics,
                )?;
            }
        }
        let mut labels = HashMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if node.alive
                && node.tag == "label"
                && let Some(target) = node.attrs.get("for")
            {
                labels
                    .entry(target.clone())
                    .or_insert_with(|| normalized(&self.text_content(index)));
            }
        }
        let mut tree: TaffyTree<Measure> = TaffyTree::new();
        let mut render = self
            .build_render(0, &styles, &labels, &mut tree)?
            .ok_or("document has no layout root")?;
        let mut root_style = tree
            .style(render.layout)
            .map_err(|e| e.to_string())?
            .clone();
        root_style.size.width = length(width);
        root_style.min_size.height = length(height);
        tree.set_style(render.layout, root_style)
            .map_err(|e| e.to_string())?;
        let mut invalid_measure = false;
        let mut calls = 0usize;
        let (mut items, root_height) = {
            let mut measure_leaf =
                |inputs,
                 _,
                 context: Option<&Measure>,
                 style: &taffy::Style,
                 arena: &crate::calc::CalcArena| {
                    taffy::compute_leaf_layout(
                        inputs,
                        style,
                        |value, basis| arena.resolve(value, basis),
                        |known, available| {
                            let Some(context) = context else {
                                return Size::ZERO;
                            };
                            if context.image {
                                return Size {
                                    width: known.width.unwrap_or(320.0),
                                    height: known.height.unwrap_or(180.0),
                                };
                            }
                            if context.text.is_empty() {
                                return Size::ZERO;
                            }
                            let available_width = known
                                .width
                                .unwrap_or(match available.width {
                                    AvailableSpace::Definite(w) => w,
                                    AvailableSpace::MinContent => 1.0,
                                    AvailableSpace::MaxContent => 100_000.0,
                                })
                                .clamp(1.0, 100_000.0);
                            if !available_width.is_finite() {
                                invalid_measure = true;
                                return Size::ZERO;
                            }
                            calls += 1;
                            if calls > 100_000 {
                                invalid_measure = true;
                                return Size::ZERO;
                            }
                            let (mut measured_width, mut measured_height) =
                                measure(&context.text, &context.text_style, available_width);
                            if !measured_width.is_finite()
                                || !measured_height.is_finite()
                                || measured_width < 0.0
                                || measured_height < 0.0
                                || measured_width > 1_000_000.0
                                || measured_height > 1_000_000.0
                            {
                                invalid_measure = true;
                                measured_width = 0.0;
                                measured_height = 0.0;
                            }
                            Size {
                                width: known.width.unwrap_or(measured_width),
                                height: known.height.unwrap_or(measured_height),
                            }
                        },
                    )
                };
            let mut view =
                crate::layout_tree::LayoutView::new(&mut tree, &calc.arena, &mut measure_leaf);
            view.compute(
                render.layout,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::MaxContent,
                },
            );
            calc.arena.check()?;
            let mut items = vec![];
            self.paint(&mut render, &view, &styles, (0.0, 0.0), None, &mut items)?;
            let root_height = view.layout(render.layout)?.size.height;
            (items, root_height)
        };
        if invalid_measure {
            return Err(
                "native text measurement returned invalid dimensions or exceeded call limit".into(),
            );
        }
        for diagnostic in calc.diagnostics() {
            self.diagnose(diagnostic);
        }
        if items.len() > 20_000 {
            return Err("display-list item limit exceeded".into());
        }
        // Layout boxes retain authored heights, but visible text can overflow a
        // fixed-height box. Measure again at its final content width so painting,
        // viewport culling, and root scrolling include every laid-out line.
        // The box item and ancestor clips remain unchanged.
        for item in items.iter_mut().filter(|item| item.kind == "text") {
            if item.width <= 0.0 {
                continue;
            }
            calls += 1;
            if calls > 100_000 {
                return Err("native text measurement exceeded call limit".into());
            }
            let text_style = crate::TextStyle {
                font_size: item.font_size,
                bold: item.bold,
                font_weight: item.font_weight,
                font_variations: item.font_variations.clone(),
                text_align: item.text_align.clone(),
                direction: item.direction.clone(),
                font_family: item.font_family.clone(),
                line_height: item.line_height,
            };
            let (measured_width, measured_height) = measure(&item.text, &text_style, item.width);
            if !measured_width.is_finite()
                || !measured_height.is_finite()
                || measured_width < 0.0
                || measured_height < 0.0
                || measured_width > 1_000_000.0
                || measured_height > 1_000_000.0
            {
                return Err("native text measurement returned invalid dimensions".into());
            }
            item.height = measured_height;
            item.content_rect = [item.x, item.y, item.width, item.height];
        }
        let title = self
            .nodes
            .iter()
            .position(|n| n.alive && n.tag == "title")
            .map(|i| normalized(&self.text_content(i)))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.url.to_string());
        let content_height = items
            .iter()
            .map(|i| {
                i.clip.map_or(i.y + i.height, |clip| {
                    (i.y + i.height).min(clip[1] + clip[3])
                })
            })
            .fold(height.max(root_height), f32::max);
        if !content_height.is_finite() || content_height > 10_000_000.0 {
            return Err("document layout exceeds coordinate limit".into());
        }
        let mut geometry = mantle_css_calc::RelativeGeometry::new(
            mantle_css_calc::RelativeRect::new([0.0, 0.0, width, content_height])
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        for (name, rect) in &self.viewport_references {
            geometry
                .insert_viewport(name, *rect)
                .map_err(|error| error.to_string())?;
        }
        let mut snapshot_styles = HashMap::new();
        for item in items.iter().filter(|item| item.kind != "text") {
            let index = self.index(item.id)?;
            geometry
                .insert_element(
                    item.id,
                    self.nodes[index].attrs.get("id").map(String::as_str),
                    mantle_css_calc::RelativeRect::new([item.x, item.y, item.width, item.height])
                        .map_err(|error| error.to_string())?,
                )
                .map_err(|error| error.to_string())?;
            snapshot_styles.insert(
                item.id,
                crate::geometry::SpatialStyle {
                    font_size: styles[index].font_size,
                    font_weight: styles[index].font_weight,
                    spatial_weight: styles[index].spatial_weight.clone(),
                },
            );
        }
        let root_font = self
            .nodes
            .iter()
            .position(|node| node.tag == "html")
            .map_or(16.0, |index| styles[index].font_size);
        let mut retained = std::collections::HashSet::new();
        let retained_program_bytes = snapshot_styles
            .values()
            .filter_map(|style| style.spatial_weight.as_ref())
            .filter(|program| retained.insert(std::sync::Arc::as_ptr(program) as usize))
            .map(|program| program.charged_bytes())
            .sum();
        self.geometry_snapshot = Some(crate::geometry::GeometrySnapshot {
            geometry,
            styles: snapshot_styles,
            root_font,
            viewport: [width, height],
            retained_program_bytes,
        });
        Ok((
            Scene {
                title,
                url: self.url.to_string(),
                width,
                height,
                content_height,
                items,
                diagnostics: self.diagnostics.clone(),
                calc_statistics: calc.statistics(),
            },
            calc.needs_reference(),
        ))
    }
    fn build_render(
        &mut self,
        index: usize,
        styles: &[Computed],
        labels: &HashMap<String, String>,
        tree: &mut TaffyTree<Measure>,
    ) -> Result<Option<Render>, String> {
        let node = &self.nodes[index];
        if !node.alive || styles[index].layout.display == Display::None {
            return Ok(None);
        }
        let tag = node.tag.clone();
        let own_text = node.text.clone();
        let child_indices = node.children.clone();
        let mut style = styles[index].layout.clone();
        if style.overflow.x == Overflow::Scroll || style.overflow.y == Overflow::Scroll {
            self.diagnose("independent nested scroll containers are unsupported; overflow is clipped and document scrolling is available");
        }
        let kind = if tag == "button" {
            "button"
        } else if self.is_text_input(index) {
            "input"
        } else if tag == "a" {
            "link"
        } else if tag == "img" {
            "image"
        } else {
            "box"
        };
        if tag == "input" && kind != "input" {
            return Ok(None);
        }
        let only_text_children = child_indices
            .iter()
            .all(|child| matches!(self.nodes[*child].tag.as_str(), "#text" | "br"));
        if kind != "box" || tag == "#text" || only_text_children {
            let text = if kind == "input" {
                self.nodes[index]
                    .attrs
                    .get("value")
                    .cloned()
                    .unwrap_or_default()
            } else if kind == "image" {
                self.nodes[index]
                    .attrs
                    .get("alt")
                    .cloned()
                    .unwrap_or_default()
            } else {
                normalized(&self.text_content(index))
            };
            let node = &self.nodes[index];
            let label = node
                .attrs
                .get("aria-label")
                .filter(|s| !s.is_empty())
                .cloned()
                .or_else(|| node.attrs.get("id").and_then(|id| labels.get(id).cloned()))
                .unwrap_or_else(|| {
                    if kind == "input" {
                        let mut parent = node.parent;
                        while let Some(index) = parent {
                            if self.nodes[index].tag == "label" {
                                return normalized(&self.text_content(index));
                            }
                            parent = self.nodes[index].parent;
                        }
                        node.attrs
                            .get("placeholder")
                            .cloned()
                            .unwrap_or_else(|| "Text input".into())
                    } else {
                        text.clone()
                    }
                });
            if tag == "#text" && text.is_empty() {
                return Ok(None);
            }
            if kind == "image" {
                for name in ["width", "height"] {
                    let value = self.nodes[index]
                        .attrs
                        .get(name)
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|v| v.is_finite() && (1.0..=16384.0).contains(v));
                    if let Some(value) = value {
                        if name == "width" && style.size.width.is_auto() {
                            style.size.width = length(value);
                        }
                        if name == "height" && style.size.height.is_auto() {
                            style.size.height = length(value);
                        }
                    }
                }
            }
            let layout = tree
                .new_leaf_with_context(
                    style,
                    Measure {
                        text: text.clone(),
                        text_style: styles[index].text_style(),
                        image: kind == "image",
                    },
                )
                .map_err(|e| e.to_string())?;
            return Ok(Some(Render {
                node: index,
                layout,
                kind: if kind == "box" { "text" } else { kind },
                text,
                label,
                children: vec![],
            }));
        }
        let mut children = vec![];
        // Inline formatting is deliberately a bounded flow subset, not a claim
        // to implement CSS's inline formatting context or rich text shaping.
        if child_indices.iter().any(|child| {
            self.nodes[*child].tag == "#text" && !normalized(&self.nodes[*child].text).is_empty()
        }) {
            self.diagnose("mixed inline content uses separate flow boxes; full inline formatting is unsupported");
        }
        if !own_text.is_empty() {
            return Err("internal DOM text/container inconsistency".into());
        }
        for child in child_indices {
            if let Some(render) = self.build_render(child, styles, labels, tree)? {
                children.push(render);
            }
        }
        let ids = children
            .iter()
            .map(|child| child.layout)
            .collect::<Vec<_>>();
        let layout = tree
            .new_with_children(style, &ids)
            .map_err(|e| e.to_string())?;
        Ok(Some(Render {
            node: index,
            layout,
            kind,
            text: String::new(),
            label: String::new(),
            children,
        }))
    }
    fn paint(
        &self,
        render: &mut Render,
        tree: &crate::layout_tree::LayoutView<'_, Measure>,
        styles: &[Computed],
        parent: (f32, f32),
        clip: Option<[f32; 4]>,
        items: &mut Vec<PaintItem>,
    ) -> Result<(), String> {
        let layout = tree.layout(render.layout).map_err(|e| e.to_string())?;
        let style = &styles[render.node];
        let x = parent.0 + layout.location.x;
        let y = parent.1 + layout.location.y;
        let node = &self.nodes[render.node];
        if [x, y, layout.size.width, layout.size.height]
            .iter()
            .any(|n| !n.is_finite() || n.abs() > 10_000_000.0)
        {
            return Err("layout coordinate limit exceeded".into());
        }
        let id = if node.tag == "#text" {
            self.id(node.parent.unwrap_or(render.node))
        } else {
            self.id(render.node)
        };
        let child_clip = if style.layout.overflow.x != Overflow::Visible
            || style.layout.overflow.y != Overflow::Visible
        {
            let bounds = [
                x + layout.border.left,
                y + layout.border.top,
                (layout.size.width - layout.border.left - layout.border.right).max(0.0),
                (layout.size.height - layout.border.top - layout.border.bottom).max(0.0),
            ];
            Some(clip.map_or(bounds, |clip| intersection(clip, bounds)))
        } else {
            clip
        };
        let mut item = PaintItem {
            id,
            kind: render.kind.into(),
            x,
            y,
            width: layout.size.width,
            height: layout.size.height,
            content_rect: [
                x + layout.padding.left + layout.border.left,
                y + layout.padding.top + layout.border.top,
                (layout.size.width
                    - layout.padding.left
                    - layout.padding.right
                    - layout.border.left
                    - layout.border.right)
                    .max(0.0),
                (layout.size.height
                    - layout.padding.top
                    - layout.padding.bottom
                    - layout.border.top
                    - layout.border.bottom)
                    .max(0.0),
            ],
            text: render.text.clone(),
            href: node
                .attrs
                .get("href")
                .and_then(|s| self.resolve(s))
                .unwrap_or_default(),
            src: node
                .attrs
                .get("src")
                .and_then(|s| self.resolve(s))
                .unwrap_or_default(),
            color: style.color,
            background: style.background,
            border_color: style.border_color,
            border_width: style.border_width,
            radius: style.radius,
            font_size: style.font_size,
            bold: style.bold,
            font_weight: style.font_weight,
            font_variations: style.font_variations.clone(),
            spatial_weight: style.spatial_weight.is_some(),
            animated_weight: style
                .spatial_weight
                .as_ref()
                .is_some_and(|program| program.uses_time()),
            text_align: style.text_align.clone(),
            direction: style.direction.clone(),
            font_family: style.font_family.clone(),
            line_height: style.used_line_height(),
            clip,
            label: render.label.clone(),
        };
        if render.kind == "text" {
            if !node.tag.starts_with('#') {
                let mut background = item.clone();
                background.kind = "box".into();
                background.text.clear();
                items.push(background);
            }
            if !item.text.is_empty() {
                item.x += layout.padding.left + layout.border.left;
                item.y += layout.padding.top + layout.border.top;
                item.width = (item.width
                    - layout.padding.left
                    - layout.padding.right
                    - layout.border.left
                    - layout.border.right)
                    .max(0.0);
                item.height = (item.height
                    - layout.padding.top
                    - layout.padding.bottom
                    - layout.border.top
                    - layout.border.bottom)
                    .max(0.0);
                item.background = [0.0; 4];
                item.border_width = 0.0;
                item.clip = child_clip;
                items.push(item);
            }
        } else if !node.tag.starts_with('#') {
            items.push(item);
        }
        for child in &mut render.children {
            self.paint(child, tree, styles, (x, y), child_clip, items)?;
        }
        Ok(())
    }
}
fn intersection(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    [
        x,
        y,
        ((a[0] + a[2]).min(b[0] + b[2]) - x).max(0.0),
        ((a[1] + a[3]).min(b[1] + b[3]) - y).max(0.0),
    ]
}
