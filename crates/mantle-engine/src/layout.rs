use crate::error::{
    LAYOUT_COLUMNS, LAYOUT_COORDINATES, LAYOUT_DOCUMENT_COORDINATES, LAYOUT_ITEMS,
    LAYOUT_MEASUREMENT, LAYOUT_MEASUREMENT_CALLS,
};
use crate::{
    PaintItem, Scene,
    css::{self, Computed, OuterDisplay, TableRole},
    dom::Document,
};
use std::collections::HashMap;
use taffy::{prelude::*, style::Overflow};

struct Measure {
    text: String,
    text_style: crate::TextStyle,
    image: bool,
    image_size: Option<[f32; 2]>,
}
struct Render {
    node: usize,
    layout: NodeId,
    kind: &'static str,
    text: String,
    label: String,
    children: Vec<Render>,
}
fn css_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{000c}')
}
fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Document {
    pub fn css_statistics(&self) -> crate::CssStatistics {
        self.css_statistics.clone()
    }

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
        if self.stylesheets_dirty {
            self.rebuild_rules()?;
        }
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
            [width, height],
            &calc,
            self.generation,
            &mut self.diagnostics,
            &mut self.css_statistics,
        )?;
        if calc.reject_feedback_loops(&self.nodes, &styles, self.generation) {
            styles = css::compute(
                &self.nodes,
                &self.rules,
                [width, height],
                &calc,
                self.generation,
                &mut self.diagnostics,
                &mut self.css_statistics,
            )?;
            if calc.reject_feedback_loops(&self.nodes, &styles, self.generation) {
                calc.disable_relative_layout();
                styles = css::compute(
                    &self.nodes,
                    &self.rules,
                    [width, height],
                    &calc,
                    self.generation,
                    &mut self.diagnostics,
                    &mut self.css_statistics,
                )?;
            }
        }
        let mut labels = HashMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if node.alive
                && !node.parser_pending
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
        self.position_layout_nodes(&render, &styles, &mut tree)?;
        let inline_runs = self.inline_layouts(&render, &styles, &mut tree)?;
        let tables = self.table_layouts(&render, &styles, &tree)?;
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
        let (mut items, geometry_items, root_height) = {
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
                                if let Some([width, height]) = context.image_size {
                                    return match (known.width, known.height) {
                                        (Some(width), Some(height)) => Size { width, height },
                                        (Some(w), None) => Size {
                                            width: w,
                                            height: height * w / width,
                                        },
                                        (None, Some(h)) => Size {
                                            width: width * h / height,
                                            height: h,
                                        },
                                        (None, None) => Size { width, height },
                                    };
                                }
                                return Size {
                                    width: known.width.unwrap_or(320.0),
                                    height: known.height.unwrap_or(180.0),
                                };
                            }
                            if context.text.is_empty() {
                                return Size::ZERO;
                            }
                            let mut available_width = known
                                .width
                                .unwrap_or(match available.width {
                                    AvailableSpace::Definite(w) => w,
                                    AvailableSpace::MinContent => 1.0,
                                    AvailableSpace::MaxContent => 100_000.0,
                                })
                                .clamp(1.0, 100_000.0);
                            if known.width.is_none()
                                && matches!(available.width, AvailableSpace::MinContent)
                            {
                                let mut minimum = 0.0f32;
                                for word in context.text.split_whitespace() {
                                    calls += 1;
                                    if calls > 100_000 {
                                        invalid_measure = true;
                                        return Size::ZERO;
                                    }
                                    let (width, height) =
                                        measure(word, &context.text_style, 100_000.0);
                                    if !width.is_finite()
                                        || !height.is_finite()
                                        || !(0.0..=1_000_000.0).contains(&width)
                                        || !(0.0..=1_000_000.0).contains(&height)
                                    {
                                        invalid_measure = true;
                                        return Size::ZERO;
                                    }
                                    minimum = minimum.max(width);
                                }
                                available_width = minimum.clamp(1.0, 100_000.0);
                            }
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
            let mut view = crate::layout_tree::LayoutView::new(
                &mut tree,
                &calc.arena,
                &mut measure_leaf,
                tables,
                inline_runs,
            );
            view.compute(
                render.layout,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::MaxContent,
                },
            )?;
            calc.arena.check()?;
            let mut items = vec![];
            self.paint(&mut render, &view, &styles, None, &mut items)?;
            let geometry_items = items
                .iter()
                .filter(|item| item.kind != "text")
                .map(|item| (item.id, [item.x, item.y, item.width, item.height]))
                .collect::<Vec<_>>();
            // Hidden boxes still participate in layout and DOM geometry. Each
            // descendant has its own inherited/overridden visibility value.
            items.retain(|item| styles[((item.id & 0x3fff) - 1) as usize].visible);
            let root_height = view.layout(render.layout)?.size.height;
            (items, geometry_items, root_height)
        };
        if invalid_measure {
            return Err(LAYOUT_MEASUREMENT.into());
        }
        for diagnostic in calc.diagnostics() {
            self.diagnose(diagnostic);
        }
        if items.len() > 20_000 {
            return Err(LAYOUT_ITEMS.into());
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
                return Err(LAYOUT_MEASUREMENT_CALLS.into());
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
            .position(|n| n.alive && !n.parser_pending && n.tag == "title")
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
            return Err(LAYOUT_DOCUMENT_COORDINATES.into());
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
        for (id, bounds) in geometry_items {
            let index = self.web_index(id)?;
            geometry
                .insert_element(
                    id,
                    self.nodes[index].attrs.get("id").map(String::as_str),
                    mantle_css_calc::RelativeRect::new(bounds)
                        .map_err(|error| error.to_string())?,
                )
                .map_err(|error| error.to_string())?;
            snapshot_styles.insert(
                id,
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
                script_blocker: self.script_blocker.clone(),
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
        if !node.alive || node.parser_pending || styles[index].layout.display == Display::None {
            return Ok(None);
        }
        let tag = node.tag.clone();
        let own_text = node.text.clone();
        let child_indices: Vec<_> = node
            .children
            .iter()
            .copied()
            .filter(|child| !self.nodes[*child].parser_pending)
            .collect();
        let checkbox = tag == "input"
            && node
                .attrs
                .get("type")
                .is_some_and(|v| v.eq_ignore_ascii_case("checkbox"));
        let mut style = styles[index].layout.clone();
        if styles[index].outer_display == OuterDisplay::InlineBlock {
            // Taffy's containment flag establishes the independent block
            // formatting context required inside an inline-block. Painting
            // still follows the authored overflow style, not containment.
            style.contain = taffy::Contain::PAINT;
        } else if styles[index].outer_display == OuterDisplay::Inline {
            style.size = Size::auto();
            style.min_size = Size::auto();
            style.max_size = Size::auto();
            style.margin.top = length(0.0);
            style.margin.bottom = length(0.0);
        }
        if style.overflow.x == Overflow::Scroll || style.overflow.y == Overflow::Scroll {
            self.diagnose("independent nested scroll containers are unsupported; overflow is clipped and document scrolling is available");
        }
        let kind = if checkbox {
            "checkbox"
        } else if tag == "button" {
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
        if tag == "input" && !matches!(kind, "input" | "checkbox") {
            return Ok(None);
        }
        let only_text_children = child_indices
            .iter()
            .all(|child| matches!(self.nodes[*child].tag.as_str(), "#text" | "br"));
        if kind != "box" || tag == "#text" || only_text_children {
            let text = if kind == "checkbox" {
                String::new()
            } else if kind == "input" {
                self.web_input_value(self.id(index))?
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
                    if matches!(kind, "input" | "checkbox") {
                        let mut parent = node.parent;
                        while let Some(index) = parent {
                            if self.nodes[index].tag == "label" {
                                return normalized(&self.text_content(index));
                            }
                            parent = self.nodes[index].parent;
                        }
                        node.attrs.get("placeholder").cloned().unwrap_or_else(|| {
                            if kind == "checkbox" {
                                "Checkbox".into()
                            } else {
                                "Text input".into()
                            }
                        })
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
            if kind == "image"
                && let Some([width, height]) = self.nodes[index].image_size
            {
                style.aspect_ratio = Some(width as f32 / height as f32);
                if style.size.width.is_auto() && style.size.height.is_auto() {
                    style.size.width = length(width as f32);
                }
            }
            let layout = tree
                .new_leaf_with_context(
                    style,
                    Measure {
                        text: text.clone(),
                        text_style: styles[index].text_style(),
                        image: kind == "image",
                        image_size: self.nodes[index]
                            .image_size
                            .map(|size| size.map(|v| v as f32)),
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
        if !own_text.is_empty() {
            return Err("internal DOM text/container inconsistency".into());
        }
        if styles[index].table_role == TableRole::Row {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Row;
            style.align_items = Some(AlignItems::STRETCH);
            style.gap = Size {
                width: length(0.0),
                height: length(0.0),
            };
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
            label: if self.nodes[index].clickable || tag == "label" {
                self.nodes[index]
                    .attrs
                    .get("aria-label")
                    .cloned()
                    .unwrap_or_else(|| {
                        normalized(&self.text_content(index))
                            .chars()
                            .take(1024)
                            .collect()
                    })
            } else {
                String::new()
            },
            children,
        }))
    }
    fn position_layout_nodes(
        &mut self,
        render: &Render,
        styles: &[Computed],
        tree: &mut TaffyTree<Measure>,
    ) -> Result<(), String> {
        let mut pending = vec![(render, render.layout)];
        while let Some((parent, containing_block)) = pending.pop() {
            for child in &parent.children {
                let style = &styles[child.node];
                if style.layout.position == Position::Absolute && parent.layout != containing_block
                {
                    let inset = style.layout.inset;
                    if (!inset.left.is_auto() || !inset.right.is_auto())
                        && (!inset.top.is_auto() || !inset.bottom.is_auto())
                    {
                        // Taffy treats every parent as positioned. Only layout
                        // edges change: the DOM/Render hierarchy still controls
                        // inherited styles, events, paint order, and clipping.
                        tree.remove_child(parent.layout, child.layout)
                            .map_err(|error| error.to_string())?;
                        tree.add_child(containing_block, child.layout)
                            .map_err(|error| error.to_string())?;
                    } else {
                        self.diagnose("absolute positioning through static ancestors requires an explicit inset on each axis; hypothetical static positioning is unsupported");
                    }
                }
                pending.push((
                    child,
                    if style.position_static {
                        containing_block
                    } else {
                        child.layout
                    },
                ));
            }
        }
        Ok(())
    }
    fn inline_layouts(
        &mut self,
        render: &Render,
        styles: &[Computed],
        tree: &mut TaffyTree<Measure>,
    ) -> Result<HashMap<NodeId, crate::layout_tree::InlineRun>, String> {
        let mut runs = HashMap::new();
        let boundaries = self.inline_boundaries(styles);
        let mut pending = vec![render];
        while let Some(parent) = pending.pop() {
            pending.extend(&parent.children);
            let parent_style = &styles[parent.node];
            if parent_style.layout.display != Display::Block
                || matches!(
                    parent_style.table_role,
                    TableRole::Table | TableRole::Group | TableRole::Row
                )
            {
                continue;
            }
            let actual = tree
                .children(parent.layout)
                .map_err(|error| error.to_string())?;
            tree.set_children(parent.layout, &[])
                .map_err(|error| error.to_string())?;
            let children = parent
                .children
                .iter()
                .map(|child| (child.layout, child))
                .collect::<HashMap<_, _>>();
            if parent
                .children
                .iter()
                .any(|child| styles[child.node].layout.float.is_floated())
                && parent
                    .children
                    .iter()
                    .any(|child| styles[child.node].outer_display != OuterDisplay::Block)
            {
                self.diagnose("inline text wrapping around floats is unsupported; float-only block layout and inline-block contents are supported");
            }
            let mut output = Vec::new();
            let mut inline = Vec::new();
            let mut spaces = false;
            let mut raw_cursor = 0;
            for id in actual {
                let Some(child) = children.get(&id) else {
                    // Positioned descendants relocated from a static ancestor
                    // are not inline participants and retain their layout edge.
                    output.push(id);
                    continue;
                };
                while let Some(raw) = self.nodes[parent.node].children.get(raw_cursor).copied() {
                    raw_cursor += 1;
                    if raw == child.node {
                        break;
                    }
                    if self.nodes[raw].tag == "#text" && self.nodes[raw].text.chars().any(css_space)
                    {
                        spaces = true;
                    }
                }
                let child_style = &styles[child.node];
                if child_style.layout.position == Position::Absolute {
                    output.push(id);
                    continue;
                }
                if child_style.outer_display == OuterDisplay::Block {
                    Self::flush_inline_run(
                        &mut inline,
                        &mut output,
                        &mut runs,
                        parent_style,
                        tree,
                    )?;
                    output.push(id);
                    spaces = false;
                    continue;
                }
                if boundaries[child.node][0] == Some(true) {
                    spaces = true;
                }
                inline.push(crate::layout_tree::InlineItem {
                    node: id,
                    space_before: spaces,
                    align: child_style.vertical_align,
                });
                spaces = boundaries[child.node][1] == Some(true);
            }
            Self::flush_inline_run(&mut inline, &mut output, &mut runs, parent_style, tree)?;
            tree.set_children(parent.layout, &output)
                .map_err(|error| error.to_string())?;
        }
        if !runs.is_empty() {
            self.diagnose("inline formatting uses atomic text runs and line-box-bottom baseline fallback; cross-element text fragmentation and font-baseline alignment are unsupported");
        }
        Ok(runs)
    }
    fn inline_boundaries(&self, styles: &[Computed]) -> Vec<[Option<bool>; 2]> {
        // Text painting trims each atomic run. Preserve collapsed boundary
        // whitespace through nested inline elements, in one bounded DOM walk.
        // Inline-block contents belong to their own formatting context and
        // must not insert whitespace between the surrounding atomic boxes.
        let mut boundaries = vec![[None, None]; self.nodes.len()];
        let mut pending = vec![(0, false)];
        while let Some((index, visited)) = pending.pop() {
            let node = &self.nodes[index];
            if !node.alive || node.parser_pending || styles[index].layout.display == Display::None {
                continue;
            }
            if !visited {
                pending.push((index, true));
                pending.extend(node.children.iter().map(|&child| (child, false)));
                continue;
            }
            boundaries[index] = if styles[index].outer_display != OuterDisplay::Inline {
                [Some(false), Some(false)]
            } else if !node.text.is_empty() {
                [
                    node.text.chars().next().map(css_space),
                    node.text.chars().next_back().map(css_space),
                ]
            } else {
                [
                    node.children.iter().find_map(|&child| boundaries[child][0]),
                    node.children
                        .iter()
                        .rev()
                        .find_map(|&child| boundaries[child][1]),
                ]
            };
        }
        boundaries
    }
    fn flush_inline_run(
        items: &mut Vec<crate::layout_tree::InlineItem>,
        output: &mut Vec<NodeId>,
        runs: &mut HashMap<NodeId, crate::layout_tree::InlineRun>,
        parent: &Computed,
        tree: &mut TaffyTree<Measure>,
    ) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let ids = items.iter().map(|item| item.node).collect::<Vec<_>>();
        let run = tree
            .new_with_children(
                Style {
                    display: Display::Block,
                    ..Style::default()
                },
                &ids,
            )
            .map_err(|error| error.to_string())?;
        let space = tree
            .new_leaf_with_context(
                Style::default(),
                Measure {
                    text: " ".into(),
                    text_style: parent.text_style(),
                    image: false,
                    image_size: None,
                },
            )
            .map_err(|error| error.to_string())?;
        runs.insert(
            run,
            crate::layout_tree::InlineRun {
                items: std::mem::take(items),
                space,
                line_height: if parent.used_line_height() < 0.0 {
                    parent.font_size * 1.2
                } else {
                    parent.used_line_height()
                },
                text_align: parent.text_align.clone(),
                rtl: parent.direction == "rtl",
            },
        );
        output.push(run);
        Ok(())
    }
    fn table_layouts(
        &mut self,
        render: &Render,
        styles: &[Computed],
        tree: &TaffyTree<Measure>,
    ) -> Result<HashMap<NodeId, crate::layout_tree::TableLayout>, String> {
        fn rows<'a>(render: &'a Render, styles: &[Computed], output: &mut Vec<&'a Render>) {
            for child in &render.children {
                match styles[child.node].table_role {
                    TableRole::Row => output.push(child),
                    TableRole::Group => rows(child, styles, output),
                    _ => {}
                }
            }
        }
        let mut tables = HashMap::new();
        let mut pending = vec![render];
        while let Some(render) = pending.pop() {
            pending.extend(&render.children);
            if styles[render.node].table_role != TableRole::Table {
                continue;
            }
            let mut table_rows = vec![];
            rows(render, styles, &mut table_rows);
            let mut table = crate::layout_tree::TableLayout {
                columns: 0,
                cells: vec![],
            };
            for row in table_rows {
                let mut column = 0;
                for cell in &row.children {
                    if styles[cell.node].table_role != TableRole::Cell {
                        continue;
                    }
                    let node = &self.nodes[cell.node];
                    let span = node
                        .attrs
                        .get("colspan")
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|n| *n > 0)
                        .unwrap_or(1);
                    if span > 256 || column + span > 256 {
                        return Err(LAYOUT_COLUMNS.into());
                    }
                    if node.attrs.get("rowspan").is_some_and(|value| value != "1") {
                        self.diagnose("table rowspan is unsupported; cells occupy one row");
                    }
                    table.cells.push(crate::layout_tree::TableCell {
                        node: cell.layout,
                        column,
                        span,
                        style: tree.style(cell.layout).map_err(|e| e.to_string())?.clone(),
                    });
                    column += span;
                }
                table.columns = table.columns.max(column);
            }
            tables.insert(render.layout, table);
        }
        Ok(tables)
    }
    fn paint(
        &self,
        render: &mut Render,
        tree: &crate::layout_tree::LayoutView<'_, Measure>,
        styles: &[Computed],
        clip: Option<[f32; 4]>,
        items: &mut Vec<PaintItem>,
    ) -> Result<(), String> {
        let layout = tree.layout(render.layout).map_err(|e| e.to_string())?;
        let style = &styles[render.node];
        let location = tree.location(render.layout)?;
        let x = location.x;
        let y = location.y;
        let node = &self.nodes[render.node];
        if [x, y, layout.size.width, layout.size.height]
            .iter()
            .any(|n| !n.is_finite() || n.abs() > 10_000_000.0)
        {
            return Err(LAYOUT_COORDINATES.into());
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
            checked: node.is_checked(),
            clickable: node.clickable || (node.tag == "label" && node.attrs.contains_key("for")),
            kind: render.kind.into(),
            input_type: crate::input::input_type(node).into(),
            read_only: self.is_text_input(render.node) && node.attrs.contains_key("readonly"),
            disabled: self.input_disabled(render.node),
            required: node.tag == "input" && node.attrs.contains_key("required"),
            multiple: node.tag == "input" && node.attrs.contains_key("multiple"),
            placeholder: if node.tag == "input" {
                node.attrs
                    .get("placeholder")
                    .map(|s| s.replace(['\r', '\n'], ""))
                    .unwrap_or_default()
            } else {
                String::new()
            },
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
                .and_then(|s| self.resolve_image(s))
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
            self.paint(child, tree, styles, child_clip, items)?;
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
