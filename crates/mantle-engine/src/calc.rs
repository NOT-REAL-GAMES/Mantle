//! Document-scoped compilation and bounded, deterministic computed-value work.
use mantle_css_calc::{
    CalcContext, CalcEvaluator, CalcProgram, CalcValue, GeometryContext, RelativeGeometry,
    RelativeRect,
};
use std::sync::Arc;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct CalcStatistics {
    pub evaluations: usize,
    pub cache_hits: usize,
    pub errors: usize,
}
#[derive(Clone, Copy)]
struct LengthValue {
    px: f64,
    percent: f64,
    nonnegative: bool,
}
#[derive(Default)]
pub(crate) struct CalcArena {
    values: RefCell<Vec<LengthValue>>,
    handles: RefCell<HashMap<(u64, u64, bool), usize>>,
    invalid: Cell<bool>,
}
impl CalcArena {
    pub fn insert(&self, px: f64, percent: f64, nonnegative: bool) -> *const () {
        let key = (px.to_bits(), percent.to_bits(), nonnegative);
        let mut handles = self.handles.borrow_mut();
        let index = *handles.entry(key).or_insert_with(|| {
            let mut values = self.values.borrow_mut();
            values.push(LengthValue {
                px,
                percent,
                nonnegative,
            });
            values.len()
        });
        // The Taffy calc payload is an opaque index, never dereferenced.
        (index << 3) as *const ()
    }
    pub fn resolve(&self, handle: *const (), basis: f32) -> f32 {
        let values = self.values.borrow();
        let Some(value) = ((handle as usize) >> 3)
            .checked_sub(1)
            .and_then(|index| values.get(index))
        else {
            self.invalid.set(true);
            return 0.0;
        };
        let raw = value.px + value.percent * f64::from(basis);
        if !raw.is_finite() || raw.abs() > 100_000.0 {
            self.invalid.set(true);
            return 0.0;
        }
        if value.nonnegative {
            raw.max(0.0) as f32
        } else {
            raw as f32
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if self.invalid.get() {
            Err("calc used value is nonfinite or exceeds 100000px limit".into())
        } else {
            Ok(())
        }
    }
}
#[derive(Hash, PartialEq, Eq)]
struct Key {
    source: String,
    context: [u32; 4],
    node: u64,
}
pub(crate) struct CalcPass<'a> {
    evaluator: &'a RefCell<CalcEvaluator>,
    results: RefCell<HashMap<Key, Result<CalcValue, String>>>,
    pub arena: CalcArena,
    statistics: RefCell<CalcStatistics>,
    diagnostics: RefCell<Vec<String>>,
    programs: RefCell<HashMap<String, Result<Arc<CalcProgram>, String>>>,
    geometry: Option<&'a RelativeGeometry>,
    needs_reference: Cell<bool>,
    dependencies: RefCell<HashMap<(u64, String), Vec<mantle_css_calc::RelativeDependency>>>,
    rejected: RefCell<HashSet<(u64, String)>>,
    active: RefCell<HashMap<(u64, String), Vec<String>>>,
    declaration_sources: RefCell<HashSet<String>>,
    disabled: Cell<bool>,
    deferred: Cell<bool>,
    retained_spatial: RefCell<HashSet<usize>>,
    spatial_bytes: Cell<usize>,
}
impl<'a> CalcPass<'a> {
    pub fn new(
        evaluator: &'a RefCell<CalcEvaluator>,
        geometry: Option<&'a RelativeGeometry>,
    ) -> Self {
        Self {
            evaluator,
            results: RefCell::new(HashMap::new()),
            arena: CalcArena::default(),
            statistics: RefCell::new(CalcStatistics::default()),
            diagnostics: RefCell::new(vec![]),
            programs: RefCell::new(HashMap::new()),
            geometry,
            needs_reference: Cell::new(false),
            dependencies: RefCell::new(HashMap::new()),
            rejected: RefCell::new(HashSet::new()),
            active: RefCell::new(HashMap::new()),
            declaration_sources: RefCell::new(HashSet::new()),
            disabled: Cell::new(false),
            deferred: Cell::new(false),
            retained_spatial: RefCell::new(HashSet::new()),
            spatial_bytes: Cell::new(0),
        }
    }
    pub fn needs_reference(&self) -> bool {
        self.needs_reference.get()
    }
    pub fn retain_spatial(&self, program: &Arc<CalcProgram>) -> bool {
        let id = Arc::as_ptr(program) as usize;
        let mut retained = self.retained_spatial.borrow_mut();
        if retained.contains(&id) {
            return true;
        }
        let bytes = self
            .spatial_bytes
            .get()
            .saturating_add(program.charged_bytes());
        if bytes > 512 * 1024 {
            self.diagnose(
                "retained spatial calculation program budget 512 KiB exceeded; declaration ignored",
            );
            return false;
        }
        retained.insert(id);
        self.spatial_bytes.set(bytes);
        true
    }
    pub fn begin_cascade(&self) {
        self.active.borrow_mut().clear();
    }
    pub fn begin_declaration(&self) {
        self.deferred.set(false);
        self.declaration_sources.borrow_mut().clear();
    }
    pub fn deferred_declaration(&self) -> bool {
        self.deferred.get()
    }
    pub fn applied(&self, node: u64, property: &str, _value: &str) {
        if property == "font-weight" {
            return;
        }
        let properties: Vec<String> = match property {
            "padding" | "margin" => ["top", "right", "bottom", "left"]
                .map(|side| format!("{property}-{side}"))
                .into(),
            "gap" => vec!["row-gap".into(), "column-gap".into()],
            "border" => vec!["border-width".into(), "border-color".into()],
            _ => vec![property.into()],
        };
        let mut active = self.active.borrow_mut();
        for property in properties {
            active.insert(
                (node, property),
                self.declaration_sources.borrow().iter().cloned().collect(),
            );
        }
    }
    pub fn disable_relative_layout(&self) {
        self.disabled.set(true);
        self.diagnose("relative layout feedback rejection changed conditional dependencies; all relative layout declarations ignored");
    }
    pub fn reject_feedback_loops(
        &self,
        nodes: &[crate::dom::Node],
        styles: &[crate::css::Computed],
        generation: u64,
    ) -> bool {
        use taffy::style::{
            Display, ExpandedDimension, ExpandedLengthPercentage, ExpandedLengthPercentageAuto,
        };
        let dependencies = self.dependencies.borrow();
        let active: HashSet<(u64, String)> = self
            .active
            .borrow()
            .iter()
            .flat_map(|((node, _), sources)| {
                sources.iter().map(move |source| (*node, source.clone()))
            })
            .collect();
        let dependencies: HashMap<_, _> = dependencies
            .iter()
            .filter(|(key, _)| active.contains(*key))
            .collect();
        let mut graph: HashMap<u64, Vec<u64>> = HashMap::new();
        for ((node, _), references) in &dependencies {
            graph
                .entry(*node)
                .or_default()
                .extend(references.iter().filter_map(|reference| reference.node));
        }
        let index = |node: u64| ((node & 0x3fff) as usize).checked_sub(1);
        let is_ancestor = |ancestor: u64, descendant: u64| {
            let mut cursor = index(descendant);
            while let Some(index) = cursor {
                if ((generation << 14) | (index as u64 + 1)) == ancestor {
                    return true;
                }
                cursor = nodes.get(index).and_then(|node| node.parent);
            }
            false
        };
        let independent = |source: u64, target: u64, axis: &str| {
            let (Some(source), Some(target)) = (index(source), index(target)) else {
                return false;
            };
            if nodes[source].parent != nodes[target].parent {
                return false;
            }
            let Some(parent) = nodes[target].parent else {
                return false;
            };
            let style = &styles[target].layout;
            if styles[parent].layout.display != Display::Block
                || style.display != Display::Block
                || styles[source].layout.float.is_floated()
                || styles[target].layout.float.is_floated()
                || styles[source].outer_display != crate::css::OuterDisplay::Block
                || styles[target].outer_display != crate::css::OuterDisplay::Block
            {
                return false;
            }
            let (size, min, max) = if axis == "x" {
                (style.size.width, style.min_size.width, style.max_size.width)
            } else {
                (
                    style.size.height,
                    style.min_size.height,
                    style.max_size.height,
                )
            };
            matches!(size.expand(), ExpandedDimension::Length(_))
                && matches!(
                    min.expand(),
                    ExpandedLengthPercentageAuto::Auto | ExpandedLengthPercentageAuto::Length(_)
                )
                && matches!(
                    max.expand(),
                    ExpandedLengthPercentageAuto::Auto | ExpandedLengthPercentageAuto::Length(_)
                )
                && [
                    style.padding.left,
                    style.padding.right,
                    style.padding.top,
                    style.padding.bottom,
                    style.border.left,
                    style.border.right,
                    style.border.top,
                    style.border.bottom,
                ]
                .iter()
                .all(|value| matches!(value.expand(), ExpandedLengthPercentage::Length(_)))
        };
        let reaches = |start: u64, target: u64| {
            let mut visited = HashSet::new();
            let mut pending = vec![start];
            while let Some(node) = pending.pop() {
                if node == target {
                    return true;
                }
                if visited.insert(node)
                    && let Some(next) = graph.get(&node)
                {
                    pending.extend(next);
                }
            }
            false
        };
        let mut rejected = self.rejected.borrow_mut();
        let before = rejected.len();
        for (key, references) in dependencies {
            if references.iter().any(|reference| {
                reference.axis.is_none()
                    || reference.space == "drel"
                    || reference.node.is_some_and(|target| {
                        is_ancestor(key.0, target)
                            || is_ancestor(target, key.0)
                            || reaches(target, key.0)
                            || !independent(key.0, target, reference.axis.as_deref().unwrap_or(""))
                    })
            }) {
                rejected.insert(key.clone());
            }
        }
        if rejected.len() == before {
            false
        } else {
            self.diagnose("relative layout feedback loop rejected; preceding valid declarations retained (cyclic or potentially dependent geometry)");
            true
        }
    }
    pub fn compile(&self, source: &str) -> Option<Arc<CalcProgram>> {
        if let Some(result) = self.programs.borrow().get(source) {
            return result.clone().ok();
        }
        if self.programs.borrow().len() >= 64 {
            self.diagnose("CSS calc compilation limit 64 per layout exceeded; declaration ignored");
            return None;
        }
        let result = self
            .evaluator
            .borrow_mut()
            .compile(source)
            .map_err(|error| error.to_string());
        if let Err(error) = &result {
            self.diagnose(format!("CSS calc declaration ignored: {error}"));
        }
        self.programs
            .borrow_mut()
            .insert(source.into(), result.clone());
        result.ok()
    }
    pub fn diagnose(&self, message: impl Into<String>) {
        self.statistics.borrow_mut().errors += 1;
        let message: String = message.into().chars().take(512).collect();
        let mut diagnostics = self.diagnostics.borrow_mut();
        if diagnostics.len() < 100 && !diagnostics.contains(&message) {
            diagnostics.push(message);
        }
    }
    pub fn evaluate(
        &self,
        source: &str,
        font: f32,
        root: f32,
        width: f32,
        height: f32,
        node: u64,
    ) -> Option<CalcValue> {
        let program = self.compile(source)?;
        self.declaration_sources.borrow_mut().insert(source.into());
        if self.rejected.borrow().contains(&(node, source.into())) {
            return None;
        }
        if self.disabled.get() && program.uses_geometry() {
            return None;
        }
        if program.uses_time() {
            self.diagnose(
                "css.time is supported only by spatial font-weight; layout declaration ignored",
            );
            return None;
        }
        if program.uses_geometry() && self.geometry.is_none() {
            self.needs_reference.set(true);
            self.deferred.set(true);
            return None;
        }
        let key = Key {
            source: source.into(),
            node: if program.uses_geometry() { node } else { 0 },
            context: [
                font.to_bits(),
                root.to_bits(),
                width.to_bits(),
                height.to_bits(),
            ],
        };
        if let Some(result) = self.results.borrow().get(&key) {
            self.statistics.borrow_mut().cache_hits += 1;
            return result.clone().ok();
        }
        if self.statistics.borrow().evaluations >= 64 {
            self.diagnose("CSS calc evaluation limit 64 per layout exceeded; declaration ignored");
            return None;
        }
        self.statistics.borrow_mut().evaluations += 1;
        let context = CalcContext {
            font_size: f64::from(font),
            root_font_size: f64::from(root),
            viewport_width: f64::from(width),
            viewport_height: f64::from(height),
        };
        let dependencies = RefCell::new(vec![]);
        let result = if program.uses_geometry() {
            let geometry = self.geometry.expect("reference checked above");
            let rect = geometry.element(node);
            let point = rect.map_or([0.0, 0.0], |rect| [rect.left, rect.top]);
            program.evaluate_geometry(
                context,
                GeometryContext {
                    geometry,
                    viewport: RelativeRect {
                        left: 0.0,
                        top: 0.0,
                        width: f64::from(width),
                        height: f64::from(height),
                    },
                    self_node: node,
                    point,
                    time_seconds: 0.0,
                    dependencies: Some(&dependencies),
                },
                mantle_css_calc::EVALUATION_FUEL,
            )
        } else {
            program.evaluate(context)
        }
        .map_err(|error| error.to_string())
        .and_then(|value| {
            let valid = match value {
                CalcValue::Number(n) => n.is_finite() && n.abs() <= 100_000.0,
                CalcValue::Length { px, percent } => {
                    px.is_finite()
                        && percent.is_finite()
                        && px.abs() <= 100_000.0
                        && percent.abs() <= 100.0
                }
            };
            if valid {
                Ok(value)
            } else {
                Err("calc result exceeds finite scalar/length/percentage limits".into())
            }
        });
        if !dependencies.borrow().is_empty() && result.is_ok() {
            let mut recorded = self.dependencies.borrow_mut();
            let entry = recorded.entry((node, source.into())).or_default();
            for dependency in dependencies.into_inner() {
                if !entry.contains(&dependency) {
                    entry.push(dependency);
                }
            }
        }
        if let Err(error) = &result {
            self.diagnose(format!("CSS calc declaration ignored: {error}"));
        }
        self.results.borrow_mut().insert(key, result.clone());
        result.ok()
    }
    pub fn diagnostics(&self) -> Vec<String> {
        self.diagnostics.borrow().clone()
    }
    pub fn statistics(&self) -> CalcStatistics {
        self.statistics.borrow().clone()
    }
}
pub(crate) fn is_calc(value: &str) -> bool {
    value
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("calc("))
}
