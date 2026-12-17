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
    match headless::render_rgba(&page, 1.0) {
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
