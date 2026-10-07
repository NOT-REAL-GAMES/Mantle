//! Bounded native-bridge runner for the unchanged HTML5test source corpus.
//! This exercises the real document VM; it does not establish GPU or device UI.
use mantle_native::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::{CStr, CString},
    path::PathBuf,
    time::{Duration, Instant},
};
fn value(pointer: *mut std::ffi::c_char) -> Value {
    assert!(!pointer.is_null());
    unsafe {
        let result = serde_json::from_str(CStr::from_ptr(pointer).to_str().unwrap()).unwrap();
        mantle_string_free(pointer);
        result
    }
}
fn source(text: &str) -> CString {
    CString::new(text).expect("source contains NUL")
}
unsafe extern "C" fn measure(
    text: *const std::ffi::c_char,
    size: f32,
    _bold: i32,
    width: f32,
    out_width: *mut f32,
    out_height: *mut f32,
) {
    unsafe {
        let text = CStr::from_ptr(text).to_string_lossy();
        let total = text.chars().count() as f32 * size * 0.5;
        *out_width = total.min(width);
        *out_height = (total / width.max(1.0)).ceil().max(1.0) * size * 1.2;
    }
}
const CATEGORIES: [&str; 8] = [
    "Semantics",
    "Device Access",
    "Multimedia",
    "3D, Graphics & Effects",
    "Connectivity",
    "Performance & Integration",
    "Offline & Storage",
    "Other",
];
fn page_evidence(scene: &Value) -> (bool, Vec<&'static str>) {
    let text: Vec<_> = scene["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["text"].as_str())
        .collect();
    let score = text
        .iter()
        .any(|s| s.contains("out of") && s.contains("points"));
    let categories = CATEGORIES
        .into_iter()
        .filter(|category| text.iter().any(|s| s.trim() == *category))
        .collect();
    (score, categories)
}
fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/html5test");
    let live = std::env::args().any(|s| s == "--live");
    let output = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/js-html5test")
        .join(if live { "live" } else { "pinned" });
    std::fs::create_dir_all(&output).unwrap();
    let fetch = |url: &str| -> Result<String, String> {
        if !live && let Some(path) = url.strip_prefix("https://html5test.co/") {
            return std::fs::read_to_string(root.join(if path.is_empty() {
                "index.html"
            } else {
                path
            }))
            .map_err(|e| e.to_string());
        }
        let result = std::process::Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--max-time",
                "20",
                "--max-filesize",
                "262144",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--user-agent",
                "Mantle/0.1",
                url,
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr).into_owned());
        }
        if result.stdout.len() > 262144 {
            return Err("resource exceeds 256 KiB".into());
        }
        String::from_utf8(result.stdout).map_err(|e| e.to_string())
    };
    let html = fetch("https://html5test.co/").unwrap();
    std::fs::write(output.join("document.html"), &html).unwrap();
    let handle = mantle_create();
    let mut all_resources = vec![];
    let mut seen = BTreeSet::new();
    let mut last_scene = Value::Null;
    let mut last_frame = Value::Null;
    let mut last_available_statistics = Value::Null;
    let mut dependencies_succeeded = true;
    let started = Instant::now();
    unsafe {
        let opened = value(mantle_open(
            handle,
            source("https://html5test.co/").as_ptr(),
            source(&html).as_ptr(),
        ));
        let generation = opened["generation"].as_u64().unwrap();
        mantle_environment(handle, 1280.0, 800.0, 2.0);
        let mut resources = opened["resources"].as_array().cloned().unwrap_or_default();
        while started.elapsed() < Duration::from_secs(45) {
            for resource in std::mem::take(&mut resources) {
                let url = resource["url"].as_str().unwrap();
                let kind = resource["kind"].as_str().unwrap();
                let node = resource["node"].as_u64().unwrap();
                let request = resource["request"].as_u64().unwrap_or(0);
                if !seen.insert((node, kind.to_string(), request)) {
                    continue;
                }
                if all_resources.len() >= 256 {
                    panic!("resource count exceeded");
                }
                if kind == "image" {
                    // This runner has no image decoder or GPU. Complete each
                    // real request with an error so site format probes finish
                    // honestly instead of hanging or fabricating support.
                    let error = "headless runner does not decode binary images";
                    all_resources.push(
                        json!({"url":url,"kind":kind,"request":request,"bytes":0,"error":error}),
                    );
                    mantle_image_response(
                        handle,
                        generation,
                        node,
                        request,
                        0,
                        0,
                        source(error).as_ptr(),
                    );
                    continue;
                }
                let fetched = fetch(url);
                if matches!(kind, "stylesheet" | "javascript" | "javascript-module")
                    && fetched.is_err()
                {
                    dependencies_succeeded = false;
                }
                let size = fetched.as_ref().map_or(0, |s| s.len());
                if let Ok(source) = &fetched {
                    std::fs::write(
                        output.join(format!("resource-{}.txt", all_resources.len())),
                        source,
                    )
                    .unwrap();
                }
                all_resources.push(
                    json!({"url":url,"kind":kind,"bytes":size,"error":fetched.as_ref().err()}),
                );
                let delivered = match (kind, fetched) {
                    ("stylesheet", Ok(css)) => {
                        mantle_add_style_for(handle, source(url).as_ptr(), source(&css).as_ptr())
                    }
                    ("javascript" | "javascript-module", Ok(js)) => mantle_script_response(
                        handle,
                        generation,
                        node,
                        source(&js).as_ptr(),
                        std::ptr::null(),
                    ),
                    ("javascript" | "javascript-module", Err(error)) => mantle_script_response(
                        handle,
                        generation,
                        node,
                        std::ptr::null(),
                        source(&error).as_ptr(),
                    ),
                    _ => 1,
                };
                if delivered == 0 {
                    dependencies_succeeded = false;
                    all_resources.last_mut().unwrap()["error"] =
                        json!("native bridge rejected resource delivery");
                }
            }
            last_frame = value(mantle_frame(handle, 1024.0, 768.0, Some(measure)));
            if !last_frame["javascript_statistics"].is_null() {
                last_available_statistics = last_frame["javascript_statistics"].clone();
            }
            if !last_frame["scene"].is_null() {
                last_scene = last_frame["scene"].clone();
            }
            resources = last_frame["resources"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let (score, categories) = page_evidence(&last_scene);
            if last_frame["runtime_state"] == "error"
                || !dependencies_succeeded
                || (last_frame["runtime_state"] == "waiting"
                    && resources.is_empty()
                    && score
                    && categories.len() == CATEGORIES.len())
            {
                break;
            }
            if last_frame["runtime_state"] != "runnable" {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        mantle_destroy(handle);
    }
    let (score, categories) = page_evidence(&last_scene);
    let completed = dependencies_succeeded
        && last_frame["runtime_state"] == "waiting"
        && last_frame["resources"].as_array().is_none_or(Vec::is_empty)
        && score
        && categories.len() == CATEGORIES.len();
    let report = json!({"live":live,"completed":completed,"completion_scope":"Score and all eight category labels in the engine display list; JavaScript waiting, resources delivered. GPU and interactive UI require separate validation.","rendered_categories":categories,"dependencies_succeeded":dependencies_succeeded,"elapsed_ms":started.elapsed().as_millis(),"gpu_verified":false,"image_policy":"No binary decoder; image requests complete with error. Native PNG capability requires separate native testing.","resources":all_resources,"last_frame":last_frame,"last_available_javascript_statistics":last_available_statistics,"scene":last_scene});
    std::fs::write(
        output.join("report.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!(
        "{}",
        json!({"completed":completed,"state":report["last_frame"]["runtime_state"],"diagnostics":report["last_frame"]["diagnostics"],"elapsed_ms":report["elapsed_ms"],"report":output.join("report.json")})
    );
    if !completed {
        std::process::exit(1);
    }
}
