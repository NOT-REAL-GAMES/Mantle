//! Taffy's public low-level adapter, with property-correct calc percentage bases.
//! The high-level TaffyTree resolver is a placeholder that always returns zero.
use crate::calc::CalcArena;
use std::collections::HashMap;
use taffy::{prelude::*, *};

type MeasureFn<'a, C> =
    dyn FnMut(LayoutInput, NodeId, Option<&C>, &Style, &CalcArena) -> LayoutOutput + 'a;

pub(crate) struct LayoutView<'a, C> {
    tree: &'a mut TaffyTree<C>,
    measure: &'a mut MeasureFn<'a, C>,
    calc: &'a CalcArena,
    unrounded: HashMap<NodeId, Layout>,
    final_layout: HashMap<NodeId, Layout>,
}
impl<'a, C> LayoutView<'a, C> {
    pub fn new(
        tree: &'a mut TaffyTree<C>,
        calc: &'a CalcArena,
        measure: &'a mut MeasureFn<'a, C>,
    ) -> Self {
        Self {
            tree,
            measure,
            calc,
            unrounded: HashMap::new(),
            final_layout: HashMap::new(),
        }
    }
    pub fn compute(&mut self, root: NodeId, available: Size<AvailableSpace>) {
        compute_root_layout(self, root, available);
        round_layout(self, root);
    }
    pub fn layout(&self, node: NodeId) -> Result<&Layout, String> {
        self.final_layout
            .get(&node)
            .ok_or_else(|| "missing computed layout".into())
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
