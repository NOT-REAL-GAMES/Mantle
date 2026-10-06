//! Small document, CSS, layout and display-list engine.
use serde::Serialize;
mod css;
mod dom;
mod layout;
pub use dom::Document;
pub type TextMeasurer<'a> = dyn FnMut(&str, f32, bool, f32) -> (f32, f32) + 'a;

#[derive(Clone, Debug, Serialize)]
pub struct Resource {
    pub url: String,
    pub kind: String,
    pub node: u64,
}
#[derive(Clone, Debug, Serialize)]
pub struct PaintItem {
    pub id: u64,
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    pub href: String,
    pub src: String,
    pub color: [f32; 4],
    pub background: [f32; 4],
    pub border_color: [f32; 4],
    pub border_width: f32,
    pub radius: f32,
    pub font_size: f32,
    pub bold: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Scene {
    pub title: String,
    pub url: String,
    pub width: f32,
    pub height: f32,
    pub content_height: f32,
    pub items: Vec<PaintItem>,
    pub diagnostics: Vec<String>,
}
