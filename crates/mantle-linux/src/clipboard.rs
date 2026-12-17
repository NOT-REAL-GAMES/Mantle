//! Clipboard for the address bar without extra crates: the system tools
//! (wl-copy/wl-paste on Wayland, xclip or xsel on X11) when installed, with a
//! process-local clipboard as the fallback so copy and paste always work
//! inside Mantle. Tools are spawned only on explicit Ctrl+C/X/V.
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PASTE_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_PASTE: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Tool {
    copy: Vec<&'static str>,
    paste: Vec<&'static str>,
}

#[derive(Clone, Debug, Default)]
pub struct Clipboard {
    tool: Option<Tool>,
    local: String,
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| Path::new(&dir).join(program).is_file())
    })
}

impl Clipboard {
    /// Choose a system clipboard tool for the session (Wayland unless the
    /// window was forced onto X11), or none.
    pub fn detect(force_x11: bool) -> Self {
        let wayland = !force_x11 && std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();
        let tool = if wayland && on_path("wl-copy") && on_path("wl-paste") {
            Some(Tool {
                copy: vec!["wl-copy"],
                paste: vec!["wl-paste", "--no-newline"],
            })
        } else if x11 && on_path("xclip") {
            Some(Tool {
                copy: vec!["xclip", "-selection", "clipboard", "-in"],
                paste: vec!["xclip", "-selection", "clipboard", "-out"],
            })
        } else if x11 && on_path("xsel") {
            Some(Tool {
                copy: vec!["xsel", "--clipboard", "--input"],
                paste: vec!["xsel", "--clipboard", "--output"],
            })
        } else {
            None
        };
        Self {
            tool,
            local: String::new(),
        }
    }
    /// A clipboard that never leaves the process.
    pub fn local() -> Self {
        Self::default()
    }
    /// Name of the system tool in use, if any.
    pub fn backend(&self) -> &str {
        self.tool.as_ref().map_or("local", |t| t.copy[0])
    }

    pub fn set(&mut self, text: &str) {
        self.local = text.to_string();
        let Some(tool) = &self.tool else { return };
        let child = Command::new(tool.copy[0])
            .args(&tool.copy[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            // wl-copy/xclip keep serving the selection; reap without blocking.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    /// Clipboard text as a single line, or None when empty.
    pub fn get(&mut self) -> Option<String> {
        let text = self.system().unwrap_or_else(|| self.local.clone());
        let line: String = text.chars().filter(|c| *c != '\r' && *c != '\n').collect();
        (!line.is_empty()).then_some(line)
    }

    fn system(&self) -> Option<String> {
        let tool = self.tool.as_ref()?;
        let mut child = Command::new(tool.paste[0])
            .args(&tool.paste[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = (&mut stdout).take(MAX_PASTE as u64).read_to_end(&mut bytes);
            bytes
        });
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let bytes = reader.join().ok()?;
                    return status
                        .success()
                        .then(|| String::from_utf8_lossy(&bytes).into_owned());
                }
                Ok(None) if start.elapsed() < PASTE_TIMEOUT => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_clipboard_round_trips_single_lines() {
        let mut clipboard = Clipboard::local();
        assert_eq!(clipboard.backend(), "local");
        assert_eq!(clipboard.get(), None);
        clipboard.set("https://example.com/\npath");
        assert_eq!(clipboard.get().as_deref(), Some("https://example.com/path"));
    }
}
