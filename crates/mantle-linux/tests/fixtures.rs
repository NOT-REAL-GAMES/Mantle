//! End-to-end checks of the Linux host on the real bundled fixtures: the
//! shared document engine, Rustscript programs, JavaScript lowered onto the
//! Rustscript VM, CSS calc programs, navigation policy and headless painting.
use mantle_linux::headless::{self, Action, find_target, settle};
use mantle_linux::net::Client;
use mantle_linux::page::Page;
use mantle_linux::scene::Scene;
use mantle_linux::text::{self, TextSystem};
use std::path::PathBuf;
use std::time::Duration;

const BUDGET: Duration = Duration::from_secs(10);

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/browser")
}

fn open(address: &str) -> (Page, Client) {
    text::install(TextSystem::fallback());
    let client = Client::new();
    let mut page = Page::new(fixtures());
    page.set_viewport(1024.0, 768.0);
    page.navigate(address, true);
    settle(&mut page, &client, BUDGET);
    (page, client)
}

fn scene(page: &Page) -> &Scene {
    page.scene().expect("page produced a scene")
}

fn has_text(page: &Page, text: &str) -> bool {
    scene(page)
        .items
        .iter()
        .any(|item| item.text.trim() == text)
}

fn act(page: &mut Page, client: &Client, action: Action) {
    headless::apply(page, client, &action, BUDGET).expect("action applies");
}

#[test]
fn counter_rustscript_program_handles_clicks() {
    let (mut page, client) = open("mantle://fixture/counter/index.html");
    assert_eq!(scene(&page).title, "Mantle · Counter");
    assert_ne!(
        page.runtime_state(),
        "error",
        "{:?}",
        page.runtime_diagnostics()
    );
    assert!(has_text(&page, "0"));
    act(&mut page, &client, Action::Click("Add one".into()));
    act(&mut page, &client, Action::Click("Add one".into()));
    act(&mut page, &client, Action::Click("Add one".into()));
    assert!(has_text(&page, "3"), "{:?}", scene(&page).text_lines());
    act(&mut page, &client, Action::Click("Reset".into()));
    assert!(has_text(&page, "0"));
    assert!(
        page.resource_log()
            .iter()
            .any(|l| l.starts_with("rustscript mantle://fixture/counter/app.rts"))
    );
    assert!(
        page.resource_log()
            .iter()
            .any(|l| l.starts_with("stylesheet mantle://fixture/counter/style.css"))
    );
}

#[test]
fn javascript_runs_as_rustscript_bytecode_on_the_vm() {
    let (mut page, client) = open("mantle://fixture/javascript/index.html");
    assert_ne!(
        page.runtime_state(),
        "error",
        "{:?}",
        page.runtime_diagnostics()
    );
    // main.js has run: its update() replaced the placeholder text.
    assert!(
        has_text(&page, "Count: 0"),
        "{:?}",
        scene(&page).text_lines()
    );
    assert!(!has_text(&page, "Waiting for translated JavaScript"));
    act(&mut page, &client, Action::Click("Add one".into()));
    act(&mut page, &client, Action::Click("Add one".into()));
    assert!(has_text(&page, "Count: 2"));
    assert!(
        page.resource_log()
            .iter()
            .any(|l| l.starts_with("javascript mantle://fixture/javascript/main.js"))
    );
    // The checkbox drives a :checked ~ sibling selector in the document engine.
    assert!(has_text(&page, "Implemented feature"));
    act(
        &mut page,
        &client,
        Action::Click("Show missing features".into()),
    );
    assert!(!has_text(&page, "Implemented feature"));
    assert!(has_text(&page, "Missing feature"));
}

#[test]
fn css_calc_programs_produce_exact_lengths() {
    let (page, _) = open("mantle://fixture/calc/index.html");
    let width_of = |label: &str| {
        scene(&page)
            .items
            .iter()
            .find(|item| item.kind == "text" && item.text.trim() == label)
            .map(|item| item.width)
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    assert_eq!(width_of("Recursion · 168px"), 168.0);
    assert_eq!(width_of("Loop · 168px"), 168.0);
    assert_eq!(width_of("Standard calc(100% - 2rem)"), 368.0);
    assert_eq!(width_of("Rustscript returns the same length"), 368.0);
    // 50vw - 1rem at a 1024px viewport.
    assert_eq!(width_of("50vw − 1rem"), 496.0);
}

#[test]
fn form_input_events_reach_the_document_program() {
    let (mut page, client) = open("mantle://fixture/form/index.html");
    assert!(has_text(&page, "Hello, World"));
    let input = scene(&page)
        .items
        .iter()
        .find(|item| item.kind == "input")
        .expect("form has an input")
        .id;
    act(
        &mut page,
        &client,
        Action::Input(format!("#{input}"), "Eugene".into()),
    );
    assert!(
        has_text(&page, "Hello, Eugene"),
        "{:?}",
        scene(&page).text_lines()
    );
    act(&mut page, &client, Action::Click("Clear name".into()));
    assert!(!has_text(&page, "Hello, Eugene"));
}

#[test]
fn links_and_history_navigate_between_fixtures() {
    let (mut page, client) = open("mantle://fixture/counter/index.html");
    act(&mut page, &client, Action::Click("Open the form".into()));
    assert_eq!(page.address(), "mantle://fixture/form/index.html");
    assert_eq!(scene(&page).title, "Mantle · Form");
    assert!(page.history().can_go_back());
    act(&mut page, &client, Action::Back);
    assert_eq!(page.address(), "mantle://fixture/counter/index.html");
    assert!(page.history().can_go_forward());
    act(&mut page, &client, Action::Forward);
    assert_eq!(page.address(), "mantle://fixture/form/index.html");
}

#[test]
fn disallowed_navigation_shows_the_error_page() {
    for address in [
        "http://example.com/",
        "file:///etc/passwd",
        "mantle://fixture/does-not-exist/index.html",
    ] {
        let (page, _) = open(address);
        assert_eq!(scene(&page).title, "Unable to load page", "{address}");
        assert!(page.status().is_some());
    }
}

#[test]
fn cross_origin_subresources_are_blocked_before_any_fetch() {
    let root = std::env::temp_dir().join(format!("mantle-linux-test-{}", std::process::id()));
    std::fs::create_dir_all(root.join("site")).unwrap();
    std::fs::write(
        root.join("site/index.html"),
        "<!doctype html><title>Policy</title><link rel=stylesheet href=\"https://example.org/x.css\"><link rel=stylesheet href=\"local.css\"><p id=t>Policy page</p>",
    )
    .unwrap();
    std::fs::write(root.join("site/local.css"), "#t { color: #c80000 }").unwrap();
    text::install(TextSystem::fallback());
    let client = Client::new();
    let mut page = Page::new(&root);
    page.navigate("mantle://fixture/site/index.html", true);
    settle(&mut page, &client, BUDGET);
    let log = page.resource_log().join("\n");
    assert!(
        log.contains("Blocked cross-origin resource: https://example.org/x.css"),
        "{log}"
    );
    assert!(
        log.contains("stylesheet mantle://fixture/site/local.css"),
        "{log}"
    );
    let paragraph = scene(&page)
        .items
        .iter()
        .find(|item| item.text.trim() == "Policy page")
        .unwrap();
    assert!(
        (paragraph.color[0] - 200.0 / 255.0).abs() < 0.01,
        "{:?}",
        paragraph.color
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn headless_targets_match_text_labels_and_nodes() {
    let (page, _) = open("mantle://fixture/counter/index.html");
    let scene = scene(&page);
    let add = find_target(scene, "Add one").unwrap();
    assert_eq!(add.kind, "button");
    assert_eq!(
        find_target(scene, &format!("#{}", add.id)).unwrap().id,
        add.id
    );
    assert_eq!(find_target(scene, "open the FORM").unwrap().kind, "link");
    assert!(find_target(scene, "no such control").is_none());
    let hit = scene.hit_test(add.x + 2.0, add.y + 2.0).unwrap();
    assert_eq!(hit.id, add.id);
}

#[test]
fn system_font_metrics_drive_layout() {
    let mut system = TextSystem::system();
    if !system.has_fonts() {
        eprintln!("skipped: no system fonts");
        return;
    }
    let spec = text::TextSpec::new(16.0);
    let (narrow, _) = system.measure("iiiiiiii", &spec, 10_000.0);
    text::install(system);
    let client = Client::new();
    let mut page = Page::new(fixtures());
    page.navigate("mantle://fixture/counter/index.html", true);
    settle(&mut page, &client, BUDGET);
    assert!(narrow > 0.0);
    let heading = scene(&page)
        .items
        .iter()
        .find(|item| item.kind == "text" && item.text.contains("Small engine"))
        .unwrap();
    assert!(heading.width > 100.0 && heading.height > 20.0);
}

#[test]
fn headless_vulkan_render_paints_the_counter() {
    let (page, _) = open("mantle://fixture/counter/index.html");
    text::install(TextSystem::system());
    match headless::render_rgba(&page, 1.0, 0.0) {
        Ok((width, height, rgba)) => {
            assert_eq!((width, height), (1024, 768));
            assert_eq!(rgba.len(), 1024 * 768 * 4);
            let colors: std::collections::HashSet<[u8; 4]> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .step_by(97)
                .copied()
                .collect();
            assert!(
                colors.len() > 8,
                "expected a painted page, saw {} colors",
                colors.len()
            );
        }
        Err(error) if error.contains("adapter") || error.contains("unavailable") => {
            eprintln!("skipped: no Vulkan adapter ({error})");
        }
        Err(error) => panic!("render failed: {error}"),
    }
}

fn open_sized(address: &str, system: TextSystem, width: f32, height: f32) -> (Page, Client) {
    text::install(system);
    let client = Client::new();
    let mut page = Page::new(fixtures());
    page.set_viewport(width, height);
    page.navigate(address, true);
    settle(&mut page, &client, BUDGET);
    (page, client)
}

fn item_with_text<'a>(page: &'a Page, text: &str) -> &'a mantle_linux::scene::PaintItem {
    scene(page)
        .items
        .iter()
        .find(|item| item.text.trim() == text)
        .unwrap_or_else(|| panic!("missing {text}"))
}

#[test]
fn spatial_relative_length_bars_use_css_pixels_and_the_viewport() {
    for (width, viewport_bar) in [(1024.0, 512.0), (600.0, 300.0), (1440.0, 720.0)] {
        let (page, _) = open_sized(
            "mantle://fixture/spatial/index.html",
            TextSystem::fallback(),
            width,
            768.0,
        );
        assert!(
            scene(&page).diagnostics.is_empty(),
            "{:?}",
            scene(&page).diagnostics
        );
        let bars: Vec<f32> = scene(&page)
            .items
            .iter()
            .filter(|item| item.kind == "box" && item.height == 24.0 && item.text.is_empty())
            .map(|item| item.width)
            .collect();
        assert_eq!(bars, vec![240.0, 120.0, viewport_bar], "viewport {width}");
    }
}

#[test]
fn spatial_effects_are_decoded_and_sampled_left_to_right() {
    let (page, _) = open_sized(
        "mantle://fixture/spatial/index.html",
        TextSystem::fallback(),
        1024.0,
        768.0,
    );
    let flow = item_with_text(&page, "Thin on the left. Bold on the right.");
    assert!(flow.spatial_weight && !flow.animated_weight);
    let pulse = item_with_text(&page, "Weight moves. Layout rests.");
    assert!(pulse.spatial_weight && pulse.animated_weight);
    assert!(scene(&page).has_animated_weight());
    let plain = item_with_text(
        &page,
        "240px reference, half its width, and half the current viewport.",
    );
    assert!(!plain.spatial_weight);
    let viewport = mantle_linux::scene::Rect::new(0.0, 0.0, 1024.0, 768.0);
    assert!(page.spatial_begin(viewport, 0.0).unwrap());
    let baseline = flow.y + flow.height * 0.75;
    let points: Vec<[f32; 2]> = (0..=10)
        .map(|i| [flow.x + flow.width * i as f32 / 10.0, baseline])
        .collect();
    let weights = page.spatial_weights(flow.id, &points).unwrap();
    assert_eq!(weights.len(), 11);
    assert!((weights[0] - 150.0).abs() < 1.0, "{weights:?}");
    assert!((weights[10] - 900.0).abs() < 1.0, "{weights:?}");
    assert!(weights.windows(2).all(|w| w[1] > w[0]), "{weights:?}");
    // The clock drives css.time(): 200 + 300 t, mirrored every 2 s.
    let center = [[pulse.x + 10.0, pulse.y + 10.0]];
    assert!(page.spatial_begin(viewport, 0.0).unwrap());
    assert!((page.spatial_weights(pulse.id, &center).unwrap()[0] - 200.0).abs() < 0.01);
    assert!(page.spatial_begin(viewport, 1.0).unwrap());
    assert!((page.spatial_weights(pulse.id, &center).unwrap()[0] - 500.0).abs() < 0.01);
    assert!(page.spatial_begin(viewport, 3.0).unwrap());
    assert!((page.spatial_weights(pulse.id, &center).unwrap()[0] - 500.0).abs() < 0.01);
    // A viewport that does not match the finalized layout waits for layout.
    let resized = mantle_linux::scene::Rect::new(0.0, 0.0, 900.0, 768.0);
    assert!(!page.spatial_begin(resized, 0.0).unwrap());
}

#[test]
fn weight_stress_stops_change_every_240th_of_a_second() {
    let (page, _) = open_sized(
        "mantle://fixture/weight-stress/index.html",
        TextSystem::fallback(),
        1024.0,
        768.0,
    );
    let stress = item_with_text(&page, "Variable weight: 0123456789");
    assert!(stress.spatial_weight && stress.animated_weight);
    let viewport = mantle_linux::scene::Rect::new(0.0, 0.0, 1024.0, 768.0);
    let content = stress.content();
    let points: Vec<[f32; 2]> = (0..=20)
        .map(|i| {
            [
                content.x + content.width * i as f32 / 20.0,
                content.y + 40.0,
            ]
        })
        .collect();
    let sample = |seconds: f64| {
        assert!(
            page.spatial_begin(viewport, mantle_linux::animation::quantise(seconds))
                .unwrap()
        );
        page.spatial_weights(stress.id, &points).unwrap()
    };
    let tick = mantle_linux::animation::TICK;
    let first = sample(0.0);
    assert!(
        first.iter().all(|w| (100.0..=900.0).contains(w)),
        "{first:?}"
    );
    let distinct: std::collections::HashSet<u32> = first.iter().map(|w| w.to_bits()).collect();
    assert!(distinct.len() > 10, "{first:?}");
    assert_eq!(sample(tick * 0.999), first, "stable within one interval");
    let next = sample(tick * 1.001);
    assert_ne!(next, first, "new state at the next boundary");
}

/// A system text system with a variable sans face, or None (test skipped).
fn variable_system() -> Option<TextSystem> {
    let mut system = TextSystem::system();
    if !system.has_fonts() {
        return None;
    }
    let mut spec = text::TextSpec::new(40.0);
    spec.families = vec!["system-ui".into()];
    spec.weight = 700.0;
    system.uniform_variation(&spec)?;
    Some(system)
}

fn render(page: &Page, seconds: f64) -> Option<(Vec<u8>, mantle_linux::paint::VectorStats)> {
    match headless::render_rgba_with_stats(page, 1.0, seconds) {
        Ok((_, _, rgba, stats)) => Some((rgba, stats)),
        Err(error) if error.contains("adapter") || error.contains("unavailable") => {
            eprintln!("skipped: no Vulkan adapter ({error})");
            None
        }
        Err(error) => panic!("render failed: {error}"),
    }
}

/// Dark pixels per column band of a rectangle (ink density).
fn ink(rgba: &[u8], width: usize, rect: [usize; 4]) -> usize {
    let [x0, y0, x1, y1] = rect;
    let mut total = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = &rgba[(y * width + x) * 4..][..3];
            if (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) < 3 * 160 {
                total += 1;
            }
        }
    }
    total
}

#[test]
fn spatial_gradient_renders_real_variable_outlines() {
    let Some(system) = variable_system() else {
        eprintln!("skipped: no variable system font with a wght axis");
        return;
    };
    let (page, _) = open_sized("mantle://fixture/spatial/index.html", system, 1024.0, 768.0);
    let Some((rgba, stats)) = render(&page, 0.0) else {
        return;
    };
    assert!(stats.errors.is_empty(), "{:?}", stats.errors);
    assert!(stats.vector_glyphs > 40, "{stats:?}");
    assert!(stats.sampled_clusters >= 29, "{stats:?}");
    assert!(stats.distinct_weights > 25, "{stats:?}");
    assert!(stats.uploads > 0 && stats.outline_bytes > 0, "{stats:?}");
    // Ink density grows from "Thin on the left." to "Bold on the right.".
    let flow = item_with_text(&page, "Thin on the left. Bold on the right.");
    let (y0, y1) = (flow.y as usize, (flow.y + flow.height) as usize);
    let left = ink(
        &rgba,
        1024,
        [flow.x as usize, y0, flow.x as usize + 200, y1],
    );
    let right = ink(
        &rgba,
        1024,
        [flow.x as usize + 420, y0, flow.x as usize + 620, y1],
    );
    assert!(
        right as f32 > left as f32 * 1.8,
        "left {left} right {right}"
    );
}

#[test]
fn weight_stress_frames_change_at_tick_boundaries() {
    let Some(system) = variable_system() else {
        eprintln!("skipped: no variable system font with a wght axis");
        return;
    };
    let (page, _) = open_sized(
        "mantle://fixture/weight-stress/index.html",
        system,
        1024.0,
        768.0,
    );
    let tick = mantle_linux::animation::TICK;
    let Some((first, stats)) = render(&page, 0.0) else {
        return;
    };
    assert!(stats.errors.is_empty(), "{:?}", stats.errors);
    assert!(stats.distinct_weights > 10, "{stats:?}");
    let (same, _) = render(&page, tick * 0.999).unwrap();
    let (next, _) = render(&page, tick * 1.001).unwrap();
    assert_eq!(first, same, "stable within one 1/240 s state");
    assert_ne!(first, next, "outlines change at the next state");
}

#[test]
fn caret_stops_follow_painted_advances() {
    let mut system = TextSystem::fallback();
    let spec = text::TextSpec::new(20.0);
    let stops = system.caret_stops("ab é", &spec);
    assert_eq!(stops.len(), 5);
    assert_eq!(stops[0], (0, 0.0));
    assert_eq!(stops.last().unwrap().0, "ab é".len());
    assert!(stops.windows(2).all(|w| w[1].1 > w[0].1));
    let (width, _) = system.measure("ab é", &spec, f32::INFINITY);
    assert!((stops.last().unwrap().1 - width).abs() <= 1.0);
}
