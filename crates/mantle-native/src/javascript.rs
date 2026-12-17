//! Document-owned JavaScript bindings. Native references are opaque arena IDs;
//! no page value can address a pointer or another document's objects.
use super::*;
use rustscript_js::{SourceTrust, compile, compile_module};
use rustscript_vm::js::{
    JsException, JsHost, JsLimits, JsPropertyKey, JsRunResult, JsRuntime, JsSymbol, JsValue,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
enum NativeObject {
    Node(u64),
    Style(u64),
    InputValidity(u64),
    NodeList(Rc<[u64]>),
    ClassList(u64),
    Collection {
        root: u64,
        tag: String,
        elements_only: bool,
    },
    Navigator,
    Location,
    Console,
    Screen,
    Event(EventState),
    Rect([f64; 4]),
}
struct Timer {
    id: u64,
    due: Instant,
    repeat: Option<Duration>,
    callback: JsValue,
    args: Vec<JsValue>,
}
#[derive(Clone)]
struct Callback {
    function: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
    event: Option<EventCallback>,
}
#[derive(Clone)]
struct EventState {
    target: u64,
    current_target: Option<u64>,
    kind: String,
    key: String,
    phase: u8,
    stopped_at: Option<(u64, u8)>,
    immediate: bool,
    prevented: bool,
}
#[derive(Clone, Copy)]
struct EventCallback {
    event: u64,
    target: u64,
    phase: u8,
}
#[derive(Clone)]
struct Listener {
    function: JsValue,
    capture: bool,
}
#[derive(Clone)]
struct ImageState {
    request: u64,
    src: String,
    width: u32,
    height: u32,
    complete: bool,
    event: Option<&'static str>,
}
const HOST_BYTES: usize = 8 * 1024 * 1024;
const HOST_RECONCILE_BYTES: usize = 64 * 1024;
fn value_bytes(value: &JsValue) -> usize {
    std::mem::size_of::<JsValue>()
        + match value {
            JsValue::String(s) => s.len() * 2,
            JsValue::Symbol(s) => s.owned_bytes(),
            JsValue::HostFunction(s) => s.len(),
            _ => 0,
        }
}
fn property_key(key: &[u16]) -> Result<String, JsException> {
    if key.len() > 4096 {
        return Err(JsException::resource(
            "native property name exceeds 4096 UTF-16 units",
        ));
    }
    String::from_utf16(key).map_err(|_| {
        JsException::type_error("native property names containing lone surrogates are unsupported")
    })
}

pub(super) struct Javascript {
    pub runtime: JsRuntime,
    host: WebHost,
    scripts: Vec<mantle_engine::ScriptResource>,
    sources: BTreeMap<u64, Result<String, String>>,
    cursor: usize,
    parser_scripts: usize,
    parser_finished: bool,
    loaded: bool,
    completed: bool,
    failed: bool,
    outgoing: Vec<mantle_engine::Resource>,
    executing: Option<(u64, Option<String>, bool)>,
    evaluated_modules: BTreeSet<String>,
}
struct WebHost {
    document: Rc<RefCell<Document>>,
    dirty: Rc<Cell<bool>>,
    viewport: Rc<Cell<[f32; 4]>>,
    objects: BTreeMap<u64, NativeObject>,
    node_objects: BTreeMap<u64, u64>,
    style_objects: BTreeMap<u64, u64>,
    validity_objects: BTreeMap<u64, u64>,
    properties: BTreeMap<(u64, String), JsValue>,
    symbol_properties: Vec<(u64, JsSymbol, JsValue)>,
    listeners: BTreeMap<(u64, String), Vec<Listener>>,
    timers: Vec<Timer>,
    callbacks: VecDeque<Callback>,
    next_object: u64,
    next_timer: u64,
    trust: SourceTrust,
    diagnostics: Vec<String>,
    pending_events: VecDeque<(u64, String, String)>,
    requests: Vec<mantle_engine::Resource>,
    requested: BTreeSet<u64>,
    active_event: Option<u64>,
    ready_state: &'static str,
    screen: [f64; 3],
    external_bytes: usize,
    window: JsValue,
    images: BTreeMap<u64, ImageState>,
    next_image_request: u64,
    work_units: Cell<u64>,
    external_active_time: Duration,
    // Successful reservations conservatively cover every growth mutation. Drops
    // need not walk the arena: reconcile after a bounded allocation quantum or
    // at the quota boundary, recovering space before rejecting an allocation.
    quota_upper: Cell<Option<usize>>,
    quota_since_reconcile: Cell<usize>,
    quota_reconciliations: Cell<u64>,
}
fn error(message: impl Into<String>) -> JsException {
    let message = message.into();
    if mantle_engine::classify_error(&message) == mantle_engine::EngineErrorKind::Resource {
        JsException::resource(message)
    } else {
        JsException::new("Error", message)
    }
}
fn text(value: &JsValue) -> Result<String, JsException> {
    match value {
        JsValue::String(v) => String::from_utf16(v).map_err(|_| {
            JsException::type_error("native DOM strings containing lone surrogates are unsupported")
        }),
        JsValue::Undefined => Ok("undefined".into()),
        JsValue::Null => Ok("null".into()),
        JsValue::Boolean(v) => Ok(v.to_string()),
        JsValue::Number(v) => Ok(if *v == 0.0 {
            "0".into()
        } else if *v == f64::INFINITY {
            "Infinity".into()
        } else if *v == f64::NEG_INFINITY {
            "-Infinity".into()
        } else {
            v.to_string()
        }),
        _ => Err(JsException::type_error(
            "DOM argument requires primitive conversion",
        )),
    }
}
fn bounded_text(value: &JsValue, limit: usize, message: &str) -> Result<String, JsException> {
    // Every valid UTF-16 unit needs at least one UTF-8 byte; avoid cloning an
    // already oversized shared string just to discover the byte limit later.
    if let JsValue::String(units) = value
        && units.len() > limit
    {
        return Err(JsException::resource(message));
    }
    let text = text(value)?;
    if text.len() > limit {
        return Err(JsException::resource(message));
    }
    Ok(text)
}
fn arg(args: &[JsValue], n: usize) -> &JsValue {
    args.get(n).unwrap_or(&JsValue::Undefined)
}
impl Javascript {
    pub fn new(
        document: Rc<RefCell<Document>>,
        dirty: Rc<Cell<bool>>,
        viewport: Rc<Cell<[f32; 4]>>,
        trust: SourceTrust,
    ) -> Result<Self, String> {
        let mut scripts = document.borrow().web_scripts();
        if scripts.len() > 256 {
            return Err("document script resource limit exceeded".into());
        }
        for script in &scripts {
            if let Some(src) = document
                .borrow()
                .web_node(script.node)?
                .attributes
                .get("src")
                && (src.is_empty() || script.url.is_none())
            {
                return Err("Script src URL is empty or unsupported".into());
            }
        }
        let images = document
            .borrow()
            .resources()
            .into_iter()
            .filter(|r| r.kind == "image")
            .map(|r| {
                (
                    r.node,
                    ImageState {
                        request: 0,
                        src: r.url,
                        width: 0,
                        height: 0,
                        complete: false,
                        event: None,
                    },
                )
            })
            .collect();
        if scripts
            .iter()
            .any(|s| s.asynchronous || (!s.module && s.deferred))
        {
            return Err("Async scripts and deferred classic scripts are not implemented".into());
        }
        // Module scripts defer by default. Preserve relative order within both
        // the parser-blocking classic list and the deferred module list.
        scripts.sort_by_key(|s| s.module);
        let parser_scripts = scripts.iter().take_while(|s| !s.module).count();
        if let Some(first) = scripts.first().filter(|s| !s.module) {
            document.borrow_mut().begin_parser_script(first.node)?;
        }
        let root = document.borrow().web_root();
        let requested = scripts.iter().map(|s| s.node).collect();
        let mut host = WebHost {
            document,
            dirty,
            viewport,
            objects: BTreeMap::new(),
            node_objects: BTreeMap::new(),
            style_objects: BTreeMap::new(),
            validity_objects: BTreeMap::new(),
            properties: BTreeMap::new(),
            symbol_properties: Vec::new(),
            listeners: BTreeMap::new(),
            timers: vec![],
            callbacks: VecDeque::new(),
            next_object: 1,
            next_timer: 1,
            trust,
            diagnostics: vec![],
            pending_events: VecDeque::new(),
            requests: vec![],
            requested,
            active_event: None,
            ready_state: "loading",
            screen: [0.0, 0.0, 1.0],
            external_bytes: 0,
            window: JsValue::Undefined,
            images,
            next_image_request: 1,
            work_units: Cell::new(0),
            external_active_time: Duration::ZERO,
            quota_upper: Cell::new(None),
            quota_since_reconcile: Cell::new(0),
            quota_reconciliations: Cell::new(0),
        };
        let mut runtime = JsRuntime::new(JsLimits::default());
        let document_value = host.node_value(root).map_err(|e| e.to_string())?;
        runtime.define_global("document", document_value);
        for (name, object) in [
            ("navigator", NativeObject::Navigator),
            ("location", NativeObject::Location),
            ("console", NativeObject::Console),
            ("screen", NativeObject::Screen),
        ] {
            runtime.define_global(name, host.allocate(object).map_err(|e| e.to_string())?);
        }
        let window = runtime.get_global("globalThis");
        host.window = window.clone();
        runtime.define_global("window", window.clone());
        runtime.define_global("self", window);
        for name in [
            "setTimeout",
            "clearTimeout",
            "setInterval",
            "clearInterval",
            "addEventListener",
            "removeEventListener",
            "Image",
        ] {
            runtime.define_global(name, JsValue::HostFunction(name.into()));
        }
        Ok(Self {
            runtime,
            host,
            scripts,
            sources: BTreeMap::new(),
            cursor: 0,
            parser_scripts,
            parser_finished: false,
            loaded: false,
            completed: false,
            failed: false,
            outgoing: vec![],
            executing: None,
            evaluated_modules: BTreeSet::new(),
        })
    }
    pub fn statistics(&self) -> serde_json::Value {
        let stats = self.runtime.stats();
        let css = self.host.document.borrow().css_statistics();
        serde_json::json!({
            "instructions": stats.instructions,
            "charged_units": stats.charged_units,
            "argument_charged_units": stats.argument_charged_units,
            "string_charged_units": stats.string_charged_units,
            "regex_charged_units": stats.regex_charged_units,
            "host_charged_units": stats.host_charged_units,
            "jobs_completed": stats.jobs_completed,
            "max_job_charged_units": stats.max_job_charged_units,
            "max_job_active_micros": stats.max_job_active_micros,
            "yields": stats.yields,
            "active_micros": stats.active_micros,
            "external_active_micros": stats.external_active_micros,
            "uses_thread_cpu_time": u8::from(stats.uses_thread_cpu_time),
            "owned_heap_bytes": stats.owned_heap_bytes,
            "peak_heap_bytes": stats.peak_heap_bytes,
            "collections": stats.collections,
            "gc_active_micros": stats.gc_active_micros,
            "gc_mark_metadata_bytes": stats.gc_mark_metadata_bytes,
            "gc_entries_visited": stats.gc_entries_visited,
            "css_nodes": css.nodes,
            "css_rules": css.rules,
            "css_candidates": css.candidates,
            "css_matching_checks": css.matching_checks,
            "css_prefix_cache_hits": css.prefix_cache_hits,
            "css_matching_work_units": css.matching_work_units,
            "css_prefix_cache_entries": css.prefix_cache_entries,
            "dom_retained_bytes": self.host.document.borrow().retained_dom_bytes(),
            "native_retained_upper_bound_bytes": self.host.retained_upper_bound(),
            "native_quota_reconciliations": self.host.quota_reconciliations.get(),
            "native_objects": self.host.objects.len(),
            "timers": self.host.timers.len(),
            "callbacks": self.host.callbacks.len(),
            "source_bytes": self.source_bytes()
        })
    }
    fn sync_window_handlers(&mut self) -> Result<(), String> {
        for name in [
            "onload",
            "onerror",
            "onclick",
            "onkeydown",
            "onkeyup",
            "oninput",
            "onchange",
            "onresize",
            "onscroll",
            "onfocus",
            "onblur",
        ] {
            let callback = self.runtime.inspect_global_property(name);
            if matches!(callback, JsValue::Object(_) | JsValue::HostFunction(_)) {
                self.host
                    .set_property(0, name.into(), callback)
                    .map_err(|e| e.to_string())?;
            } else {
                self.host.properties.remove(&(0, name.into()));
            }
        }
        Ok(())
    }
    pub fn set_metrics(&mut self, metrics: [f64; 3]) {
        self.host.screen = metrics;
    }
    fn source_bytes(&self) -> usize {
        self.executing
            .as_ref()
            .and_then(|(_, url, _)| url.as_ref())
            .map_or(0, |url| 64 + url.len())
            + self
                .evaluated_modules
                .iter()
                .map(|url| 64 + url.len())
                .sum::<usize>()
            + self
                .scripts
                .iter()
                .map(|s| 96 + s.source.len() + s.url.as_ref().map_or(0, String::len))
                .sum::<usize>()
            + self
                .sources
                .values()
                .map(|s| {
                    64 + match s {
                        Ok(s) | Err(s) => s.len(),
                    }
                })
                .sum::<usize>()
            + self
                .outgoing
                .iter()
                .map(|r| 64 + r.url.len() + r.kind.len())
                .sum::<usize>()
    }
    pub fn validate_response_node(&self, node: u64) -> Result<(), String> {
        if !self.scripts[self.cursor..]
            .iter()
            .any(|s| s.node == node && s.url.is_some())
        {
            return Err("unknown or consumed document script resource".into());
        }
        if self.sources.contains_key(&node) {
            return Err("script resource was already delivered".into());
        }
        Ok(())
    }
    pub fn provide(&mut self, node: u64, source: Result<String, String>) -> Result<(), String> {
        self.validate_response_node(node)?;
        if source
            .as_ref()
            .is_ok_and(|source| source.len() > 256 * 1024)
        {
            return Err("JavaScript resource exceeds 256 KiB".into());
        }
        let source = source.map_err(|error| error.chars().take(1024).collect::<String>());
        self.host.set_external_bytes(self.source_bytes());
        self.host
            .reserve(
                64 + match &source {
                    Ok(s) | Err(s) => s.len(),
                },
            )
            .map_err(|e| e.to_string())?;
        self.sources.insert(node, source);
        self.host.set_external_bytes(self.source_bytes());
        Ok(())
    }
    pub fn provide_image(
        &mut self,
        node: u64,
        request: u64,
        width: u32,
        height: u32,
        failure: Option<String>,
    ) -> Result<(), String> {
        self.host
            .provide_image(node, request, width, height, failure)
            .map_err(|e| e.to_string())
    }
    pub fn event(&mut self, node: u64, kind: &str, key: &str) -> Result<(), String> {
        self.host
            .queue_event(node, kind, key)
            .map_err(|e| e.to_string())
    }
    pub fn pump(&mut self, measure: &mut StyledTextMeasurer<'_>) -> Result<&'static str, String> {
        if self.failed {
            return Ok("error");
        }
        let result = self.pump_inner(measure);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn pump_inner(&mut self, measure: &mut StyledTextMeasurer<'_>) -> Result<&'static str, String> {
        self.host.set_external_bytes(self.source_bytes());
        self.host.reserve(0).map_err(|e| e.to_string())?;
        let viewport = self.host.viewport.get();
        self.runtime
            .define_global("innerWidth", JsValue::Number(viewport[2] as f64));
        self.runtime
            .define_global("innerHeight", JsValue::Number(viewport[3] as f64));
        self.runtime
            .define_global("devicePixelRatio", JsValue::Number(self.host.screen[2]));
        // A listener is its own VM job. Its context remains valid across yields,
        // and propagation is checked before scheduling the next listener.
        if self.runtime.is_idle() {
            self.host.finish_callback();
            self.sync_window_handlers()?;
            if let Some((node, module_url, external)) = self.executing.take() {
                if let Some(url) = module_url {
                    self.evaluated_modules.insert(url);
                }
                if external {
                    self.host
                        .dispatch(node, "load", "")
                        .map_err(|e| e.to_string())?;
                }
            }
            if !self.parser_finished && self.cursor == self.parser_scripts {
                self.host
                    .document
                    .borrow_mut()
                    .finish_parser()
                    .map_err(|e| e.to_string())?;
                self.host.dirty.set(true);
                self.parser_finished = true;
                self.host.ready_state = "interactive";
            }
            if self.host.callbacks.is_empty() {
                if let Some(script) = self.scripts.get_mut(self.cursor) {
                    if script.module
                        && script
                            .url
                            .as_ref()
                            .is_some_and(|url| self.evaluated_modules.contains(url))
                    {
                        self.sources.remove(&script.node);
                        self.host
                            .dispatch(script.node, "load", "")
                            .map_err(|e| e.to_string())?;
                        self.cursor += 1;
                        return Ok("runnable");
                    }
                    if self.cursor < self.parser_scripts {
                        self.host
                            .document
                            .borrow_mut()
                            .begin_parser_script(script.node)?;
                        self.host.dirty.set(true);
                    }
                    let source = if script.url.is_some() {
                        self.sources.remove(&script.node)
                    } else {
                        Some(Ok(std::mem::take(&mut script.source)))
                    };
                    if let Some(source) = source {
                        let source = source?;
                        if script.module
                            && let Some(url) = &script.url
                        {
                            self.host
                                .reserve(64 + url.len())
                                .map_err(|e| e.to_string())?;
                        }
                        let url = script.url.clone().unwrap_or_else(|| {
                            format!("{}#script-{}", self.host.document_url(), self.cursor)
                        });
                        let program = if script.module {
                            compile_module(&url, &source, self.host.trust)
                        } else {
                            compile(&url, &source, self.host.trust)
                        }
                        .map_err(|e| e.to_string())?;
                        // The document loader does not fetch module graphs yet.
                        // Refuse before any code runs instead of failing later
                        // inside the engine's default host hooks.
                        if let Some(module) = &program.module {
                            if !module.requests.is_empty() {
                                return Err(format!(
                                    "{url}: static import module dependencies are not supported yet"
                                ));
                            }
                            if module.top_level_await {
                                return Err(format!(
                                    "{url}: top-level await is not supported in document modules yet"
                                ));
                            }
                        }
                        if script.module {
                            self.runtime.install_module(program)
                        } else {
                            self.runtime.install(program)
                        }
                        .map_err(|e| e.to_string())?;
                        self.executing = Some((
                            script.node,
                            script.module.then(|| script.url.clone()).flatten(),
                            script.url.is_some(),
                        ));
                        self.cursor += 1;
                    }
                } else if !self.loaded {
                    self.loaded = true;
                    self.host.ready_state = "interactive";
                    let root = self.host.document.borrow().web_root();
                    self.host
                        .dispatch(root, "DOMContentLoaded", "")
                        .map_err(|e| e.to_string())?;
                }
            }
            self.host.poll_image_events().map_err(|e| e.to_string())?;
            while let Some((node, kind, key)) = self.host.pending_events.pop_front() {
                self.host
                    .dispatch(node, &kind, &key)
                    .map_err(|e| e.to_string())?;
            }
            self.host.poll_timers().map_err(|e| e.to_string())?;
            if self.runtime.is_idle() {
                if let Some(callback) = self.host.next_callback() {
                    self.runtime
                        .enqueue_call(callback.function, callback.this, callback.args)
                        .map_err(|e| e.to_string())?;
                } else if self.loaded
                    && !self.completed
                    && self.cursor == self.scripts.len()
                    && self.host.requests.is_empty()
                    && self
                        .host
                        .images
                        .values()
                        .all(|image| image.complete && image.event.is_none())
                {
                    self.completed = true;
                    self.host.ready_state = "complete";
                    let root = self.host.document.borrow().web_root();
                    self.host
                        .queue_event(root, "load", "")
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        // Exclude host-driven paint/parser/event preparation from the next JS
        // callback's DOM-operation accounting. Calls made by the VM are drained
        // immediately by its native-operation boundary, including failed calls.
        self.host.document.borrow().take_web_work_units();
        self.host.work_units.set(0);
        let outcome = self
            .runtime
            .run(&mut MeasuredHost {
                host: &mut self.host,
                measure,
            })
            .map_err(|e| self.runtime.describe_error(&e))?;
        if outcome == JsRunResult::Idle {
            let (_, rejections) = self
                .runtime
                .take_unhandled_rejections(64usize.saturating_sub(self.host.diagnostics.len()))
                .map_err(|e| self.runtime.describe_error(&e))?;
            for info in rejections {
                let message = format!(
                    "Unhandled promise rejection: {}{}",
                    info.intrinsic_error_type
                        .as_deref()
                        .unwrap_or(info.value_type),
                    info.message
                        .as_ref()
                        .map_or(String::new(), |message| format!(": {message}"))
                );
                self.host
                    .reserve(32 + message.len())
                    .map_err(|e| e.to_string())?;
                self.host.diagnostics.push(message);
            }
        }
        for request in self.host.requests.drain(..) {
            if matches!(request.kind.as_str(), "javascript" | "javascript-module") {
                let module = request.kind == "javascript-module";
                let cached = module
                    && (self.evaluated_modules.contains(&request.url)
                        || self
                            .scripts
                            .iter()
                            .any(|s| s.module && s.url.as_ref() == Some(&request.url)));
                self.scripts.push(mantle_engine::ScriptResource {
                    node: request.node,
                    url: Some(request.url.clone()),
                    source: String::new(),
                    module,
                    deferred: false,
                    asynchronous: true,
                });
                if cached {
                    continue;
                }
            }
            self.outgoing.push(request);
        }
        self.host.set_external_bytes(self.source_bytes());
        self.host.reserve(0).map_err(|e| e.to_string())?;
        match outcome {
            JsRunResult::Yielded => Ok("runnable"),
            JsRunResult::Idle => Ok(if self.has_ready_work() {
                "runnable"
            } else {
                "waiting"
            }),
        }
    }
    fn has_ready_work(&self) -> bool {
        self.executing.is_some()
            || self.host.active_event.is_some()
            || !self.host.callbacks.is_empty()
            || !self.host.pending_events.is_empty()
            || self.scripts.get(self.cursor).is_some_and(|s| {
                s.url.is_none()
                    || self.sources.contains_key(&s.node)
                    || (s.module
                        && s.url
                            .as_ref()
                            .is_some_and(|url| self.evaluated_modules.contains(url)))
            })
            || self.host.images.iter().any(|(node, image)| {
                image.event.is_some() && self.host.document.borrow().web_node(*node).is_ok()
            })
            || (self.cursor == self.scripts.len()
                && (!self.loaded
                    || (!self.completed
                        && self
                            .host
                            .images
                            .values()
                            .all(|image| image.complete && image.event.is_none()))))
    }
    pub fn next_wake(&self) -> Option<f64> {
        if self.failed {
            return None;
        }
        if self.has_ready_work() {
            return Some(0.0);
        }
        self.host
            .timers
            .iter()
            .map(|t| t.due)
            .min()
            .map(|d| d.saturating_duration_since(Instant::now()).as_secs_f64() * 1000.0)
    }
    pub fn take_resources(&mut self) -> Vec<mantle_engine::Resource> {
        std::mem::take(&mut self.outgoing)
    }
    pub fn diagnostics(&mut self) -> Vec<String> {
        std::mem::take(&mut self.host.diagnostics)
    }
}
impl WebHost {
    fn set_external_bytes(&mut self, bytes: usize) {
        if self.external_bytes != bytes {
            self.external_bytes = bytes;
            self.quota_upper.set(None);
            self.quota_since_reconcile.set(0);
        }
    }
    fn retained_upper_bound(&self) -> usize {
        self.quota_upper
            .get()
            .unwrap_or_else(|| self.reconcile_quota())
    }
    fn reconcile_quota(&self) -> usize {
        let bytes = self.retained_bytes();
        self.quota_upper.set(Some(bytes));
        self.quota_since_reconcile.set(0);
        self.quota_reconciliations
            .set(self.quota_reconciliations.get().saturating_add(1));
        bytes
    }
    fn retained_bytes(&self) -> usize {
        self.work_units.set(self.work_units.get().saturating_add(
            (self.objects.len()
                + self.node_objects.len()
                + self.style_objects.len()
                + self.validity_objects.len()
                + self.properties.len()
                + self.symbol_properties.len()
                + self.listeners.len()
                + self.timers.len()
                + self.callbacks.len()
                + self.pending_events.len()
                + self.requests.len()
                + self.images.len()) as u64,
        ));
        self.external_bytes
            + self
                .images
                .values()
                .map(|image| 128 + image.src.len())
                .sum::<usize>()
            + self
                .objects
                .values()
                .map(|v| {
                    128 + match v {
                        NativeObject::Collection { tag, .. } => tag.len(),
                        NativeObject::NodeList(nodes) => nodes.len() * 8,
                        NativeObject::Event(e) => e.kind.len() + e.key.len(),
                        _ => 0,
                    }
                })
                .sum::<usize>()
            + (self.node_objects.len()
                + self.style_objects.len()
                + self.validity_objects.len()
                + self.requested.len())
                * 64
            + self
                .properties
                .iter()
                .map(|((_, key), v)| 64 + key.len() + value_bytes(v))
                .sum::<usize>()
            + self
                .symbol_properties
                .iter()
                .map(|(_, symbol, value)| 64 + symbol.owned_bytes() + value_bytes(value))
                .sum::<usize>()
            + self
                .listeners
                .iter()
                .map(|((_, key), v)| {
                    64 + key.len()
                        + v.iter()
                            .map(|l| 32 + value_bytes(&l.function))
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self
                .timers
                .iter()
                .map(|t| {
                    128 + value_bytes(&t.callback) + t.args.iter().map(value_bytes).sum::<usize>()
                })
                .sum::<usize>()
            + self
                .callbacks
                .iter()
                .map(|c| {
                    128 + value_bytes(&c.function)
                        + value_bytes(&c.this)
                        + c.args.iter().map(value_bytes).sum::<usize>()
                })
                .sum::<usize>()
            + self
                .pending_events
                .iter()
                .map(|(_, kind, key)| 64 + kind.len() + key.len())
                .sum::<usize>()
            + self
                .requests
                .iter()
                .map(|r| 64 + r.url.len() + r.kind.len())
                .sum::<usize>()
            + self.diagnostics.iter().map(|s| 32 + s.len()).sum::<usize>()
    }
    fn reserve(&self, bytes: usize) -> Result<(), JsException> {
        self.reserve_replacing(bytes, 0)
    }
    fn reserve_replacing(&self, bytes: usize, released: usize) -> Result<(), JsException> {
        let mut current = self.retained_upper_bound();
        if self.quota_since_reconcile.get().saturating_add(bytes) >= HOST_RECONCILE_BYTES
            || current > HOST_BYTES
            || bytes > HOST_BYTES.saturating_sub(current)
        {
            current = self.reconcile_quota();
        }
        if current.saturating_sub(released) > HOST_BYTES
            || bytes > HOST_BYTES.saturating_sub(current.saturating_sub(released))
        {
            return Err(JsException::resource(
                "native JavaScript state exceeds 8 MiB",
            ));
        }
        // Do not subtract a proposed release until observing the committed
        // state at reconciliation: a later validation error can abort mutation.
        self.quota_upper.set(Some(current.saturating_add(bytes)));
        self.quota_since_reconcile
            .set(self.quota_since_reconcile.get().saturating_add(bytes));
        Ok(())
    }
    fn queue_event(&mut self, node: u64, kind: &str, key: &str) -> Result<(), JsException> {
        if kind.len() > 128 || key.encode_utf16().count() > 4096 {
            return Err(JsException::resource("DOM event name/key limit exceeded"));
        }
        if self.pending_events.len() >= 64 {
            return Err(JsException::resource("DOM event queue limit exceeded"));
        }
        self.reserve(64 + kind.len() + key.len())?;
        self.pending_events
            .push_back((node, kind.into(), key.into()));
        Ok(())
    }
    fn set_property(
        &mut self,
        object: u64,
        key: String,
        value: JsValue,
    ) -> Result<(), JsException> {
        let old = self.properties.get(&(object, key.clone()));
        if old.is_none() && self.properties.len() + self.symbol_properties.len() >= 4096 {
            return Err(JsException::resource(
                "native property count limit exceeded",
            ));
        }
        self.reserve_replacing(
            64 + key.len() + value_bytes(&value),
            old.map_or(0, |v| 64 + key.len() + value_bytes(v)),
        )?;
        self.properties.insert((object, key), value);
        Ok(())
    }
    fn allocate(&mut self, object: NativeObject) -> Result<JsValue, JsException> {
        if self.objects.len() >= 20_000 {
            return Err(JsException::resource("native DOM reference limit exceeded"));
        }
        self.reserve(
            256 + match &object {
                NativeObject::Collection { tag, .. } => tag.len(),
                NativeObject::NodeList(nodes) => nodes.len() * 8,
                NativeObject::Event(e) => e.kind.len() + e.key.len(),
                _ => 0,
            },
        )?;
        let id = self.next_object;
        self.next_object += 1;
        self.objects.insert(id, object);
        Ok(JsValue::HostObject(id))
    }
    fn node_value(&mut self, node: u64) -> Result<JsValue, JsException> {
        if let Some(id) = self.node_objects.get(&node) {
            return Ok(JsValue::HostObject(*id));
        }
        self.document.borrow().web_node(node).map_err(error)?;
        let value = self.allocate(NativeObject::Node(node))?;
        if let JsValue::HostObject(id) = value {
            self.node_objects.insert(node, id);
        }
        Ok(value)
    }
    fn node_id(&self, value: &JsValue) -> Result<u64, JsException> {
        if let JsValue::HostObject(id) = value
            && let Some(NativeObject::Node(node)) = self.objects.get(id)
        {
            return Ok(*node);
        }
        Err(JsException::type_error(
            "expected a node belonging to this document",
        ))
    }
    fn document_url(&self) -> String {
        self.document.borrow().document_url().to_string()
    }
    fn event_receiver(&mut self, target: u64) -> Result<JsValue, JsException> {
        if target == 0 {
            Ok(self.window.clone())
        } else {
            self.node_value(target)
        }
    }
    fn dispatch(&mut self, node: u64, kind: &str, key: &str) -> Result<(), JsException> {
        let document_root = self.document.borrow().web_root();
        // HTML's window load event has the document as its legacy target, but
        // its currentTarget/receiver is Window and it does not visit Document.
        let dispatch_target = if kind == "load" && node == document_root {
            0
        } else {
            node
        };
        let mut path = vec![dispatch_target];
        if dispatch_target != 0 {
            while let Some(parent) = self
                .document
                .borrow()
                .web_node(*path.last().unwrap())
                .map_err(error)?
                .parent
            {
                path.push(parent);
            }
            if path.last() == Some(&document_root) {
                path.push(0);
            }
        }
        let event = self.allocate(NativeObject::Event(EventState {
            target: node,
            current_target: None,
            kind: kind.into(),
            key: key.into(),
            phase: 0,
            stopped_at: None,
            immediate: false,
            prevented: false,
        }))?;
        let JsValue::HostObject(event_id) = event else {
            unreachable!()
        };
        let mut callbacks = vec![];
        let mut add =
            |host: &mut Self, target: u64, capture: bool, phase: u8| -> Result<(), JsException> {
                let receiver = host.event_receiver(target)?;
                let id = if target == 0 {
                    0
                } else {
                    let JsValue::HostObject(id) = receiver else {
                        unreachable!()
                    };
                    id
                };
                for listener in host
                    .listeners
                    .get(&(id, kind.into()))
                    .into_iter()
                    .flatten()
                    .filter(|l| l.capture == capture)
                {
                    callbacks.push(Callback {
                        function: listener.function.clone(),
                        this: receiver.clone(),
                        args: vec![event.clone()],
                        event: Some(EventCallback {
                            event: event_id,
                            target,
                            phase,
                        }),
                    });
                }
                if !capture
                    && let Some(callback) = host.properties.get(&(id, format!("on{kind}")))
                    && !matches!(callback, JsValue::Null | JsValue::Undefined)
                {
                    callbacks.push(Callback {
                        function: callback.clone(),
                        this: receiver,
                        args: vec![event.clone()],
                        event: Some(EventCallback {
                            event: event_id,
                            target,
                            phase,
                        }),
                    });
                }
                Ok(())
            };
        for target in path
            .iter()
            .rev()
            .copied()
            .filter(|target| *target != dispatch_target)
        {
            add(self, target, true, 1)?;
        }
        add(self, dispatch_target, true, 2)?;
        add(self, dispatch_target, false, 2)?;
        if !matches!(kind, "load" | "error" | "focus" | "blur") {
            for target in path.into_iter().skip(1) {
                add(self, target, false, 3)?;
            }
        }
        if self.callbacks.len() + callbacks.len() > 256 {
            return Err(JsException::resource("DOM callback queue limit exceeded"));
        }
        self.reserve(
            callbacks
                .iter()
                .map(|c| {
                    128 + value_bytes(&c.function)
                        + value_bytes(&c.this)
                        + c.args.iter().map(value_bytes).sum::<usize>()
                })
                .sum(),
        )?;
        self.callbacks.extend(callbacks);
        Ok(())
    }
    fn finish_callback(&mut self) {
        if let Some(id) = self.active_event.take()
            && let Some(NativeObject::Event(event)) = self.objects.get_mut(&id)
        {
            event.current_target = None;
            event.phase = 0;
        }
    }
    fn next_callback(&mut self) -> Option<Callback> {
        while let Some(callback) = self.callbacks.pop_front() {
            if let Some(context) = callback.event {
                let Some(NativeObject::Event(event)) = self.objects.get_mut(&context.event) else {
                    continue;
                };
                if event.immediate
                    || event
                        .stopped_at
                        .is_some_and(|group| group != (context.target, context.phase))
                {
                    continue;
                }
                event.current_target = Some(context.target);
                event.phase = context.phase;
                self.active_event = Some(context.event);
            }
            return Some(callback);
        }
        None
    }
    fn poll_timers(&mut self) -> Result<(), JsException> {
        self.timers.sort_by_key(|t| (t.due, t.id));
        let now = Instant::now();
        let mut ready = vec![];
        self.timers.retain_mut(|timer| {
            if timer.due > now {
                return true;
            }
            ready.push(Callback {
                function: timer.callback.clone(),
                this: JsValue::Undefined,
                args: timer.args.clone(),
                event: None,
            });
            if let Some(delay) = timer.repeat {
                timer.due = now + delay;
                true
            } else {
                false
            }
        });
        if self.callbacks.len() + ready.len() > 256 {
            return Err(JsException::resource("timer callback queue limit exceeded"));
        }
        self.reserve(
            ready
                .iter()
                .map(|c| {
                    128 + value_bytes(&c.function)
                        + value_bytes(&c.this)
                        + c.args.iter().map(value_bytes).sum::<usize>()
                })
                .sum(),
        )?;
        self.callbacks.extend(ready);
        Ok(())
    }
    fn request_node(&mut self, node: u64) -> Result<(), JsException> {
        if self.requested.contains(&node) || !self.document.borrow().web_is_connected(node) {
            return Ok(());
        }
        let value = self.document.borrow().web_node(node).map_err(error)?;
        if value.tag != "script" {
            return Ok(());
        }
        let Some(script) = self.document.borrow().web_script(node).map_err(error)? else {
            return Ok(());
        };
        let Some(src) = value.attributes.get("src") else {
            return Err(error("dynamic inline scripts are not implemented"));
        };
        if src.is_empty() || script.url.is_none() {
            return Err(error("unsupported dynamic script URL"));
        }
        let url = script.url.expect("checked script URL");
        if self.requested.len() >= 256 {
            return Err(JsException::resource(
                "document script resource limit exceeded",
            ));
        }
        self.reserve(256 + url.len() * 3)?;
        self.requested.insert(node);
        self.requests.push(mantle_engine::Resource {
            node,
            kind: if script.module {
                "javascript-module"
            } else {
                "javascript"
            }
            .into(),
            url,
            request: 0,
        });
        Ok(())
    }
    fn request_image(&mut self, node: u64) -> Result<(), JsException> {
        let element = self.document.borrow().web_node(node).map_err(error)?;
        if element.tag != "img" {
            return Ok(());
        }
        if self.next_image_request > 256 {
            return Err(JsException::resource(
                "document image request limit 256 exceeded",
            ));
        }
        let source = element.attributes.get("src");
        let parsed = source.filter(|s| !s.is_empty()).and_then(|src| {
            Url::parse(&self.document_url())
                .ok()
                .and_then(|base| base.join(src).ok())
        });
        let url = parsed
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        let allowed = parsed.as_ref().is_some_and(|url| {
            matches!(url.scheme(), "https" | "mantle")
                || (url.scheme() == "data"
                    && url.as_str().get(..22).is_some_and(|prefix| {
                        prefix.eq_ignore_ascii_case("data:image/png;base64,")
                    }))
        });
        let released = self
            .images
            .get(&node)
            .map_or(0, |image| 128 + image.src.len());
        self.reserve_replacing(256 + url.len() * 2, released)?;
        let request = self.next_image_request;
        self.next_image_request += 1;
        // A source change invalidates every not-yet-delivered completion, even
        // when the new source has exactly the same URL as an older request.
        self.pending_events.retain(|(target, kind, _)| {
            *target != node || !matches!(kind.as_str(), "load" | "error")
        });
        let stale_events: BTreeSet<u64> = self
            .objects
            .iter()
            .filter_map(|(id, object)| match object {
                NativeObject::Event(event)
                    if event.target == node && matches!(event.kind.as_str(), "load" | "error") =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .collect();
        self.callbacks.retain(|callback| {
            callback
                .event
                .is_none_or(|context| !stale_events.contains(&context.event))
        });
        self.requests
            .retain(|resource| resource.kind != "image" || resource.node != node);
        self.document
            .borrow_mut()
            .web_image_size(node, 0, 0)
            .map_err(error)?;
        self.images.insert(
            node,
            ImageState {
                request,
                src: url.clone(),
                width: 0,
                height: 0,
                complete: !allowed,
                event: (!allowed && source.is_some()).then_some("error"),
            },
        );
        if allowed {
            self.requests.push(mantle_engine::Resource {
                node,
                request,
                url,
                kind: "image".into(),
            });
        }
        self.dirty.set(true);
        Ok(())
    }
    fn provide_image(
        &mut self,
        node: u64,
        request: u64,
        width: u32,
        height: u32,
        failure: Option<String>,
    ) -> Result<(), JsException> {
        let Some(image) = self.images.get(&node) else {
            return Err(error("unknown image response"));
        };
        if image.request != request || image.complete {
            return Ok(());
        }
        if failure.as_ref().is_some_and(|message| message.len() > 4096) {
            return Err(JsException::resource("image error exceeds 4096 bytes"));
        }
        if failure.is_none()
            && (width == 0 || height == 0 || u64::from(width) * u64::from(height) > 4_000_000)
        {
            return Err(error(
                "image response exceeds PNG dimension admission limits",
            ));
        }
        self.document
            .borrow_mut()
            .web_image_size(
                node,
                if failure.is_none() { width } else { 0 },
                if failure.is_none() { height } else { 0 },
            )
            .map_err(error)?;
        let image = self.images.get_mut(&node).expect("checked image");
        image.complete = true;
        image.width = if failure.is_none() { width } else { 0 };
        image.height = if failure.is_none() { height } else { 0 };
        image.event = Some(if failure.is_none() { "load" } else { "error" });
        self.dirty.set(true);
        Ok(())
    }
    fn poll_image_events(&mut self) -> Result<(), JsException> {
        let ready: Vec<_> = self
            .images
            .iter()
            .filter_map(|(node, image)| {
                image
                    .event
                    .filter(|_| self.document.borrow().web_node(*node).is_ok())
                    .map(|event| (*node, event))
            })
            .collect();
        for (node, event) in ready {
            self.queue_event(node, event, "")?;
            self.images.get_mut(&node).expect("pending image").event = None;
        }
        Ok(())
    }
    fn collection(
        &mut self,
        root: u64,
        tag: &str,
        elements_only: bool,
    ) -> Result<JsValue, JsException> {
        if tag.encode_utf16().count() > 4096 {
            return Err(JsException::resource(
                "collection query exceeds 4096 UTF-16 units",
            ));
        }
        self.allocate(NativeObject::Collection {
            root,
            tag: tag.into(),
            elements_only,
        })
    }
    fn collection_nodes(&mut self, object: u64) -> Result<Vec<u64>, JsException> {
        let native = self
            .objects
            .get(&object)
            .ok_or_else(|| error("stale DOM collection"))?;
        match native {
            NativeObject::NodeList(nodes) => {
                self.work_units
                    .set(self.work_units.get().saturating_add(nodes.len() as u64));
                Ok(nodes.to_vec())
            }
            NativeObject::Collection {
                root,
                tag,
                elements_only,
            } => {
                let doc = self.document.borrow();
                if tag.is_empty() {
                    Ok(doc
                        .web_node(*root)
                        .map_err(error)?
                        .children
                        .into_iter()
                        .filter(|id| {
                            !elements_only
                                || doc.web_node(*id).is_ok_and(|n| !n.tag.starts_with('#'))
                        })
                        .collect())
                } else {
                    doc.web_elements(*root, tag).map_err(error)
                }
            }
            _ => Err(JsException::type_error("method requires a DOM collection")),
        }
    }
    fn class_tokens(&mut self, object: u64) -> Result<(u64, Vec<String>), JsException> {
        let Some(NativeObject::ClassList(node)) = self.objects.get(&object) else {
            return Err(JsException::type_error("method requires a DOMTokenList"));
        };
        let node = *node;
        let snapshot = self.document.borrow().web_node(node).map_err(error)?;
        let mut tokens = vec![];
        let mut seen = BTreeSet::new();
        for token in snapshot
            .attributes
            .get("class")
            .map(String::as_str)
            .unwrap_or_default()
            .split(['\t', '\n', '\u{000C}', '\r', ' '])
            .filter(|token| !token.is_empty())
        {
            if seen.insert(token) {
                tokens.push(token.to_owned());
            }
        }
        Ok((node, tokens))
    }
    fn insertion_nodes(&mut self, args: &[JsValue]) -> Result<Vec<u64>, JsException> {
        // Convert every argument before altering the tree. Detached text nodes
        // remain arena-owned if a later hierarchy check fails.
        let mut converted = vec![];
        let mut bytes = 0usize;
        for arg in args {
            if let JsValue::HostObject(_) = arg {
                converted.push(Ok(self.node_id(arg)?));
            } else {
                let value = bounded_text(
                    arg,
                    65_536usize.saturating_sub(bytes),
                    "DOM mutation exceeds 64 KiB value limit",
                )?;
                bytes += value.len();
                converted.push(Err(value));
            }
        }
        let mut nodes = vec![];
        for value in converted {
            nodes.push(match value {
                Ok(node) => node,
                Err(value) => self
                    .document
                    .borrow_mut()
                    .web_create("#text", &value)
                    .map_err(error)?,
            });
        }
        Ok(nodes)
    }
}
impl JsHost for WebHost {
    fn take_charged_units(&mut self) -> u64 {
        self.work_units
            .replace(0)
            .saturating_add(self.document.borrow().take_web_work_units())
    }
    fn take_external_active_time(&mut self) -> Duration {
        std::mem::take(&mut self.external_active_time)
    }

    fn roots(&self) -> Vec<JsValue> {
        std::iter::once(self.window.clone())
            .chain(
                self.properties
                    .values()
                    .cloned()
                    .chain(
                        self.symbol_properties
                            .iter()
                            .map(|(_, _, value)| value.clone()),
                    )
                    .chain(
                        self.listeners
                            .values()
                            .flatten()
                            .map(|l| l.function.clone()),
                    )
                    .chain(
                        self.timers.iter().flat_map(|t| {
                            std::iter::once(t.callback.clone()).chain(t.args.clone())
                        }),
                    )
                    .chain(self.callbacks.iter().flat_map(|c| {
                        [c.function.clone(), c.this.clone()]
                            .into_iter()
                            .chain(c.args.clone())
                    })),
            )
            .collect()
    }
    fn compile(
        &mut self,
        source: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsProgram, JsException> {
        self.compile_eval(source, url, false)
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Ordinary)
    }
    fn compile_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Generator)
    }
    fn compile_async_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Async)
    }
    fn compile_async_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::AsyncGenerator)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<rustscript_vm::js::JsProgram, JsException> {
        self.compile_eval_context(
            source,
            url,
            &rustscript_vm::js::JsEvalContext {
                strict: inherited_strict,
                ..Default::default()
            },
        )
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &rustscript_vm::js::JsEvalContext,
    ) -> Result<rustscript_vm::js::JsProgram, JsException> {
        // Unpaired surrogates travel through the frontend as placeholders.
        let trust = self.trust;
        let ((compiled, profile), source_bytes) =
            rustscript_js::with_dynamic_source(source, |source| {
                (
                    rustscript_js::compile_eval_context_profiled(
                        url,
                        source,
                        trust,
                        context,
                        rustscript_js::CompileLimits::default(),
                    ),
                    source.len(),
                )
            })
            .ok_or_else(|| {
                JsException::unsupported(
                    "dynamic source mixing unpaired surrogates with their private-use stand-ins is unsupported",
                )
            })?;
        let active = profile.worker_active_time;
        let phase = profile.phases.last().map(|p| p.phase);
        self.external_active_time = self.external_active_time.saturating_add(active);
        self.work_units.set(
            self.work_units
                .get()
                .saturating_add(source_bytes.div_ceil(16) as u64),
        );
        compiled.map_err(|e| match e.kind {
            rustscript_js::DiagnosticKind::Resource | rustscript_js::DiagnosticKind::Internal => {
                JsException::resource(e.to_string())
            }
            rustscript_js::DiagnosticKind::Unsupported => JsException::unsupported(e.to_string()),
            rustscript_js::DiagnosticKind::Syntax
                if matches!(
                    phase,
                    Some(
                        rustscript_js::CompilePhase::Parser | rustscript_js::CompilePhase::Semantic
                    )
                ) =>
            {
                JsException::syntax_error(e.to_string())
            }
            rustscript_js::DiagnosticKind::Syntax => JsException::unsupported(e.to_string()),
        })
    }
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        let null = JsValue::Null;
        match name {
            "console.log" | "console.warn" | "console.error" => {
                if self.diagnostics.len() < 64 {
                    let mut message = String::new();
                    let mut remaining = 1024;
                    for value in args {
                        if remaining == 0 {
                            break;
                        }
                        if !message.is_empty() {
                            message.push(' ');
                            remaining -= 1;
                        }
                        match value {
                            JsValue::String(units) => {
                                for c in char::decode_utf16(units.iter().copied()).take(remaining) {
                                    message.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
                                    remaining -= 1;
                                }
                            }
                            _ => {
                                for c in text(value)
                                    .unwrap_or_else(|_| "[object]".into())
                                    .chars()
                                    .take(remaining)
                                {
                                    message.push(c);
                                    remaining -= 1;
                                }
                            }
                        }
                    }
                    self.reserve(32 + message.len())?;
                    self.diagnostics.push(message);
                }
                Ok(JsValue::Undefined)
            }
            "setCustomValidity" => {
                let node = self.node_id(this)?;
                self.document
                    .borrow_mut()
                    .web_set_custom_validity(node, &text(arg(args, 0))?)
                    .map_err(error)?;
                self.dirty.set(true);
                Ok(JsValue::Undefined)
            }
            "setTimeout" | "setInterval" => {
                if self.timers.len() >= 64 {
                    return Err(JsException::resource("timer limit exceeded"));
                }
                self.reserve(128 + args.iter().map(value_bytes).sum::<usize>())?;
                if !matches!(arg(args, 0), JsValue::Object(_) | JsValue::HostFunction(_)) {
                    return Err(JsException::type_error(
                        "timer callback must be callable; string timers unsupported",
                    ));
                }
                let millis = arg(args, 1)
                    .as_number()
                    .unwrap_or(0.0)
                    .clamp(0.0, 2_147_483_647.0);
                let delay = Duration::from_secs_f64(if millis.is_finite() {
                    millis / 1000.0
                } else {
                    0.0
                });
                let id = self.next_timer;
                self.next_timer += 1;
                self.timers.push(Timer {
                    id,
                    due: Instant::now() + delay,
                    repeat: (name == "setInterval").then_some(delay.max(Duration::from_millis(1))),
                    callback: arg(args, 0).clone(),
                    args: args.get(2..).unwrap_or_default().to_vec(),
                });
                Ok(JsValue::Number(id as f64))
            }
            "clearTimeout" | "clearInterval" => {
                let id = arg(args, 0).as_number().unwrap_or(0.0) as u64;
                self.timers.retain(|t| t.id != id);
                Ok(JsValue::Undefined)
            }
            "Image" => {
                let node = self
                    .document
                    .borrow_mut()
                    .web_create("img", "")
                    .map_err(error)?;
                self.node_value(node)
            }
            "getElementById" => {
                let found = self.document.borrow().find(&text(arg(args, 0))?);
                found.map(|n| self.node_value(n)).unwrap_or(Ok(null))
            }
            "querySelector" | "querySelectorAll" | "matches" | "closest" => {
                let node = self.node_id(this)?;
                let selector = bounded_text(arg(args, 0), 1024, "DOM selector exceeds 1024 bytes")?;
                let selector_error = |message: String| {
                    if mantle_engine::classify_error(&message)
                        == mantle_engine::EngineErrorKind::Resource
                    {
                        JsException::resource(message)
                    } else {
                        JsException::syntax_error(message)
                    }
                };
                if matches!(name, "matches" | "closest") {
                    let result = self
                        .document
                        .borrow()
                        .web_matches_selector(node, &selector, name == "closest")
                        .map_err(selector_error)?;
                    if name == "matches" {
                        Ok(JsValue::Boolean(result.is_some()))
                    } else {
                        result.map(|n| self.node_value(n)).unwrap_or(Ok(null))
                    }
                } else {
                    let found = self
                        .document
                        .borrow()
                        .web_query_selector(node, &selector, name == "querySelector")
                        .map_err(selector_error)?;
                    if name == "querySelector" {
                        found
                            .first()
                            .map(|&n| self.node_value(n))
                            .unwrap_or(Ok(null))
                    } else {
                        self.allocate(NativeObject::NodeList(found.into()))
                    }
                }
            }
            "collection.item" => {
                let JsValue::HostObject(object) = this else {
                    return Err(JsException::type_error("method requires a DOM collection"));
                };
                let index = arg(args, 0).as_number().unwrap_or(0.0);
                let index = if index.is_finite() {
                    index.trunc().rem_euclid(4_294_967_296.0) as usize
                } else {
                    0
                };
                self.collection_nodes(*object)?
                    .get(index)
                    .map(|&n| self.node_value(n))
                    .unwrap_or(Ok(null))
            }
            "classList.add" | "classList.remove" | "classList.toggle" | "classList.replace"
            | "classList.contains" | "classList.item" | "classList.toString" => {
                let JsValue::HostObject(object) = this else {
                    return Err(JsException::type_error("method requires a DOMTokenList"));
                };
                let (node, mut tokens) = self.class_tokens(*object)?;
                if name == "classList.toString" {
                    return Ok(JsValue::string(
                        self.document
                            .borrow()
                            .web_node(node)
                            .map_err(error)?
                            .attributes
                            .get("class")
                            .map(String::as_str)
                            .unwrap_or_default(),
                    ));
                }
                if name == "classList.item" {
                    let index = arg(args, 0).as_number().unwrap_or(0.0);
                    let index = if index.is_finite() {
                        index.trunc().rem_euclid(4_294_967_296.0) as usize
                    } else {
                        0
                    };
                    return Ok(tokens.get(index).map(JsValue::string).unwrap_or(null));
                }
                let count = match name {
                    "classList.toggle" | "classList.contains" => 1,
                    "classList.replace" => 2,
                    _ => args.len(),
                };
                // UTF-8 uses at most three bytes per UTF-16 unit. Admit the
                // bounded scratch copies (tokens, membership and joined value)
                // against native state before constructing argument strings.
                let converted_upper = args
                    .iter()
                    .take(count)
                    .fold(0usize, |sum, value| {
                        sum.saturating_add(match value {
                            JsValue::String(units) => units.len().saturating_mul(3),
                            _ => 64,
                        })
                    })
                    .min(65_536 * 3);
                self.reserve(
                    converted_upper
                        .saturating_mul(3)
                        .saturating_add(count.saturating_mul(64))
                        .saturating_add(
                            tokens
                                .iter()
                                .map(|token| token.len() + 64)
                                .sum::<usize>()
                                .saturating_mul(3),
                        ),
                )?;
                let mut arguments = vec![];
                let mut argument_bytes = 0usize;
                for index in 0..count {
                    if let JsValue::String(units) = arg(args, index)
                        && units.len() > 65_536usize.saturating_sub(argument_bytes)
                    {
                        return Err(JsException::resource(
                            "DOM token list exceeds 64 KiB argument limit",
                        ));
                    }
                    let token = text(arg(args, index))?;
                    self.work_units
                        .set(self.work_units.get().saturating_add(token.len() as u64 + 1));
                    argument_bytes = argument_bytes.saturating_add(token.len());
                    if argument_bytes > 65_536 {
                        return Err(JsException::resource(
                            "DOM token list exceeds 64 KiB argument limit",
                        ));
                    }
                    if token.is_empty() {
                        return Err(JsException::syntax_error("DOMTokenList token is empty"));
                    }
                    if token
                        .bytes()
                        .any(|b| matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' '))
                    {
                        return Err(JsException::new(
                            "InvalidCharacterError",
                            "DOMTokenList token contains whitespace",
                        ));
                    }
                    arguments.push(token);
                }
                // Bound ordered membership work by input bytes and tree height.
                // The token vector preserves DOMTokenList order; indexed membership
                // avoids repeated scans of an increasingly long list for add(...).
                let count = tokens.len().saturating_add(arguments.len()).max(1);
                let height = usize::BITS as usize - count.leading_zeros() as usize;
                let bytes = tokens
                    .iter()
                    .chain(&arguments)
                    .fold(0usize, |sum, token| sum.saturating_add(token.len() + 1));
                let work = bytes.saturating_mul(height.saturating_mul(4) + 2);
                self.work_units
                    .set(self.work_units.get().saturating_add(work as u64));
                if work > 2_000_000 {
                    return Err(JsException::resource(
                        "DOM token list complexity limit exceeded",
                    ));
                }
                let mut membership = tokens.iter().cloned().collect::<BTreeSet<_>>();
                let present = arguments
                    .first()
                    .is_some_and(|token| membership.contains(token));
                let result = match name {
                    "classList.contains" => return Ok(JsValue::Boolean(present)),
                    "classList.toggle" => {
                        let enabled = args.get(1).map(JsValue::is_truthy).unwrap_or(!present);
                        if enabled == present {
                            return Ok(JsValue::Boolean(enabled));
                        }
                        if enabled {
                            tokens.push(arguments[0].clone());
                        } else {
                            tokens.retain(|t| t != &arguments[0]);
                        }
                        JsValue::Boolean(enabled)
                    }
                    "classList.replace" => {
                        if !present {
                            return Ok(JsValue::Boolean(false));
                        }
                        if arguments[0] != arguments[1]
                            && let Some(index) = tokens.iter().position(|t| t == &arguments[0])
                        {
                            tokens[index] = arguments[1].clone();
                            let mut seen = false;
                            tokens.retain(|token| {
                                if token != &arguments[1] {
                                    return true;
                                }
                                let keep = !seen;
                                seen = true;
                                keep
                            });
                        }
                        JsValue::Boolean(true)
                    }
                    "classList.remove" => {
                        let removed = arguments.iter().collect::<BTreeSet<_>>();
                        tokens.retain(|t| !removed.contains(t));
                        JsValue::Undefined
                    }
                    _ => {
                        for token in arguments {
                            if membership.insert(token.clone()) {
                                tokens.push(token);
                            }
                        }
                        JsValue::Undefined
                    }
                };
                self.document
                    .borrow_mut()
                    .web_set_attribute(node, "class", Some(&tokens.join(" ")))
                    .map_err(error)?;
                self.dirty.set(true);
                Ok(result)
            }
            "createElementNS" => {
                if text(arg(args, 0))? != "http://www.w3.org/1999/xhtml" {
                    return Err(JsException::new(
                        "NotSupportedError",
                        "DOM namespaces other than HTML are not implemented",
                    ));
                }
                let value = text(arg(args, 1))?;
                if value.starts_with('#') || value.contains(':') {
                    return Err(JsException::new(
                        "InvalidCharacterError",
                        "unsupported qualified element name",
                    ));
                }
                let node = self
                    .document
                    .borrow_mut()
                    .web_create(&value, "")
                    .map_err(error)?;
                self.node_value(node)
            }
            "createElement" | "createTextNode" => {
                let value = text(arg(args, 0))?;
                if name == "createElement" && value.starts_with('#') {
                    return Err(JsException::new(
                        "InvalidCharacterError",
                        "invalid DOM element name",
                    ));
                }
                let node = self
                    .document
                    .borrow_mut()
                    .web_create(
                        if name == "createTextNode" {
                            "#text"
                        } else {
                            &value
                        },
                        if name == "createTextNode" { &value } else { "" },
                    )
                    .map_err(error)?;
                self.node_value(node)
            }
            "getElementsByTagName" => {
                let root = self.node_id(this)?;
                self.collection(root, &text(arg(args, 0))?, true)
            }
            "contains" => {
                if matches!(arg(args, 0), JsValue::Null) {
                    return Ok(JsValue::Boolean(false));
                }
                Ok(JsValue::Boolean(
                    self.document
                        .borrow()
                        .web_contains(self.node_id(this)?, self.node_id(arg(args, 0))?)
                        .map_err(error)?,
                ))
            }
            "hasChildNodes" => Ok(JsValue::Boolean(
                !self
                    .document
                    .borrow()
                    .web_node(self.node_id(this)?)
                    .map_err(error)?
                    .children
                    .is_empty(),
            )),
            "append" | "prepend" | "replaceChildren" | "replaceWith" => {
                let target = self.node_id(this)?;
                let nodes = self.insertion_nodes(args)?;
                let snapshot = self.document.borrow().web_node(target).map_err(error)?;
                let (parent, before) = if name == "replaceWith" {
                    let Some(parent) = snapshot.parent else {
                        return Ok(JsValue::Undefined);
                    };
                    (parent, Some(target))
                } else {
                    (
                        target,
                        if name == "prepend" {
                            snapshot.children.first().copied()
                        } else {
                            None
                        },
                    )
                };
                self.document
                    .borrow_mut()
                    .web_insert_many(
                        parent,
                        &nodes,
                        before,
                        name == "replaceWith",
                        name == "replaceChildren",
                    )
                    .map_err(error)?;
                self.dirty.set(true);
                for node in nodes {
                    self.request_node(node)?;
                }
                Ok(JsValue::Undefined)
            }
            "remove" => {
                let node = self.node_id(this)?;
                let parent = self.document.borrow().web_node(node).map_err(error)?.parent;
                if let Some(parent) = parent {
                    self.document
                        .borrow_mut()
                        .web_remove(parent, node)
                        .map_err(error)?;
                    self.dirty.set(true);
                }
                Ok(JsValue::Undefined)
            }
            "appendChild" | "insertBefore" => {
                let p = self.node_id(this)?;
                let c = self.node_id(arg(args, 0))?;
                let before = if name == "insertBefore"
                    && !matches!(arg(args, 1), JsValue::Null | JsValue::Undefined)
                {
                    Some(self.node_id(arg(args, 1))?)
                } else {
                    None
                };
                self.document
                    .borrow_mut()
                    .web_insert(p, c, before)
                    .map_err(error)?;
                self.dirty.set(true);
                self.request_node(c)?;
                Ok(arg(args, 0).clone())
            }
            "removeChild" => {
                self.document
                    .borrow_mut()
                    .web_remove(self.node_id(this)?, self.node_id(arg(args, 0))?)
                    .map_err(error)?;
                self.dirty.set(true);
                Ok(arg(args, 0).clone())
            }
            "cloneNode" => {
                let id = self
                    .document
                    .borrow_mut()
                    .web_clone(self.node_id(this)?, arg(args, 0).is_truthy())
                    .map_err(error)?;
                self.node_value(id)
            }
            "setAttribute" | "removeAttribute" => {
                let value = if name == "setAttribute" {
                    Some(text(arg(args, 1))?)
                } else {
                    None
                };
                let node = self.node_id(this)?;
                let attribute = text(arg(args, 0))?;
                self.document
                    .borrow_mut()
                    .web_set_attribute(node, &attribute, value.as_deref())
                    .map_err(error)?;
                if attribute.eq_ignore_ascii_case("src") {
                    self.request_image(node)?;
                }
                self.dirty.set(true);
                Ok(JsValue::Undefined)
            }
            "getAttribute" | "hasAttribute" => {
                let node = self
                    .document
                    .borrow()
                    .web_node(self.node_id(this)?)
                    .map_err(error)?;
                let key = text(arg(args, 0))?.to_ascii_lowercase();
                let value = node.attributes.get(&key);
                Ok(if name == "hasAttribute" {
                    JsValue::Boolean(value.is_some())
                } else {
                    value.map(JsValue::string).unwrap_or(null)
                })
            }
            "addEventListener" | "removeEventListener" => {
                let id = match this {
                    JsValue::HostObject(id)
                        if matches!(self.objects.get(id), Some(NativeObject::Node(_))) =>
                    {
                        *id
                    }
                    JsValue::Undefined | JsValue::Null => 0,
                    value if *value == self.window => 0,
                    _ => {
                        return Err(JsException::type_error(
                            "event listener receiver must be Window or a DOM node",
                        ));
                    }
                };
                let kind = text(arg(args, 0))?;
                if kind.len() > 128 {
                    return Err(JsException::resource("event listener name limit exceeded"));
                }
                let capture = match arg(args, 2) {
                    JsValue::Undefined | JsValue::Null => false,
                    JsValue::Boolean(b) => *b,
                    _ => {
                        return Err(error(
                            "event listener option dictionaries (once/passive/signal) are unsupported",
                        ));
                    }
                };
                let function = arg(args, 1);
                if matches!(function, JsValue::Null | JsValue::Undefined) {
                    return Ok(JsValue::Undefined);
                }
                if !matches!(function, JsValue::Object(_) | JsValue::HostFunction(_)) {
                    return Err(JsException::type_error("event listener must be callable"));
                }
                let key = (id, kind.clone());
                if name == "removeEventListener" {
                    if let Some(listeners) = self.listeners.get_mut(&key) {
                        listeners.retain(|l| l.function != *function || l.capture != capture);
                        if listeners.is_empty() {
                            self.listeners.remove(&key);
                        }
                    }
                    return Ok(JsValue::Undefined);
                }
                if self.listeners.get(&key).is_some_and(|listeners| {
                    listeners
                        .iter()
                        .any(|l| l.function == *function && l.capture == capture)
                }) {
                    return Ok(JsValue::Undefined);
                }
                if self.listeners.values().map(Vec::len).sum::<usize>() >= 128 {
                    return Err(JsException::resource("event listener limit exceeded"));
                }
                self.reserve(96 + kind.len() + value_bytes(function))?;
                if kind == "click"
                    && let Some(NativeObject::Node(node)) = self.objects.get(&id)
                {
                    self.document
                        .borrow_mut()
                        .web_set_clickable(*node, true)
                        .map_err(error)?;
                    self.dirty.set(true);
                }
                self.listeners.entry(key).or_default().push(Listener {
                    function: function.clone(),
                    capture,
                });
                Ok(JsValue::Undefined)
            }
            "preventDefault" | "stopPropagation" | "stopImmediatePropagation" => {
                let JsValue::HostObject(id) = this else {
                    return Err(JsException::type_error("event receiver required"));
                };
                let Some(NativeObject::Event(event)) = self.objects.get_mut(id) else {
                    return Err(JsException::type_error("event receiver required"));
                };
                if name == "preventDefault" {
                    event.prevented = true;
                } else {
                    event.stopped_at = event.current_target.map(|target| (target, event.phase));
                    if name == "stopImmediatePropagation" {
                        event.immediate = true;
                    }
                }
                Ok(JsValue::Undefined)
            }
            "getBoundingClientRect" => {
                let node = self.node_id(this)?;
                let viewport = self.viewport.get();
                // Browser::frame supplies a real layout before invoking JS. A
                // mutation requires the native shaped layout callback to flush.

                let rect = self
                    .document
                    .borrow()
                    .web_bounds(node, viewport)
                    .map_err(error)?;
                self.allocate(NativeObject::Rect(rect))
            }
            _ => Err(error(format!("unsupported DOM method: {name}"))),
        }
    }
    fn get_key(&mut self, object: u64, key: &JsPropertyKey) -> Result<JsValue, JsException> {
        match key {
            JsPropertyKey::String(text) => self.get(object, text),
            JsPropertyKey::Symbol(symbol) => {
                if !self.objects.contains_key(&object) {
                    return Err(error("stale DOM object"));
                }
                self.work_units.set(
                    self.work_units
                        .get()
                        .saturating_add(self.symbol_properties.len() as u64 + 1),
                );
                Ok(self
                    .symbol_properties
                    .iter()
                    .find(|(id, name, _)| *id == object && name == symbol)
                    .map_or(JsValue::Undefined, |(_, _, value)| value.clone()))
            }
        }
    }
    fn set_key(
        &mut self,
        object: u64,
        key: &JsPropertyKey,
        value: JsValue,
    ) -> Result<(), JsException> {
        match key {
            JsPropertyKey::String(text) => self.set(object, text, value),
            JsPropertyKey::Symbol(symbol) => {
                if !self.objects.contains_key(&object) {
                    return Err(error("stale DOM object"));
                }
                self.work_units.set(
                    self.work_units
                        .get()
                        .saturating_add(self.symbol_properties.len() as u64 + 1),
                );
                let index = self
                    .symbol_properties
                    .iter()
                    .position(|(id, name, _)| *id == object && name == symbol);
                if index.is_none() && self.properties.len() + self.symbol_properties.len() >= 4096 {
                    return Err(JsException::resource(
                        "native property count limit exceeded",
                    ));
                }
                self.reserve_replacing(
                    64 + symbol.owned_bytes() + value_bytes(&value),
                    index.map_or(0, |i| {
                        64 + self.symbol_properties[i].1.owned_bytes()
                            + value_bytes(&self.symbol_properties[i].2)
                    }),
                )?;
                if let Some(index) = index {
                    self.symbol_properties[index].2 = value;
                } else {
                    self.symbol_properties.push((object, symbol.clone(), value));
                }
                Ok(())
            }
        }
    }
    fn delete_key(&mut self, object: u64, key: &JsPropertyKey) -> Result<bool, JsException> {
        match key {
            JsPropertyKey::String(text) => self.delete(object, text),
            JsPropertyKey::Symbol(symbol) => {
                self.work_units.set(
                    self.work_units
                        .get()
                        .saturating_add(self.symbol_properties.len() as u64 + 1),
                );
                self.symbol_properties
                    .retain(|(id, name, _)| *id != object || name != symbol);
                Ok(true)
            }
        }
    }
    fn own_keys(&mut self, object: u64) -> Result<Vec<JsPropertyKey>, JsException> {
        let mut keys = self
            .keys(object)?
            .into_iter()
            .map(JsPropertyKey::String)
            .collect::<Vec<_>>();
        self.work_units.set(
            self.work_units
                .get()
                .saturating_add(self.symbol_properties.len() as u64 + 1),
        );
        keys.extend(
            self.symbol_properties
                .iter()
                .filter(|(id, _, _)| *id == object)
                .map(|(_, symbol, _)| JsPropertyKey::Symbol(symbol.clone())),
        );
        Ok(keys)
    }
    fn get(&mut self, object: u64, key: &[u16]) -> Result<JsValue, JsException> {
        let key = property_key(key)?;
        if let Some(value) = self.properties.get(&(object, key.clone())) {
            return Ok(value.clone());
        }
        let native = self
            .objects
            .get(&object)
            .cloned()
            .ok_or_else(|| error("stale DOM object"))?;
        let string = |s: &str| JsValue::string(s);
        match native {
            NativeObject::Console => Ok(if matches!(key.as_str(), "log" | "warn" | "error") {
                JsValue::HostFunction(format!("console.{key}"))
            } else {
                JsValue::Undefined
            }),
            NativeObject::Navigator => Ok(match key.as_str() {
                "userAgent" => string("Mantle/0.1"),
                "platform" => string("Mantle"),
                "language" => string("en"),
                _ => JsValue::Undefined,
            }),
            NativeObject::Location => {
                let url = Url::parse(&self.document_url()).map_err(|e| error(e.to_string()))?;
                Ok(match key.as_str() {
                    "href" => string(url.as_str()),
                    "protocol" => string(&format!("{}:", url.scheme())),
                    "hostname" => string(url.host_str().unwrap_or_default()),
                    "search" => string(&url.query().map(|q| format!("?{q}")).unwrap_or_default()),
                    "hash" => string(&url.fragment().map(|q| format!("#{q}")).unwrap_or_default()),
                    "pathname" => string(url.path()),
                    _ => JsValue::Undefined,
                })
            }
            NativeObject::Screen => Ok(match key.as_str() {
                "width" => JsValue::Number(self.screen[0]),
                "height" => JsValue::Number(self.screen[1]),
                _ => JsValue::Undefined,
            }),
            NativeObject::Event(event) => match key.as_str() {
                "target" => self.event_receiver(event.target),
                "currentTarget" => event
                    .current_target
                    .map(|n| self.event_receiver(n))
                    .unwrap_or(Ok(JsValue::Null)),
                "type" => Ok(string(&event.kind)),
                "key" => Ok(string(&event.key)),
                "eventPhase" => Ok(JsValue::Number(event.phase as f64)),
                "defaultPrevented" => Ok(JsValue::Boolean(event.prevented)),
                "preventDefault" | "stopPropagation" | "stopImmediatePropagation" => {
                    Ok(JsValue::HostFunction(key))
                }
                _ => Ok(JsValue::Undefined),
            },
            NativeObject::Rect(r) => Ok(match key.as_str() {
                "x" | "left" => JsValue::Number(r[0]),
                "y" | "top" => JsValue::Number(r[1]),
                "width" => JsValue::Number(r[2]),
                "height" => JsValue::Number(r[3]),
                "right" => JsValue::Number(r[0] + r[2]),
                "bottom" => JsValue::Number(r[1] + r[3]),
                _ => JsValue::Undefined,
            }),
            NativeObject::NodeList(nodes) => {
                if key == "length" {
                    Ok(JsValue::Number(nodes.len() as f64))
                } else if key == "item" {
                    Ok(JsValue::HostFunction("collection.item".into()))
                } else if let Some(index) = collection_index(&key) {
                    nodes
                        .get(index)
                        .map(|&node| self.node_value(node))
                        .unwrap_or(Ok(JsValue::Undefined))
                } else {
                    Ok(JsValue::Undefined)
                }
            }
            NativeObject::ClassList(_) => {
                let (node, tokens) = self.class_tokens(object)?;
                match key.as_str() {
                    "length" => Ok(JsValue::Number(tokens.len() as f64)),
                    "value" => Ok(string(
                        self.document
                            .borrow()
                            .web_node(node)
                            .map_err(error)?
                            .attributes
                            .get("class")
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "add" | "remove" | "toggle" | "replace" | "contains" | "item" | "toString" => {
                        Ok(JsValue::HostFunction(format!("classList.{key}")))
                    }
                    _ => Ok(collection_index(&key)
                        .and_then(|index| tokens.get(index))
                        .map(JsValue::string)
                        .unwrap_or(JsValue::Undefined)),
                }
            }
            NativeObject::Collection {
                root,
                tag,
                elements_only,
            } => {
                let doc = self.document.borrow();
                let values = if tag.is_empty() {
                    doc.web_node(root)
                        .map_err(error)?
                        .children
                        .into_iter()
                        .filter(|id| {
                            !elements_only
                                || doc.web_node(*id).is_ok_and(|n| !n.tag.starts_with('#'))
                        })
                        .collect::<Vec<_>>()
                } else {
                    doc.web_elements(root, &tag).map_err(error)?
                };
                drop(doc);
                if key == "length" {
                    Ok(JsValue::Number(values.len() as f64))
                } else if key == "item" {
                    Ok(JsValue::HostFunction("collection.item".into()))
                } else if let Ok(i) = key.parse::<usize>() {
                    values
                        .get(i)
                        .map(|v| self.node_value(*v))
                        .unwrap_or(Ok(JsValue::Undefined))
                } else {
                    Ok(JsValue::Undefined)
                }
            }
            NativeObject::InputValidity(node) => {
                if !matches!(
                    key.as_str(),
                    "valueMissing" | "typeMismatch" | "customError" | "valid"
                ) {
                    return Ok(JsValue::Undefined);
                }
                let validity = self
                    .document
                    .borrow()
                    .web_input_validity(node)
                    .map_err(error)?;
                Ok(JsValue::Boolean(match key.as_str() {
                    "valueMissing" => validity.value_missing,
                    "typeMismatch" => validity.type_mismatch,
                    "customError" => validity.custom_error,
                    "valid" => validity.valid,
                    _ => unreachable!("validated validity field"),
                }))
            }
            NativeObject::Style(node) => {
                let node = self.document.borrow().web_node(node).map_err(error)?;
                let css = node
                    .attributes
                    .get("style")
                    .map(String::as_str)
                    .unwrap_or_default();
                if key == "cssText" {
                    return Ok(string(css));
                }
                let name = css_name(&key);
                Ok(css
                    .split(';')
                    .filter_map(|d| d.split_once(':'))
                    .rev()
                    .find(|(n, _)| n.trim() == name)
                    .map(|(_, v)| string(v.trim()))
                    .unwrap_or_else(|| {
                        if supported_style(&name) {
                            string("")
                        } else {
                            JsValue::Undefined
                        }
                    }))
            }
            NativeObject::Node(id) => {
                let node = self.document.borrow().web_node(id).map_err(error)?;
                if matches!(
                    key.as_str(),
                    "appendChild"
                        | "insertBefore"
                        | "removeChild"
                        | "cloneNode"
                        | "setAttribute"
                        | "getAttribute"
                        | "removeAttribute"
                        | "hasAttribute"
                        | "getElementsByTagName"
                        | "addEventListener"
                        | "removeEventListener"
                        | "getBoundingClientRect"
                        | "contains"
                        | "hasChildNodes"
                ) || (node.tag == "#document"
                    && matches!(
                        key.as_str(),
                        "getElementById" | "createElement" | "createElementNS" | "createTextNode"
                    ))
                {
                    return Ok(JsValue::HostFunction(key));
                }
                if (!node.tag.starts_with('#') || node.tag == "#document")
                    && matches!(
                        key.as_str(),
                        "querySelector"
                            | "querySelectorAll"
                            | "append"
                            | "prepend"
                            | "replaceChildren"
                    )
                {
                    return Ok(JsValue::HostFunction(key));
                }
                if !node.tag.starts_with('#') && matches!(key.as_str(), "matches" | "closest")
                    || node.tag != "#document" && matches!(key.as_str(), "remove" | "replaceWith")
                {
                    return Ok(JsValue::HostFunction(key));
                }
                match key.as_str() {
                    "nodeType" => Ok(JsValue::Number(match node.tag.as_str() {
                        "#document" => 9.0,
                        "#text" => 3.0,
                        _ => 1.0,
                    })),
                    "nodeName" | "tagName" => Ok(string(&node.tag.to_ascii_uppercase())),
                    "isConnected" => Ok(JsValue::Boolean(
                        self.document.borrow().web_is_connected(id),
                    )),
                    "ownerDocument" => {
                        if node.tag == "#document" {
                            Ok(JsValue::Null)
                        } else {
                            let root = self.document.borrow().web_root();
                            self.node_value(root)
                        }
                    }
                    "localName" => Ok(if node.tag.starts_with('#') {
                        JsValue::Null
                    } else {
                        string(&node.tag)
                    }),
                    "textContent" | "innerText" => {
                        Ok(string(&self.document.borrow().web_text(id).map_err(error)?))
                    }
                    "innerHTML" => Ok(string(
                        &self.document.borrow().web_inner_html(id).map_err(error)?,
                    )),
                    "nodeValue" => Ok(if node.tag == "#text" {
                        string(&node.text)
                    } else {
                        JsValue::Null
                    }),
                    "parentNode" | "parentElement" => {
                        let parent = node.parent.filter(|id| {
                            key == "parentNode"
                                || self
                                    .document
                                    .borrow()
                                    .web_node(*id)
                                    .is_ok_and(|n| !n.tag.starts_with('#'))
                        });
                        parent
                            .map(|n| self.node_value(n))
                            .unwrap_or(Ok(JsValue::Null))
                    }
                    "nextSibling"
                    | "previousSibling"
                    | "nextElementSibling"
                    | "previousElementSibling" => {
                        let mut found = None;
                        if let Some(parent) = node.parent {
                            let doc = self.document.borrow();
                            let siblings = doc.web_node(parent).map_err(error)?.children;
                            if let Some(index) = siblings.iter().position(|n| *n == id) {
                                let candidates: Box<dyn Iterator<Item = &u64>> =
                                    if key.starts_with("next") {
                                        Box::new(siblings[index + 1..].iter())
                                    } else {
                                        Box::new(siblings[..index].iter().rev())
                                    };
                                found = candidates
                                    .filter(|n| {
                                        !key.contains("Element")
                                            || doc
                                                .web_node(**n)
                                                .is_ok_and(|n| !n.tag.starts_with('#'))
                                    })
                                    .copied()
                                    .next();
                            }
                        }
                        found
                            .map(|n| self.node_value(n))
                            .unwrap_or(Ok(JsValue::Null))
                    }
                    "firstChild" | "lastChild" => {
                        let n = if key == "firstChild" {
                            node.children.first()
                        } else {
                            node.children.last()
                        };
                        n.map(|n| self.node_value(*n)).unwrap_or(Ok(JsValue::Null))
                    }
                    "firstElementChild" | "lastElementChild" | "childElementCount" => {
                        let children: Vec<_> = node
                            .children
                            .iter()
                            .copied()
                            .filter(|id| {
                                self.document
                                    .borrow()
                                    .web_node(*id)
                                    .is_ok_and(|n| !n.tag.starts_with('#'))
                            })
                            .collect();
                        if key == "childElementCount" {
                            Ok(JsValue::Number(children.len() as f64))
                        } else {
                            let child = if key == "firstElementChild" {
                                children.first()
                            } else {
                                children.last()
                            };
                            child
                                .map(|&n| self.node_value(n))
                                .unwrap_or(Ok(JsValue::Null))
                        }
                    }
                    "classList" if !node.tag.starts_with('#') => {
                        let list = self.allocate(NativeObject::ClassList(id))?;
                        self.set_property(object, key, list.clone())?;
                        Ok(list)
                    }
                    "children" | "childNodes" => self.collection(id, "", key == "children"),
                    "style" => {
                        if let Some(id) = self.style_objects.get(&id) {
                            return Ok(JsValue::HostObject(*id));
                        }
                        let value = self.allocate(NativeObject::Style(id))?;
                        if let JsValue::HostObject(style) = value {
                            self.style_objects.insert(id, style);
                        }
                        Ok(value)
                    }
                    "body" | "head" | "documentElement" if node.tag == "#document" => {
                        let tag = if key == "documentElement" {
                            "html"
                        } else {
                            &key
                        };
                        let value = self
                            .document
                            .borrow()
                            .web_elements(id, tag)
                            .map_err(error)?
                            .first()
                            .copied();
                        value
                            .map(|n| self.node_value(n))
                            .unwrap_or(Ok(JsValue::Null))
                    }
                    "readyState" if node.tag == "#document" => Ok(string(self.ready_state)),
                    "location" if node.tag == "#document" => self.allocate(NativeObject::Location),
                    "checked" if node.tag == "input" => Ok(JsValue::Boolean(node.checked)),
                    "type" if node.tag == "input" => Ok(string(
                        self.document.borrow().web_input_type(id).map_err(error)?,
                    )),
                    "type" if node.tag == "script" => Ok(string(
                        node.attributes
                            .get("type")
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "noModule" if node.tag == "script" => {
                        Ok(JsValue::Boolean(node.attributes.contains_key("nomodule")))
                    }
                    "value" if node.tag == "input" => Ok(string(
                        &self.document.borrow().web_input_value(id).map_err(error)?,
                    )),
                    "defaultValue" if node.tag == "input" => Ok(string(
                        node.attributes
                            .get("value")
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "placeholder" if node.tag == "input" => Ok(string(
                        node.attributes
                            .get("placeholder")
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "required" | "multiple" | "readOnly" | "disabled" if node.tag == "input" => {
                        let attribute = if key == "readOnly" { "readonly" } else { &key };
                        Ok(JsValue::Boolean(node.attributes.contains_key(attribute)))
                    }
                    "validity" if node.tag == "input" => {
                        if let Some(object) = self.validity_objects.get(&id) {
                            return Ok(JsValue::HostObject(*object));
                        }
                        let value = self.allocate(NativeObject::InputValidity(id))?;
                        if let JsValue::HostObject(object) = value {
                            self.validity_objects.insert(id, object);
                        }
                        Ok(value)
                    }
                    "willValidate" if node.tag == "input" => Ok(JsValue::Boolean(
                        self.document
                            .borrow()
                            .web_input_validity(id)
                            .map_err(error)?
                            .will_validate,
                    )),
                    "validationMessage" if node.tag == "input" => Ok(string(
                        &self
                            .document
                            .borrow()
                            .web_input_validity(id)
                            .map_err(error)?
                            .validation_message,
                    )),
                    "setCustomValidity" if node.tag == "input" => Ok(JsValue::HostFunction(key)),
                    "className" => Ok(string(
                        node.attributes
                            .get("class")
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "id" | "title" | "value" | "name" => Ok(string(
                        node.attributes
                            .get(&key)
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "naturalWidth" | "naturalHeight" if node.tag == "img" => {
                        Ok(JsValue::Number(self.images.get(&id).map_or(0, |image| {
                            if key == "naturalWidth" {
                                image.width
                            } else {
                                image.height
                            }
                        }) as f64))
                    }
                    "complete" if node.tag == "img" => Ok(JsValue::Boolean(
                        self.images.get(&id).is_none_or(|image| image.complete),
                    )),
                    "width" | "height" if node.tag == "img" => {
                        let natural = self.images.get(&id).map_or(0, |image| {
                            if key == "width" {
                                image.width
                            } else {
                                image.height
                            }
                        }) as f64;
                        let attribute = node
                            .attributes
                            .get(&key)
                            .and_then(|s| s.parse::<u32>().ok())
                            .map(f64::from);
                        Ok(JsValue::Number(attribute.unwrap_or(natural)))
                    }
                    "src" if node.tag == "img" => Ok(string(
                        &self
                            .images
                            .get(&id)
                            .map(|image| image.src.clone())
                            .unwrap_or_else(|| {
                                node.attributes.get("src").cloned().unwrap_or_default()
                            }),
                    )),
                    "src" | "href" => Ok(string(
                        node.attributes
                            .get(&key)
                            .map(String::as_str)
                            .unwrap_or_default(),
                    )),
                    "colSpan" => Ok(JsValue::Number(
                        node.attributes
                            .get("colspan")
                            .and_then(|v| v.parse::<u32>().ok())
                            .unwrap_or(1)
                            .max(1) as f64,
                    )),
                    _ => Ok(JsValue::Undefined),
                }
            }
        }
    }
    fn set(&mut self, object: u64, key: &[u16], value: JsValue) -> Result<(), JsException> {
        let key = property_key(key)?;
        match self
            .objects
            .get(&object)
            .cloned()
            .ok_or_else(|| error("stale DOM object"))?
        {
            NativeObject::ClassList(node) if key == "value" => {
                self.document
                    .borrow_mut()
                    .web_set_attribute(node, "class", Some(&text(&value)?))
                    .map_err(error)?;
                self.dirty.set(true);
                Ok(())
            }
            NativeObject::ClassList(_) | NativeObject::NodeList(_)
                if key == "length" || collection_index(&key).is_some() =>
            {
                Err(JsException::type_error(
                    "DOM collection indices and length are read-only",
                ))
            }
            NativeObject::InputValidity(_)
                if matches!(
                    key.as_str(),
                    "valueMissing" | "typeMismatch" | "customError" | "valid"
                ) =>
            {
                Err(JsException::type_error(
                    "ValidityState fields are read-only",
                ))
            }
            NativeObject::Style(id) => {
                let value = text(&value)?;
                let css = if key == "cssText" {
                    value
                } else {
                    let name = css_name(&key);
                    let old = self
                        .document
                        .borrow()
                        .web_node(id)
                        .map_err(error)?
                        .attributes
                        .get("style")
                        .cloned()
                        .unwrap_or_default();
                    format!("{old};{name}:{value}")
                };
                self.document
                    .borrow_mut()
                    .web_set_attribute(id, "style", Some(&css))
                    .map_err(error)?;
                self.dirty.set(true);
                Ok(())
            }
            NativeObject::Node(id) => {
                let is_input = self.document.borrow().web_node(id).map_err(error)?.tag == "input";
                match key.as_str() {
                    "noModule"
                        if self.document.borrow().web_node(id).map_err(error)?.tag == "script" =>
                    {
                        self.document
                            .borrow_mut()
                            .web_set_attribute(id, "nomodule", value.is_truthy().then_some(""))
                            .map_err(error)?;
                    }
                    "classList"
                        if !self
                            .document
                            .borrow()
                            .web_node(id)
                            .map_err(error)?
                            .tag
                            .starts_with('#') =>
                    {
                        self.document
                            .borrow_mut()
                            .web_set_attribute(id, "class", Some(&text(&value)?))
                            .map_err(error)?;
                    }
                    "validity" | "willValidate" | "validationMessage" if is_input => {
                        return Err(JsException::type_error(
                            "input validation properties are read-only",
                        ));
                    }
                    "value" if is_input => {
                        let value = if matches!(value, JsValue::Null) {
                            String::new()
                        } else {
                            text(&value)?
                        };
                        self.document
                            .borrow_mut()
                            .web_set_input_value(id, &value)
                            .map_err(error)?;
                    }
                    "defaultValue" | "placeholder" if is_input => {
                        let attr = if key == "defaultValue" {
                            "value"
                        } else {
                            "placeholder"
                        };
                        self.document
                            .borrow_mut()
                            .web_set_attribute(id, attr, Some(&text(&value)?))
                            .map_err(error)?;
                    }
                    "required" | "multiple" | "readOnly" | "disabled" if is_input => {
                        let attr = if key == "readOnly" { "readonly" } else { &key };
                        self.document
                            .borrow_mut()
                            .web_set_attribute(id, attr, value.is_truthy().then_some(""))
                            .map_err(error)?;
                    }
                    "textContent" | "innerText" | "nodeValue" => self
                        .document
                        .borrow_mut()
                        .web_set_text(id, &text(&value)?)
                        .map_err(error)?,
                    "innerHTML" => self
                        .document
                        .borrow_mut()
                        .web_set_inner_html(id, &text(&value)?)
                        .map_err(error)?,
                    "checked" => self
                        .document
                        .borrow_mut()
                        .web_set_checked(id, value.is_truthy())
                        .map_err(error)?,
                    "width" | "height"
                        if self.document.borrow().web_node(id).map_err(error)?.tag == "img" =>
                    {
                        let number = value.as_number().ok_or_else(|| {
                            JsException::type_error("image dimensions require numbers")
                        })?;
                        if !number.is_finite() || !(0.0..=16384.0).contains(&number) {
                            return Err(error("image dimension exceeds 16384 CSS pixels"));
                        }
                        self.document
                            .borrow_mut()
                            .web_set_attribute(id, &key, Some(&(number.trunc() as u32).to_string()))
                            .map_err(error)?;
                    }
                    "id" | "title" | "className" | "value" | "name" | "type" | "src" | "href"
                    | "colSpan" => {
                        let attr = match key.as_str() {
                            "className" => "class",
                            "colSpan" => "colspan",
                            _ => &key,
                        };
                        self.document
                            .borrow_mut()
                            .web_set_attribute(id, attr, Some(&text(&value)?))
                            .map_err(error)?;
                        if key == "src" {
                            let node = self.document.borrow().web_node(id).map_err(error)?;
                            if node.tag == "script" {
                                self.request_node(id)?;
                            } else if node.tag == "img" {
                                self.request_image(id)?;
                            }
                        }
                    }
                    _ => {
                        if key == "onclick" {
                            self.document
                                .borrow_mut()
                                .web_set_clickable(
                                    id,
                                    !matches!(value, JsValue::Null | JsValue::Undefined),
                                )
                                .map_err(error)?;
                            self.dirty.set(true);
                        }
                        return self.set_property(object, key, value);
                    }
                }
                self.dirty.set(true);
                Ok(())
            }
            _ => self.set_property(object, key, value),
        }
    }
    fn delete(&mut self, object: u64, key: &[u16]) -> Result<bool, JsException> {
        self.properties.remove(&(object, property_key(key)?));
        Ok(true)
    }
    fn keys(&mut self, object: u64) -> Result<Vec<Vec<u16>>, JsException> {
        let count = match self.objects.get(&object).cloned() {
            Some(NativeObject::NodeList(nodes)) => nodes.len(),
            Some(NativeObject::ClassList(_)) => self.class_tokens(object)?.1.len(),
            Some(NativeObject::Collection { .. }) => self.collection_nodes(object)?.len(),
            _ => 0,
        };
        let mut keys = (0..count)
            .map(|index| index.to_string())
            .collect::<Vec<_>>();
        keys.extend(
            self.properties
                .keys()
                .filter(|(id, key)| {
                    *id == object && !collection_index(key).is_some_and(|index| index < count)
                })
                .map(|(_, key)| key.clone()),
        );
        self.work_units.set(
            self.work_units
                .get()
                .saturating_add(keys.iter().map(|key| key.len() as u64 + 1).sum::<u64>()),
        );
        Ok(keys
            .into_iter()
            .map(|key| key.encode_utf16().collect())
            .collect())
    }
}
fn collection_index(key: &str) -> Option<usize> {
    key.parse::<usize>()
        .ok()
        .filter(|index| index.to_string() == key)
}
fn css_name(key: &str) -> String {
    let mut result = String::new();
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            result.push('-');
            result.push(c.to_ascii_lowercase());
        } else {
            result.push(c);
        }
    }
    result
}
fn supported_style(name: &str) -> bool {
    matches!(
        name,
        "display"
            | "visibility"
            | "width"
            | "height"
            | "color"
            | "background-color"
            | "font-size"
            | "font-weight"
            | "text-align"
            | "padding"
            | "margin"
            | "border"
            | "overflow"
    )
}

// The measurement callback is borrowed only for the native frame call. A DOM
// geometry read can synchronously flush layout without recursively running JS.
struct MeasuredHost<'a, 'b> {
    host: &'a mut WebHost,
    measure: &'a mut StyledTextMeasurer<'b>,
}
impl JsHost for MeasuredHost<'_, '_> {
    fn take_charged_units(&mut self) -> u64 {
        self.host.take_charged_units()
    }
    fn take_external_active_time(&mut self) -> Duration {
        self.host.take_external_active_time()
    }

    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        if name == "getBoundingClientRect" {
            let viewport = self.host.viewport.get();
            self.host
                .document
                .borrow_mut()
                .layout_styled(viewport[2], viewport[3], self.measure)
                .map_err(error)?;
            let stats = self.host.document.borrow().css_statistics();
            self.host
                .work_units
                .set(self.host.work_units.get().saturating_add(
                    (stats.nodes + stats.candidates + stats.matching_work_units) as u64,
                ));
        }
        self.host.call(name, this, args)
    }
    fn construct(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue, JsException> {
        self.host.construct(name, args)
    }
    fn get_key(&mut self, object: u64, key: &JsPropertyKey) -> Result<JsValue, JsException> {
        self.host.get_key(object, key)
    }
    fn set_key(
        &mut self,
        object: u64,
        key: &JsPropertyKey,
        value: JsValue,
    ) -> Result<(), JsException> {
        self.host.set_key(object, key, value)
    }
    fn delete_key(&mut self, object: u64, key: &JsPropertyKey) -> Result<bool, JsException> {
        self.host.delete_key(object, key)
    }
    fn own_keys(&mut self, object: u64) -> Result<Vec<JsPropertyKey>, JsException> {
        self.host.own_keys(object)
    }
    fn get(&mut self, object: u64, key: &[u16]) -> Result<JsValue, JsException> {
        self.host.get(object, key)
    }
    fn set(&mut self, object: u64, key: &[u16], value: JsValue) -> Result<(), JsException> {
        self.host.set(object, key, value)
    }
    fn delete(&mut self, object: u64, key: &[u16]) -> Result<bool, JsException> {
        self.host.delete(object, key)
    }
    fn keys(&mut self, object: u64) -> Result<Vec<Vec<u16>>, JsException> {
        self.host.keys(object)
    }
    fn roots(&self) -> Vec<JsValue> {
        self.host.roots()
    }
    fn compile(
        &mut self,
        source: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsProgram, JsException> {
        self.host.compile(source, url)
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.host.compile_function(parameters, body, url)
    }
    fn compile_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.host.compile_generator_function(parameters, body, url)
    }
    fn compile_async_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.host.compile_async_function(parameters, body, url)
    }
    fn compile_async_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.host
            .compile_async_generator_function(parameters, body, url)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<rustscript_vm::js::JsProgram, JsException> {
        self.host.compile_eval(source, url, inherited_strict)
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &rustscript_vm::js::JsEvalContext,
    ) -> Result<rustscript_vm::js::JsProgram, JsException> {
        self.host.compile_eval_context(source, url, context)
    }
}

#[cfg(test)]
#[path = "javascript_host_tests.rs"]
mod host_tests;

enum DynamicFunctionKind {
    Ordinary,
    Generator,
    Async,
    AsyncGenerator,
}

impl WebHost {
    fn compile_dynamic_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
        kind: DynamicFunctionKind,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        let compiler = match kind {
            DynamicFunctionKind::Ordinary => rustscript_js::compile_function_profiled,
            DynamicFunctionKind::Generator => rustscript_js::compile_generator_function_profiled,
            DynamicFunctionKind::Async => rustscript_js::compile_async_function_profiled,
            DynamicFunctionKind::AsyncGenerator => {
                rustscript_js::compile_async_generator_function_profiled
            }
        };
        let (compiled, profile) = compiler(
            url,
            parameters,
            body,
            self.trust,
            rustscript_js::CompileLimits::default(),
        );
        self.external_active_time = self
            .external_active_time
            .saturating_add(profile.worker_active_time);
        let units = parameters
            .iter()
            .fold(body.len(), |sum, value| sum.saturating_add(value.len()));
        self.work_units.set(
            self.work_units
                .get()
                .saturating_add(units.saturating_mul(2).div_ceil(16) as u64),
        );
        let stage = profile.phases.last().map(|entry| entry.phase);
        compiled.map_err(|error| match error.kind {
            rustscript_js::DiagnosticKind::Resource | rustscript_js::DiagnosticKind::Internal => {
                JsException::resource(error.to_string())
            }
            rustscript_js::DiagnosticKind::Syntax
                if matches!(
                    stage,
                    Some(
                        rustscript_js::CompilePhase::Parser | rustscript_js::CompilePhase::Semantic
                    )
                ) =>
            {
                JsException::syntax_error(error.to_string())
            }
            // A lowering rejection must not be caught as a successful grammar probe.
            _ => JsException::unsupported(error.to_string()),
        })
    }
}
