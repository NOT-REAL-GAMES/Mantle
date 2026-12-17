//! mantle: the Linux Mantle browser.
use mantle_linux::headless::{self, Action};
use mantle_linux::net::Client;
use mantle_linux::page::Page;
use mantle_linux::policy;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "Usage: mantle [OPTIONS] [URL]

Mantle for Linux. URL is an https:// address or a bundled fixture such as
mantle://fixture/counter/index.html (the default). Bare hosts become https://.

Window mode (default):
  --x11                   Use X11 (XWayland) instead of Wayland for the window
  Ctrl+L address bar, Enter go, Alt+Left/Right back/forward, F5 or Ctrl+R reload,
  wheel/PageUp/PageDown/Space/Home/End scroll, Tab moves focus, Ctrl+Q quits.

Headless mode:
  --headless              Run without a display; print the page summary and text
  --click TARGET          Activate a button/link/checkbox (text, label or #node)
  --input TARGET=VALUE    Type VALUE into an input (placeholder, label or #node)
  --key TARGET=KEY        Send a keydown (e.g. Enter) to TARGET
  --navigate URL          Navigate during the action sequence
  --back, --forward       History navigation during the action sequence
  --dump-scene            Print the final scene as JSON
  --dump-text             Print only the visible text
  --dump-frame            Print runtime state, diagnostics and resources as JSON
  --screenshot FILE.png   Render the viewport through headless Vulkan to a PNG
  --wait-ms N             Settle budget per step in milliseconds (default 3000)

Common:
  --width N --height N    Viewport size in CSS pixels (default 1024x768)
  --scale N               Device scale for screenshots (default 1)
  --time SECONDS          Effect clock for spatial/animated font weights in
                          screenshots (default 0; quantised to 240 Hz)
  --fixtures DIR          Fixture root (default: fixtures/browser)
  --fallback-fonts        Use deterministic metrics instead of system fonts
  -h, --help              Show this help
  -V, --version           Show the version
";

struct Options {
    address: String,
    headless: bool,
    x11: bool,
    actions: Vec<Action>,
    dump_scene: bool,
    dump_text: bool,
    dump_frame: bool,
    screenshot: Option<PathBuf>,
    wait: Duration,
    width: f32,
    height: f32,
    scale: f32,
    time: f64,
    fixtures: PathBuf,
}

fn split_pair(value: &str, flag: &str) -> Result<(String, String), String> {
    value
        .split_once('=')
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .ok_or_else(|| format!("{flag} expects TARGET=VALUE"))
}

fn parse(args: Vec<String>) -> Result<Option<Options>, String> {
    let mut options = Options {
        address: "mantle://fixture/counter/index.html".into(),
        headless: false,
        x11: false,
        actions: Vec::new(),
        dump_scene: false,
        dump_text: false,
        dump_frame: false,
        screenshot: None,
        wait: Duration::from_millis(3000),
        width: 1024.0,
        height: 768.0,
        scale: 1.0,
        time: 0.0,
        fixtures: mantle_linux::default_fixtures(),
    };
    let mut iter = args.into_iter();
    let value = |iter: &mut std::vec::IntoIter<String>, flag: &str| {
        iter.next().ok_or_else(|| format!("{flag} expects a value"))
    };
    let number = |text: String, flag: &str| {
        text.parse::<f32>()
            .ok()
            .filter(|n| n.is_finite() && *n > 0.0)
            .ok_or_else(|| format!("{flag} expects a positive number"))
    };
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("mantle {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--headless" => options.headless = true,
            "--x11" => options.x11 = true,
            "--dump-scene" => options.dump_scene = true,
            "--dump-text" => options.dump_text = true,
            "--dump-frame" => options.dump_frame = true,
            "--fallback-fonts" => {
                mantle_linux::text::install(mantle_linux::text::TextSystem::fallback())
            }
            "--back" => options.actions.push(Action::Back),
            "--forward" => options.actions.push(Action::Forward),
            "--click" => options
                .actions
                .push(Action::Click(value(&mut iter, "--click")?)),
            "--navigate" => options
                .actions
                .push(Action::Navigate(policy::normalize_address(&value(
                    &mut iter,
                    "--navigate",
                )?))),
            "--input" => {
                let (target, text) = split_pair(&value(&mut iter, "--input")?, "--input")?;
                options.actions.push(Action::Input(target, text));
            }
            "--key" => {
                let (target, key) = split_pair(&value(&mut iter, "--key")?, "--key")?;
                options.actions.push(Action::Key(target, key));
            }
            "--screenshot" => options.screenshot = Some(value(&mut iter, "--screenshot")?.into()),
            "--fixtures" => options.fixtures = value(&mut iter, "--fixtures")?.into(),
            "--wait-ms" => {
                let ms = number(value(&mut iter, "--wait-ms")?, "--wait-ms")?;
                options.wait = Duration::from_millis(ms as u64);
            }
            "--width" => {
                options.width = number(value(&mut iter, "--width")?, "--width")?.min(8192.0)
            }
            "--height" => {
                options.height = number(value(&mut iter, "--height")?, "--height")?.min(8192.0)
            }
            "--time" => {
                let text = value(&mut iter, "--time")?;
                options.time = text
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && (0.0..=1.0e7).contains(n))
                    .ok_or("--time expects seconds from 0")?;
            }
            "--scale" => {
                options.scale = number(value(&mut iter, "--scale")?, "--scale")?.clamp(0.5, 4.0)
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option {flag}\n\n{USAGE}"));
            }
            address => options.address = policy::normalize_address(address),
        }
    }
    if !options.actions.is_empty()
        || options.dump_scene
        || options.dump_text
        || options.dump_frame
        || options.screenshot.is_some()
    {
        options.headless = true;
    }
    Ok(Some(options))
}

fn run_headless(options: Options) -> ExitCode {
    let client = Client::new();
    let mut page = Page::new(&options.fixtures);
    page.set_viewport(options.width, options.height);
    page.set_screen(
        options.width as f64,
        options.height as f64,
        options.scale as f64,
    );
    page.navigate(&options.address, true);
    headless::settle(&mut page, &client, options.wait);
    let mut failed = false;
    let mut log = Vec::new();
    for action in &options.actions {
        match headless::apply(&mut page, &client, action, options.wait) {
            Ok(line) => log.push(line),
            Err(error) => {
                eprintln!("mantle: {error}");
                failed = true;
            }
        }
    }
    let summary = |page: &Page| {
        serde_json::json!({
            "url": page.address(),
            "title": page.scene().map(|s| s.title.clone()),
            "runtime_state": page.runtime_state(),
            "native_work_active": page.native_work_active(),
            "next_wake_ms": page.next_wake_ms(),
            "status": page.status(),
            "runtime_diagnostics": page.runtime_diagnostics(),
            "document_diagnostics": page.scene().map(|s| s.diagnostics.clone()),
            "script_blocker": page.scene().and_then(|s| s.script_blocker.clone()),
            "resources": page.resource_log(),
            "actions": log,
            "items": page.scene().map_or(0, |s| s.items.len()),
            "content_height": page.scene().map(|s| s.content_height),
            "javascript_statistics": page.javascript_statistics(),
        })
    };
    if options.dump_frame {
        println!(
            "{}",
            serde_json::to_string_pretty(&summary(&page)).unwrap_or_default()
        );
    }
    if options.dump_scene {
        match page.scene() {
            Some(scene) => println!(
                "{}",
                serde_json::to_string_pretty(scene).unwrap_or_default()
            ),
            None => println!("null"),
        }
    }
    let text = page.scene().map(|s| s.text_lines()).unwrap_or_default();
    if options.dump_text {
        for line in &text {
            println!("{line}");
        }
    }
    if !options.dump_frame && !options.dump_scene && !options.dump_text {
        let scene = page.scene();
        println!("url:     {}", page.address());
        println!("title:   {}", scene.map_or("", |s| s.title.as_str()));
        println!("state:   {}", page.runtime_state());
        if let Some(status) = page.status() {
            println!("status:  {status}");
        }
        for line in &log {
            println!("action:  {line}");
        }
        for diagnostic in page.runtime_diagnostics() {
            println!("runtime: {diagnostic}");
        }
        if let Some(blocker) = scene.and_then(|s| s.script_blocker.as_deref()) {
            println!("blocked: {blocker}");
        }
        println!("--- text ---");
        for line in &text {
            println!("{line}");
        }
    }
    if let Some(path) = &options.screenshot {
        match headless::render_rgba(&page, options.scale, options.time)
            .and_then(|(w, h, rgba)| headless::write_png(path, w, h, &rgba).map(|_| (w, h)))
        {
            Ok((w, h)) => eprintln!("mantle: wrote {} ({w}x{h})", path.display()),
            Err(error) => {
                eprintln!("mantle: screenshot failed: {error}");
                failed = true;
            }
        }
    }
    if failed || page.runtime_state() == "error" {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1).collect()) {
        Ok(Some(options)) => options,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mantle: {error}");
            return ExitCode::from(2);
        }
    };
    if options.headless {
        return run_headless(options);
    }
    #[cfg(target_os = "linux")]
    {
        match mantle_linux::window::run(
            &options.address,
            options.x11,
            options.fixtures.clone(),
            options.width,
            options.height,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("mantle: {error}");
                eprintln!("mantle: use --headless to run without a display");
                ExitCode::from(1)
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("mantle: the window shell is Linux-only; use --headless");
        ExitCode::from(2)
    }
}
