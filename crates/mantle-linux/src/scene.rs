//! Serde views of the JSON produced by mantle-native (snake_case fields of
//! mantle_engine::Scene / PaintItem and the frame/open envelopes).
use serde::{Deserialize, Serialize};

fn transparent() -> [f32; 4] {
    [0.0; 4]
}
fn black() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}
fn normal_line() -> f32 {
    -1.0
}
fn sixteen() -> f32 {
    16.0
}

/// One font-variation-settings axis as serialized by mantle-engine.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct FontVariation {
    pub tag: String,
    pub value: f32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PaintItem {
    pub id: u64,
    pub kind: String,
    pub checked: bool,
    pub clickable: bool,
    pub input_type: Option<String>,
    pub read_only: bool,
    pub disabled: bool,
    pub required: bool,
    pub multiple: bool,
    pub placeholder: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub content_rect: Vec<f32>,
    pub text: String,
    pub href: String,
    pub src: String,
    #[serde(default = "black")]
    pub color: [f32; 4],
    #[serde(default = "transparent")]
    pub background: [f32; 4],
    #[serde(default = "transparent")]
    pub border_color: [f32; 4],
    pub border_width: f32,
    pub radius: f32,
    #[serde(default = "sixteen")]
    pub font_size: f32,
    pub bold: bool,
    pub font_weight: f32,
    pub font_variations: Vec<FontVariation>,
    /// A programmable calc() font-weight effect sampled per cluster at paint.
    pub spatial_weight: bool,
    /// The effect reads css.time() and needs the 240 Hz effect clock.
    pub animated_weight: bool,
    pub text_align: String,
    pub direction: String,
    pub font_family: Vec<String>,
    #[serde(default = "normal_line")]
    pub line_height: f32,
    pub clip: Option<[f32; 4]>,
    pub label: String,
}

/// Axis-aligned rectangle in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width: width.max(0.0),
            height: height.max(0.0),
        }
    }
    pub fn max_x(&self) -> f32 {
        self.x + self.width
    }
    pub fn max_y(&self) -> f32 {
        self.y + self.height
    }
    pub fn is_empty(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
    pub fn intersection(&self, other: &Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Rect::new(
            x,
            y,
            self.max_x().min(other.max_x()) - x,
            self.max_y().min(other.max_y()) - y,
        )
    }
    pub fn intersects(&self, other: &Rect) -> bool {
        !self.intersection(other).is_empty()
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.max_x() && y >= self.y && y < self.max_y()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(
            self.x + dx,
            self.y + dy,
            self.width - 2.0 * dx,
            self.height - 2.0 * dy,
        )
    }
}

impl PaintItem {
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.width, self.height)
    }
    /// Page-space content box (padding and border removed).
    pub fn content(&self) -> Rect {
        match self.content_rect.as_slice() {
            [x, y, w, h] => Rect::new(*x, *y, *w, *h),
            _ => self.rect(),
        }
    }
    pub fn clip_rect(&self) -> Option<Rect> {
        self.clip.map(|[x, y, w, h]| Rect::new(x, y, w, h))
    }
    /// The visible, hit-testable part of the item.
    pub fn visible(&self) -> Rect {
        self.clip_rect()
            .map_or(self.rect(), |clip| self.rect().intersection(&clip))
    }
    pub fn input_type(&self) -> &str {
        self.input_type.as_deref().unwrap_or("text")
    }
    /// Items the user can activate or focus.
    pub fn is_action(&self) -> bool {
        matches!(self.kind.as_str(), "button" | "link" | "checkbox" | "input")
            || (self.clickable && self.kind != "text")
    }
    pub fn text_spec(&self) -> crate::text::TextSpec {
        crate::text::TextSpec {
            size: self.font_size,
            bold: self.bold,
            weight: self.font_weight,
            families: self.font_family.clone(),
            line_height: self.line_height,
            align: crate::text::Align::from_css(&self.text_align),
            rtl: self.direction == "rtl",
            variations: self
                .font_variations
                .iter()
                .take(16)
                .filter_map(|v| crate::text::axis_tag(&v.tag).map(|tag| (tag, v.value)))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Scene {
    pub title: String,
    pub url: String,
    pub width: f32,
    pub height: f32,
    pub content_height: f32,
    pub items: Vec<PaintItem>,
    pub diagnostics: Vec<String>,
    pub script_blocker: Option<String>,
}
impl Scene {
    /// Whether any item carries a time-driven weight effect.
    pub fn has_animated_weight(&self) -> bool {
        self.items.iter().any(|item| item.animated_weight)
    }
    pub fn has_spatial_weight(&self) -> bool {
        self.items.iter().any(|item| item.spatial_weight)
    }
    /// Visible document text in paint order, one entry per text-bearing item.
    pub fn text_lines(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| {
                matches!(item.kind.as_str(), "text" | "button" | "link" | "input")
                    && !item.text.trim().is_empty()
            })
            .map(|item| match item.kind.as_str() {
                "text" => item.text.trim().to_string(),
                "input" => format!("[input {}] {}", item.input_type(), item.text.trim()),
                kind => format!("[{kind}] {}", item.text.trim()),
            })
            .collect()
    }
    /// Topmost action item under a page-space point.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<&PaintItem> {
        self.items
            .iter()
            .rev()
            .find(|item| item.is_action() && item.visible().contains(x, y))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Resource {
    pub url: String,
    pub kind: String,
    pub node: u64,
    #[serde(default)]
    pub request: Option<u64>,
}
impl Resource {
    pub fn is_javascript(&self) -> bool {
        self.kind == "javascript" || self.kind == "javascript-module"
    }
    pub fn realm_owned(&self) -> bool {
        self.is_javascript() || self.kind == "rustscript" || self.request.unwrap_or(0) != 0
    }
    pub fn rank(&self) -> u8 {
        match self.kind.as_str() {
            "stylesheet" => 0,
            "image" => 1,
            "rustscript" => 2,
            _ => 3,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OpenResult {
    pub generation: Option<u64>,
    pub resources: Option<Vec<Resource>>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FrameResult {
    pub scene: Option<Scene>,
    pub runtime_state: String,
    pub native_work_active: bool,
    pub next_wake_ms: Option<f64>,
    pub diagnostics: Vec<String>,
    pub resources: Option<Vec<Resource>>,
    pub error: Option<String>,
    pub javascript_statistics: serde_json::Value,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DecodedHtml {
    pub source: Option<String>,
    pub encoding: Option<String>,
    pub error: Option<String>,
}
