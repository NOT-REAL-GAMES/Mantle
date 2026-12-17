//! Navigation and subresource security policy shared with the Apple hosts
//! (macos/MantleApp.swift and apple/Shared/DocumentBridge.swift).
use std::path::{Path, PathBuf};
use url::Url;

/// Largest top-level document accepted from the network or fixtures.
pub const MAX_DOCUMENT_BYTES: usize = 1_048_576;
/// Largest image resource.
pub const MAX_RESOURCE_BYTES: usize = 1_048_576;
/// Largest stylesheet, Rustscript or JavaScript resource.
pub const MAX_CODE_BYTES: usize = 262_144;
/// Byte budget for one navigation, including every subresource.
pub const MAX_NAVIGATION_BYTES: usize = 8_388_608;
/// Pixel admission limit for one image.
pub const MAX_IMAGE_PIXELS: u64 = 4_000_000;
/// Pixel admission limit for all images in one document.
pub const MAX_DOCUMENT_IMAGE_PIXELS: u64 = 8_000_000;
/// HTTPS redirects followed before a fetch is rejected.
pub const MAX_REDIRECTS: usize = 5;
/// Subresources admitted per document.
pub const MAX_RESOURCES: usize = 256;
/// Session history entries retained per window.
pub const MAX_HISTORY: usize = 128;

/// Only HTTPS documents and bundled fixtures may be navigated to.
pub fn valid_url(url: &Url) -> bool {
    (url.scheme().eq_ignore_ascii_case("https") && url.host_str().is_some_and(|h| !h.is_empty()))
        || (url.scheme() == "mantle" && url.host_str() == Some("fixture"))
}

/// Scheme, host and port (HTTPS default 443) must match.
pub fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme().eq_ignore_ascii_case(right.scheme())
        && left.host_str().map(str::to_ascii_lowercase)
            == right.host_str().map(str::to_ascii_lowercase)
        && left.port().unwrap_or(443) == right.port().unwrap_or(443)
}

/// Subresources are same-origin, except classic JavaScript, which may come
/// from any HTTPS origin (matching the Apple hosts).
pub fn subresource_allowed(url: &Url, document: &Url, kind: &str) -> bool {
    (same_origin(url, document) || (kind == "javascript" && url.scheme() == "https"))
        && valid_url(url)
}

/// What a fetch, and each of its redirect hops, is allowed to reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Allow {
    /// A top-level navigation: any valid URL.
    Navigation,
    /// A subresource of the given document.
    Subresource { document: Url, kind: String },
}
impl Allow {
    pub fn permits(&self, url: &Url) -> bool {
        match self {
            Self::Navigation => valid_url(url),
            Self::Subresource { document, kind } => subresource_allowed(url, document, kind),
        }
    }
}

/// Resolve one redirect hop. Only HTTPS destinations admitted by the policy
/// are followed, and never more than MAX_REDIRECTS.
pub fn redirect_target(
    current: &Url,
    location: &str,
    redirects_so_far: usize,
    allow: &Allow,
) -> Result<Url, String> {
    if redirects_so_far >= MAX_REDIRECTS {
        return Err("Blocked resource redirect (more than 5 redirects)".into());
    }
    let next = current
        .join(location.trim())
        .map_err(|_| "Blocked resource redirect (invalid location)".to_string())?;
    if next.scheme() != "https" || !allow.permits(&next) {
        return Err(format!("Blocked resource redirect to {next}"));
    }
    Ok(next)
}

/// Address-bar input: bare hosts become HTTPS addresses.
pub fn normalize_address(input: &str) -> String {
    let text = input.trim();
    if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    }
}

/// Map a mantle://fixture/ URL onto a file under root, rejecting traversal,
/// encoded separators and anything that resolves outside the root.
pub fn fixture_path(root: &Path, url: &Url) -> Result<PathBuf, String> {
    if url.scheme() != "mantle" || url.host_str() != Some("fixture") {
        return Err("Not a bundled fixture URL".into());
    }
    let encoded = url.path().to_ascii_lowercase();
    if encoded.contains("%2f") || encoded.contains("%5c") {
        return Err("Encoded path separator rejected".into());
    }
    let mut file = root.to_path_buf();
    for component in url.path().split('/').filter(|c| !c.is_empty()) {
        let decoded = percent_decode(component)?;
        if decoded == ".." || decoded == "." || decoded.contains('\\') || decoded.contains('\0') {
            return Err("Fixture path traversal rejected".into());
        }
        file.push(decoded);
    }
    if url.path().ends_with('/') {
        file.push("index.html");
    }
    let root = root
        .canonicalize()
        .map_err(|e| format!("Fixture root unavailable: {e}"))?;
    let resolved = file
        .canonicalize()
        .map_err(|_| format!("Fixture not found: {url}"))?;
    if !resolved.starts_with(&root) || resolved == root {
        return Err("Fixture path escapes the fixture root".into());
    }
    Ok(resolved)
}

fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text
                .get(index + 1..index + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or("Invalid percent escape in fixture path")?;
            out.push(hex);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Fixture path is not UTF-8".into())
}

/// Read a fixture with the same byte limit the network path enforces.
pub fn read_fixture(root: &Path, url: &Url, limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let path = fixture_path(root, url)?;
    let file = std::fs::File::open(&path).map_err(|e| format!("Fixture unreadable: {e}"))?;
    let mut data = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("Fixture unreadable: {e}"))?;
    if data.len() > limit {
        return Err("Fixture byte limit exceeded".into());
    }
    Ok(data)
}

/// Module scripts need a JavaScript MIME essence; parameters are allowed.
pub fn is_javascript_mime(content_type: Option<&str>) -> bool {
    let Some(content_type) = content_type else {
        return false;
    };
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        essence.as_str(),
        "application/ecmascript"
            | "application/javascript"
            | "application/x-ecmascript"
            | "application/x-javascript"
            | "text/ecmascript"
            | "text/javascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/jscript"
            | "text/livescript"
            | "text/x-ecmascript"
            | "text/x-javascript"
    )
}

/// The charset parameter of a Content-Type header, if any.
pub fn charset(content_type: Option<&str>) -> Option<String> {
    content_type?.split(';').skip(1).find_map(|parameter| {
        let (name, value) = parameter.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches('"').to_string())
    })
}

/// Back/forward list bounded to MAX_HISTORY entries.
#[derive(Clone, Debug, Default)]
pub struct History {
    entries: Vec<String>,
    index: Option<usize>,
}
impl History {
    pub fn push(&mut self, address: &str) {
        let keep = self.index.map_or(0, |i| i + 1);
        self.entries.truncate(keep);
        self.entries.push(address.to_string());
        if self.entries.len() > MAX_HISTORY {
            let excess = self.entries.len() - MAX_HISTORY;
            self.entries.drain(..excess);
        }
        self.index = Some(self.entries.len() - 1);
    }
    pub fn can_go_back(&self) -> bool {
        self.index.is_some_and(|i| i > 0)
    }
    pub fn can_go_forward(&self) -> bool {
        self.index.is_some_and(|i| i + 1 < self.entries.len())
    }
    pub fn back(&mut self) -> Option<String> {
        let index = self.index.filter(|i| *i > 0)? - 1;
        self.index = Some(index);
        Some(self.entries[index].clone())
    }
    pub fn forward(&mut self) -> Option<String> {
        let index = self.index? + 1;
        let entry = self.entries.get(index)?.clone();
        self.index = Some(index);
        Some(entry)
    }
    pub fn current(&self) -> Option<&str> {
        self.entries.get(self.index?).map(String::as_str)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }
    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/browser")
    }

    #[test]
    fn only_https_and_fixture_urls_are_valid() {
        assert!(valid_url(&url("https://example.com/")));
        assert!(valid_url(&url("mantle://fixture/counter/index.html")));
        assert!(!valid_url(&url("http://example.com/")));
        assert!(!valid_url(&url("file:///etc/passwd")));
        assert!(!valid_url(&url("mantle://other/counter/index.html")));
        assert!(!valid_url(&url("data:text/html,hi")));
    }

    #[test]
    fn same_origin_compares_scheme_host_and_port() {
        let page = url("https://Example.com/page");
        assert!(same_origin(&page, &url("https://example.com/style.css")));
        assert!(same_origin(&page, &url("https://example.com:443/a")));
        assert!(!same_origin(&page, &url("https://example.org/style.css")));
        assert!(!same_origin(&page, &url("https://example.com:8443/a")));
        assert!(!same_origin(&page, &url("http://example.com/a")));
    }

    #[test]
    fn subresources_are_same_origin_except_classic_javascript() {
        let page = url("https://example.com/");
        let other = url("https://cdn.example.net/app.js");
        assert!(!subresource_allowed(&other, &page, "stylesheet"));
        assert!(!subresource_allowed(&other, &page, "javascript-module"));
        assert!(!subresource_allowed(&other, &page, "image"));
        assert!(subresource_allowed(&other, &page, "javascript"));
        assert!(!subresource_allowed(
            &url("http://example.com/app.js"),
            &page,
            "javascript"
        ));
        let fixture = url("mantle://fixture/javascript/index.html");
        assert!(subresource_allowed(
            &url("mantle://fixture/counter/style.css"),
            &fixture,
            "stylesheet"
        ));
        assert!(!subresource_allowed(
            &url("https://example.com/x.css"),
            &fixture,
            "stylesheet"
        ));
    }

    #[test]
    fn redirects_are_bounded_https_and_policy_checked() {
        let allow = Allow::Subresource {
            document: url("https://example.com/"),
            kind: "stylesheet".into(),
        };
        let current = url("https://example.com/a.css");
        assert_eq!(
            redirect_target(&current, "/b.css", 0, &allow).unwrap(),
            url("https://example.com/b.css")
        );
        assert!(redirect_target(&current, "/b.css", 4, &allow).is_ok());
        assert!(redirect_target(&current, "/b.css", 5, &allow).is_err());
        assert!(redirect_target(&current, "https://evil.example/b.css", 0, &allow).is_err());
        assert!(redirect_target(&current, "http://example.com/b.css", 0, &allow).is_err());
        let nav = Allow::Navigation;
        assert!(redirect_target(&current, "https://other.example/", 0, &nav).is_ok());
        assert!(redirect_target(&current, "mantle://fixture/counter/", 0, &nav).is_err());
    }

    #[test]
    fn fixtures_resolve_and_reject_traversal() {
        let root = fixtures();
        let counter = fixture_path(&root, &url("mantle://fixture/counter/index.html")).unwrap();
        assert!(counter.ends_with("counter/index.html"));
        let index = fixture_path(&root, &url("mantle://fixture/counter/")).unwrap();
        assert_eq!(index, counter);
        assert!(fixture_path(&root, &url("mantle://fixture/../Cargo.toml")).is_err());
        assert!(fixture_path(&root, &url("mantle://fixture/counter/%2e%2e/%2e%2e/x")).is_err());
        assert!(fixture_path(&root, &url("mantle://fixture/counter%2findex.html")).is_err());
        assert!(fixture_path(&root, &url("mantle://fixture/counter%5Cindex.html")).is_err());
        assert!(fixture_path(&root, &url("mantle://fixture/missing/index.html")).is_err());
        assert!(fixture_path(&root, &url("https://example.com/")).is_err());
    }

    #[test]
    fn fixture_reads_enforce_byte_limit() {
        let root = fixtures();
        let page = url("mantle://fixture/counter/index.html");
        assert!(read_fixture(&root, &page, 8).is_err());
        let html = read_fixture(&root, &page, MAX_DOCUMENT_BYTES).unwrap();
        assert!(String::from_utf8(html).unwrap().contains("Small engine"));
    }

    #[test]
    fn address_normalization_and_mime_rules() {
        assert_eq!(normalize_address(" example.com "), "https://example.com");
        assert_eq!(
            normalize_address("mantle://fixture/calc/index.html"),
            "mantle://fixture/calc/index.html"
        );
        assert!(is_javascript_mime(Some("text/javascript; charset=utf-8")));
        assert!(is_javascript_mime(Some(" Application/JavaScript")));
        assert!(!is_javascript_mime(Some("text/plain")));
        assert!(!is_javascript_mime(None));
        assert_eq!(
            charset(Some("text/html; Charset=\"ISO-8859-1\"")).as_deref(),
            Some("ISO-8859-1")
        );
        assert_eq!(charset(Some("text/html")), None);
    }

    #[test]
    fn history_truncates_forward_entries_and_caps_length() {
        let mut history = History::default();
        assert!(!history.can_go_back());
        history.push("a");
        history.push("b");
        history.push("c");
        assert_eq!(history.back().as_deref(), Some("b"));
        assert!(history.can_go_forward());
        history.push("d");
        assert!(!history.can_go_forward());
        assert_eq!(history.back().as_deref(), Some("b"));
        assert_eq!(history.back().as_deref(), Some("a"));
        assert_eq!(history.back(), None);
        for index in 0..300 {
            history.push(&format!("page-{index}"));
        }
        assert_eq!(history.len(), MAX_HISTORY);
        assert_eq!(history.current(), Some("page-299"));
        let mut steps = 0;
        while history.back().is_some() {
            steps += 1;
        }
        assert_eq!(steps, MAX_HISTORY - 1);
        assert_eq!(history.current(), Some("page-172"));
    }
}
