//! Display-free driving of a page: settle network and script work, apply
//! scripted user actions, report the scene and optionally render it to a PNG
//! through the headless Vulkan renderer.
use crate::net::Client;
use crate::page::Page;
use crate::paint::{Focus, Painter, VectorStats, WeightSampler, capture, submit};
use crate::scene::{PaintItem, Rect, Scene};
use std::time::{Duration, Instant};

/// Run fetches, script and layout until the page is idle (waiting for user
/// events), errors, or the wall-clock budget is spent.
pub fn settle(page: &mut Page, client: &Client, budget: Duration) {
    let start = Instant::now();
    for _ in 0..200_000 {
        while let Some(job) = page.take_job() {
            let result = client.execute(&job, page.fixtures());
            page.complete(job.token, result);
        }
        page.frame();
        if page.has_job() {
            continue;
        }
        let elapsed = start.elapsed();
        if elapsed >= budget {
            break;
        }
        match page.runtime_state() {
            "runnable" => continue,
            "error" | "finished" if !page.native_work_active() => break,
            _ => {}
        }
        let remaining = budget - elapsed;
        match page.next_wake_ms() {
            Some(ms) if ms.is_finite() && ms >= 0.0 => {
                let wait = Duration::from_secs_f64(ms / 1000.0);
                if wait > remaining {
                    break;
                }
                std::thread::sleep(wait.max(Duration::from_millis(1)));
            }
            _ if page.native_work_active() => {
                std::thread::sleep(Duration::from_millis(5).min(remaining));
            }
            _ => break,
        }
    }
}

/// Find an actionable item by "#node", "node:N", exact text/label/placeholder,
/// or a case-insensitive substring.
pub fn find_target<'a>(scene: &'a Scene, target: &str) -> Option<&'a PaintItem> {
    let target = target.trim();
    let node = target
        .strip_prefix('#')
        .or_else(|| target.strip_prefix("node:"))
        .and_then(|n| n.parse::<u64>().ok());
    let actions = || scene.items.iter().filter(|item| item.is_action());
    if let Some(node) = node {
        return actions().find(|item| item.id == node);
    }
    let names = |item: &PaintItem| {
        [
            item.text.trim().to_string(),
            item.label.trim().to_string(),
            item.placeholder.trim().to_string(),
        ]
    };
    actions()
        .find(|item| names(item).iter().any(|n| !n.is_empty() && n == target))
        .or_else(|| {
            let lower = target.to_lowercase();
            actions().find(|item| {
                names(item)
                    .iter()
                    .any(|n| !n.is_empty() && n.to_lowercase().contains(&lower))
            })
        })
}

/// A scripted user action.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Click(String),
    Input(String, String),
    Key(String, String),
    Navigate(String),
    Back,
    Forward,
}

/// Apply one action and settle again.
pub fn apply(
    page: &mut Page,
    client: &Client,
    action: &Action,
    budget: Duration,
) -> Result<String, String> {
    let scene = page.scene().cloned().ok_or("No scene to act on")?;
    let outcome = match action {
        Action::Click(target) => {
            let item = find_target(&scene, target)
                .ok_or_else(|| format!("click: no target matches {target:?}"))?;
            let accepted = page.activate(item);
            format!(
                "click {} node {} ({}) accepted={accepted}",
                item.kind,
                item.id,
                item.text.trim()
            )
        }
        Action::Input(target, value) => {
            let item = find_target(&scene, target)
                .filter(|item| item.kind == "input")
                .ok_or_else(|| format!("input: no input matches {target:?}"))?;
            let accepted = page.set_input(item.id, value);
            format!("input node {} = {value:?} accepted={accepted}", item.id)
        }
        Action::Key(target, key) => {
            let item = find_target(&scene, target)
                .ok_or_else(|| format!("key: no target matches {target:?}"))?;
            let accepted = page.event(item.id, "keydown", "", key);
            format!("keydown {key} node {} accepted={accepted}", item.id)
        }
        Action::Navigate(address) => {
            page.navigate(address, true);
            format!("navigate {address}")
        }
        Action::Back => format!("back={}", page.back()),
        Action::Forward => format!("forward={}", page.forward()),
    };
    settle(page, client, budget);
    Ok(outcome)
}

/// Render the current viewport through a headless Vulkan renderer into
/// premultiplied-free RGBA8 rows (width, height, pixels). Spatial and
/// clock-driven font weights are evaluated at effect time seconds (quantised
/// to the 240 Hz effect clock), exactly as a window frame would.
pub fn render_rgba(page: &Page, scale: f32, seconds: f64) -> Result<(u32, u32, Vec<u8>), String> {
    render_rgba_with_stats(page, scale, seconds).map(|(w, h, rgba, _)| (w, h, rgba))
}

/// render_rgba plus the outline/effect counters of the frame.
pub fn render_rgba_with_stats(
    page: &Page,
    scale: f32,
    seconds: f64,
) -> Result<(u32, u32, Vec<u8>, VectorStats), String> {
    let scene = page.scene().ok_or("No scene to render")?;
    // SAFETY: a null layer requests the offscreen renderer.
    let renderer = unsafe { mantle_renderer::mantle_renderer_create(std::ptr::null_mut()) };
    if renderer.is_null() {
        return Err(format!(
            "GPU renderer unavailable: {}",
            crate::paint::renderer_error(renderer)
        ));
    }
    let result = (|| {
        let mut painter = Painter::new(renderer);
        let (width, height) = page.viewport();
        let viewport = Rect::new(0.0, 0.0, width, height);
        let mut commands = vec![crate::paint::command(viewport, viewport, [1.0; 4])];
        let sample = |node: u64, points: &[[f32; 2]]| page.spatial_weights(node, points);
        let sampler: Option<WeightSampler> = if scene.has_spatial_weight()
            && page.spatial_begin(viewport, crate::animation::quantise(seconds))?
        {
            Some(&sample)
        } else {
            None
        };
        painter.scene(
            scene,
            page.images(),
            viewport,
            scale,
            &Focus::default(),
            sampler,
            &mut commands,
        )?;
        submit(renderer, &commands, width, height, scale, 0.0, 0.0)?;
        let captured = capture(renderer);
        painter.end_frame();
        let stats = painter.take_vector_stats();
        drop(painter);
        captured.map(|(w, h, rgba)| (w, h, rgba, stats))
    })();
    // SAFETY: created above and not used afterwards.
    unsafe { mantle_renderer::mantle_renderer_destroy(renderer) };
    result
}

/// Encode RGBA8 rows as PNG.
pub fn write_png(
    path: &std::path::Path,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())
}
