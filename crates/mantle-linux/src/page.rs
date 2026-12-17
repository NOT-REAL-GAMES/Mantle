//! One browsing context: drives mantle-native (document, Rustscript VM and
//! JavaScript-on-Rustscript realm) through its trusted embedding ABI, using
//! the same resource ordering, budgets and failure reporting as the Apple
//! hosts. Fetches are handed out as data (FetchJob) so a host can run them
//! inline (headless) or on a worker thread (window shell).
use crate::net::{FetchJob, Fetched};
use crate::policy::{self, Allow, History};
use crate::scene::{DecodedHtml, FrameResult, OpenResult, PaintItem, Rect, Resource, Scene};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use url::Url;

/// Decoded, premultiplied RGBA8 image.
#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Rc<Vec<u8>>,
}

struct Engine(*mut c_void);
impl Engine {
    fn new() -> Self {
        Self(mantle_native::mantle_create())
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: the handle came from mantle_create and is destroyed once.
        unsafe { mantle_native::mantle_destroy(self.0) }
    }
}

fn c_text(value: &str) -> CString {
    CString::new(value.replace('\0', "\u{fffd}")).expect("NUL bytes replaced")
}

/// Take ownership of a JSON string returned by mantle-native.
fn take_json<T: serde::de::DeserializeOwned + Default>(pointer: *mut c_char) -> (T, String) {
    if pointer.is_null() {
        return (T::default(), String::new());
    }
    // SAFETY: mantle-native returns a NUL-terminated string we must free once.
    let text = unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned();
    unsafe { mantle_native::mantle_string_free(pointer) };
    (serde_json::from_str(&text).unwrap_or_default(), text)
}

/// Decode HTML bytes with the shared Rust decoder (BOM, transport charset,
/// meta prescan; UTF-8 for fixtures and windows-1252 for the web).
pub fn decode_html(bytes: &[u8], charset: Option<&str>, fixture: bool) -> Result<String, String> {
    let transport = c_text(charset.unwrap_or(""));
    let fallback = c_text(if fixture { "utf-8" } else { "windows-1252" });
    // SAFETY: bytes is readable for its length; labels are valid C strings.
    let pointer = unsafe {
        mantle_native::mantle_decode_html(
            bytes.as_ptr(),
            bytes.len(),
            transport.as_ptr(),
            fallback.as_ptr(),
        )
    };
    let (decoded, _): (DecodedHtml, _) = take_json(pointer);
    decoded.source.ok_or_else(|| {
        decoded
            .error
            .unwrap_or_else(|| "Document text decoding failed".into())
    })
}

/// Decode a PNG into premultiplied RGBA8 within the per-image pixel budget.
pub fn decode_png(bytes: &[u8]) -> Result<Image, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("PNG: {e}"))?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > policy::MAX_IMAGE_PIXELS
    {
        return Err("Image rejected: PNG required, 4M pixels per image".into());
    }
    let size = reader
        .output_buffer_size()
        .ok_or("PNG output size overflow")?;
    let mut buffer = vec![0; size];
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|e| format!("PNG: {e}"))?;
    let data = &buffer[..frame.buffer_size()];
    let pixels = width as usize * height as usize;
    let mut rgba = Vec::with_capacity(pixels * 4);
    let channels = match frame.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err("PNG palette was not expanded".into()),
    };
    for pixel in data.chunks_exact(channels).take(pixels) {
        let (r, g, b, a) = match *pixel {
            [v] => (v, v, v, 255),
            [v, a] => (v, v, v, a),
            [r, g, b] => (r, g, b, 255),
            [r, g, b, a] => (r, g, b, a),
            _ => unreachable!("chunks_exact yields channel-sized pixels"),
        };
        let premultiply = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        rgba.extend_from_slice(&[premultiply(r), premultiply(g), premultiply(b), a]);
    }
    if rgba.len() != pixels * 4 {
        return Err("PNG data truncated".into());
    }
    Ok(Image {
        width,
        height,
        rgba: Rc::new(rgba),
    })
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// Bounded explicit base64 PNG data URLs only.
pub fn data_png(source: &str) -> Option<Vec<u8>> {
    const PREFIX: &str = "data:image/png;base64,";
    if source.len() > policy::MAX_RESOURCE_BYTES * 4 / 3 + 128
        || !source.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX)
    {
        return None;
    }
    base64(&source[PREFIX.len()..]).filter(|data| data.len() <= policy::MAX_RESOURCE_BYTES)
}

enum Pending {
    Document,
    Resource(Resource),
}

pub struct Page {
    engine: Engine,
    fixtures: PathBuf,
    generation: u64,
    engine_generation: u64,
    document_url: Option<Url>,
    address: String,
    history: History,
    queue: VecDeque<Resource>,
    pending: Option<Pending>,
    job: Option<FetchJob>,
    loading: bool,
    document_ready: bool,
    total_bytes: usize,
    runtime_state: String,
    native_work_active: bool,
    next_wake_ms: Option<f64>,
    runtime_diagnostics: Vec<String>,
    status: Option<String>,
    scene: Option<Scene>,
    scene_serial: u64,
    images: HashMap<String, Image>,
    image_pixels: u64,
    viewport: (f32, f32),
    screen: (f64, f64, f64),
    resource_log: Vec<String>,
    javascript_statistics: serde_json::Value,
}

impl Page {
    pub fn new(fixtures: impl Into<PathBuf>) -> Self {
        Self {
            engine: Engine::new(),
            fixtures: fixtures.into(),
            generation: 0,
            engine_generation: 0,
            document_url: None,
            address: String::new(),
            history: History::default(),
            queue: VecDeque::new(),
            pending: None,
            job: None,
            loading: false,
            document_ready: false,
            total_bytes: 0,
            runtime_state: "finished".into(),
            native_work_active: false,
            next_wake_ms: None,
            runtime_diagnostics: Vec::new(),
            status: None,
            scene: None,
            scene_serial: 0,
            images: HashMap::new(),
            image_pixels: 0,
            viewport: (1024.0, 768.0),
            screen: (1920.0, 1080.0, 1.0),
            resource_log: Vec::new(),
            javascript_statistics: serde_json::Value::Null,
        }
    }

    /// Increments on every navigation (including link activation).
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn fixtures(&self) -> &Path {
        &self.fixtures
    }
    pub fn address(&self) -> &str {
        &self.address
    }
    pub fn history(&self) -> &History {
        &self.history
    }
    pub fn scene(&self) -> Option<&Scene> {
        self.scene.as_ref()
    }
    /// Increments whenever a new scene is installed.
    pub fn scene_serial(&self) -> u64 {
        self.scene_serial
    }
    pub fn images(&self) -> &HashMap<String, Image> {
        &self.images
    }
    pub fn runtime_state(&self) -> &str {
        &self.runtime_state
    }
    pub fn native_work_active(&self) -> bool {
        self.native_work_active
    }
    pub fn next_wake_ms(&self) -> Option<f64> {
        self.next_wake_ms
    }
    pub fn runtime_diagnostics(&self) -> &[String] {
        &self.runtime_diagnostics
    }
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }
    pub fn is_loading(&self) -> bool {
        self.loading || self.pending.is_some() || self.job.is_some()
    }
    pub fn resource_log(&self) -> &[String] {
        &self.resource_log
    }
    pub fn javascript_statistics(&self) -> &serde_json::Value {
        &self.javascript_statistics
    }
    /// Layout viewport in CSS pixels.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width.max(1.0), height.max(1.0));
    }
    pub fn viewport(&self) -> (f32, f32) {
        self.viewport
    }
    /// Screen size in CSS pixels and device scale for script-visible metrics.
    pub fn set_screen(&mut self, width: f64, height: f64, scale: f64) {
        self.screen = (width, height, scale);
    }

    /// Start a navigation. Invalid addresses show the error page.
    pub fn navigate(&mut self, value: &str, record_history: bool) {
        self.generation += 1;
        // SAFETY: live handle owned by this page on this thread.
        unsafe { mantle_native::mantle_cancel(self.engine.0) };
        self.queue.clear();
        self.pending = None;
        self.job = None;
        self.scene = None;
        self.scene_serial += 1;
        self.images.clear();
        self.image_pixels = 0;
        self.document_ready = false;
        self.total_bytes = 0;
        self.loading = true;
        self.runtime_state = "loading".into();
        self.runtime_diagnostics.clear();
        self.status = None;
        self.next_wake_ms = None;
        self.resource_log.clear();
        self.address = value.to_string();
        let url = Url::parse(value).ok().filter(policy::valid_url);
        let Some(url) = url else {
            self.show_error("Only HTTPS and bundled mantle://fixture/ pages are supported");
            return;
        };
        self.document_url = Some(url.clone());
        if record_history {
            self.history.push(value);
        }
        self.pending = Some(Pending::Document);
        self.job = Some(FetchJob {
            token: self.generation,
            url,
            limit: policy::MAX_DOCUMENT_BYTES,
            allow: Allow::Navigation,
            require_javascript_mime: false,
        });
    }

    pub fn back(&mut self) -> bool {
        match self.history.back() {
            Some(address) => {
                self.navigate(&address, false);
                true
            }
            None => false,
        }
    }
    pub fn forward(&mut self) -> bool {
        match self.history.forward() {
            Some(address) => {
                self.navigate(&address, false);
                true
            }
            None => false,
        }
    }
    pub fn reload(&mut self) {
        let address = self
            .document_url
            .as_ref()
            .map(Url::to_string)
            .unwrap_or_else(|| self.address.clone());
        if !address.is_empty() {
            self.navigate(&address, false);
        }
    }

    /// The next fetch the host must perform, if any. One fetch runs at a time.
    pub fn take_job(&mut self) -> Option<FetchJob> {
        self.job.take()
    }
    pub fn has_job(&self) -> bool {
        self.job.is_some()
    }

    /// Deliver a fetch result. Results from older navigations are ignored.
    pub fn complete(&mut self, token: u64, result: Result<Fetched, String>) {
        if token != self.generation {
            return;
        }
        match self.pending.take() {
            Some(Pending::Document) => self.document_loaded(result),
            Some(Pending::Resource(resource)) => {
                self.resource_loaded(resource, result);
                self.load_next();
            }
            None => {}
        }
    }

    fn consume(&mut self, count: usize) -> bool {
        if count > policy::MAX_NAVIGATION_BYTES - self.total_bytes {
            self.total_bytes = policy::MAX_NAVIGATION_BYTES;
            false
        } else {
            self.total_bytes += count;
            true
        }
    }

    fn open(&mut self, url: &str, html: &str) -> OpenResult {
        let (url, html) = (c_text(url), c_text(html));
        // SAFETY: live handle and call-scoped C strings.
        let pointer =
            unsafe { mantle_native::mantle_open(self.engine.0, url.as_ptr(), html.as_ptr()) };
        let (opened, _): (OpenResult, _) = take_json(pointer);
        if let Some(generation) = opened.generation {
            self.engine_generation = generation;
        }
        opened
    }

    fn document_loaded(&mut self, result: Result<Fetched, String>) {
        let fetched = match result {
            Ok(fetched) => fetched,
            Err(error) => return self.show_error(&error),
        };
        if !self.consume(fetched.bytes.len()) {
            return self.show_error("Navigation resource budget exceeded");
        }
        let fixture = fetched.url.scheme() == "mantle";
        let charset = policy::charset(fetched.content_type.as_deref());
        let html = match decode_html(&fetched.bytes, charset.as_deref(), fixture) {
            Ok(html) => html,
            Err(error) => return self.show_error(&error),
        };
        self.document_url = Some(fetched.url.clone());
        self.address = fetched.url.to_string();
        let opened = self.open(fetched.url.as_str(), &html);
        if let Some(error) = opened.error {
            return self.show_error(&error);
        }
        self.document_ready = true;
        let mut resources = opened.resources.unwrap_or_default();
        if resources.len() > policy::MAX_RESOURCES {
            self.report("Resource count limit exceeded; loading first 256 resources");
            resources.truncate(policy::MAX_RESOURCES);
        }
        resources.sort_by_key(Resource::rank);
        self.queue = resources.into();
        self.load_next();
    }

    fn script_failure(&mut self, resource: &Resource, message: &str) {
        if resource.is_javascript() {
            let message = c_text(message);
            // SAFETY: live handle; message is valid for the call.
            unsafe {
                mantle_native::mantle_script_response(
                    self.engine.0,
                    self.engine_generation,
                    resource.node,
                    std::ptr::null(),
                    message.as_ptr(),
                );
            }
        }
    }

    fn image_completed(&mut self, resource: &Resource, error: Option<&str>) {
        let (width, height) = self
            .images
            .get(&resource.url)
            .map_or((0, 0), |image| (image.width, image.height));
        let error = error.map(|e| c_text(&e.chars().take(1024).collect::<String>()));
        // SAFETY: live handle; error is null or valid for the call.
        unsafe {
            mantle_native::mantle_image_response(
                self.engine.0,
                self.engine_generation,
                resource.node,
                resource.request.unwrap_or(0),
                width,
                height,
                error.as_ref().map_or(std::ptr::null(), |e| e.as_ptr()),
            );
        }
    }

    fn install_image(&mut self, url: &str, data: &[u8]) -> Result<(), String> {
        let image = decode_png(data)?;
        let pixels = u64::from(image.width) * u64::from(image.height);
        if pixels > policy::MAX_DOCUMENT_IMAGE_PIXELS - self.image_pixels {
            return Err("Image rejected: 8M decoded pixels per document".into());
        }
        self.image_pixels += pixels;
        self.images.insert(url.to_string(), image);
        Ok(())
    }

    fn fail_resource(&mut self, resource: &Resource, message: &str) {
        self.script_failure(resource, message);
        if resource.kind == "image" {
            self.image_completed(resource, Some(message));
        }
        self.resource_log
            .push(format!("{} {}: {message}", resource.kind, resource.url));
        self.report(message);
    }

    fn load_next(&mut self) {
        loop {
            if self.runtime_state == "error" {
                self.queue.retain(|r| !r.realm_owned());
            }
            if self.total_bytes >= policy::MAX_NAVIGATION_BYTES {
                for resource in std::mem::take(&mut self.queue) {
                    self.fail_resource(&resource, "Navigation resource budget exhausted");
                }
                self.loading = false;
                return;
            }
            let Some(resource) = self.queue.pop_front() else {
                self.loading = false;
                return;
            };
            if resource.kind == "image" && self.images.contains_key(&resource.url) {
                self.image_completed(&resource, None);
                continue;
            }
            if resource.kind == "image" && resource.url.to_ascii_lowercase().starts_with("data:") {
                let installed = data_png(&resource.url)
                    .ok_or_else(|| {
                        "Unsupported or invalid data image; bounded PNG required".to_string()
                    })
                    .and_then(|data| {
                        if self.consume(data.len()) {
                            self.install_image(&resource.url, &data)
                        } else {
                            Err("Navigation resource budget exceeded".into())
                        }
                    });
                match installed {
                    Ok(()) => self.image_completed(&resource, None),
                    Err(error) => self.image_completed(&resource, Some(&error)),
                }
                continue;
            }
            let target = Url::parse(&resource.url).ok();
            let allowed = match (&target, &self.document_url) {
                (Some(url), Some(document)) => {
                    policy::subresource_allowed(url, document, &resource.kind)
                }
                _ => false,
            };
            let (Some(url), true) = (target, allowed) else {
                let message = format!("Blocked cross-origin resource: {}", resource.url);
                self.fail_resource(&resource, &message);
                continue;
            };
            let limit = if resource.kind == "image" {
                policy::MAX_RESOURCE_BYTES
            } else {
                policy::MAX_CODE_BYTES
            };
            let document = self.document_url.clone().expect("checked above");
            self.job = Some(FetchJob {
                token: self.generation,
                url,
                limit: limit.min(policy::MAX_NAVIGATION_BYTES - self.total_bytes),
                allow: Allow::Subresource {
                    document,
                    kind: resource.kind.clone(),
                },
                require_javascript_mime: resource.kind == "javascript-module",
            });
            self.pending = Some(Pending::Resource(resource));
            return;
        }
    }

    fn resource_loaded(&mut self, resource: Resource, result: Result<Fetched, String>) {
        if self.runtime_state == "error" && resource.realm_owned() {
            return;
        }
        let fetched = match result {
            Ok(fetched) => fetched,
            Err(error) => {
                let message = format!("{}: {error}", resource.kind);
                return self.fail_resource(&resource, &message);
            }
        };
        if !self.consume(fetched.bytes.len()) {
            return self.fail_resource(&resource, "Navigation resource budget exceeded");
        }
        self.resource_log.push(format!(
            "{} {} ({} bytes)",
            resource.kind,
            fetched.url,
            fetched.bytes.len()
        ));
        if resource.kind == "image" {
            match self.install_image(&resource.url, &fetched.bytes) {
                Ok(()) => self.image_completed(&resource, None),
                Err(error) => {
                    self.image_completed(&resource, Some(&error));
                    self.report(&error);
                }
            }
            return;
        }
        let source = String::from_utf8(fetched.bytes)
            .ok()
            .filter(|text| !text.contains('\0'));
        let Some(source) = source else {
            let message = format!(
                "Resource must be UTF-8 and contain no NUL characters: {}",
                resource.url
            );
            return self.fail_resource(&resource, &message);
        };
        let text = c_text(&source);
        let url = c_text(&resource.url);
        // SAFETY: live handle and call-scoped C strings.
        unsafe {
            match resource.kind.as_str() {
                "stylesheet" => {
                    if mantle_native::mantle_add_style_for(
                        self.engine.0,
                        url.as_ptr(),
                        text.as_ptr(),
                    ) != 1
                    {
                        self.resource_log
                            .push(format!("stylesheet {}: admission failed", resource.url));
                    }
                }
                "rustscript" => {
                    mantle_native::mantle_set_script(self.engine.0, text.as_ptr());
                }
                "javascript" | "javascript-module" => {
                    mantle_native::mantle_script_response(
                        self.engine.0,
                        self.engine_generation,
                        resource.node,
                        text.as_ptr(),
                        std::ptr::null(),
                    );
                }
                other => {
                    let message = format!("Unsupported resource kind: {other}");
                    self.report(&message);
                }
            }
        }
    }

    fn show_error(&mut self, message: &str) {
        self.loading = false;
        self.pending = None;
        self.job = None;
        let escaped = message
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let html = format!(
            "<html><head><title>Unable to load page</title></head><body><h1>Unable to load page</h1><p>{escaped}</p></body></html>"
        );
        self.open("mantle://fixture/error/", &html);
        self.document_ready = true;
        self.report(message);
    }

    fn report(&mut self, message: &str) {
        let text = c_text(message);
        // SAFETY: live handle; message valid for the call.
        unsafe { mantle_native::mantle_error(self.engine.0, text.as_ptr()) };
        self.status = Some(message.to_string());
    }

    /// Advance the document: run due script work, lay out with Linux text
    /// metrics and install a new scene when one is produced.
    pub fn frame(&mut self) -> Option<FrameResult> {
        if !self.document_ready {
            return None;
        }
        let (width, height, scale) = self.screen;
        // SAFETY: live handle; plain values.
        unsafe { mantle_native::mantle_environment(self.engine.0, width, height, scale) };
        // SAFETY: live handle; the callback only reads call-scoped pointers.
        let pointer = unsafe {
            mantle_native::mantle_frame_styled(
                self.engine.0,
                self.viewport.0,
                self.viewport.1,
                Some(crate::text::measure_styled),
            )
        };
        let (mut frame, _): (FrameResult, _) = take_json(pointer);
        self.runtime_state = frame.runtime_state.clone();
        self.native_work_active = frame.native_work_active;
        self.next_wake_ms = frame.next_wake_ms;
        self.runtime_diagnostics = frame.diagnostics.clone();
        if !frame.javascript_statistics.is_null() {
            self.javascript_statistics = frame.javascript_statistics.clone();
        }
        if self.runtime_state == "error" {
            self.queue.retain(|r| !r.realm_owned());
        }
        if let Some(resources) = frame.resources.take().filter(|r| !r.is_empty()) {
            self.queue.extend(resources);
            if !self.loading && self.pending.is_none() {
                self.loading = true;
                self.load_next();
            }
        }
        if let Some(scene) = frame.scene.take() {
            self.scene = Some(scene);
            self.scene_serial += 1;
        }
        Some(frame)
    }

    /// Begin one spatial paint batch: hands the page viewport (document
    /// coordinates, including the scroll origin) and the quantised effect
    /// clock to the core. Ok(false) means a layout is pending for this
    /// viewport; keep the last image and pump the page first. No page VM or
    /// layout work runs here.
    pub fn spatial_begin(&self, viewport: Rect, seconds: f64) -> Result<bool, String> {
        let rect = mantle_native::MantleGpuRect {
            x: viewport.x,
            y: viewport.y,
            width: viewport.width,
            height: viewport.height,
        };
        // SAFETY: live handle on its owner thread; plain values.
        let pointer = unsafe { mantle_native::mantle_spatial_begin(self.engine.0, rect, seconds) };
        let (value, _): (serde_json::Value, _) = take_json(pointer);
        if value["pending_layout"] == true {
            return Ok(false);
        }
        if value["ok"] == true {
            return Ok(true);
        }
        Err(value["error"]
            .as_str()
            .unwrap_or("Relative geometry could not begin a paint frame")
            .to_string())
    }

    /// Evaluate a node's spatial font-weight effect at document-space
    /// reference cluster positions (at most 4096 per call).
    pub fn spatial_weights(&self, node: u64, points: &[[f32; 2]]) -> Result<Vec<f32>, String> {
        let samples: Vec<mantle_native::MantlePoint> = points
            .iter()
            .map(|p| mantle_native::MantlePoint { x: p[0], y: p[1] })
            .collect();
        // SAFETY: live handle; samples outlive the call.
        let pointer = unsafe {
            mantle_native::mantle_spatial_weights(
                self.engine.0,
                node,
                samples.as_ptr(),
                samples.len(),
            )
        };
        let (value, _): (serde_json::Value, _) = take_json(pointer);
        match value["weights"].as_array() {
            Some(weights) if weights.len() == points.len() => Ok(weights
                .iter()
                .map(|w| w.as_f64().unwrap_or(f64::NAN) as f32)
                .collect()),
            _ => Err(value["error"]
                .as_str()
                .unwrap_or("Spatial font-weight evaluation failed")
                .to_string()),
        }
    }

    /// Effect sampling statistics for the current document.
    pub fn spatial_statistics(&self) -> serde_json::Value {
        // SAFETY: live handle.
        let pointer = unsafe { mantle_native::mantle_spatial_statistics(self.engine.0) };
        take_json::<serde_json::Value>(pointer).0
    }

    /// Dispatch a trusted user event to a node (click, input, change, keydown).
    pub fn event(&mut self, node: u64, kind: &str, value: &str, key: &str) -> bool {
        let (kind, value, key) = (c_text(kind), c_text(value), c_text(key));
        // SAFETY: live handle and call-scoped C strings.
        unsafe {
            mantle_native::mantle_event(
                self.engine.0,
                node,
                kind.as_ptr(),
                value.as_ptr(),
                key.as_ptr(),
            ) == 1
        }
    }

    /// Activate an item as a pointer click would: dispatch click, then follow links.
    pub fn activate(&mut self, item: &PaintItem) -> bool {
        if item.disabled {
            return false;
        }
        let accepted = self.event(item.id, "click", "", "");
        if item.kind == "link" && !item.href.is_empty() {
            let target = self
                .document_url
                .as_ref()
                .and_then(|base| base.join(&item.href).ok())
                .map(|url| url.to_string())
                .unwrap_or_else(|| item.href.clone());
            self.navigate(&target, true);
        }
        accepted
    }

    /// Replace an input's value as typing would (input, then change).
    pub fn set_input(&mut self, node: u64, value: &str) -> bool {
        let accepted = self.event(node, "input", value, "");
        self.event(node, "change", value, "") && accepted
    }
}
