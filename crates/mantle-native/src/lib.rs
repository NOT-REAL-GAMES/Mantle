//! Document-owned Rustscript runtime. The C ABI is a trusted native embedding
//! boundary, never a guest FFI. All calls for one handle must stay on one thread.
use mantle_engine::{Document, StyledTextMeasurer, TextMeasurer, TextStyle};
pub use mantle_renderer::*;
use rustscript_compiler::{CompileLimits, compile_with_host_defaults};
use rustscript_vm::bytecode::{Constant, HostSignature, Op, Program, Type, standard_hosts};
use rustscript_vm::{CompletionId, Host, HostResult, HostValue, Limits, StandardHost, Step, Vm};
use serde_json::{Value as Json, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::{Duration, Instant};
use url::Url;

const MAX_EVENTS: usize = 64;
const MAX_TEXT: usize = 8192;
const MAX_DIAGNOSTICS: usize = 64;
mod javascript;
#[cfg(test)]
mod javascript_tests;
#[cfg(test)]
mod module_tests;
mod spatial;
pub use spatial::*;
mod text_decode;
pub use text_decode::*;
mod resources;
mod test262;
pub use resources::{mantle_native_active, mantle_native_resources};
pub use test262::mantle_test262_snapshot;

fn event_type() -> Type {
    Type::Record(vec![
        ("key".into(), Type::String),
        ("kind".into(), Type::String),
        ("target".into(), Type::Number),
        ("value".into(), Type::String),
    ])
}
fn browser_signatures() -> Vec<HostSignature> {
    let mut hosts: Vec<_> = standard_hosts()
        .into_iter()
        .filter(|s| !s.name.starts_with("diagnostic."))
        .collect();
    for (name, params, result, is_async) in [
        ("ui.find", vec![Type::String], Type::Number, false),
        (
            "ui.setText",
            vec![Type::Number, Type::String],
            Type::Void,
            false,
        ),
        (
            "ui.setClass",
            vec![Type::Number, Type::String],
            Type::Void,
            false,
        ),
        (
            "ui.setValue",
            vec![Type::Number, Type::String],
            Type::Void,
            false,
        ),
        ("ui.getValue", vec![Type::Number], Type::String, false),
        ("ui.nextEvent", vec![], event_type(), true),
        ("text.number", vec![Type::Number], Type::String, false),
        (
            "text.concat",
            vec![Type::String, Type::String],
            Type::String,
            false,
        ),
    ] {
        hosts.push(HostSignature {
            name: name.into(),
            params,
            result,
            is_async,
        });
    }
    hosts.extend(spatial::signatures());
    hosts
}

struct DocumentHost {
    document: Rc<RefCell<Document>>,
    dirty: Rc<Cell<bool>>,
    viewport: Rc<Cell<[f32; 4]>>,
    console: StandardHost,
    events: VecDeque<HostValue>,
    waiters: VecDeque<CompletionId>,
    timers: HashMap<CompletionId, Instant>,
    ready: Vec<(CompletionId, Result<HostValue, String>)>,
}
impl DocumentHost {
    fn new(
        document: Rc<RefCell<Document>>,
        dirty: Rc<Cell<bool>>,
        viewport: Rc<Cell<[f32; 4]>>,
    ) -> Self {
        Self {
            document,
            dirty,
            viewport,
            console: StandardHost::new(),
            events: VecDeque::new(),
            waiters: VecDeque::new(),
            timers: HashMap::new(),
            ready: Vec::new(),
        }
    }
    fn push_event(&mut self, node: u64, kind: &str, value: &str, key: &str) -> Result<(), String> {
        if !self.document.borrow().element_exists(node) {
            return Err("stale or foreign event target".into());
        }
        if !["click", "input", "keydown", "change"].contains(&kind) {
            return Err("unsupported event kind".into());
        }
        if value.len() > MAX_TEXT || key.len() > 64 {
            return Err("event text limit exceeded".into());
        }
        if value.contains('\0') || key.contains('\0') {
            return Err("native input cannot contain NUL".into());
        }
        if self.waiters.is_empty() && self.events.len() >= MAX_EVENTS {
            return Err("input event queue limit exceeded".into());
        }
        if kind == "input" || kind == "change" {
            if !self.document.borrow().web_input_user_editable(node)? {
                return Err("input is disabled or read-only".into());
            }
            self.document.borrow_mut().set_value(node, value)?;
            self.dirty.set(true);
        }
        let value = if matches!(kind, "input" | "change") {
            self.document.borrow().web_input_value(node)?
        } else {
            value.to_owned()
        };
        let event = HostValue::Record(vec![
            ("key".into(), HostValue::String(key.into())),
            ("kind".into(), HostValue::String(kind.into())),
            ("target".into(), HostValue::Number(node as f64)),
            ("value".into(), HostValue::String(value)),
        ]);
        if let Some(id) = self.waiters.pop_front() {
            self.ready.push((id, Ok(event)));
        } else {
            if self.events.len() >= MAX_EVENTS {
                return Err("input event queue limit exceeded".into());
            }
            self.events.push_back(event);
        }
        Ok(())
    }
    fn next_wake_ms(&self) -> Option<f64> {
        self.timers
            .values()
            .min()
            .map(|due| due.saturating_duration_since(Instant::now()).as_secs_f64() * 1000.0)
    }
    fn node(value: f64) -> Result<u64, String> {
        if !value.is_finite()
            || value.fract() != 0.0
            || !(1.0..=9_007_199_254_740_991.0).contains(&value)
        {
            return Err("invalid document element handle".into());
        }
        Ok(value as u64)
    }
}
impl Host for DocumentHost {
    fn signatures(&self) -> Vec<HostSignature> {
        browser_signatures()
    }
    fn call(
        &mut self,
        signature: &HostSignature,
        args: &[HostValue],
        id: CompletionId,
    ) -> Result<HostResult, String> {
        let ready = |value| Ok(HostResult::Ready(value));
        if matches!(signature.name.as_str(), "ui.vrel" | "ui.drel" | "ui.erel") {
            if self.dirty.get() {
                return Err("relative geometry is stale after a document change; request it after the next layout".into());
            }
            return ready(spatial::query_host(
                &self.document.borrow(),
                self.viewport.get(),
                &signature.name,
                args,
            )?);
        }
        match (signature.name.as_str(), args) {
            ("ui.find", [HostValue::String(name)]) => {
                let node = self
                    .document
                    .borrow()
                    .find(name)
                    .ok_or_else(|| format!("element #{name} was not found"))?;
                ready(HostValue::Number(node as f64))
            }
            (
                name @ ("ui.setText" | "ui.setClass" | "ui.setValue"),
                [HostValue::Number(node), HostValue::String(text)],
            ) => {
                if text.len() > MAX_TEXT {
                    return Err("UI text limit exceeded".into());
                }
                if text.contains('\0') {
                    return Err("native UI text cannot contain NUL".into());
                }
                let node = Self::node(*node)?;
                let mut document = self.document.borrow_mut();
                match name {
                    "ui.setText" => document.set_text(node, text)?,
                    "ui.setClass" => document.set_class(node, text)?,
                    _ => document.set_value(node, text)?,
                }
                self.dirty.set(true);
                ready(HostValue::Void)
            }
            ("ui.getValue", [HostValue::Number(node)]) => ready(HostValue::String(
                self.document.borrow().get_value(Self::node(*node)?)?,
            )),
            ("ui.nextEvent", []) => {
                if let Some(event) = self.events.pop_front() {
                    ready(event)
                } else {
                    if self.waiters.len() >= MAX_EVENTS {
                        return Err("event waiter limit exceeded".into());
                    }
                    self.waiters.push_back(id);
                    Ok(HostResult::Pending)
                }
            }
            ("sleep", [HostValue::Number(ms)]) => {
                if !ms.is_finite() || !(0.0..=30_000.0).contains(ms) {
                    return Err("sleep duration must be 0 to 30000 milliseconds".into());
                }
                self.timers
                    .insert(id, Instant::now() + Duration::from_secs_f64(ms / 1000.0));
                Ok(HostResult::Pending)
            }
            ("text.number", [HostValue::Number(number)]) => {
                ready(HostValue::String(number.to_string()))
            }
            ("text.concat", [HostValue::String(a), HostValue::String(b)]) => {
                if a.len().saturating_add(b.len()) > MAX_TEXT {
                    return Err("text concatenation limit exceeded".into());
                }
                ready(HostValue::String(format!("{a}{b}")))
            }
            ("console.log" | "console.write", _) => self.console.call(signature, args, id),
            _ => Err("host operation is unavailable in this document".into()),
        }
    }
    fn poll(&mut self) -> Vec<(CompletionId, Result<HostValue, String>)> {
        let now = Instant::now();
        let mut ready = std::mem::take(&mut self.ready);
        self.timers.retain(|id, due| {
            if *due <= now {
                ready.push((*id, Ok(HostValue::Void)));
                false
            } else {
                true
            }
        });
        ready
    }
    fn cancel(&mut self, id: CompletionId) {
        self.waiters.retain(|other| *other != id);
        self.timers.remove(&id);
        self.ready.retain(|(other, _)| *other != id);
    }
}

struct Browser {
    document: Option<Rc<RefCell<Document>>>,
    host: Option<DocumentHost>,
    vm: Option<Vm>,
    pending_program: Option<Program>,
    script_installed: bool,
    dirty: Rc<Cell<bool>>,
    diagnostics: Vec<String>,
    dimensions: (f32, f32),
    state: &'static str,
    generation: u64,
    viewport: Rc<Cell<[f32; 4]>>,
    geometry_script: bool,
    javascript: Option<javascript::Javascript>,
    last_javascript_statistics: Json,
    test262: Option<test262::Session>,
    native_resources: Option<resources::NativeResources>,
    native_active: bool,
}
impl Browser {
    fn new() -> Self {
        Self {
            document: None,
            host: None,
            vm: None,
            pending_program: None,
            script_installed: false,
            dirty: Rc::new(Cell::new(false)),
            diagnostics: Vec::new(),
            dimensions: (0.0, 0.0),
            state: "finished",
            generation: 0,
            viewport: Rc::new(Cell::new([0.0; 4])),
            geometry_script: false,
            javascript: None,
            last_javascript_statistics: Json::Null,
            test262: None,
            native_resources: None,
            native_active: true,
        }
    }
    fn cancel(&mut self) {
        self.test262 = None;
        if let Some(js) = &self.javascript {
            self.last_javascript_statistics = js.statistics();
        }
        if let (Some(vm), Some(host)) = (&mut self.vm, &mut self.host) {
            vm.cancel(host);
        }
        self.vm = None;
        self.pending_program = None;
        self.host = None;
        self.geometry_script = false;
        self.javascript = None;
    }
    fn diagnostic(&mut self, message: impl Into<String>) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics
                .push(message.into().chars().take(1024).collect());
        }
    }
    fn fail_javascript(&mut self, error: String) {
        self.cancel();
        self.state = "error";
        self.diagnostic(error);
        // A failed script must not keep the HTML parser's visible frontier
        // closed. Reveal static markup while preserving the explicit failure.
        let finished = self
            .document
            .as_ref()
            .map(|document| document.borrow_mut().finish_parser());
        if let Some(Err(error)) = finished {
            self.diagnostic(error);
        }
        self.dirty.set(true);
    }
    fn open(&mut self, url: &str, html: &str) -> Result<Json, String> {
        self.cancel();
        self.script_installed = false;
        self.last_javascript_statistics = Json::Null;
        self.document = None;
        self.diagnostics.clear();
        self.state = "finished";
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or("document generation exhausted")?;
        let parsed = Url::parse(url).map_err(|_| "invalid document URL")?;
        if !matches!(parsed.scheme(), "https" | "mantle") {
            return Err("only HTTPS and bundled fixture documents are supported".into());
        }
        let document = Document::parse(url, html)?;
        let mut resources = document.resources();
        let document = Rc::new(RefCell::new(document));
        self.document = Some(document.clone());
        if parsed.as_str() == test262::FIXTURE {
            self.test262 = Some(
                self.native_resources
                    .as_ref()
                    .map_or_else(test262::Session::new, |roots| {
                        roots.test262_session(self.native_active)
                    }),
            );
        }
        self.viewport
            .set([0.0, 0.0, self.dimensions.0, self.dimensions.1]);
        self.host = Some(DocumentHost::new(
            document.clone(),
            self.dirty.clone(),
            self.viewport.clone(),
        ));
        if !document.borrow().web_scripts().is_empty() {
            let trust = if parsed.scheme() == "mantle" {
                rustscript_js::SourceTrust::TrustedFixture
            } else {
                rustscript_js::SourceTrust::UntrustedDocument
            };
            match javascript::Javascript::new(
                document.clone(),
                self.dirty.clone(),
                self.viewport.clone(),
                trust,
            ) {
                Ok(javascript) => {
                    self.javascript = Some(javascript);
                    self.state = "runnable";
                }
                Err(error) => {
                    self.fail_javascript(error);
                    resources.retain(|resource| {
                        !matches!(
                            resource.kind.as_str(),
                            "javascript" | "javascript-module" | "rustscript"
                        )
                    });
                }
            }
        }
        self.document = Some(document);
        self.dirty.set(true);
        Ok(json!({"generation":self.generation,"resources":resources}))
    }
    fn style(&mut self, url: Option<&str>, css: &str) -> Result<(), String> {
        let document = self.document.as_ref().ok_or("no active document")?;
        // Failed installation can rebuild the previous rule set while rolling
        // back, which invalidates its geometry snapshot as well.
        self.dirty.set(true);
        if let Some(url) = url {
            document.borrow_mut().add_stylesheet_for(url, css)?;
        } else {
            document.borrow_mut().add_stylesheet(css)?;
        }
        Ok(())
    }
    fn script(&mut self, source: &str) -> Result<(), String> {
        if self.state == "error" {
            return Err("document execution has failed; navigate to start a new runtime".into());
        }
        if self.script_installed {
            return Err("only one script entry is permitted per document".into());
        }
        if self.document.is_none() {
            return Err("no active document".into());
        }
        let program = compile_with_host_defaults(
            source,
            browser_signatures(),
            CompileLimits::default(),
            &[
                ("ui.vrel".into(), vec![Constant::String(String::new())]),
                ("ui.erel".into(), vec![Constant::String(String::new())]),
            ],
        )
        .map_err(|e| {
            format!(
                "Rustscript bytes {}..{}: {}",
                e.span.start, e.span.end, e.message
            )
        })?;
        self.geometry_script = program.functions.iter().flat_map(|f| &f.code).any(|instruction| {
            matches!(instruction.op, Op::HostCall { host, .. } if matches!(program.hosts[host].name.as_str(), "ui.vrel" | "ui.erel" | "ui.drel"))
        });
        // Native loading, scene activation and the first GPU paint can delay the
        // first valid frame. Start every document's unchanged execution budget
        // immediately before its first step, after any required geometry layout.
        self.pending_program = Some(program);
        self.script_installed = true;
        self.state = "runnable";
        Ok(())
    }
    fn new_page_vm(program: &Program) -> Result<Vm, String> {
        Vm::new_document(
            program,
            Limits {
                fuel: 200_000,
                quantum: 1024,
                max_frames: 128,
                max_tasks: 128,
                max_heap_bytes: 8 * 1024 * 1024,
                max_registers: 20_000,
                max_wall_time: Duration::from_millis(250),
            },
        )
        .map_err(|error| error.to_string())
    }
    fn event(&mut self, node: u64, kind: &str, value: &str, key: &str) -> Result<(), String> {
        if !["click", "input", "keydown", "change"].contains(&kind)
            || value.len() > MAX_TEXT
            || key.len() > 64
            || value.contains('\0')
            || key.contains('\0')
        {
            return Err("invalid native event".into());
        }
        let document = self.document.as_ref().ok_or("no active document")?;
        if !document.borrow().element_exists(node) {
            return Err("stale or foreign event target".into());
        }
        if let Some(session) = &mut self.test262
            && session.event(&document.borrow(), node, kind)
        {
            self.dirty.set(true);
            return Ok(());
        }
        if matches!(kind, "input" | "change") && !document.borrow().web_input_user_editable(node)? {
            return Err("input is disabled or read-only".into());
        }
        let mut target = node;
        if kind == "click" {
            let snapshot = document.borrow().web_node(node)?;
            if snapshot.tag == "label" {
                if let Some(id) = snapshot
                    .attributes
                    .get("for")
                    .and_then(|id| document.borrow().find(id))
                {
                    target = id;
                } else if let Some(id) = document.borrow().web_elements(node, "input")?.first() {
                    target = *id;
                }
            }
            let snapshot = document.borrow().web_node(target)?;
            if matches!(snapshot.tag.as_str(), "input" | "button")
                && document.borrow().web_input_disabled(target)?
            {
                return Ok(());
            }
            if snapshot.tag == "input"
                && snapshot
                    .attributes
                    .get("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
            {
                document
                    .borrow_mut()
                    .web_set_checked(target, !snapshot.checked)?;
                self.dirty.set(true);
            }
        }
        if let Some(js) = &mut self.javascript {
            if matches!(kind, "input" | "change") {
                document.borrow_mut().set_value(node, value)?;
                self.dirty.set(true);
            }
            js.event(target, kind, key)?;
            self.state = "runnable";
            return Ok(());
        }
        if (self.vm.is_none() && self.pending_program.is_none())
            || matches!(self.state, "finished" | "error")
        {
            let document = self.document.as_ref().ok_or("no active document")?;
            if !document.borrow().element_exists(node) {
                return Err("stale or foreign event target".into());
            }
            if value.len() > MAX_TEXT {
                return Err("event text limit exceeded".into());
            }
            if value.contains('\0') || key.contains('\0') {
                return Err("native input cannot contain NUL".into());
            }
            if matches!(kind, "input" | "change") {
                document.borrow_mut().set_value(node, value)?;
                self.dirty.set(true);
            }
            return Ok(());
        }
        self.host
            .as_mut()
            .ok_or("no active document")?
            .push_event(node, kind, value, key)?;
        self.state = "runnable";
        Ok(())
    }
    fn abandon(&mut self) {
        self.cancel();
        self.script_installed = false;
        self.last_javascript_statistics = Json::Null;
        self.document = None;
        self.state = "finished";
        self.dirty.set(true);
        self.diagnostics.clear();
    }
    fn native_work_active(&self) -> bool {
        self.test262
            .as_ref()
            .is_some_and(test262::Session::work_active)
    }
    fn frame(
        &mut self,
        width: f32,
        height: f32,
        measure: &mut TextMeasurer<'_>,
    ) -> Result<Json, String> {
        self.frame_styled(width, height, &mut |text, style, available| {
            measure(text, style.font_size, style.bold, available)
        })
    }
    fn frame_styled(
        &mut self,
        width: f32,
        height: f32,
        measure: &mut StyledTextMeasurer<'_>,
    ) -> Result<Json, String> {
        if !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
            || width > 16384.0
            || height > 16384.0
        {
            return Err("invalid viewport dimensions".into());
        }
        if self.dimensions != (width, height) {
            self.dirty.set(true);
            self.dimensions = (width, height);
            let old = self.viewport.get();
            self.viewport.set([old[0], old[1], width, height]);
        }
        // Geometry-reading page programs need a finalized snapshot before their
        // first query. Mutations invalidate it; querying again before layout is
        // explicitly rejected instead of recursively laying out inside the VM.
        let mut scene = None;
        if let (Some(session), Some(document)) = (&mut self.test262, &self.document)
            && session.paint(&mut document.borrow_mut())?
        {
            self.dirty.set(true);
        }
        if self.geometry_script
            && self.dirty.get()
            && let Some(document) = &self.document
        {
            let laid_out = document.borrow_mut().layout_styled(width, height, measure);
            match laid_out {
                Ok(laid_out) => scene = Some(laid_out),
                Err(error) => {
                    self.dirty.set(true);
                    self.cancel();
                    self.state = "error";
                    return Err(error);
                }
            }
            self.dirty.set(false);
        }
        if let Some(program) = self.pending_program.take() {
            match Self::new_page_vm(&program) {
                Ok(vm) => self.vm = Some(vm),
                Err(error) => {
                    self.cancel();
                    self.state = "error";
                    return Err(error);
                }
            }
        }
        if let Some(js) = &mut self.javascript {
            let failure = match js.pump(measure) {
                Ok(state) => {
                    self.state = state;
                    None
                }
                Err(error) => Some(error),
            };
            self.last_javascript_statistics = self
                .javascript
                .as_ref()
                .map(|js| js.statistics())
                .unwrap_or(Json::Null);
            let messages = self
                .javascript
                .as_mut()
                .map(|js| js.diagnostics())
                .unwrap_or_default();
            for message in messages {
                self.diagnostic(message);
            }
            if let Some(error) = failure {
                self.fail_javascript(error);
            }
        }
        if self.state != "finished"
            && self.state != "error"
            && let (Some(vm), Some(host)) = (&mut self.vm, &mut self.host)
        {
            for _ in 0..8 {
                match vm.step(host) {
                    Ok(Step::Runnable) => self.state = "runnable",
                    Ok(Step::Waiting) => {
                        self.state = "waiting";
                        break;
                    }
                    Ok(Step::Finished(_)) => {
                        self.state = "finished";
                        break;
                    }
                    Err(error) => {
                        self.state = "error";
                        self.diagnostic(format!("Rustscript runtime: {error}"));
                        break;
                    }
                }
            }
        }
        if (self.state != "runnable" || self.javascript.is_none())
            && self.dirty.replace(false)
            && let Some(document) = &self.document
        {
            let laid_out = document.borrow_mut().layout_styled(width, height, measure);
            match laid_out {
                Ok(laid_out) => scene = Some(laid_out),
                Err(error) => {
                    self.dirty.set(true);
                    self.cancel();
                    self.state = "error";
                    return Err(error);
                }
            }
        }
        let mut next_wake = self
            .javascript
            .as_ref()
            .and_then(|js| js.next_wake())
            .or_else(|| self.host.as_ref().and_then(DocumentHost::next_wake_ms));
        if let Some(session) = &self.test262 {
            // A worker may finish after paint but during layout. Its pending
            // terminal revision still needs a frame even though native work is
            // already inactive; state and wake must use the same poll snapshot.
            let needs_poll = session.needs_poll();
            self.state = if needs_poll { "waiting" } else { "finished" };
            if needs_poll {
                next_wake = Some(100.0);
            }
        }
        let resources = self
            .javascript
            .as_mut()
            .map(|js| js.take_resources())
            .unwrap_or_default();
        Ok(
            json!({"scene":scene,"runtime_state":self.state,"native_work_active":self.native_work_active(),"next_wake_ms":next_wake,"diagnostics":self.diagnostics,"resources":resources,"javascript_statistics":self.last_javascript_statistics}),
        )
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.cancel();
    }
}

type Measure = unsafe extern "C" fn(*const c_char, f32, i32, f32, *mut f32, *mut f32);
/// Call-scoped view of computed text style; every pointer expires with the callback.
#[repr(C)]
pub struct MantleTextStyle {
    pub font_size: f32,
    pub bold: i32,
    pub font_families: *const *const c_char,
    pub font_family_count: usize,
    pub line_height: f32,
    pub text_align: i32,
    pub direction: i32,
    pub font_weight: f32,
    pub font_variations: *const MantleFontVariation,
    pub font_variation_count: usize,
}
#[repr(C)]
pub struct MantleFontVariation {
    pub tag: u32,
    pub value: f32,
}
type StyledMeasure =
    unsafe extern "C" fn(*const c_char, *const MantleTextStyle, f32, *mut f32, *mut f32);
fn string(value: Json) -> *mut c_char {
    CString::new(value.to_string())
        .expect("JSON escapes zero bytes")
        .into_raw()
}
unsafe fn input<'a>(value: *const c_char) -> Result<&'a str, String> {
    if value.is_null() {
        return Err("missing native string".into());
    }
    // SAFETY: the embedding supplies valid NUL-terminated UTF-8 for the call.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .map_err(|_| "native text is not UTF-8".into())
}
unsafe fn browser<'a>(handle: *mut c_void) -> Option<&'a mut Browser> {
    // SAFETY: handles originate in mantle_create and are used exclusively on one thread.
    unsafe { handle.cast::<Browser>().as_mut() }
}
fn result(browser: &mut Browser, outcome: Result<(), String>) -> i32 {
    match outcome {
        Ok(()) => 1,
        Err(error) => {
            browser.diagnostic(error);
            0
        }
    }
}

/// Allocate a native document owner. Calls on it must be serialized on one thread.
#[unsafe(no_mangle)]
pub extern "C" fn mantle_create() -> *mut c_void {
    Box::into_raw(Box::new(Browser::new())).cast()
}
/// Cancel immediately when navigation begins, before an asynchronous replacement load.
/// # Safety
/// Handle must be live and exclusively accessible on its native owner thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_cancel(handle: *mut c_void) {
    if let Some(browser) = unsafe { browser(handle) } {
        browser.abandon();
    }
}
/// # Safety
/// Handle must be live, exclusively owned, and returned by mantle_create; destroy once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_destroy(handle: *mut c_void) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle.cast::<Browser>()) });
    }
}
/// # Safety
/// Handle must be live and exclusive; input strings must remain NUL-terminated and valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_open(
    handle: *mut c_void,
    url: *const c_char,
    html: *const c_char,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle"}));
    };
    let output = catch_unwind(AssertUnwindSafe(|| unsafe {
        browser.open(input(url)?, input(html)?)
    }));
    match output {
        Ok(Ok(value)) => string(value),
        Ok(Err(error)) => {
            browser.diagnostic(&error);
            string(json!({"error":error,"resources":[],"generation":browser.generation}))
        }
        Err(_) => {
            browser.cancel();
            browser.state = "error";
            string(json!({"error":"native document processing failed"}))
        }
    }
}
/// # Safety
/// Handle and CSS string must be valid and exclusively accessible for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_add_style(handle: *mut c_void, css: *const c_char) -> i32 {
    unsafe { mantle_add_style_for(handle, std::ptr::null(), css) }
}
/// # Safety
/// Handle and supplied NUL-terminated strings must be live and exclusive for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_add_style_for(
    handle: *mut c_void,
    url: *const c_char,
    css: *const c_char,
) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let url = if url.is_null() {
            None
        } else {
            Some(unsafe { input(url) }?)
        };
        browser.style(url, unsafe { input(css) }?)
    }))
    .unwrap_or_else(|_| Err("native style processing failed".into()));
    result(browser, outcome)
}
/// # Safety
/// Handle and source string must be live and exclusively accessible for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_set_script(handle: *mut c_void, source: *const c_char) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        browser.script(unsafe { input(source) }?)
    }))
    .unwrap_or_else(|_| Err("native script processing failed".into()));
    result(browser, outcome)
}
/// # Safety
/// Handle and NUL-terminated strings are live and exclusive for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_script_response(
    handle: *mut c_void,
    generation: u64,
    node: u64,
    source: *const c_char,
    error: *const c_char,
) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    let mut current_pending_response = false;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if browser.generation != generation {
            return Err("stale script response".into());
        }
        browser
            .javascript
            .as_ref()
            .ok_or("document has no JavaScript realm")?
            .validate_response_node(node)?;
        current_pending_response = true;
        let response = if error.is_null() {
            let source = unsafe { input(source) }?;
            if source.len() > 256 * 1024 {
                return Err("JavaScript resource exceeds 256 KiB".into());
            }
            Ok(source.to_owned())
        } else {
            Err(unsafe { input(error) }?.chars().take(1024).collect())
        };
        browser
            .javascript
            .as_mut()
            .ok_or("document has no JavaScript realm")?
            .provide(node, response)?;
        browser.state = "runnable";
        Ok(())
    }))
    .unwrap_or_else(|_| Err("native script response failed".into()));
    // Once identity is validated, an admission failure is terminal: the
    // pending script cannot otherwise receive a completion and would wait forever.
    // Stale, unknown and duplicate deliveries must not destroy the current realm.
    match outcome {
        Err(error) if current_pending_response => {
            browser.fail_javascript(error);
            0
        }
        outcome => result(browser, outcome),
    }
}
/// # Safety
/// Handle and optional NUL-terminated error must be live for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_image_response(
    handle: *mut c_void,
    generation: u64,
    node: u64,
    request: u64,
    width: u32,
    height: u32,
    error: *const c_char,
) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if browser.generation != generation {
            return Err("stale image response".into());
        }
        let error = if error.is_null() {
            None
        } else {
            Some(unsafe { input(error) }?.to_owned())
        };
        if error.as_ref().is_some_and(|s| s.len() > 4096) {
            return Err("image error exceeds 4096 bytes".into());
        }
        if error.is_none()
            && (width == 0 || height == 0 || u64::from(width) * u64::from(height) > 4_000_000)
        {
            return Err("image dimensions exceed admission limit".into());
        }
        if let Some(js) = &mut browser.javascript {
            js.provide_image(node, request, width, height, error)?;
            browser.state = "runnable";
        } else if request == 0 {
            let (width, height) = if error.is_none() {
                (width, height)
            } else {
                (0, 0)
            };
            browser
                .document
                .as_ref()
                .ok_or("no active document")?
                .borrow_mut()
                .web_image_size(node, width, height)?;
            browser.dirty.set(true);
        } else {
            return Err("document has no JavaScript image request".into());
        }
        Ok(())
    }))
    .unwrap_or_else(|_| Err("native image response failed".into()));
    result(browser, outcome)
}
/// # Safety
/// Handle must be live and exclusively owned for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_environment(
    handle: *mut c_void,
    width: f64,
    height: f64,
    scale: f64,
) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    if !width.is_finite()
        || !height.is_finite()
        || !scale.is_finite()
        || !(1.0..=65536.0).contains(&width)
        || !(1.0..=65536.0).contains(&height)
        || !(0.25..=8.0).contains(&scale)
    {
        return 0;
    }
    if let Some(js) = &mut browser.javascript {
        js.set_metrics([width, height, scale]);
    }
    1
}
/// # Safety
/// Handle and all strings must be live and exclusive; node must come from the current scene.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_event(
    handle: *mut c_void,
    node: u64,
    kind: *const c_char,
    value: *const c_char,
    key: *const c_char,
) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| unsafe {
        browser.event(node, input(kind)?, input(value)?, input(key)?)
    }))
    .unwrap_or_else(|_| Err("native input processing failed".into()));
    result(browser, outcome)
}
/// # Safety
/// Handle must be live/exclusive. Callback may measure text but must not re-enter this handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_frame(
    handle: *mut c_void,
    width: f32,
    height: f32,
    measure: Option<Measure>,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle","native_work_active":false}));
    };
    let mut native_measure = |text: &str, size: f32, bold: bool, max_width: f32| {
        if let Some(callback) = measure {
            let text = CString::new(text.replace('\0', "�")).expect("zero bytes replaced");
            let (mut w, mut h) = (0.0, 0.0);
            unsafe {
                callback(
                    text.as_ptr(),
                    size,
                    i32::from(bold),
                    max_width,
                    &mut w,
                    &mut h,
                )
            };
            if w.is_finite() && h.is_finite() && w >= 0.0 && h >= 0.0 {
                (w, h)
            } else {
                (0.0, size.max(1.0))
            }
        } else {
            (
                (text.chars().count() as f32 * size * 0.55).min(max_width.max(1.0)),
                size * 1.3,
            )
        }
    };
    match catch_unwind(AssertUnwindSafe(|| {
        browser.frame(width, height, &mut native_measure)
    })) {
        Ok(Ok(frame)) => string(frame),
        Ok(Err(error)) => {
            browser.diagnostic(&error);
            string(
                json!({"error":error,"runtime_state":"error","native_work_active":browser.native_work_active(),"next_wake_ms":null,"diagnostics":browser.diagnostics,"javascript_statistics":browser.last_javascript_statistics}),
            )
        }
        Err(_) => {
            browser.cancel();
            browser.state = "error";
            string(
                json!({"error":"native frame processing failed","runtime_state":"error","native_work_active":browser.native_work_active(),"diagnostics":["Native frame processing failed"],"javascript_statistics":browser.last_javascript_statistics}),
            )
        }
    }
}
/// # Safety
/// Handle must be live/exclusive. Callback pointers live only for the call;
/// callbacks must not re-enter or destroy the handle. Computed styles match paint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_frame_styled(
    handle: *mut c_void,
    width: f32,
    height: f32,
    measure: Option<StyledMeasure>,
) -> *mut c_char {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return string(json!({"error":"invalid native handle","native_work_active":false}));
    };
    let mut native_measure = |text: &str, style: &TextStyle, max_width: f32| {
        if let Some(callback) = measure {
            let text = CString::new(text.replace('\0', "�")).expect("zero bytes replaced");
            let families: Vec<_> = style
                .font_family
                .iter()
                .map(|family| CString::new(family.replace('\0', "�")).expect("zero bytes replaced"))
                .collect();
            let pointers: Vec<_> = families.iter().map(|family| family.as_ptr()).collect();
            let variations: Vec<_> = style
                .font_variations
                .iter()
                .map(|axis| MantleFontVariation {
                    tag: axis
                        .tag
                        .bytes()
                        .fold(0u32, |tag, byte| (tag << 8) | u32::from(byte)),
                    value: axis.value,
                })
                .collect();
            let native = MantleTextStyle {
                font_size: style.font_size,
                bold: i32::from(style.bold),
                font_families: pointers.as_ptr(),
                font_family_count: pointers.len(),
                line_height: style.line_height,
                text_align: match style.text_align.as_str() {
                    "end" => 1,
                    "left" => 2,
                    "right" => 3,
                    "center" => 4,
                    "justify" => 5,
                    _ => 0,
                },
                direction: i32::from(style.direction == "rtl"),
                font_weight: style.font_weight,
                font_variations: variations.as_ptr(),
                font_variation_count: variations.len(),
            };
            let (mut w, mut h) = (0.0, 0.0);
            // SAFETY: all owned inputs outlive the trusted synchronous callback.
            unsafe { callback(text.as_ptr(), &native, max_width, &mut w, &mut h) };
            (w, h)
        } else {
            (
                (text.chars().count() as f32 * style.font_size * 0.55).min(max_width.max(1.0)),
                if style.line_height < 0.0 {
                    style.font_size * 1.3
                } else {
                    style.line_height
                },
            )
        }
    };
    match catch_unwind(AssertUnwindSafe(|| {
        browser.frame_styled(width, height, &mut native_measure)
    })) {
        Ok(Ok(frame)) => string(frame),
        Ok(Err(error)) => {
            browser.diagnostic(&error);
            string(
                json!({"error":error,"runtime_state":"error","native_work_active":browser.native_work_active(),"next_wake_ms":null,"diagnostics":browser.diagnostics,"javascript_statistics":browser.last_javascript_statistics}),
            )
        }
        Err(_) => {
            browser.cancel();
            browser.state = "error";
            string(
                json!({"error":"native styled frame processing failed","runtime_state":"error","native_work_active":browser.native_work_active(),"diagnostics":["Native styled frame processing failed"],"javascript_statistics":browser.last_javascript_statistics}),
            )
        }
    }
}
/// # Safety
/// Handle and diagnostic string must be live and exclusive for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_error(handle: *mut c_void, message: *const c_char) {
    if let (Some(browser), Ok(message)) = (unsafe { browser(handle) }, unsafe { input(message) }) {
        browser.diagnostic(message);
    }
}
/// # Safety
/// Value must be a live pointer returned by this library; free exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_string_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HTML: &str = include_str!("../../../fixtures/browser/counter/index.html");
    const SCRIPT: &str = include_str!("../../../fixtures/browser/counter/app.rts");
    fn frame(browser: &mut Browser) -> Json {
        browser
            .frame(800.0, 600.0, &mut |text, size, _, width| {
                (
                    (text.len() as f32 * size * 0.55).min(width.max(1.0)),
                    size * 1.3,
                )
            })
            .unwrap()
    }
    fn browser() -> Browser {
        let mut browser = Browser::new();
        browser
            .open("mantle://fixture/counter/index.html", HTML)
            .unwrap();
        browser.script(SCRIPT).unwrap();
        assert_eq!(frame(&mut browser)["runtime_state"], "waiting");
        browser
    }
    fn text(frame: &Json, id: u64) -> String {
        frame["scene"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id && item["kind"] == "text")
            .unwrap()["text"]
            .as_str()
            .unwrap()
            .into()
    }
    #[test]
    fn document_script_updates_scene_and_does_not_redraw_when_idle() {
        let mut browser = browser();
        let inc = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("increment")
            .unwrap();
        let count = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("count")
            .unwrap();
        assert!(frame(&mut browser)["scene"].is_null());
        browser.event(inc, "click", "", "").unwrap();
        let updated = frame(&mut browser);
        assert_eq!(updated["runtime_state"], "waiting");
        assert_eq!(text(&updated, count), "1");
        assert!(frame(&mut browser)["scene"].is_null());
    }
    #[test]
    fn repeated_interactions_do_not_exhaust_completed_task_capacity() {
        let mut browser = browser();
        let inc = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("increment")
            .unwrap();
        let count = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("count")
            .unwrap();
        for value in 1..=2100 {
            browser.event(inc, "click", "", "").unwrap();
            let updated = frame(&mut browser);
            assert_eq!(
                updated["runtime_state"], "waiting",
                "{:?}",
                updated["diagnostics"]
            );
            assert_eq!(text(&updated, count), value.to_string());
        }
    }
    #[test]
    fn navigation_rejects_old_targets_and_cancels_pending_input() {
        let mut browser = browser();
        let old = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("increment")
            .unwrap();
        assert_eq!(browser.host.as_ref().unwrap().waiters.len(), 1);
        browser
            .open("mantle://fixture/counter/index.html", HTML)
            .unwrap();
        assert!(browser.event(old, "click", "", "").is_err());
        assert!(browser.host.as_ref().unwrap().waiters.is_empty());
        assert_ne!(
            browser
                .document
                .as_ref()
                .unwrap()
                .borrow()
                .find("increment")
                .unwrap(),
            old
        );
    }
    #[test]
    fn form_input_is_typed_and_synchronized_with_document() {
        let mut browser = Browser::new();
        browser
            .open(
                "mantle://fixture/form/index.html",
                include_str!("../../../fixtures/browser/form/index.html"),
            )
            .unwrap();
        browser
            .script(include_str!("../../../fixtures/browser/form/app.rts"))
            .unwrap();
        frame(&mut browser);
        let name = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("name")
            .unwrap();
        let greeting = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("greeting")
            .unwrap();
        browser
            .event(name, "input", "Reykjavík 東京 👋", "")
            .unwrap();
        let output = frame(&mut browser);
        assert_eq!(text(&output, greeting), "Hello, Reykjavík 東京 👋");
        assert_eq!(
            browser
                .document
                .as_ref()
                .unwrap()
                .borrow()
                .get_value(name)
                .unwrap(),
            "Reykjavík 東京 👋"
        );
    }
    #[test]
    fn document_host_excludes_native_diagnostic_authority_and_bounds_work() {
        let mut browser = Browser::new();
        assert!(browser.open("http://example.com/", HTML).is_err());
        browser.open("https://example.com/", HTML).unwrap();
        assert!(browser.script("diagnostic.probeAdd(1,2);").is_err());
        browser.script("while(true) {}").unwrap();
        for _ in 0..30 {
            if frame(&mut browser)["runtime_state"] == "error" {
                break;
            }
        }
        assert_eq!(browser.state, "error");
        assert!(
            browser
                .diagnostics
                .iter()
                .any(|s| s.contains("fuel") || s.contains("time"))
        );
    }
    #[test]
    fn event_queue_and_text_are_bounded() {
        let mut browser = Browser::new();
        browser.open("https://example.com/", HTML).unwrap();
        let node = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("increment")
            .unwrap();
        let host = browser.host.as_mut().unwrap();
        assert!(
            host.push_event(node, "input", &"x".repeat(MAX_TEXT + 1), "")
                .is_err()
        );
        for _ in 0..MAX_EVENTS {
            host.push_event(node, "click", "", "").unwrap();
        }
        assert!(host.push_event(node, "click", "", "").is_err());
    }
    #[test]
    fn finished_scripts_and_static_inputs_do_not_restart_vm_or_fill_event_queue() {
        let mut browser = Browser::new();
        browser
            .open(
                "mantle://fixture/form/index.html",
                include_str!("../../../fixtures/browser/form/index.html"),
            )
            .unwrap();
        browser
            .script("ui.setText(ui.find(\"greeting\"),\"Ready\");")
            .unwrap();
        assert_eq!(frame(&mut browser)["runtime_state"], "finished");
        let input = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("name")
            .unwrap();
        for _ in 0..100 {
            browser.event(input, "input", "Updated", "").unwrap();
        }
        assert_eq!(frame(&mut browser)["runtime_state"], "finished");
        assert!(browser.diagnostics.is_empty());
        assert!(browser.host.as_ref().unwrap().events.is_empty());
    }
    #[test]
    fn navigation_start_cancels_before_replacement_arrives() {
        let mut browser = browser();
        let old = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("increment")
            .unwrap();
        browser.abandon();
        assert!(browser.document.is_none());
        assert!(browser.vm.is_none());
        assert!(browser.host.is_none());
        assert!(browser.event(old, "click", "", "").is_err());
    }
    #[test]
    fn rejected_input_does_not_mutate_document() {
        let mut browser = Browser::new();
        browser
            .open(
                "mantle://fixture/form/index.html",
                include_str!("../../../fixtures/browser/form/index.html"),
            )
            .unwrap();
        let node = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("name")
            .unwrap();
        let host = browser.host.as_mut().unwrap();
        for _ in 0..MAX_EVENTS {
            host.push_event(node, "click", "", "").unwrap();
        }
        assert!(host.push_event(node, "input", "Rejected", "").is_err());
        assert_eq!(host.document.borrow().get_value(node).unwrap(), "World");
    }
    #[test]
    fn native_input_enforces_editability_and_typed_events_use_sanitized_value() {
        let mut browser = Browser::new();
        browser.open("https://example.test/", "<input id=email type=email><input id=readonly readonly value=original><input id=disabled type=tel disabled value=original><label id=label for=check>Toggle</label><input id=check type=checkbox disabled>").unwrap();
        let document = browser.document.as_ref().unwrap().clone();
        let email = document.borrow().find("email").unwrap();
        for id in ["readonly", "disabled"] {
            let node = document.borrow().find(id).unwrap();
            assert!(browser.event(node, "input", "changed", "").is_err());
            assert_eq!(document.borrow().get_value(node).unwrap(), "original");
        }
        let label = document.borrow().find("label").unwrap();
        let check = document.borrow().find("check").unwrap();
        browser.event(label, "click", "", "").unwrap();
        assert!(!document.borrow().web_node(check).unwrap().checked);
        let host = browser.host.as_mut().unwrap();
        host.push_event(email, "input", "  a@b.\ncom  ", "")
            .unwrap();
        let HostValue::Record(event) = host.events.pop_back().unwrap() else {
            panic!("event record")
        };
        assert_eq!(
            event.iter().find(|(key, _)| key == "value").unwrap().1,
            HostValue::String("a@b.com".into())
        );
        assert_eq!(document.borrow().get_value(email).unwrap(), "a@b.com");
    }
    #[test]
    fn nul_ui_text_is_rejected_without_mutating_input() {
        let mut browser = Browser::new();
        browser
            .open(
                "mantle://fixture/form/index.html",
                include_str!("../../../fixtures/browser/form/index.html"),
            )
            .unwrap();
        let input = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("name")
            .unwrap();
        assert!(browser.event(input, "input", "prefix\0suffix", "").is_err());
        assert_eq!(
            browser
                .document
                .as_ref()
                .unwrap()
                .borrow()
                .get_value(input)
                .unwrap(),
            "World"
        );
        assert!(
            browser
                .host
                .as_mut()
                .unwrap()
                .push_event(input, "input", "prefix\0suffix", "")
                .is_err()
        );
        browser
            .script("ui.setValue(ui.find(\"name\"), \"prefix\0suffix\");")
            .unwrap();
        assert_eq!(frame(&mut browser)["runtime_state"], "error");
        assert_eq!(
            browser
                .document
                .as_ref()
                .unwrap()
                .borrow()
                .get_value(input)
                .unwrap(),
            "World"
        );
    }
    #[test]
    fn pure_css_programs_layout_without_creating_a_page_vm() {
        let mut browser = Browser::new();
        browser.open("mantle://fixture/calc/native.html", r#"<style>
            body {margin:0} #parent {width:50vw}
            #mixed {width:calc(50% - 12px);height:8px}
            #recursive {height:8px;width:calc({
                function factorial(n:number):number {
                    if (n <= 1) {return 1;} return n * factorial(n - 1);
                }
                return css.px(factorial(5));
            })}
            #failed {height:8px;width:23px;width:calc({while(true) {} return css.px(1);})}
            </style><div id=parent><div id=mixed></div><div id=recursive></div><div id=failed></div></div>"#).unwrap();
        let find = |name| {
            browser
                .document
                .as_ref()
                .unwrap()
                .borrow()
                .find(name)
                .unwrap()
        };
        let (mixed, recursive, failed) = (find("mixed"), find("recursive"), find("failed"));
        let rendered = frame(&mut browser);
        let width = |scene: &Json, id| {
            scene["scene"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap()["width"]
                .as_f64()
                .unwrap()
        };
        assert_eq!(width(&rendered, mixed), 188.0);
        assert_eq!(width(&rendered, recursive), 120.0);
        assert_eq!(width(&rendered, failed), 23.0);
        assert!(
            rendered["scene"]["calc_statistics"]["errors"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert!(browser.vm.is_none());
        assert_eq!(rendered["runtime_state"], "finished");
        assert!(frame(&mut browser)["scene"].is_null());
        let resized = browser
            .frame(1000.0, 600.0, &mut |text, size, _, max_width| {
                ((text.len() as f32 * size * 0.5).min(max_width), size * 1.3)
            })
            .unwrap();
        assert_eq!(width(&resized, mixed), 238.0);
        assert_eq!(width(&resized, recursive), 120.0);
        assert!(browser.vm.is_none());
    }
    #[test]
    fn styled_ffi_measurement_matches_paint_and_rejects_invalid_geometry() {
        unsafe extern "C" fn measure(
            text: *const c_char,
            style: *const MantleTextStyle,
            _: f32,
            width: *mut f32,
            height: *mut f32,
        ) {
            // A mismatch becomes invalid geometry, so assertions never unwind
            // through the C callback boundary.
            unsafe {
                let style = &*style;
                let valid = CStr::from_ptr(text).to_bytes() == b"Sample"
                    && style.font_size == 24.0
                    && style.bold == 1
                    && style.line_height == 36.0
                    && style.text_align == 4
                    && style.direction == 1
                    && style.font_family_count == 2
                    && CStr::from_ptr(*style.font_families).to_bytes() == b"Missing Font"
                    && CStr::from_ptr(*style.font_families.add(1)).to_bytes() == b"serif";
                *width = if valid { 123.0 } else { f32::NAN };
                *height = 36.0;
            }
        }
        unsafe extern "C" fn invalid_measure(
            _: *const c_char,
            _: *const MantleTextStyle,
            _: f32,
            width: *mut f32,
            height: *mut f32,
        ) {
            unsafe {
                *width = f32::INFINITY;
                *height = 1.0;
            }
        }
        let handle = mantle_create();
        let url = CString::new("mantle://fixture/styled/index.html").unwrap();
        let html = CString::new("<p style=\"font-size:24px;font-weight:bold;font-family:'Missing Font',serif;text-align:center;direction:rtl;line-height:1.5\">Sample</p>").unwrap();
        unsafe {
            mantle_string_free(mantle_open(handle, url.as_ptr(), html.as_ptr()));
            let response = mantle_frame_styled(handle, 800.0, 600.0, Some(measure));
            let json: Json =
                serde_json::from_str(CStr::from_ptr(response).to_str().unwrap()).unwrap();
            mantle_string_free(response);
            let item = json["scene"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["kind"] == "text")
                .unwrap();
            assert_eq!(item["font_family"], json!(["Missing Font", "serif"]));
            assert_eq!(item["text_align"], "center");
            assert_eq!(item["direction"], "rtl");
            assert_eq!(item["line_height"], 36.0);
            mantle_string_free(mantle_open(handle, url.as_ptr(), html.as_ptr()));
            let response = mantle_frame_styled(handle, 800.0, 600.0, Some(invalid_measure));
            let json: Json =
                serde_json::from_str(CStr::from_ptr(response).to_str().unwrap()).unwrap();
            mantle_string_free(response);
            assert!(
                json["error"]
                    .as_str()
                    .unwrap()
                    .contains("invalid dimensions")
            );
            mantle_destroy(handle);
        }
    }
    #[test]
    fn ffi_json_allocation_and_invalid_inputs_are_safe_at_trusted_boundary() {
        let handle = mantle_create();
        let url = CString::new("mantle://fixture/counter/index.html").unwrap();
        let html = CString::new(HTML).unwrap();
        unsafe {
            let response = mantle_open(handle, url.as_ptr(), html.as_ptr());
            let json: Json =
                serde_json::from_str(CStr::from_ptr(response).to_str().unwrap()).unwrap();
            assert!(json["resources"].is_array());
            mantle_string_free(response);
            assert_eq!(mantle_set_script(handle, std::ptr::null()), 0);
            let response = mantle_frame(handle, 800.0, 600.0, None);
            let json: Json =
                serde_json::from_str(CStr::from_ptr(response).to_str().unwrap()).unwrap();
            assert!(json["scene"].is_object());
            mantle_string_free(response);
            mantle_destroy(handle);
        }
    }

    #[test]
    fn geometry_prelayout_failure_cancels_pending_program_and_is_terminal() {
        let mut browser = Browser::new();
        browser
            .open("mantle://fixture/geometry-error", "<p id=box>Text</p>")
            .unwrap();
        browser
            .script("let box=ui.find('box'); let value=ui.erel(box,0,0); console.log(value.width);")
            .unwrap();
        assert!(browser.pending_program.is_some() && browser.vm.is_none());
        assert!(browser.script("console.log(1);").is_err());
        let failure = browser
            .frame(400.0, 200.0, &mut |_, _, _, _| (f32::NAN, 10.0))
            .unwrap_err();
        assert!(failure.contains("invalid dimensions"));
        assert_eq!(browser.state, "error");
        assert!(
            browser.pending_program.is_none() && browser.vm.is_none() && browser.host.is_none()
        );
        assert!(browser.dirty.get());
        assert!(browser.script("console.log(2);").is_err());
        let result = browser
            .frame(400.0, 200.0, &mut |_, _, _, _| (10.0, 10.0))
            .unwrap();
        assert_eq!(result["runtime_state"], "error");
        assert!(result["scene"].is_object());
    }

    #[test]
    fn delayed_first_frame_preserves_counter_events_and_execution_budget() {
        let mut browser = Browser::new();
        browser
            .open("mantle://fixture/counter/index.html", HTML)
            .unwrap();
        browser.script(SCRIPT).unwrap();
        assert!(!browser.geometry_script);
        assert!(browser.pending_program.is_some() && browser.vm.is_none());
        let document = browser.document.as_ref().unwrap().borrow();
        let increment = document.find("increment").unwrap();
        let count = document.find("count").unwrap();
        drop(document);
        browser.event(increment, "click", "", "").unwrap();
        // An inactive or zero-sized native surface cannot pump the page yet.
        assert!(
            browser
                .frame(0.0, 0.0, &mut |_, _, _, _| (10.0, 10.0))
                .is_err()
        );
        assert!(browser.pending_program.is_some() && browser.vm.is_none());
        std::thread::sleep(Duration::from_millis(300));
        let initial = frame(&mut browser);
        assert_eq!(initial["runtime_state"], "waiting", "{initial}");
        assert_eq!(text(&initial, count), "1");
        assert!(initial["diagnostics"].as_array().unwrap().is_empty());
        assert!(browser.pending_program.is_none() && browser.vm.is_some());

        browser.event(increment, "click", "", "").unwrap();
        let updated = frame(&mut browser);
        assert_eq!(updated["runtime_state"], "waiting", "{updated}");
        assert_eq!(text(&updated, count), "2");
        assert!(updated["diagnostics"].as_array().unwrap().is_empty());
    }

    #[test]
    fn initial_geometry_layout_does_not_consume_page_vm_wall_time() {
        let mut browser = Browser::new();
        browser
            .open("mantle://fixture/slow-layout", "<p id=box>Text</p>")
            .unwrap();
        browser.script("let box=ui.find('box'); let value=ui.erel(box,0,0); ui.setText(box,text.number(value.width));").unwrap();
        let mut slept = false;
        let result = browser
            .frame(400.0, 200.0, &mut |_, _, _, _| {
                if !slept {
                    slept = true;
                    std::thread::sleep(Duration::from_millis(300));
                }
                (10.0, 10.0)
            })
            .unwrap();
        assert!(slept);
        assert_eq!(result["runtime_state"], "finished", "{result}");
        assert!(browser.pending_program.is_none() && browser.vm.is_some());
        assert!(!browser.dirty.get());
        assert!(result["diagnostics"].as_array().unwrap().is_empty());
    }

    #[test]
    fn deferred_geometry_program_preserves_events_and_navigation_cancels_it() {
        let mut browser = Browser::new();
        browser
            .open(
                "mantle://fixture/deferred",
                "<button id=box>Before</button>",
            )
            .unwrap();
        browser.script("let box=ui.find('box'); let bounds=ui.erel(box,0,0); let event=await ui.nextEvent(); ui.setText(box,event.kind);").unwrap();
        let node = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("box")
            .unwrap();
        browser.event(node, "click", "", "").unwrap();
        assert_eq!(browser.host.as_ref().unwrap().events.len(), 1);
        let result = browser
            .frame(400.0, 200.0, &mut |_, _, _, _| (10.0, 10.0))
            .unwrap();
        assert_eq!(result["runtime_state"], "finished");
        assert!(
            result["scene"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["text"] == "click")
        );
        browser.open("mantle://fixture/old", "<p>Old</p>").unwrap();
        browser.script("let value=ui.vrel(0,0);").unwrap();
        assert!(browser.pending_program.is_some());
        browser.abandon();
        assert!(browser.pending_program.is_none() && browser.host.is_none());
        browser.open("mantle://fixture/new", "<p>New</p>").unwrap();
        browser.script("console.log(42);").unwrap();
        assert!(browser.pending_program.is_some() && browser.vm.is_none());
        browser.abandon();
        assert!(browser.pending_program.is_none() && browser.host.is_none());
    }

    #[test]
    fn failed_stylesheet_rollback_refreshes_relative_geometry() {
        let mut browser = Browser::new();
        let html = format!(
            "<style>{}</style><link rel=stylesheet href='extra.css'><p id=box style='width:200px;height:100px'>Stable</p>",
            "p{color:red}".repeat(600)
        );
        browser.open("mantle://fixture/rollback", &html).unwrap();
        let initial = frame(&mut browser);
        assert!(initial["scene"].is_object());
        assert!(!browser.dirty.get());
        let node = browser
            .document
            .as_ref()
            .unwrap()
            .borrow()
            .find("box")
            .unwrap();
        let query = |browser: &Browser| {
            browser
                .document
                .as_ref()
                .unwrap()
                .borrow()
                .relative_geometry("erel", "", node, [0.0, 0.0], browser.viewport.get())
        };
        assert_eq!(query(&browser).unwrap().width, 200.0);
        // Each sheet independently fits the rule budget, but their combination
        // exceeds it and exercises installation rollback and rule rebuilding.
        let failure = browser
            .style(
                Some("mantle://fixture/extra.css"),
                &"p{color:blue}".repeat(600),
            )
            .unwrap_err();
        assert!(failure.contains("rule limit"), "{failure}");
        assert!(browser.dirty.get());
        assert!(query(&browser).is_err());
        let refreshed = frame(&mut browser);
        assert!(refreshed["scene"].is_object());
        assert!(!browser.dirty.get());
        assert_eq!(query(&browser).unwrap().width, 200.0);
        assert!(
            refreshed["scene"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["text"] == "Stable")
                .all(|item| item["color"] == json!([1.0, 0.0, 0.0, 1.0]))
        );
    }
}
