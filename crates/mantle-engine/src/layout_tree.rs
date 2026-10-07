//! Taffy's public low-level adapter, with property-correct calc percentage bases.
//! The high-level TaffyTree resolver is a placeholder that always returns zero.
use crate::calc::CalcArena;
use std::collections::HashMap;
use taffy::util::{MaybeResolve, ResolveOrZero};
use taffy::{prelude::*, *};

#[derive(Clone)]
pub(crate) struct TableCell {
    pub node: NodeId,
    pub column: usize,
    pub span: usize,
    pub style: Style,
}
#[derive(Clone)]
pub(crate) struct TableLayout {
    pub columns: usize,
    pub cells: Vec<TableCell>,
}

#[derive(Clone)]
pub(crate) struct InlineItem {
    pub node: NodeId,
    pub space_before: bool,
    pub align: crate::css::VerticalAlign,
}
#[derive(Clone)]
pub(crate) struct InlineRun {
    pub items: Vec<InlineItem>,
    pub space: NodeId,
    pub line_height: f32,
    pub text_align: String,
    pub rtl: bool,
}
struct LineItem {
    node: NodeId,
    layout: Layout,
    align: crate::css::VerticalAlign,
    relative_x: f32,
}
type MeasureFn<'a, C> =
    dyn FnMut(LayoutInput, NodeId, Option<&C>, &Style, &CalcArena) -> LayoutOutput + 'a;

pub(crate) struct LayoutView<'a, C> {
    tree: &'a mut TaffyTree<C>,
    measure: &'a mut MeasureFn<'a, C>,
    calc: &'a CalcArena,
    unrounded: HashMap<NodeId, Layout>,
    final_layout: HashMap<NodeId, Layout>,
    locations: HashMap<NodeId, Point<f32>>,
    tables: HashMap<NodeId, TableLayout>,
    inline_runs: HashMap<NodeId, InlineRun>,
    inline_work: usize,
    inline_error: Option<String>,
}
impl<'a, C> LayoutView<'a, C> {
    pub fn new(
        tree: &'a mut TaffyTree<C>,
        calc: &'a CalcArena,
        measure: &'a mut MeasureFn<'a, C>,
        tables: HashMap<NodeId, TableLayout>,
        inline_runs: HashMap<NodeId, InlineRun>,
    ) -> Self {
        Self {
            tree,
            measure,
            calc,
            unrounded: HashMap::new(),
            final_layout: HashMap::new(),
            locations: HashMap::new(),
            tables,
            inline_runs,
            inline_work: 0,
            inline_error: None,
        }
    }
    pub fn compute(&mut self, root: NodeId, available: Size<AvailableSpace>) -> Result<(), String> {
        compute_root_layout(self, root, available);
        if let Some(error) = self.inline_error.take() {
            return Err(error);
        }
        round_layout(self, root);
        // Layout-only edges can differ from DOM ancestry for positioned boxes.
        // Resolve locations once, then retain DOM paint order and clipping.
        let mut pending = vec![(root, Point::ZERO)];
        while let Some((node, parent)) = pending.pop() {
            let location = parent + self.final_layout[&node].location;
            self.locations.insert(node, location);
            pending.extend(self.tree.child_ids(node).map(|child| (child, location)));
        }
        Ok(())
    }
    pub fn layout(&self, node: NodeId) -> Result<&Layout, String> {
        self.final_layout
            .get(&node)
            .ok_or_else(|| "missing computed layout".into())
    }
    pub fn location(&self, node: NodeId) -> Result<Point<f32>, String> {
        self.locations
            .get(&node)
            .copied()
            .ok_or_else(|| "missing computed location".into())
    }
    fn compute_with_block(
        &mut self,
        node: NodeId,
        inputs: LayoutInput,
        block: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return compute_hidden_layout(self, node);
        }
        compute_cached_layout(self, node, inputs, |view, node, inputs| {
            let display = view.tree.style(node).expect("valid layout node").display;
            if let Some(run) = view.inline_runs.get(&node).cloned() {
                return view.compute_inline_run(node, inputs, run);
            }
            if display != Display::None
                && let Some(table) = view.tables.get(&node).cloned()
            {
                view.size_table_columns(node, inputs, table);
                return compute_block_layout(view, node, inputs, block);
            }
            match (display, view.child_count(node) > 0) {
                (Display::None, _) => compute_hidden_layout(view, node),
                (Display::Block, true) => compute_block_layout(view, node, inputs, block),
                (Display::Flex, true) => compute_flexbox_layout(view, node, inputs),
                (_, false) => (view.measure)(
                    inputs,
                    node,
                    view.tree.get_node_context(node),
                    view.tree.style(node).expect("valid layout node"),
                    view.calc,
                ),
                _ => compute_hidden_layout(view, node),
            }
        })
    }
    fn inline_child(&mut self, node: NodeId, input: LayoutInput) -> LayoutOutput {
        self.inline_work += 1;
        if self.inline_work > 100_000 {
            self.inline_error = Some(crate::error::LAYOUT_INLINE_WORK.into());
            return LayoutOutput::HIDDEN;
        }
        self.compute_child_layout(node, input)
    }
    fn compute_inline_run(
        &mut self,
        node: NodeId,
        input: LayoutInput,
        run: InlineRun,
    ) -> LayoutOutput {
        let style = self.tree.style(node).expect("inline run").clone();
        let calc = self.calc;
        // Anonymous line boxes have no authored border/padding. Taffy's leaf
        // wrapper supplies the containing block's definite width and sizing
        // contract, while this callback owns atomic inline layout completely.
        compute_leaf_layout(
            input,
            &style,
            |value, basis| calc.resolve(value, basis),
            |known, available| self.inline_contents(input, known, available, &run),
        )
    }
    fn inline_contents(
        &mut self,
        input: LayoutInput,
        known: Size<Option<f32>>,
        available: Size<AvailableSpace>,
        run: &InlineRun,
    ) -> Size<f32> {
        let width = known.width.or_else(|| match available.width {
            AvailableSpace::Definite(width) => Some(width.max(0.0)),
            _ => None,
        });
        let parent_size = Size {
            width,
            height: input.parent_size.height,
        };
        let child_input = LayoutInput {
            run_mode: RunMode::ComputeSize,
            sizing_mode: SizingMode::InherentSize,
            axis: RequestedAxis::Both,
            known_dimensions: Size::NONE,
            known_dimensions_are_definite: Size {
                width: true,
                height: true,
            },
            parent_size,
            available_space: Size {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            vertical_margins_are_collapsible: Line::FALSE,
        };
        let space = self.inline_child(run.space, child_input).size.width;
        let mut line = Vec::new();
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut line_height = run.line_height;
        let mut widest = 0.0f32;
        for (order, item) in run.items.iter().enumerate() {
            if self.inline_error.is_some() {
                break;
            }
            let style = self.tree.style(item.node).expect("inline child").clone();
            let calc = self.calc;
            let resolve = |value, basis| calc.resolve(value, basis);
            let margin = style.margin.resolve_or_zero(width, resolve);
            let padding = style.padding.resolve_or_zero(width, resolve);
            let border = style.border.resolve_or_zero(width, resolve);
            let minimum = self
                .inline_child(
                    item.node,
                    LayoutInput {
                        available_space: Size {
                            width: AvailableSpace::MinContent,
                            height: AvailableSpace::MaxContent,
                        },
                        ..child_input
                    },
                )
                .size
                .width;
            let maximum = self
                .inline_child(item.node, child_input)
                .size
                .width
                .max(minimum);
            let box_width = match available.width {
                AvailableSpace::MinContent if known.width.is_none() => minimum,
                AvailableSpace::MaxContent if known.width.is_none() => maximum,
                _ => maximum
                    .min((width.unwrap_or(maximum) - margin.left - margin.right).max(minimum)),
            };
            let dimensions = Size {
                width: Some(box_width),
                height: None,
            };
            let measured = self.inline_child(
                item.node,
                LayoutInput {
                    run_mode: input.run_mode,
                    known_dimensions: dimensions,
                    available_space: Size {
                        width: AvailableSpace::Definite(box_width),
                        height: AvailableSpace::MaxContent,
                    },
                    ..child_input
                },
            );
            let outer = measured.size.width + margin.left + margin.right;
            let mut gap = if !line.is_empty() && item.space_before {
                space
            } else {
                0.0
            };
            let wrap = match available.width {
                AvailableSpace::MinContent if known.width.is_none() => !line.is_empty(),
                _ => width.is_some_and(|limit| !line.is_empty() && x + gap + outer > limit + 0.001),
            };
            if wrap {
                widest = widest.max(x);
                self.finish_inline_line(&mut line, [x, y, line_height], width, run, input.run_mode);
                y += line_height;
                x = 0.0;
                gap = 0.0;
                line_height = run.line_height;
            }
            x += gap;
            let inset_x = style
                .inset
                .left
                .maybe_resolve(width, resolve)
                .or_else(|| style.inset.right.maybe_resolve(width, resolve).map(|v| -v))
                .unwrap_or(0.0);
            let inset_y = style
                .inset
                .top
                .maybe_resolve(parent_size.height, resolve)
                .or_else(|| {
                    style
                        .inset
                        .bottom
                        .maybe_resolve(parent_size.height, resolve)
                        .map(|v| -v)
                })
                .unwrap_or(0.0);
            let layout = Layout {
                order: order as u32,
                location: Point {
                    x: x + margin.left,
                    y: margin.top + inset_y,
                },
                size: measured.size,
                scrollable_overflow_rect: measured.scrollable_overflow_rect,
                scrollbar_size: Size::ZERO,
                border,
                padding,
                margin,
            };
            line_height = line_height.max(measured.size.height + margin.top + margin.bottom);
            line.push(LineItem {
                node: item.node,
                layout,
                align: item.align,
                relative_x: inset_x,
            });
            x += outer;
        }
        if !line.is_empty() {
            widest = widest.max(x);
            self.finish_inline_line(&mut line, [x, y, line_height], width, run, input.run_mode);
            y += line_height;
        }
        Size {
            width: known.width.unwrap_or(widest),
            height: y,
        }
    }
    fn finish_inline_line(
        &mut self,
        line: &mut Vec<LineItem>,
        metrics: [f32; 3],
        width: Option<f32>,
        run: &InlineRun,
        mode: RunMode,
    ) {
        let [used, y, height] = metrics;
        if mode == RunMode::PerformLayout {
            let remaining = (width.unwrap_or(used) - used).max(0.0);
            let offset = match run.text_align.as_str() {
                "center" => remaining / 2.0,
                "right" => remaining,
                "end" if !run.rtl => remaining,
                "start" | "justify" if run.rtl => remaining,
                _ => 0.0,
            };
            for item in line.iter_mut() {
                if run.rtl {
                    item.layout.location.x = used - item.layout.location.x - item.layout.size.width
                        + item.layout.margin.left
                        - item.layout.margin.right;
                }
                item.layout.location.x += offset + item.relative_x;
                item.layout.location.y += y + match item.align {
                    crate::css::VerticalAlign::Top => 0.0,
                    crate::css::VerticalAlign::Bottom | crate::css::VerticalAlign::Baseline => {
                        height
                            - item.layout.size.height
                            - item.layout.margin.top
                            - item.layout.margin.bottom
                    }
                };
                self.set_unrounded_layout(item.node, &item.layout);
            }
        }
        line.clear();
    }
    fn size_table_columns(&mut self, node: NodeId, inputs: LayoutInput, mut table: TableLayout) {
        if table.columns == 0 {
            return;
        }
        // Restore authored sizes before intrinsic measurement. A table may be
        // queried at several widths during flex/block intrinsic sizing.
        for cell in &table.cells {
            self.tree
                .set_style(cell.node, cell.style.clone())
                .expect("valid table cell");
        }
        let mut minimum = vec![0.0f32; table.columns];
        let mut maximum = vec![0.0f32; table.columns];
        table.cells.sort_by_key(|cell| cell.span);
        for cell in &table.cells {
            for (space, columns) in [
                (AvailableSpace::MinContent, &mut minimum),
                (AvailableSpace::MaxContent, &mut maximum),
            ] {
                let output = self.compute_child_layout(
                    cell.node,
                    LayoutInput {
                        run_mode: RunMode::ComputeSize,
                        sizing_mode: SizingMode::InherentSize,
                        axis: RequestedAxis::Horizontal,
                        known_dimensions: Size::NONE,
                        known_dimensions_are_definite: Size {
                            width: true,
                            height: true,
                        },
                        parent_size: Size::NONE,
                        available_space: Size {
                            width: space,
                            height: AvailableSpace::MaxContent,
                        },
                        vertical_margins_are_collapsible: Line::FALSE,
                    },
                );
                let span = &mut columns[cell.column..cell.column + cell.span];
                let deficit =
                    (output.size.width - span.iter().sum::<f32>()).max(0.0) / cell.span as f32;
                for value in span {
                    *value += deficit;
                }
            }
        }
        for (min, max) in minimum.iter().zip(&mut maximum) {
            *max = max.max(*min);
        }
        let style = self.tree.style(node).expect("valid table style");
        let resolve = |value, basis| self.calc.resolve(value, basis);
        let padding = style
            .padding
            .resolve_or_zero(inputs.parent_size.width, resolve);
        let border = style
            .border
            .resolve_or_zero(inputs.parent_size.width, resolve);
        let inset = padding.left + padding.right + border.left + border.right;
        let authored = style
            .size
            .width
            .maybe_resolve(inputs.parent_size.width, resolve)
            .map(|width| {
                width
                    + if style.box_sizing == BoxSizing::ContentBox {
                        inset
                    } else {
                        0.0
                    }
            });
        let minimum_total = minimum.iter().sum::<f32>();
        let maximum_total = maximum.iter().sum::<f32>();
        let available = match inputs.available_space.width {
            AvailableSpace::Definite(width) => (width - inset).max(0.0),
            AvailableSpace::MinContent => minimum_total,
            AvailableSpace::MaxContent => maximum_total,
        };
        let width = inputs
            .known_dimensions
            .width
            .or(authored)
            .map(|width| (width - inset).max(0.0))
            .unwrap_or(available);
        let mut columns = minimum.clone();
        if width >= minimum_total {
            let flexibility = (maximum_total - minimum_total).max(0.0);
            let remaining = width - minimum_total;
            for (i, column) in columns.iter_mut().enumerate() {
                *column += if flexibility > 0.0 {
                    remaining * (maximum[i] - minimum[i]) / flexibility
                } else {
                    remaining / table.columns as f32
                };
            }
        } else if minimum_total > 0.0 {
            // This bounded table subset lets content wrap below its preferred
            // minimum when the containing viewport is narrower than the table.
            for column in &mut columns {
                *column *= width / minimum_total;
            }
        }
        for cell in table.cells {
            let mut style = cell.style;
            style.box_sizing = BoxSizing::BorderBox;
            style.size.width = length(
                columns[cell.column..cell.column + cell.span]
                    .iter()
                    .sum::<f32>(),
            );
            style.min_size.width = length(0.0);
            style.flex_grow = 0.0;
            style.flex_shrink = 0.0;
            self.tree
                .set_style(cell.node, style)
                .expect("valid table cell");
        }
    }
}
impl<C> TraversePartialTree for LayoutView<'_, C> {
    type ChildIter<'a>
        = <TaffyTree<C> as TraversePartialTree>::ChildIter<'a>
    where
        Self: 'a;
    fn child_ids(&self, node: NodeId) -> Self::ChildIter<'_> {
        self.tree.child_ids(node)
    }
    fn child_count(&self, node: NodeId) -> usize {
        self.tree.child_count(node)
    }
    fn get_child_id(&self, node: NodeId, index: usize) -> NodeId {
        self.tree.get_child_id(node, index)
    }
}
impl<C> TraverseTree for LayoutView<'_, C> {}
impl<C> LayoutPartialTree for LayoutView<'_, C> {
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type CustomIdent = String;
    fn get_core_container_style(&self, node: NodeId) -> &Style {
        self.tree.style(node).expect("valid layout node")
    }
    fn set_unrounded_layout(&mut self, node: NodeId, layout: &Layout) {
        self.unrounded.insert(node, *layout);
    }
    fn resolve_calc_value(&self, value: *const (), basis: f32) -> f32 {
        self.calc.resolve(value, basis)
    }
    fn compute_child_layout(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.compute_with_block(node, inputs, None)
    }
}
impl<C> CacheTree for LayoutView<'_, C> {
    fn cache_get(&mut self, node: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        self.tree.cache_get(node, input)
    }
    fn cache_store(&mut self, node: NodeId, input: &LayoutInput, output: LayoutOutput) {
        self.tree.cache_store(node, input, output);
    }
    fn cache_clear(&mut self, node: NodeId) {
        self.tree.cache_clear(node);
    }
}
impl<C> LayoutBlockContainer for LayoutView<'_, C> {
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;
    fn get_block_container_style(&self, node: NodeId) -> &Style {
        self.get_core_container_style(node)
    }
    fn get_block_child_style(&self, node: NodeId) -> &Style {
        self.get_core_container_style(node)
    }
    fn compute_block_child_layout(
        &mut self,
        node: NodeId,
        inputs: LayoutInput,
        block: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        self.compute_with_block(node, inputs, block)
    }
}
impl<C> LayoutFlexboxContainer for LayoutView<'_, C> {
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;
    fn get_flexbox_container_style(&self, node: NodeId) -> &Style {
        self.get_core_container_style(node)
    }
    fn get_flexbox_child_style(&self, node: NodeId) -> &Style {
        self.get_core_container_style(node)
    }
}
impl<C> RoundTree for LayoutView<'_, C> {
    fn get_unrounded_layout(&self, node: NodeId) -> Layout {
        self.unrounded.get(&node).copied().unwrap_or_default()
    }
    fn set_final_layout(&mut self, node: NodeId, layout: &Layout) {
        self.final_layout.insert(node, *layout);
    }
}
