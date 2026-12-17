//! Turns a mantle-native scene into ordered wgpu commands for
//! mantle-renderer, rasterizing text with the Linux text system. Mirrors
//! the Apple canvas (macos/GPUCanvas.swift + apple/Shared/GPUText.swift):
//! boxes, borders and radii are kind 0, stable text is an R8 coverage texture
//! (kind 1), images are premultiplied RGBA textures (kind 2), and spatial,
//! clock-driven or numerically varied text from variable fonts is filled from
//! real flattened glyph outlines on the GPU (kind 3, nonzero winding).
use crate::page::Image;
use crate::scene::{PaintItem, Rect, Scene};
use crate::text::{Align, PositionedGlyph, TextSpec, with_text};
use mantle_renderer::{MantleGpuColor, MantleGpuCommand, MantleGpuRect};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CStr, c_void};

const COVERAGE_BUDGET: usize = 14 * 1024 * 1024;
/// Retained GPU outline geometry (mantle-renderer's MAX_OUTLINE_BYTES).
const OUTLINE_BUDGET: usize = 4 * 1024 * 1024;
/// Uploaded source geometry between valid frames (renderer limit).
const OUTLINE_UPLOAD_BUDGET: usize = 4 * 1024 * 1024;
const MAX_OUTLINES: usize = 4096;
/// Cluster samples per mantle_spatial_weights call (core limit).
const MAX_SAMPLES: usize = 4096;

/// Evaluates a node's spatial font-weight effect at document-space points.
pub type WeightSampler<'a> = &'a dyn Fn(u64, &[[f32; 2]]) -> Result<Vec<f32>, String>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct OutlineKey {
    face: fontdb::ID,
    glyph: u16,
    size: u32,
    scale: u32,
    settings: Vec<(u32, u32)>,
}

struct OutlineEntry {
    id: u64,
    /// Glyph-local CSS bounds with antialias padding [min_x, min_y, max_x, max_y].
    bounds: [f32; 4],
    bytes: usize,
    stamp: u64,
    frame: u64,
}

/// Outline and effect counters, for diagnostics and tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VectorStats {
    pub outline_entries: usize,
    pub outline_bytes: usize,
    pub uploads: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    /// Glyphs filled from outlines in the frames since the last take.
    pub vector_glyphs: u64,
    /// Glyphs kept on the raster path inside vector runs (static faces,
    /// bitmap glyphs, or exhausted budgets).
    pub raster_glyphs: u64,
    pub sampled_clusters: u64,
    /// Distinct wght values filled since the last take.
    pub distinct_weights: usize,
    pub errors: Vec<String>,
}

/// LRU of uploaded outlines. Entries drawn in the current frame are pinned
/// until end_frame so a frame never evicts geometry it still references.
#[derive(Default)]
struct OutlineCache {
    entries: HashMap<OutlineKey, OutlineEntry>,
    order: BTreeMap<u64, OutlineKey>,
    bytes: usize,
    stamp: u64,
    frame: u64,
    frame_upload: usize,
    stats: VectorStats,
    weights: HashSet<u32>,
}

impl OutlineCache {
    fn touch(&mut self, key: &OutlineKey) -> Option<([f32; 4], u64)> {
        self.stamp += 1;
        let (stamp, frame) = (self.stamp, self.frame);
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.stamp);
        entry.stamp = stamp;
        entry.frame = frame;
        self.order.insert(stamp, key.clone());
        Some((entry.bounds, entry.id))
    }
}
const FOCUS: [f32; 4] = [0.24, 0.52, 0.94, 1.0];

pub fn command(rect: Rect, clip: Rect, color: [f32; 4]) -> MantleGpuCommand {
    MantleGpuCommand {
        rect: MantleGpuRect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        },
        clip: MantleGpuRect {
            x: clip.x,
            y: clip.y,
            width: clip.width,
            height: clip.height,
        },
        color: gpu_color(color),
        border_color: gpu_color([0.0; 4]),
        border_width: 0.0,
        radius: 0.0,
        texture: 0,
        u0: 0.0,
        v0: 0.0,
        u1: 1.0,
        v1: 1.0,
        kind: 0,
    }
}
pub fn boxed(
    rect: Rect,
    clip: Rect,
    color: [f32; 4],
    border: [f32; 4],
    border_width: f32,
    radius: f32,
) -> MantleGpuCommand {
    MantleGpuCommand {
        border_color: gpu_color(border),
        border_width: border_width.max(0.0),
        radius: radius.max(0.0),
        ..command(rect, clip, color)
    }
}
fn gpu_color(c: [f32; 4]) -> MantleGpuColor {
    let f = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    MantleGpuColor {
        r: f(c[0]),
        g: f(c[1]),
        b: f(c[2]),
        a: f(c[3]),
    }
}

/// Per-frame editing state the host overlays on the scene.
#[derive(Clone, Debug, Default)]
pub struct Focus {
    pub node: Option<u64>,
    /// Locally edited value for the focused input (shown before the engine echoes it).
    pub value: Option<String>,
    pub caret_visible: bool,
}

struct TextTexture {
    id: u64,
    width: f32,
    height: f32,
    bytes: usize,
}

/// Owns renderer textures for text and images. The renderer handle is
/// borrowed and must outlive the painter's use of it.
pub struct Painter {
    renderer: *mut c_void,
    next_id: u64,
    text: HashMap<String, Option<TextTexture>>,
    used: HashSet<String>,
    coverage: usize,
    images: HashMap<String, (u64, u32, u32)>,
    outlines: OutlineCache,
}

pub(crate) fn renderer_error(handle: *mut c_void) -> String {
    // SAFETY: the returned string is owned by us and freed once.
    unsafe {
        let pointer = mantle_renderer::mantle_renderer_error(handle);
        if pointer.is_null() {
            return "Unknown renderer error".into();
        }
        let text = CStr::from_ptr(pointer).to_string_lossy().into_owned();
        mantle_renderer::mantle_renderer_string_free(pointer);
        text
    }
}

impl Painter {
    pub fn new(renderer: *mut c_void) -> Self {
        Self {
            renderer,
            next_id: 1,
            text: HashMap::new(),
            used: HashSet::new(),
            coverage: 0,
            images: HashMap::new(),
            outlines: OutlineCache::default(),
        }
    }

    fn allocate(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn upload(
        &mut self,
        id: u64,
        width: u32,
        height: u32,
        kind: u32,
        bytes: &[u8],
    ) -> Result<(), String> {
        // SAFETY: live renderer handle; bytes readable for its length.
        let status = unsafe {
            mantle_renderer::mantle_renderer_upload(
                self.renderer,
                id,
                width,
                height,
                kind,
                bytes.as_ptr(),
                bytes.len(),
            )
        };
        if status != 0 {
            return Err(renderer_error(self.renderer));
        }
        Ok(())
    }

    fn remove(&mut self, id: u64) {
        // SAFETY: live renderer handle.
        unsafe { mantle_renderer::mantle_renderer_remove(self.renderer, id) };
    }

    /// Forget every texture (navigation).
    pub fn clear(&mut self) {
        let ids: Vec<u64> = self
            .text
            .drain()
            .filter_map(|(_, t)| t.map(|t| t.id))
            .chain(self.images.drain().map(|(_, (id, _, _))| id))
            .chain(self.outlines.entries.drain().map(|(_, e)| e.id))
            .collect();
        for id in ids {
            self.remove(id);
        }
        self.outlines.order.clear();
        self.outlines.bytes = 0;
        self.coverage = 0;
        self.used.clear();
    }

    /// Outline cache and effect counters; per-frame counters reset.
    pub fn take_vector_stats(&mut self) -> VectorStats {
        let cache = &mut self.outlines;
        cache.stats.outline_entries = cache.entries.len();
        cache.stats.outline_bytes = cache.bytes;
        cache.stats.distinct_weights = cache.weights.len();
        let stats = cache.stats.clone();
        cache.stats.vector_glyphs = 0;
        cache.stats.raster_glyphs = 0;
        cache.stats.sampled_clusters = 0;
        cache.stats.errors.clear();
        cache.weights.clear();
        stats
    }

    /// Release text textures not drawn this frame.
    pub fn end_frame(&mut self) {
        let stale: Vec<String> = self
            .text
            .keys()
            .filter(|key| !self.used.contains(*key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(Some(texture)) = self.text.remove(&key) {
                self.coverage -= texture.bytes;
                self.remove(texture.id);
            }
        }
        self.used.clear();
        // Unpin this frame's outlines; the renderer resets its upload budget
        // after each valid frame attempt.
        self.outlines.frame += 1;
        self.outlines.frame_upload = 0;
    }

    /// Draw text inside rect (CSS pixels), clipped to clip.
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        text: &str,
        spec: &TextSpec,
        rect: Rect,
        clip: Rect,
        color: [f32; 4],
        scale: f32,
        single_line: bool,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        self.text_effect(
            text,
            spec,
            rect,
            clip,
            color,
            scale,
            single_line,
            None,
            commands,
        )
    }

    /// Draw text with an optional spatial weight effect (node, sampler).
    /// Variable faces at non-default weights or variation settings are filled
    /// from outlines; everything else uses the coverage atlas.
    #[allow(clippy::too_many_arguments)]
    pub fn text_effect(
        &mut self,
        text: &str,
        spec: &TextSpec,
        rect: Rect,
        clip: Rect,
        color: [f32; 4],
        scale: f32,
        single_line: bool,
        effect: Option<(u64, WeightSampler)>,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        if text.trim().is_empty() || rect.width <= 0.0 || clip.is_empty() {
            return Ok(());
        }
        let weights = match effect {
            Some((node, sampler)) => Some(Weights::Spatial(node, sampler)),
            None => with_text(|t| t.uniform_variation(spec)).map(|_| Weights::Uniform),
        };
        if let Some(weights) = weights
            && with_text(|t| t.has_fonts())
        {
            let glyphs = with_text(|t| t.positioned_glyphs(text, spec, rect, single_line));
            match self.vector_glyphs(&glyphs, spec, clip, color, scale, weights, commands) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    // Keep the reference raster image for this run.
                    if self.outlines.stats.errors.len() < 16 {
                        self.outlines.stats.errors.push(error);
                    }
                }
            }
        }
        self.raster_text(text, spec, rect, clip, color, scale, single_line, commands)
    }

    #[allow(clippy::too_many_arguments)]
    fn raster_text(
        &mut self,
        text: &str,
        spec: &TextSpec,
        rect: Rect,
        clip: Rect,
        color: [f32; 4],
        scale: f32,
        single_line: bool,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        let key = format!(
            "{text}\u{1}{spec:?}\u{1}{}\u{1}{}\u{1}{}\u{1}{single_line}",
            rect.width.to_bits(),
            rect.height.to_bits(),
            scale.to_bits()
        );
        if !self.text.contains_key(&key) {
            let coverage = with_text(|system| {
                system.rasterize(text, spec, rect.width, rect.height, scale, single_line)
            });
            let texture = match coverage {
                Some(coverage) => {
                    let bytes = coverage.data.len();
                    if self.coverage + bytes > COVERAGE_BUDGET {
                        self.evict_unused();
                    }
                    if self.coverage + bytes > COVERAGE_BUDGET {
                        return Ok(());
                    }
                    let id = self.allocate();
                    self.upload(id, coverage.width, coverage.height, 1, &coverage.data)?;
                    self.coverage += bytes;
                    Some(TextTexture {
                        id,
                        width: coverage.width as f32 / scale,
                        height: coverage.height as f32 / scale,
                        bytes,
                    })
                }
                None => None,
            };
            self.text.insert(key.clone(), texture);
        }
        self.used.insert(key.clone());
        if let Some(Some(texture)) = self.text.get(&key) {
            let mut draw = command(
                Rect::new(rect.x, rect.y, texture.width, texture.height),
                clip,
                color,
            );
            draw.texture = texture.id;
            draw.kind = 1;
            commands.push(draw);
        }
        Ok(())
    }

    /// Fill positioned glyphs from outlines. A spatial effect is sampled once
    /// per visible cluster at the center of its reference advance on the
    /// baseline; all glyphs of a cluster share that weight. Glyphs of static
    /// faces and glyphs without vector outlines keep the raster path.
    #[allow(clippy::too_many_arguments)]
    fn vector_glyphs(
        &mut self,
        glyphs: &[PositionedGlyph],
        spec: &TextSpec,
        clip: Rect,
        color: [f32; 4],
        scale: f32,
        weights: Weights,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        let size = spec.size.max(1.0);
        let visible: Vec<&PositionedGlyph> = glyphs
            .iter()
            .filter(|g| {
                let allowance = size * 0.25 + 1.0 / scale;
                Rect::new(
                    g.x - allowance,
                    g.baseline - size * 1.25 - allowance,
                    g.advance + 2.0 * allowance,
                    size * 1.75 + 2.0 * allowance,
                )
                .intersects(&clip)
            })
            .collect();
        if visible.is_empty() {
            return Ok(());
        }
        let sampled: Option<Vec<f32>> = match weights {
            Weights::Spatial(node, sampler) => {
                let points: Vec<[f32; 2]> = visible
                    .iter()
                    .map(|g| [g.x + g.advance / 2.0, g.baseline])
                    .collect();
                let mut weights = Vec::with_capacity(points.len());
                for chunk in points.chunks(MAX_SAMPLES) {
                    weights.extend(sampler(node, chunk)?);
                }
                if weights.len() != points.len()
                    || weights
                        .iter()
                        .any(|w| !w.is_finite() || !(1.0..=1000.0).contains(w))
                {
                    return Err(
                        "Spatial font weight must return one finite value between 1 and 1000 per shaped cluster"
                            .into(),
                    );
                }
                self.outlines.stats.sampled_clusters += weights.len() as u64;
                Some(weights)
            }
            Weights::Uniform => None,
        };
        let tolerance = 0.25 / scale;
        for (index, glyph) in visible.iter().enumerate() {
            let weight = sampled
                .as_ref()
                .map_or_else(|| spec.css_weight(), |w| w[index]);
            let settings = with_text(|t| {
                t.face_data(glyph.face)
                    .filter(|data| sampled.is_none() || data.weight_axis().is_some())
                    .map(|data| match sampled {
                        Some(_) => data.spatial_settings(weight, &spec.variations),
                        None => data.settings(Some(weight), &spec.variations),
                    })
            });
            let drawn = match settings {
                Some(settings) => self.outline_glyph(
                    glyph, size, &settings, scale, tolerance, clip, color, commands,
                )?,
                None => false,
            };
            if drawn {
                self.outlines.stats.vector_glyphs += 1;
                self.outlines.weights.insert(weight.to_bits());
            } else {
                self.outlines.stats.raster_glyphs += 1;
                self.raster_glyph(glyph, spec, clip, color, scale, commands)?;
            }
        }
        Ok(())
    }

    /// Fill one glyph from a cached or newly uploaded outline. Ok(false)
    /// leaves it to the raster path (no outline, or budgets exhausted).
    #[allow(clippy::too_many_arguments)]
    fn outline_glyph(
        &mut self,
        glyph: &PositionedGlyph,
        size: f32,
        settings: &[(u32, f32)],
        scale: f32,
        tolerance: f32,
        clip: Rect,
        color: [f32; 4],
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<bool, String> {
        let key = OutlineKey {
            face: glyph.face,
            glyph: glyph.index,
            size: size.to_bits(),
            scale: scale.to_bits(),
            settings: settings.iter().map(|(t, v)| (*t, v.to_bits())).collect(),
        };
        let (bounds, id) = match self.outlines.touch(&key) {
            Some(found) => {
                self.outlines.stats.hits += 1;
                found
            }
            None => {
                self.outlines.stats.misses += 1;
                let outline = with_text(|t| {
                    t.glyph_outline(glyph.face, glyph.index, size, settings, tolerance)
                });
                let outline = match outline {
                    Ok(Some(outline)) => outline,
                    Ok(None) => return Ok(false),
                    Err(_) => return Ok(false),
                };
                let pad = 1.0 / scale;
                let bounds = [
                    outline.bounds[0] - pad,
                    outline.bounds[1] - pad,
                    outline.bounds[2] + pad,
                    outline.bounds[3] + pad,
                ];
                if !Rect::new(
                    glyph.x + bounds[0],
                    glyph.baseline + bounds[1],
                    bounds[2] - bounds[0],
                    bounds[3] - bounds[1],
                )
                .intersects(&clip)
                {
                    return Ok(true);
                }
                match self.upload_outline(key, &outline.segments, bounds)? {
                    Some(id) => (bounds, id),
                    None => return Ok(false),
                }
            }
        };
        let rect = Rect::new(
            glyph.x + bounds[0],
            glyph.baseline + bounds[1],
            bounds[2] - bounds[0],
            bounds[3] - bounds[1],
        );
        if !rect.intersects(&clip) {
            return Ok(true);
        }
        let mut draw = command(rect, clip, color);
        draw.texture = id;
        draw.kind = 3;
        draw.u0 = bounds[0];
        draw.v0 = bounds[1];
        draw.u1 = bounds[2];
        draw.v1 = bounds[3];
        commands.push(draw);
        Ok(true)
    }

    /// Admit an outline under the GPU geometry, entry and per-frame upload
    /// budgets, evicting the least recently used unpinned entries.
    fn upload_outline(
        &mut self,
        key: OutlineKey,
        segments: &[f32],
        bounds: [f32; 4],
    ) -> Result<Option<u64>, String> {
        // SAFETY: segments readable for its length; no handle needed.
        let bytes = unsafe {
            mantle_renderer::mantle_renderer_outline_bytes(segments.as_ptr(), segments.len())
        };
        let source = std::mem::size_of_val(segments);
        if bytes == 0 || bytes > OUTLINE_BUDGET {
            return Ok(None);
        }
        if self.outlines.frame_upload + source > OUTLINE_UPLOAD_BUDGET {
            return Ok(None);
        }
        while self.outlines.entries.len() >= MAX_OUTLINES
            || self.outlines.bytes + bytes > OUTLINE_BUDGET
        {
            let Some((&stamp, oldest)) = self.outlines.order.iter().next() else {
                return Ok(None);
            };
            if self.outlines.entries[oldest].frame == self.outlines.frame {
                // Everything left is pinned by this frame.
                return Ok(None);
            }
            let oldest = oldest.clone();
            self.outlines.order.remove(&stamp);
            if let Some(entry) = self.outlines.entries.remove(&oldest) {
                self.outlines.bytes -= entry.bytes;
                self.outlines.stats.evictions += 1;
                self.remove(entry.id);
            }
        }
        let id = self.allocate();
        // SAFETY: live renderer handle; segments readable for its length.
        let status = unsafe {
            mantle_renderer::mantle_renderer_upload_outline(
                self.renderer,
                id,
                segments.as_ptr(),
                segments.len(),
            )
        };
        if status != 0 {
            return Err(renderer_error(self.renderer));
        }
        self.outlines.frame_upload += source;
        self.outlines.bytes += bytes;
        self.outlines.stats.uploads += 1;
        self.outlines.stamp += 1;
        let stamp = self.outlines.stamp;
        self.outlines.order.insert(stamp, key.clone());
        self.outlines.entries.insert(
            key,
            OutlineEntry {
                id,
                bounds,
                bytes,
                stamp,
                frame: self.outlines.frame,
            },
        );
        Ok(Some(id))
    }

    /// Raster one glyph at its reference position (static faces, emoji).
    fn raster_glyph(
        &mut self,
        glyph: &PositionedGlyph,
        spec: &TextSpec,
        clip: Rect,
        color: [f32; 4],
        scale: f32,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        let mut single = spec.clone();
        single.align = Align::Start;
        single.rtl = false;
        let rect = Rect::new(
            glyph.x,
            glyph.line_top,
            glyph.advance.max(1.0) + spec.size.max(1.0) * 0.5,
            glyph.line_height.max(1.0),
        );
        self.raster_text(
            &glyph.ch.to_string(),
            &single,
            rect,
            clip,
            color,
            scale,
            true,
            commands,
        )
    }

    fn evict_unused(&mut self) {
        let stale: Vec<String> = self
            .text
            .keys()
            .filter(|key| !self.used.contains(*key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(Some(texture)) = self.text.remove(&key) {
                self.coverage -= texture.bytes;
                self.remove(texture.id);
            }
        }
    }

    fn image(&mut self, url: &str, image: &Image) -> Result<Option<u64>, String> {
        if let Some((id, _, _)) = self.images.get(url) {
            return Ok(Some(*id));
        }
        if image.width > crate::text::MAX_BITMAP_SIDE || image.height > crate::text::MAX_BITMAP_SIDE
        {
            return Ok(None);
        }
        let id = self.allocate();
        self.upload(id, image.width, image.height, 2, &image.rgba)?;
        self.images
            .insert(url.to_string(), (id, image.width, image.height));
        Ok(Some(id))
    }

    /// Build commands for the visible part of a scene. viewport is the page
    /// area in document coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn scene(
        &mut self,
        scene: &Scene,
        images: &HashMap<String, Image>,
        viewport: Rect,
        scale: f32,
        focus: &Focus,
        sampler: Option<WeightSampler>,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        for item in &scene.items {
            let bounds = if item.kind == "text" {
                item.rect()
                    .inset(-item.font_size * 0.5, -item.font_size * 0.5)
            } else {
                item.rect()
            };
            if !bounds.intersects(&viewport) {
                continue;
            }
            let clip = item.clip_rect().unwrap_or(viewport).intersection(&viewport);
            if clip.is_empty() {
                continue;
            }
            self.item(item, images, clip, scale, focus, sampler, commands)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn item(
        &mut self,
        item: &PaintItem,
        images: &HashMap<String, Image>,
        clip: Rect,
        scale: f32,
        focus: &Focus,
        sampler: Option<WeightSampler>,
        commands: &mut Vec<MantleGpuCommand>,
    ) -> Result<(), String> {
        let rect = item.rect();
        let effect = sampler
            .filter(|_| item.spatial_weight)
            .map(|sampler| (item.id, sampler));
        let focused = focus.node == Some(item.id);
        if matches!(item.kind.as_str(), "box" | "button" | "input" | "checkbox") {
            commands.push(boxed(
                rect,
                clip,
                item.background,
                item.border_color,
                item.border_width,
                item.radius,
            ));
        }
        let spec = item.text_spec();
        match item.kind.as_str() {
            "text" => self.text_effect(
                &item.text, &spec, rect, clip, item.color, scale, false, effect, commands,
            )?,
            "image" => match images.get(&item.src) {
                Some(image) => match self.image(&item.src, image)? {
                    Some(id) => {
                        let mut draw = command(rect, clip, [1.0; 4]);
                        draw.texture = id;
                        draw.kind = 2;
                        commands.push(draw);
                    }
                    None => commands.push(command(rect, clip, [0.94, 0.94, 0.94, 1.0])),
                },
                None => commands.push(command(rect, clip, [0.94, 0.94, 0.94, 1.0])),
            },
            "checkbox" => {
                if item.checked {
                    commands.push(boxed(
                        rect.inset(2.0, 2.0),
                        clip,
                        [0.12, 0.43, 0.9, 1.0],
                        [0.0; 4],
                        0.0,
                        (item.radius - 1.0).max(1.0),
                    ));
                    let mut mark = TextSpec::new((item.height - 3.0).max(8.0));
                    mark.bold = true;
                    mark.weight = 700.0;
                    mark.align = crate::text::Align::Center;
                    self.text(
                        "✓",
                        &mark,
                        rect.inset(0.0, 0.0),
                        clip.intersection(&rect),
                        [1.0; 4],
                        scale,
                        true,
                        commands,
                    )?;
                }
            }
            "input" => {
                let content = item.content();
                let text_clip = content.intersection(&clip);
                if focused {
                    commands.push(boxed(
                        rect.inset(-2.0, -2.0),
                        clip,
                        [0.0; 4],
                        [0.24, 0.52, 0.94, 0.8],
                        2.0,
                        item.radius.max(3.0),
                    ));
                }
                let value = if focused {
                    focus.value.clone().unwrap_or_else(|| item.text.clone())
                } else {
                    item.text.clone()
                };
                let shown = if item.input_type() == "password" {
                    "•".repeat(value.chars().count())
                } else {
                    value.clone()
                };
                let (line_height, text_width) = with_text(|system| {
                    let layout = system.layout(
                        if shown.is_empty() { " " } else { &shown },
                        &spec,
                        f32::INFINITY,
                    );
                    (layout.line_height, layout.width)
                });
                // Center the line box on the content box; tall line heights
                // overflow equally and are clipped to the content.
                let top = content.y + (content.height - line_height) / 2.0;
                let line = Rect::new(content.x, top, content.width.max(1.0), line_height);
                if shown.is_empty() && !item.placeholder.is_empty() {
                    self.text(
                        &item.placeholder,
                        &spec,
                        line,
                        text_clip,
                        [0.45, 0.45, 0.45, 1.0],
                        scale,
                        true,
                        commands,
                    )?;
                } else {
                    self.text_effect(
                        &shown, &spec, line, text_clip, item.color, scale, true, effect, commands,
                    )?;
                }
                if focused && focus.caret_visible {
                    let x = (content.x + text_width).min(content.max_x() - 1.0);
                    commands.push(command(
                        Rect::new(x, top, 1.5, line_height),
                        text_clip,
                        item.color,
                    ));
                }
            }
            "button" | "link" => {
                let content = item.content();
                let (_, height) =
                    with_text(|system| system.measure(&item.text, &spec, content.width));
                let text_rect = Rect::new(
                    content.x,
                    content.y + ((content.height - height) / 2.0).max(0.0),
                    content.width,
                    height,
                );
                self.text_effect(
                    &item.text,
                    &spec,
                    text_rect,
                    clip.intersection(&rect),
                    item.color,
                    scale,
                    false,
                    effect,
                    commands,
                )?;
            }
            _ => {}
        }
        if focused && item.kind != "input" && item.kind != "text" {
            commands.push(boxed(
                rect,
                clip,
                [0.0; 4],
                FOCUS,
                2.0,
                item.radius.max(3.0),
            ));
        }
        Ok(())
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Render commands to the renderer. Returns the renderer status (0 = presented).
pub(crate) fn submit(
    renderer: *mut c_void,
    commands: &[MantleGpuCommand],
    width: f32,
    height: f32,
    scale: f32,
    scroll_x: f32,
    scroll_y: f32,
) -> Result<i32, String> {
    // SAFETY: live renderer; commands readable for their length.
    let status = unsafe {
        mantle_renderer::mantle_renderer_render(
            renderer,
            commands.as_ptr(),
            commands.len(),
            width,
            height,
            scale,
            scroll_x,
            scroll_y,
        )
    };
    if status < 0 {
        Err(renderer_error(renderer))
    } else {
        Ok(status)
    }
}

/// Animation-only render: skips GPU submission when the exact command list,
/// viewport and scale already reached the surface and no resource changed.
pub(crate) fn submit_if_changed(
    renderer: *mut c_void,
    commands: &[MantleGpuCommand],
    width: f32,
    height: f32,
    scale: f32,
    scroll_x: f32,
    scroll_y: f32,
) -> Result<i32, String> {
    // SAFETY: live renderer; commands readable for their length.
    let status = unsafe {
        mantle_renderer::mantle_renderer_render_if_changed(
            renderer,
            commands.as_ptr(),
            commands.len(),
            width,
            height,
            scale,
            scroll_x,
            scroll_y,
        )
    };
    if status < 0 {
        Err(renderer_error(renderer))
    } else {
        Ok(status)
    }
}

/// Read back the last rendered frame as tightly packed RGBA8.
pub(crate) fn capture(renderer: *mut c_void) -> Result<(u32, u32, Vec<u8>), String> {
    let mut data = std::ptr::null_mut();
    let (mut width, mut height) = (0u32, 0u32);
    // SAFETY: live renderer and valid out pointers; bytes freed below.
    let length = unsafe {
        mantle_renderer::mantle_renderer_capture(renderer, &mut data, &mut width, &mut height)
    };
    if length == 0 || data.is_null() {
        return Err(renderer_error(renderer));
    }
    // SAFETY: data holds length bytes owned by the renderer allocator.
    let bytes = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
    unsafe { mantle_renderer::mantle_renderer_bytes_free(data, length) };
    Ok((width, height, bytes))
}

/// Where a vector run's weights come from.
enum Weights<'a> {
    /// The resolved face's uniform settings (numeric weight / variations).
    Uniform,
    /// A per-cluster spatial effect.
    Spatial(u64, WeightSampler<'a>),
}
