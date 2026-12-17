//! Linux text measurement and glyph rasterization. System fonts are found
//! with fontdb and rasterized with fontdue. When no usable font exists (or
//! MANTLE_FONTS=fallback is set) deterministic fallback metrics are used, so
//! layout stays reproducible on minimal and headless machines.
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::rc::Rc;

const FALLBACK_ADVANCE: f32 = 0.55;
const FALLBACK_LINE: f32 = 1.3;
const MAX_MEASURE_CACHE: usize = 16_384;
const MAX_GLYPH_CACHE: usize = 8_192;
/// Largest coverage bitmap side, matching the renderer's texture limit.
pub const MAX_BITMAP_SIDE: u32 = 8192;
/// Largest coverage bitmap produced for one text run.
pub const MAX_BITMAP_PIXELS: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
}
impl Align {
    pub fn from_css(value: &str) -> Self {
        match value {
            "end" => Self::End,
            "left" => Self::Left,
            "right" => Self::Right,
            "center" => Self::Center,
            "justify" => Self::Justify,
            _ => Self::Start,
        }
    }
    fn from_native(value: i32) -> Self {
        match value {
            1 => Self::End,
            2 => Self::Left,
            3 => Self::Right,
            4 => Self::Center,
            5 => Self::Justify,
            _ => Self::Start,
        }
    }
}

/// Computed text style, as supplied by mantle-native or a paint item.
#[derive(Clone, Debug, PartialEq)]
pub struct TextSpec {
    pub size: f32,
    pub bold: bool,
    pub weight: f32,
    pub families: Vec<String>,
    /// Used line height in pixels, or a negative value for normal metrics.
    pub line_height: f32,
    pub align: Align,
    pub rtl: bool,
}
impl TextSpec {
    pub fn new(size: f32) -> Self {
        Self {
            size,
            bold: false,
            weight: 400.0,
            families: Vec::new(),
            line_height: -1.0,
            align: Align::Start,
            rtl: false,
        }
    }
    fn size(&self) -> f32 {
        if self.size.is_finite() && self.size > 0.0 {
            self.size.min(4096.0)
        } else {
            16.0
        }
    }
    fn weight(&self) -> u16 {
        if self.weight.is_finite() && self.weight >= 1.0 {
            self.weight.clamp(1.0, 1000.0) as u16
        } else if self.bold {
            700
        } else {
            400
        }
    }
    fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{:?}|{}",
            self.size().to_bits(),
            self.weight(),
            self.line_height.to_bits(),
            self.families.join(","),
            self.align,
            self.rtl
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlacedGlyph {
    face: Option<fontdb::ID>,
    index: u16,
    /// Pen position from the line start, CSS pixels.
    pub x: f32,
}
#[derive(Clone, Debug, Default)]
pub struct Line {
    pub glyphs: Vec<PlacedGlyph>,
    pub width: f32,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub line_height: f32,
    pub ascent: f32,
    pub descent: f32,
    pub width: f32,
    pub height: f32,
}

/// An R8 coverage bitmap at device scale.
#[derive(Clone, Debug)]
pub struct Coverage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

type GlyphRaster = Rc<(fontdue::Metrics, Vec<u8>)>;

pub struct TextSystem {
    db: Option<fontdb::Database>,
    fonts: HashMap<fontdb::ID, Option<Rc<fontdue::Font>>>,
    resolved: HashMap<(String, u16), Option<fontdb::ID>>,
    fallbacks: Vec<fontdb::ID>,
    coverage: HashMap<char, Option<fontdb::ID>>,
    measures: HashMap<(String, String, u32), (f32, f32)>,
    glyphs: HashMap<(fontdb::ID, u16, u32), GlyphRaster>,
}

const SANS: &[&str] = &[
    "DejaVu Sans",
    "Noto Sans",
    "Liberation Sans",
    "Cantarell",
    "Ubuntu",
    "Roboto",
    "Arial",
    "FreeSans",
];
const SERIF: &[&str] = &[
    "DejaVu Serif",
    "Noto Serif",
    "Liberation Serif",
    "Times New Roman",
    "FreeSerif",
];
const MONO: &[&str] = &[
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Ubuntu Mono",
    "Courier New",
    "FreeMono",
];
const FALLBACK_FAMILIES: &[&str] = &[
    "DejaVu Sans",
    "Noto Sans",
    "Noto Sans CJK JP",
    "Noto Sans Symbols",
    "Noto Sans Symbols 2",
    "Noto Sans Arabic",
    "Noto Sans Hebrew",
    "Noto Sans Devanagari",
    "Noto Sans Thai",
    "DejaVu Sans Mono",
    "FreeSerif",
];

impl TextSystem {
    /// Deterministic metrics only; nothing is rasterized.
    pub fn fallback() -> Self {
        Self {
            db: None,
            fonts: HashMap::new(),
            resolved: HashMap::new(),
            fallbacks: Vec::new(),
            coverage: HashMap::new(),
            measures: HashMap::new(),
            glyphs: HashMap::new(),
        }
    }

    /// Discover system fonts. Falls back to deterministic metrics when none load
    /// or when MANTLE_FONTS=fallback.
    pub fn system() -> Self {
        if std::env::var("MANTLE_FONTS").is_ok_and(|v| v == "fallback") {
            return Self::fallback();
        }
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        if db.is_empty() {
            return Self::fallback();
        }
        let installed = |db: &fontdb::Database, names: &[&str]| {
            names
                .iter()
                .find(|name| {
                    db.faces()
                        .any(|face| face.families.iter().any(|(family, _)| family == *name))
                })
                .map(|name| name.to_string())
        };
        let sans = installed(&db, SANS);
        if let Some(name) = &sans {
            db.set_sans_serif_family(name.clone());
        } else {
            let first = db
                .faces()
                .next()
                .and_then(|f| f.families.first())
                .map(|f| f.0.clone());
            if let Some(name) = first {
                db.set_sans_serif_family(name);
            }
        }
        if let Some(name) = installed(&db, SERIF).or_else(|| sans.clone()) {
            db.set_serif_family(name);
        }
        if let Some(name) = installed(&db, MONO).or_else(|| sans.clone()) {
            db.set_monospace_family(name);
        }
        let mut fallbacks = Vec::new();
        for family in FALLBACK_FAMILIES {
            if let Some(id) = db.query(&fontdb::Query {
                families: &[fontdb::Family::Name(family)],
                ..Default::default()
            }) && !fallbacks.contains(&id)
            {
                fallbacks.push(id);
            }
        }
        let mut system = Self {
            db: Some(db),
            ..Self::fallback()
        };
        system.fallbacks = fallbacks;
        let probe = TextSpec::new(16.0);
        if system.primary(&probe).is_none() {
            return Self::fallback();
        }
        system
    }

    pub fn has_fonts(&self) -> bool {
        self.db.is_some()
    }

    /// Name of the face used for a style, for diagnostics.
    pub fn describe(&mut self, spec: &TextSpec) -> String {
        match (self.primary(spec), &self.db) {
            (Some(id), Some(db)) => db
                .face(id)
                .map(|face| face.post_script_name.clone())
                .unwrap_or_default(),
            _ => "deterministic fallback metrics".into(),
        }
    }

    fn font(&mut self, id: fontdb::ID) -> Option<Rc<fontdue::Font>> {
        if let Some(font) = self.fonts.get(&id) {
            return font.clone();
        }
        let db = self.db.as_ref()?;
        let font = db
            .with_face_data(id, |data, index| {
                fontdue::Font::from_bytes(
                    data,
                    fontdue::FontSettings {
                        collection_index: index,
                        scale: 40.0,
                        load_substitutions: false,
                    },
                )
                .ok()
            })
            .flatten()
            .map(Rc::new);
        self.fonts.insert(id, font.clone());
        font
    }

    fn primary(&mut self, spec: &TextSpec) -> Option<fontdb::ID> {
        let db = self.db.as_ref()?;
        let weight = spec.weight();
        let key = (spec.families.join(",").to_ascii_lowercase(), weight);
        if let Some(found) = self.resolved.get(&key) {
            return *found;
        }
        let mut families: Vec<fontdb::Family> = Vec::new();
        for family in &spec.families {
            let lower = family.trim().to_ascii_lowercase();
            families.push(match lower.as_str() {
                "serif" | "ui-serif" | "georgia" | "times" => fontdb::Family::Serif,
                "monospace" | "ui-monospace" | "sfmono-regular" | "menlo" | "monaco"
                | "consolas" | "courier" => fontdb::Family::Monospace,
                "sans-serif" | "system-ui" | "-apple-system" | "blinkmacsystemfont"
                | "ui-sans-serif" | "helvetica" | "helvetica neue" | "arial" => {
                    fontdb::Family::SansSerif
                }
                "cursive" => fontdb::Family::Cursive,
                "fantasy" => fontdb::Family::Fantasy,
                _ => fontdb::Family::Name(family.trim()),
            });
        }
        families.push(fontdb::Family::SansSerif);
        let found = db.query(&fontdb::Query {
            families: &families,
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        });
        let found = found.filter(|id| self.font(*id).is_some());
        self.resolved.insert(key, found);
        found
    }

    /// First fallback face whose cmap covers ch, probed without loading it.
    fn fallback_for(&mut self, ch: char, fallbacks: &[fontdb::ID]) -> Option<fontdb::ID> {
        if let Some(found) = self.coverage.get(&ch) {
            return *found;
        }
        let db = self.db.as_ref()?;
        let found = fallbacks.iter().copied().find(|id| {
            db.with_face_data(*id, |data, index| {
                ttf_parser::Face::parse(data, index)
                    .ok()
                    .and_then(|face| face.glyph_index(ch))
                    .is_some()
            })
            .unwrap_or(false)
        });
        if self.coverage.len() < MAX_GLYPH_CACHE {
            self.coverage.insert(ch, found);
        }
        found
    }

    /// Ascent and (negative) descent in CSS pixels, plus normal line height.
    fn metrics(&mut self, spec: &TextSpec) -> (f32, f32, f32) {
        let size = spec.size();
        let font = self.primary(spec).and_then(|id| self.font(id));
        let (ascent, descent, normal) = match font.and_then(|f| f.horizontal_line_metrics(size)) {
            Some(m) => (
                m.ascent,
                m.descent,
                m.ascent - m.descent + m.line_gap.max(0.0),
            ),
            None => (size * 0.8, -size * 0.2, size * FALLBACK_LINE),
        };
        let line = if spec.line_height >= 0.0 && spec.line_height.is_finite() {
            spec.line_height.min(100_000.0)
        } else {
            normal
        };
        (ascent, descent, line)
    }

    fn shape(&mut self, text: &str, spec: &TextSpec) -> Vec<(char, PlacedGlyph, f32)> {
        let size = spec.size();
        let primary = self.primary(spec);
        let primary_font = primary.and_then(|id| self.font(id));
        let fallbacks = self.fallbacks.clone();
        let mut out = Vec::with_capacity(text.len());
        for ch in text.chars() {
            let ch = if ch == '\t' { ' ' } else { ch };
            let mut chosen = None;
            if let (Some(id), Some(font)) = (primary, &primary_font) {
                let index = font.lookup_glyph_index(ch);
                if index != 0 || ch.is_whitespace() || ch.is_control() {
                    chosen = Some((id, font.clone(), index));
                } else {
                    if let Some(candidate) = self.fallback_for(ch, &fallbacks)
                        && let Some(font) = self.font(candidate)
                    {
                        let index = font.lookup_glyph_index(ch);
                        if index != 0 {
                            chosen = Some((candidate, font, index));
                        }
                    }
                    if chosen.is_none() {
                        chosen = Some((id, font.clone(), 0));
                    }
                }
            }
            let (face, index, advance) = match chosen {
                Some((id, font, index)) if !ch.is_control() => (
                    Some(id),
                    index,
                    font.metrics_indexed(index, size).advance_width,
                ),
                Some(_) => (None, 0, 0.0),
                None if ch.is_control() => (None, 0, 0.0),
                None => (None, 0, size * FALLBACK_ADVANCE),
            };
            out.push((
                ch,
                PlacedGlyph {
                    face,
                    index,
                    x: 0.0,
                },
                advance,
            ));
        }
        out
    }

    /// Greedy line breaking at whitespace, splitting overlong words by
    /// character. Measurement and painting share this exact algorithm.
    pub fn layout(&mut self, text: &str, spec: &TextSpec, max_width: f32) -> Layout {
        let (ascent, descent, line_height) = self.metrics(spec);
        let limit = if max_width.is_finite() && max_width > 0.0 {
            max_width + 0.01
        } else {
            f32::INFINITY
        };
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let shaped = self.shape(paragraph, spec);
            let mut line = Line::default();
            let mut pen = 0.0f32;
            let mut index = 0;
            // line.width only advances on visible glyphs, so trailing spaces never count.
            let flush = |line: &mut Line, lines: &mut Vec<Line>| lines.push(std::mem::take(line));
            while index < shaped.len() {
                let space = shaped[index].0.is_whitespace();
                let mut end = index;
                while end < shaped.len() && shaped[end].0.is_whitespace() == space {
                    end += 1;
                }
                let token = &shaped[index..end];
                let token_width: f32 = token.iter().map(|g| g.2).sum();
                if space {
                    if !line.glyphs.is_empty() {
                        for (ch, glyph, advance) in token {
                            line.glyphs.push(PlacedGlyph { x: pen, ..*glyph });
                            line.text.push(*ch);
                            pen += advance;
                        }
                    }
                } else {
                    if !line.glyphs.is_empty() && pen + token_width > limit {
                        flush(&mut line, &mut lines);
                        pen = 0.0;
                    }
                    for (ch, glyph, advance) in token {
                        if !line.glyphs.is_empty()
                            && pen + advance > limit
                            && !line.text.chars().all(char::is_whitespace)
                            && token_width > limit
                        {
                            flush(&mut line, &mut lines);
                            pen = 0.0;
                        }
                        line.glyphs.push(PlacedGlyph { x: pen, ..*glyph });
                        line.text.push(*ch);
                        pen += advance;
                        line.width = pen;
                    }
                }
                index = end;
            }
            flush(&mut line, &mut lines);
        }
        let width = lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
        let height = if line_height == 0.0 {
            0.0
        } else {
            (lines.len() as f32 * line_height).ceil()
        };
        Layout {
            lines,
            line_height,
            ascent,
            descent,
            width: width.ceil(),
            height,
        }
    }

    /// Size of text wrapped to max_width, in CSS pixels.
    pub fn measure(&mut self, text: &str, spec: &TextSpec, max_width: f32) -> (f32, f32) {
        let key = (text.to_string(), spec.key(), max_width.to_bits());
        if let Some(size) = self.measures.get(&key) {
            return *size;
        }
        let layout = self.layout(text, spec, max_width);
        let size = (layout.width, layout.height);
        if self.measures.len() >= MAX_MEASURE_CACHE {
            self.measures.clear();
        }
        self.measures.insert(key, size);
        size
    }

    fn glyph(
        &mut self,
        face: fontdb::ID,
        index: u16,
        px: f32,
    ) -> Option<Rc<(fontdue::Metrics, Vec<u8>)>> {
        let key = (face, index, px.to_bits());
        if let Some(glyph) = self.glyphs.get(&key) {
            return Some(glyph.clone());
        }
        let font = self.font(face)?;
        let glyph = Rc::new(font.rasterize_indexed(index, px));
        if self.glyphs.len() >= MAX_GLYPH_CACHE {
            self.glyphs.clear();
        }
        self.glyphs.insert(key, glyph.clone());
        Some(glyph)
    }

    /// Rasterize text laid out inside a CSS-pixel box at the device scale.
    /// Returns None for blank text or when no font is available.
    pub fn rasterize(
        &mut self,
        text: &str,
        spec: &TextSpec,
        width: f32,
        height: f32,
        scale: f32,
        single_line: bool,
    ) -> Option<Coverage> {
        if !self.has_fonts() || text.trim().is_empty() || scale.is_nan() || scale <= 0.0 {
            return None;
        }
        let wrap = if single_line {
            f32::INFINITY
        } else {
            width + 0.5
        };
        let layout = self.layout(text, spec, wrap);
        let full_height = height.max(layout.height).max(layout.line_height);
        let bitmap_w = ((width.max(1.0) * scale).ceil() as u32).clamp(1, MAX_BITMAP_SIDE);
        let mut bitmap_h = ((full_height * scale).ceil() as u32).clamp(1, MAX_BITMAP_SIDE);
        if u64::from(bitmap_w) * u64::from(bitmap_h) > MAX_BITMAP_PIXELS {
            bitmap_h = (MAX_BITMAP_PIXELS / u64::from(bitmap_w)).max(1) as u32;
        }
        let mut data = vec![0u8; bitmap_w as usize * bitmap_h as usize];
        let px = spec.size() * scale;
        let glyph_box = layout.ascent - layout.descent;
        let mut inked = false;
        for (row, line) in layout.lines.iter().enumerate() {
            let top = row as f32 * layout.line_height;
            if top * scale > bitmap_h as f32 {
                break;
            }
            let baseline = top + (layout.line_height - glyph_box) / 2.0 + layout.ascent;
            let free = (width - line.width).max(0.0);
            let offset = match (spec.align, spec.rtl) {
                (Align::Center, _) => free / 2.0,
                (Align::Right, _) | (Align::End, false) | (Align::Start, true) => free,
                _ => 0.0,
            };
            for glyph in &line.glyphs {
                let Some(face) = glyph.face else { continue };
                let Some(raster) = self.glyph(face, glyph.index, px) else {
                    continue;
                };
                let (metrics, coverage) = (&raster.0, &raster.1);
                if metrics.width == 0 || metrics.height == 0 {
                    continue;
                }
                let gx = ((offset + glyph.x) * scale).round() as i64 + i64::from(metrics.xmin);
                let gy = (baseline * scale).round() as i64
                    - i64::from(metrics.ymin)
                    - metrics.height as i64;
                for y in 0..metrics.height {
                    let ty = gy + y as i64;
                    if ty < 0 || ty >= i64::from(bitmap_h) {
                        continue;
                    }
                    for x in 0..metrics.width {
                        let tx = gx + x as i64;
                        if tx < 0 || tx >= i64::from(bitmap_w) {
                            continue;
                        }
                        let value = coverage[y * metrics.width + x];
                        if value != 0 {
                            let cell = &mut data[ty as usize * bitmap_w as usize + tx as usize];
                            *cell = (*cell).max(value);
                            inked = true;
                        }
                    }
                }
            }
        }
        inked.then_some(Coverage {
            width: bitmap_w,
            height: bitmap_h,
            data,
        })
    }
}

thread_local! {
    static TEXT: RefCell<Option<TextSystem>> = const { RefCell::new(None) };
}

/// Run with this thread's text system, discovering system fonts on first use.
pub fn with_text<R>(action: impl FnOnce(&mut TextSystem) -> R) -> R {
    TEXT.with(|cell| {
        let mut slot = cell.borrow_mut();
        action(slot.get_or_insert_with(TextSystem::system))
    })
}

/// Replace this thread's text system (for example with deterministic metrics).
pub fn install(system: TextSystem) {
    TEXT.with(|cell| *cell.borrow_mut() = Some(system));
}

/// mantle-native styled measurement callback (mantle_frame_styled).
///
/// # Safety
/// Called by mantle-native with call-scoped, valid pointers on the owner thread.
pub unsafe extern "C" fn measure_styled(
    text: *const c_char,
    style: *const mantle_native::MantleTextStyle,
    max_width: f32,
    out_width: *mut f32,
    out_height: *mut f32,
) {
    if out_width.is_null() || out_height.is_null() {
        return;
    }
    let result = std::panic::catch_unwind(|| {
        if text.is_null() || style.is_null() {
            return (0.0, 0.0);
        }
        // SAFETY: mantle-native passes NUL-terminated text and a live style.
        let (value, raw) = unsafe { (CStr::from_ptr(text).to_string_lossy(), &*style) };
        let mut families = Vec::new();
        for index in 0..raw.font_family_count.min(16) {
            // SAFETY: font_families holds font_family_count live C strings.
            let family = unsafe { *raw.font_families.add(index) };
            if !family.is_null() {
                families.push(
                    unsafe { CStr::from_ptr(family) }
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        let spec = TextSpec {
            size: raw.font_size,
            bold: raw.bold != 0,
            weight: raw.font_weight,
            families,
            line_height: raw.line_height,
            align: Align::from_native(raw.text_align),
            rtl: raw.direction == 1,
        };
        with_text(|system| system.measure(&value, &spec, max_width))
    });
    let (width, height) = result.unwrap_or((0.0, 16.0));
    // SAFETY: both output pointers were checked for null above.
    unsafe {
        *out_width = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
        *out_height = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_metrics_are_deterministic() {
        let mut system = TextSystem::fallback();
        let spec = TextSpec::new(20.0);
        let (w, h) = system.measure("abcd", &spec, 1000.0);
        assert!((44.0..=45.0).contains(&w), "{w}");
        assert!((26.0..=27.0).contains(&h), "{h}");
        assert_eq!(system.measure("abcd", &spec, 1000.0), (w, h));
        assert!(
            system
                .rasterize("abcd", &spec, 100.0, 30.0, 2.0, false)
                .is_none()
        );
    }

    #[test]
    fn wrapping_breaks_at_spaces_and_splits_long_words() {
        let mut system = TextSystem::fallback();
        let spec = TextSpec::new(10.0);
        // Each character advances 5.5px.
        let layout = system.layout("aaaa bbbb cccc", &spec, 50.0);
        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.lines[0].text.trim_end(), "aaaa bbbb");
        assert_eq!(layout.lines[1].text, "cccc");
        let long = system.layout("abcdefghijklmnop", &spec, 22.0);
        assert!(long.lines.len() >= 4);
        assert!(long.lines.iter().all(|l| l.width <= 22.01));
        let unbounded = system.layout("aaaa bbbb cccc", &spec, f32::INFINITY);
        assert_eq!(unbounded.lines.len(), 1);
        let explicit = system.layout("one\ntwo", &spec, 1000.0);
        assert_eq!(explicit.lines.len(), 2);
    }

    #[test]
    fn fixed_and_zero_line_heights_are_respected() {
        let mut system = TextSystem::fallback();
        let mut spec = TextSpec::new(18.0);
        spec.line_height = 32.0;
        assert_eq!(system.measure("a b", &spec, 1000.0).1, 32.0);
        spec.line_height = 0.0;
        assert_eq!(system.measure("a b", &spec, 1000.0).1, 0.0);
        let (_, empty) = system.measure("", &TextSpec::new(10.0), 100.0);
        assert_eq!(empty, 13.0);
    }

    #[test]
    fn system_fonts_measure_and_rasterize_when_available() {
        let mut system = TextSystem::system();
        if !system.has_fonts() {
            eprintln!("no system fonts; deterministic fallback covered elsewhere");
            return;
        }
        let spec = TextSpec::new(16.0);
        let (narrow, _) = system.measure("iiii", &spec, 1000.0);
        let (wide, height) = system.measure("WWWW", &spec, 1000.0);
        assert!(
            wide > narrow,
            "proportional font expected: {wide} vs {narrow}"
        );
        assert!(height >= 16.0);
        let mut bold = spec.clone();
        bold.bold = true;
        bold.weight = 700.0;
        assert!(!system.describe(&bold).is_empty());
        let coverage = system
            .rasterize("Mantle", &spec, wide * 3.0, height, 2.0, false)
            .unwrap();
        assert_eq!(coverage.width, (wide * 3.0 * 2.0).ceil() as u32);
        assert!(coverage.data.iter().any(|v| *v > 128));
        let mut mono = spec.clone();
        mono.families = vec!["monospace".into()];
        let (i, _) = system.measure("iiii", &mono, 1000.0);
        let (m, _) = system.measure("mmmm", &mono, 1000.0);
        assert!((i - m).abs() < 0.5, "monospace advances differ: {i} vs {m}");
    }
}
