//! Finalized geometry queries and bounded pure font effects. Font effects never
//! alter the layout snapshot from which their coordinates were sampled.
use crate::Document;
use mantle_css_calc::{CalcContext, CalcValue, GeometryContext, RelativeGeometry, RelativeRect};
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct RelativeValue {
    pub x: f64,
    pub y: f64,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}
impl From<mantle_css_calc::RelativeValue> for RelativeValue {
    fn from(value: mantle_css_calc::RelativeValue) -> Self {
        Self {
            x: value.x,
            y: value.y,
            left: value.left,
            top: value.top,
            width: value.width,
            height: value.height,
        }
    }
}
pub(crate) struct GeometrySnapshot {
    pub geometry: RelativeGeometry,
    pub styles: HashMap<u64, SpatialStyle>,
    pub root_font: f32,
    pub viewport: [f32; 2],
    pub retained_program_bytes: usize,
}
pub(crate) struct SpatialStyle {
    pub font_size: f32,
    pub font_weight: f32,
    pub spatial_weight: Option<std::sync::Arc<mantle_css_calc::CalcProgram>>,
}
#[derive(Default)]
pub(crate) struct SpatialBudget {
    samples: usize,
    elapsed: Duration,
    time: f64,
    active: bool,
    errors: usize,
}
#[derive(Clone, Copy, Debug, Serialize)]
pub struct SpatialStatistics {
    pub samples: usize,
    pub errors: usize,
    pub elapsed_ms: f64,
    pub retained_program_bytes: usize,
}
impl Document {
    pub fn spatial_statistics(&self) -> SpatialStatistics {
        let budget = self.spatial_budget.borrow();
        SpatialStatistics {
            samples: budget.samples,
            errors: budget.errors,
            elapsed_ms: budget.elapsed.as_secs_f64() * 1000.0,
            retained_program_bytes: self
                .geometry_snapshot
                .as_ref()
                .map_or(0, |snapshot| snapshot.retained_program_bytes),
        }
    }
    /// Host-registered document-local viewports. No ambient cross-window lookup.
    pub fn set_viewport_reference(&mut self, name: &str, bounds: [f32; 4]) -> Result<(), String> {
        if name.is_empty() || name == "current" || name.len() > 4096 {
            return Err(
                "viewport name must contain 1..4096 bytes and cannot replace current".into(),
            );
        }
        if !self.viewport_references.contains_key(name) && self.viewport_references.len() >= 16 {
            return Err("relative viewport limit 16 exceeded".into());
        }
        let rect = RelativeRect::new(bounds).map_err(|error| error.to_string())?;
        rect.sample([rect.left, rect.top])
            .map_err(|error| error.to_string())?;
        self.viewport_references.insert(name.into(), rect);
        self.geometry_snapshot = None;
        Ok(())
    }
    /// Begin a GPU-effect collection without running a document VM frame.
    pub fn begin_spatial_frame_at(&self, time_seconds: f64) -> Result<(), String> {
        if !time_seconds.is_finite() || time_seconds < 0.0 {
            return Err("spatial frame time must be finite and nonnegative".into());
        }
        *self.spatial_budget.borrow_mut() = SpatialBudget {
            samples: 0,
            elapsed: Duration::ZERO,
            time: time_seconds,
            active: true,
            errors: 0,
        };
        Ok(())
    }
    pub fn begin_spatial_frame(&self) {
        let _ = self.begin_spatial_frame_at(0.0);
    }

    /// Coordinates and rectangles use document CSS pixels. An empty viewport
    /// identifier (or `current`) denotes the current native window. Element
    /// references use HTML IDs without a selector prefix; empty means self.
    pub fn relative_geometry(
        &self,
        space: &str,
        target: &str,
        self_node: u64,
        point: [f32; 2],
        viewport: [f32; 4],
    ) -> Result<RelativeValue, String> {
        let snapshot = self.geometry_snapshot.as_ref().ok_or("relative geometry requires a current finalized layout; document is dirty or not laid out")?;
        if self_node != 0 {
            self.index(self_node)?;
        }
        let viewport = checked_viewport(viewport, snapshot.viewport)?;
        let target = if space == "vrel" && target == "current" {
            ""
        } else {
            target
        };
        snapshot
            .geometry
            .sample(space, target, self_node, viewport, point.map(f64::from))
            .map(Into::into)
            .map_err(|error| error.to_string())
    }
    pub fn sample_font_weights(
        &self,
        node: u64,
        points: &[[f32; 2]],
        viewport: [f32; 4],
    ) -> Result<Vec<f32>, String> {
        self.index(node)?;
        let snapshot = self.geometry_snapshot.as_ref().ok_or(
            "font effects require a current finalized layout; document is dirty or not laid out",
        )?;
        let viewport = checked_viewport(viewport, snapshot.viewport)?;
        let style = snapshot
            .styles
            .get(&node)
            .ok_or("font effect element has no layout box")?;
        let mut budget = self.spatial_budget.borrow_mut();
        if !budget.active {
            return Err("begin_spatial_frame must precede font effect sampling".into());
        }
        if budget.samples.saturating_add(points.len()) > 4096
            || budget.elapsed >= Duration::from_millis(40)
        {
            budget.errors += 1;
            return Err("spatial font effect frame budget exceeded (4096 samples/40ms)".into());
        }
        budget.samples += points.len();
        let time = budget.time;
        let started = Instant::now();
        let result = (|| {
            let mut values = Vec::with_capacity(points.len());
            for point in points {
                if point
                    .iter()
                    .any(|value| !value.is_finite() || value.abs() > 10_000_000.0)
                {
                    return Err("font effect sample exceeds finite coordinate limits".into());
                }
                if budget.elapsed + started.elapsed() >= Duration::from_millis(40) {
                    return Err("spatial font effect frame wall-time budget exceeded".into());
                }
                let value = if let Some(program) = &style.spatial_weight {
                    let value = program
                        .evaluate_geometry(
                            CalcContext {
                                font_size: f64::from(style.font_size),
                                root_font_size: f64::from(snapshot.root_font),
                                viewport_width: viewport.width,
                                viewport_height: viewport.height,
                            },
                            GeometryContext {
                                geometry: &snapshot.geometry,
                                viewport,
                                self_node: node,
                                point: point.map(f64::from),
                                time_seconds: time,
                                dependencies: None,
                            },
                            512,
                        )
                        .map_err(|error| format!("spatial font-weight: {error}"))?;
                    let CalcValue::Number(value) = value else {
                        return Err("spatial font-weight must return a number".into());
                    };
                    if !(1.0..=1000.0).contains(&value) {
                        return Err(
                            "spatial font-weight must return a finite number from 1 to 1000".into(),
                        );
                    }
                    value as f32
                } else {
                    style.font_weight
                };
                values.push(value);
            }
            Ok(values)
        })();
        budget.elapsed += started.elapsed();
        if budget.elapsed >= Duration::from_millis(40) {
            budget.errors += 1;
            return Err("spatial font effect frame wall-time budget exceeded".into());
        }
        if result.is_err() {
            budget.errors += 1;
        }
        result
    }
}
fn checked_viewport(viewport: [f32; 4], expected: [f32; 2]) -> Result<RelativeRect, String> {
    if viewport[2..] != expected {
        return Err(
            "relative viewport size differs from finalized layout; resize requires layout".into(),
        );
    }
    RelativeRect::new(viewport).map_err(|error| error.to_string())
}

pub(crate) fn budget() -> RefCell<SpatialBudget> {
    RefCell::new(SpatialBudget::default())
}
