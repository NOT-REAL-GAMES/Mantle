//! Mantle for Linux: a Rust host for the shared Mantle core. Documents are
//! parsed, styled and laid out by mantle-engine, page programs run on the
//! Rustscript VM (JavaScript is lowered to Rustscript compatibility bytecode
//! by rustscript-js; no JavaScript engine is embedded), and frames are painted
//! by mantle-renderer through Vulkan. This crate supplies what the Swift
//! shells supply on Apple platforms: fetching, text metrics, painting, input
//! and the window.
pub mod animation;
pub mod clipboard;
pub mod editor;
pub mod headless;
pub mod net;
pub mod outline;
pub mod page;
pub mod paint;
pub mod policy;
pub mod scene;
pub mod text;
#[cfg(target_os = "linux")]
pub mod window;

/// The HTML single-line value sanitization also enforced by the document
/// (line breaks removed; email and URL values trimmed).
pub fn policy_input(value: &str, input_type: &str) -> String {
    let line: String = value.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    if matches!(input_type, "email" | "url") {
        line.trim_matches(|c: char| matches!(c, '\t' | '\u{c}' | ' '))
            .to_string()
    } else {
        line
    }
}

/// Locate the bundled fixture root (fixtures/browser in the repository).
pub fn default_fixtures() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("MANTLE_FIXTURES") {
        return dir.into();
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for candidate in [
            dir.join("fixtures"),
            dir.join("../share/mantle/fixtures"),
            dir.join("../../fixtures/browser"),
        ] {
            if candidate.join("counter/index.html").is_file() {
                return candidate;
            }
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/browser")
}
