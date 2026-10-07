//! Trusted embedding resource roots. Platform shells locate directories; Rust
//! resolves registered assets, verifies packages and owns diagnostic file I/O.
//! No page script receives these paths or an ambient filesystem capability.
use super::*;
use std::path::{Component, Path, PathBuf};

pub(super) struct NativeResources {
    bundle: PathBuf,
    reports: PathBuf,
    environment: String,
}

impl NativeResources {
    fn new(bundle: &str, reports: &str, environment: &str) -> Result<Self, String> {
        for path in [bundle, reports] {
            if path.is_empty() || path.len() > 4096 || !Path::new(path).is_absolute() {
                return Err("native resource roots must be bounded absolute paths".into());
            }
        }
        if environment.len() > 1024
            || !serde_json::from_str::<Json>(environment)
                .map_err(|_| "invalid native environment metadata")?
                .is_object()
        {
            return Err("native environment must be a bounded JSON object".into());
        }
        let bundle = std::fs::canonicalize(bundle).map_err(|e| e.to_string())?;
        if !bundle.is_dir() {
            return Err("native bundle root is not a directory".into());
        }
        std::fs::create_dir_all(reports).map_err(|e| e.to_string())?;
        let reports = std::fs::canonicalize(reports).map_err(|e| e.to_string())?;
        Ok(Self {
            bundle,
            reports,
            environment: environment.into(),
        })
    }

    fn bundled_file(&self, relative: &str) -> Result<PathBuf, String> {
        let relative = Path::new(relative);
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err("invalid bundled resource path".into());
        }
        let path = self
            .bundle
            .join(relative)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !path.starts_with(&self.bundle) || !path.is_file() {
            return Err("bundled resource is not a file inside its registered root".into());
        }
        Ok(path)
    }

    pub(super) fn test262_session(&self, active: bool) -> test262::Session {
        let mut session = test262::Session::new();
        let configured = self
            .bundled_file("test262/test262.jsonl.gz")
            .and_then(|package| {
                let reports = self.reports.join("test262");
                session.configure(
                    package.to_str().ok_or("bundle path is not UTF-8")?,
                    reports.to_str().ok_or("report path is not UTF-8")?,
                    &self.environment,
                )
            });
        if let Err(error) = configured {
            session.configuration_error(error);
        }
        session.active(active);
        session
    }
}

/// Register embedding-owned roots before opening a document. These copied paths
/// persist across navigation; the core selects registered diagnostic resources.
/// # Safety
/// Handle is live/exclusive; strings are valid NUL-terminated UTF-8 for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_native_resources(
    handle: *mut c_void,
    bundle: *const c_char,
    reports: *const c_char,
    environment: *const c_char,
) -> *mut c_char {
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let browser = unsafe { browser(handle) }.ok_or("invalid browser handle")?;
        if browser.document.is_some() {
            return Err(
                "native resource roots must be configured before opening a document".into(),
            );
        }
        let resources = NativeResources::new(
            unsafe { input(bundle)? },
            unsafe { input(reports)? },
            unsafe { input(environment)? },
        )?;
        browser.native_resources = Some(resources);
        Ok(())
    }))
    .unwrap_or_else(|_| Err("native resource registration failed".into()));
    string(match outcome {
        Ok(()) => json!({"ok":true}),
        Err(error) => json!({"error":error}),
    })
}

/// Pause/resume document-owned native background work, including diagnostics.
/// # Safety
/// Handle is live/exclusive on its creating thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_native_active(handle: *mut c_void, active: i32) {
    if let Some(browser) = unsafe { browser(handle) } {
        browser.native_active = active != 0;
        if let Some(session) = &browser.test262 {
            session.active(browser.native_active);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_are_portable_and_fixture_registration_is_core_owned() {
        let root = std::env::temp_dir().join(format!("mantle-roots-{}", std::process::id()));
        let bundle = root.join("bundle");
        std::fs::create_dir_all(bundle.join("test262")).unwrap();
        std::fs::write(
            bundle.join("test262/test262.jsonl.gz"),
            b"not a verified package",
        )
        .unwrap();
        let roots = NativeResources::new(
            bundle.to_str().unwrap(),
            root.join("reports").to_str().unwrap(),
            "{\"platform\":\"portable-test\"}",
        )
        .unwrap();
        assert!(roots.bundled_file("test262/test262.jsonl.gz").is_ok());
        for path in ["", "/etc/passwd", "../outside", "test262/../test262.jsonl"] {
            assert!(roots.bundled_file(path).is_err());
        }
        let mut browser = Browser::new();
        browser.native_resources = Some(roots);
        browser.native_active = false;
        browser.open(test262::FIXTURE, "<p>Diagnostic</p>").unwrap();
        let snapshot = browser.test262.as_ref().unwrap().snapshot();
        assert_eq!(snapshot["state"], "ready");
        assert_eq!(snapshot["environment"]["platform"], "portable-test");
        browser
            .open("https://example.com/", "<p>Remote</p>")
            .unwrap();
        assert!(browser.test262.is_none());
        assert!(browser.native_resources.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_roots_and_metadata_are_rejected_before_io() {
        let root = std::env::temp_dir();
        let root = root.to_str().unwrap();
        assert!(NativeResources::new("relative", root, "{}").is_err());
        assert!(NativeResources::new(root, "relative", "{}").is_err());
        for value in ["[]", "null", "bad json"] {
            assert!(NativeResources::new(root, root, value).is_err());
        }
        assert!(NativeResources::new(root, root, &" ".repeat(1025)).is_err());
    }

    #[test]
    fn missing_registered_package_is_an_explicit_blocker() {
        let root = std::env::temp_dir();
        let roots = NativeResources {
            bundle: root.join("mantle-missing-bundle"),
            reports: root,
            environment: "{}".into(),
        };
        let snapshot = roots.test262_session(true).snapshot();
        assert_eq!(snapshot["state"], "blocked");
        assert!(!snapshot["error"].as_str().unwrap().is_empty());
    }
}
