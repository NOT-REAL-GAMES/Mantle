//! Document-scoped compilation and bounded, deterministic computed-value work.
use mantle_css_calc::{CalcContext, CalcEvaluator, CalcValue};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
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
}
pub(crate) struct CalcPass<'a> {
    evaluator: &'a RefCell<CalcEvaluator>,
    results: RefCell<HashMap<Key, Result<CalcValue, String>>>,
    pub arena: CalcArena,
    statistics: RefCell<CalcStatistics>,
    diagnostics: RefCell<Vec<String>>,
}
impl<'a> CalcPass<'a> {
    pub fn new(evaluator: &'a RefCell<CalcEvaluator>) -> Self {
        Self {
            evaluator,
            results: RefCell::new(HashMap::new()),
            arena: CalcArena::default(),
            statistics: RefCell::new(CalcStatistics::default()),
            diagnostics: RefCell::new(vec![]),
        }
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
    ) -> Option<CalcValue> {
        let key = Key {
            source: source.into(),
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
            self.diagnose("CSS calc evaluation limit64 per layout exceeded; declaration ignored");
            return None;
        }
        self.statistics.borrow_mut().evaluations += 1;
        let result = self
            .evaluator
            .borrow_mut()
            .evaluate(
                source,
                CalcContext {
                    font_size: f64::from(font),
                    root_font_size: f64::from(root),
                    viewport_width: f64::from(width),
                    viewport_height: f64::from(height),
                },
            )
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
