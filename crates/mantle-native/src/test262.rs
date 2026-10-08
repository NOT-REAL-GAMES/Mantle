//! Bundled diagnostic fixture. One background worker executes fresh JS realms;
//! it never touches a document or exposes a guest native-call capability.
use super::*;
use rustscript_js::test262_modern::{ModernTest262Runner, classify_result};
use std::collections::BTreeMap;
use std::fs::{File, create_dir_all};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub(super) const FIXTURE: &str = "mantle://fixture/test262/index.html";
#[path = "test262_package.rs"]
mod package;
use package::{
    BODY_SHA, COMMIT, HARNESS_SHA, HEADER_SHA, MAX_SOURCE_BUFFERS, POLICY, POLICY_SHA, Package,
    RESOURCES, SOURCES, SPEC_SHA, TEST_SHA, TOTAL, Variant,
};
// Serialize diagnostic workers (and latest-report writes) across windows and
// navigation. Cancellation never joins a worker on the UI thread.
static RUN_GATE: Mutex<()> = Mutex::new(());
const PAGE: usize = 10;
const MAX_REPORT: usize = 128 * 1024 * 1024;
const MAX_UI_BYTES: usize = 64 * 1024 * 1024;
const MAX_REASON_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Pass,
    Fail,
    Unsupported,
    Resource,
    Timeout,
    Harness,
    Internal,
    Verification,
    Protocol,
}
impl Category {
    fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Unsupported => "unsupported",
            Self::Resource => "resource",
            Self::Timeout => "timeout",
            Self::Harness => "harness",
            Self::Internal => "internal",
            Self::Verification => "verification",
            Self::Protocol => "protocol",
        }
    }
    fn parse(name: &str) -> Result<Self, String> {
        [
            Self::Pass,
            Self::Fail,
            Self::Unsupported,
            Self::Resource,
            Self::Timeout,
            Self::Harness,
            Self::Internal,
            Self::Verification,
            Self::Protocol,
        ]
        .into_iter()
        .find(|c| c.name() == name)
        .ok_or_else(|| format!("Invalid Test262 verdict category: {name}"))
    }
}
struct Row {
    source: u32,
    variant: Variant,
    category: Category,
    reason: Box<str>,
}
struct State {
    revision: u64,
    run_id: String,
    environment: Json,
    mode: &'static str,
    counts: BTreeMap<String, usize>,
    rows: Vec<Row>,
    paths: Vec<Box<str>>,
    nonpasses: Vec<u32>,
    ui_payload_bytes: usize,
    source_buffer_bytes: usize,
    peak_source_buffer_bytes: usize,
    report_bytes: usize,
    current: String,
    phase: String,
    active_micros: u64,
    peak_heap: u64,
    error: String,
    body_sha: String,
}
impl Default for State {
    fn default() -> Self {
        Self {
            revision: 1,
            run_id: String::new(),
            environment: Json::Null,
            mode: "ready",
            counts: BTreeMap::new(),
            rows: Vec::new(),
            paths: Vec::new(),
            nonpasses: Vec::new(),
            ui_payload_bytes: 0,
            source_buffer_bytes: 0,
            peak_source_buffer_bytes: 0,
            report_bytes: 0,
            current: String::new(),
            phase: String::new(),
            active_micros: 0,
            peak_heap: 0,
            error: String::new(),
            body_sha: String::new(),
        }
    }
}
impl State {
    fn ui_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + package::json_bytes(&self.environment)
            + self.run_id.capacity()
            + self.current.capacity()
            + self.phase.capacity()
            + self.error.capacity()
            + self.body_sha.capacity()
            + self
                .counts
                .keys()
                .map(|key| 256 + key.capacity())
                .sum::<usize>()
            + self.ui_payload_bytes
            + self.rows.capacity() * std::mem::size_of::<Row>()
            + self.paths.capacity() * std::mem::size_of::<Box<str>>()
            + self.nonpasses.capacity() * std::mem::size_of::<u32>()
    }
    fn reserve_ui(&mut self) -> Result<(), String> {
        // Exact inventory reservations avoid capacity doubling near the final
        // row. Paths are stored once per source, categories/variants are enums.
        self.rows
            .try_reserve_exact(TOTAL)
            .map_err(|_| "Cannot reserve Test262 result rows")?;
        self.paths
            .try_reserve_exact(SOURCES)
            .map_err(|_| "Cannot reserve Test262 source paths")?;
        self.nonpasses
            .try_reserve_exact(TOTAL)
            .map_err(|_| "Cannot reserve Test262 nonpass index")?;
        if self.ui_bytes() > MAX_UI_BYTES {
            return Err("Test262 UI reservation exceeds 64 MiB".into());
        }
        Ok(())
    }
    fn add_source(&mut self, path: &str) -> Result<u32, String> {
        if self.paths.len() >= SOURCES
            || path.len() > 512
            || self.ui_bytes().saturating_add(path.len()) > MAX_UI_BYTES
        {
            return Err("Test262 source path retention limit exceeded".into());
        }
        let index = self.paths.len() as u32;
        self.paths.push(path.into());
        self.ui_payload_bytes += path.len();
        Ok(index)
    }
    fn admit_row(&self, row: &Row) -> Result<(), String> {
        if self.rows.len() >= TOTAL
            || row.source as usize >= self.paths.len()
            || row.reason.len() > MAX_REASON_BYTES
            || self.ui_bytes().saturating_add(row.reason.len()) > MAX_UI_BYTES
        {
            return Err("Test262 retained UI exceeds 64 MiB or its record limits".into());
        }
        Ok(())
    }
    fn push_row(&mut self, row: Row) {
        *self.counts.entry(row.category.name().into()).or_default() += 1;
        if row.category != Category::Pass {
            self.nonpasses.push(self.rows.len() as u32);
        }
        self.ui_payload_bytes += row.reason.len();
        self.rows.push(row);
    }
    fn source_buffers(&mut self, bytes: usize) -> Result<(), String> {
        if bytes > MAX_SOURCE_BUFFERS {
            return Err("Test262 source buffers exceed 16 MiB diagnostic limit".into());
        }
        self.source_buffer_bytes = bytes;
        self.peak_source_buffer_bytes = self.peak_source_buffer_bytes.max(bytes);
        Ok(())
    }
}
struct Control {
    state: Mutex<State>,
    cancelled: AtomicBool,
    running: AtomicBool,
    active: AtomicBool,
    pause_lock: Mutex<()>,
    wake: Condvar,
}
impl Control {
    fn allowed(&self) -> bool {
        let guard = self.pause_lock.lock().unwrap_or_else(|p| p.into_inner());
        drop(
            self.wake
                .wait_while(guard, |_| {
                    !self.active.load(Ordering::Acquire) && !self.cancelled.load(Ordering::Acquire)
                })
                .unwrap_or_else(|p| p.into_inner()),
        );
        !self.cancelled.load(Ordering::Acquire)
    }
    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        change(&mut state);
        state.revision = state.revision.saturating_add(1);
    }
    fn try_update<T>(
        &self,
        change: impl FnOnce(&mut State) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let value = change(&mut state)?;
        state.revision = state.revision.saturating_add(1);
        Ok(value)
    }
}
pub(super) struct Session {
    control: Arc<Control>,
    package: Option<PathBuf>,
    reports: Option<PathBuf>,
    painted_revision: u64,
    page: usize,
    only_nonpasses: bool,
}
impl Session {
    pub(super) fn new() -> Self {
        Self {
            control: Arc::new(Control {
                state: Mutex::new(State::default()),
                cancelled: AtomicBool::new(false),
                running: AtomicBool::new(false),
                active: AtomicBool::new(true),
                pause_lock: Mutex::new(()),
                wake: Condvar::new(),
            }),
            package: None,
            reports: None,
            painted_revision: 0,
            page: 0,
            only_nonpasses: false,
        }
    }
    pub(super) fn configure(
        &mut self,
        package: &str,
        reports: &str,
        environment: &str,
    ) -> Result<(), String> {
        if self.running() {
            return Err("a Test262 run is already active".into());
        }
        if package.is_empty() || reports.is_empty() || package.len() > 4096 || reports.len() > 4096
        {
            return Err("invalid Test262 native resource paths".into());
        }
        if environment.len() > 1024 {
            return Err("Test262 environment metadata is too large".into());
        }
        let environment: Json =
            serde_json::from_str(environment).map_err(|error| error.to_string())?;
        if !environment.is_object() {
            return Err("Test262 environment must be an object".into());
        }
        self.control.update(|state| state.environment = environment);
        self.package = Some(package.into());
        self.reports = Some(reports.into());
        self.control.update(|state| {
            state.mode = "ready";
            state.error.clear();
        });
        Ok(())
    }
    pub(super) fn configuration_error(&self, error: String) {
        self.control.update(|state| {
            state.mode = "blocked";
            state.error = bounded(&error, 512);
        });
    }
    pub(super) fn active(&self, active: bool) {
        // Synchronize with wait_while to avoid a lost wakeup on resume/cancel.
        let _guard = self
            .control
            .pause_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.control.active.store(active, Ordering::Release);
        self.control.wake.notify_all();
    }
    pub(super) fn running(&self) -> bool {
        self.control.running.load(Ordering::Acquire)
    }
    /// Native work can remain active while the page VM is waiting. Paused or
    /// cancelled workers must not keep a shell activity assertion alive while
    /// they wait to publish their terminal revision.
    pub(super) fn work_active(&self) -> bool {
        self.running()
            && self.control.active.load(Ordering::Acquire)
            && !self.control.cancelled.load(Ordering::Acquire)
    }
    pub(super) fn needs_poll(&self) -> bool {
        let state = self.control.state.lock().unwrap_or_else(|p| p.into_inner());
        self.running() || state.revision != self.painted_revision
    }
    fn stop(&self) {
        let _guard = self
            .control
            .pause_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.control.cancelled.store(true, Ordering::Release);
        self.control.wake.notify_all();
        if self.running() {
            self.control.update(|state| state.mode = "stopping");
        }
    }
    fn start(&mut self) {
        if self.running() {
            return;
        }
        let (Some(package), Some(reports)) = (self.package.clone(), self.reports.clone()) else {
            self.control.update(|state| {
                state.mode = "blocked";
                state.error = "The bundled Test262 package has not been configured.".into();
            });
            return;
        };
        self.page = 0;
        self.control.cancelled.store(false, Ordering::Release);
        self.control.running.store(true, Ordering::Release);
        self.control.update(|state| {
            let revision = state.revision;
            let environment = state.environment.clone();
            *state = State::default();
            state.environment = environment;
            state.revision = revision;
            state.mode = "running";
            state.phase = "Verifying offline package".into();
        });
        let control = self.control.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("mantle-test262".into())
            .spawn(move || {
                let result =
                    catch_unwind(AssertUnwindSafe(|| run_suite(&control, &package, &reports)));
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => control.update(|state| {
                        state.mode = "blocked";
                        state.error = bounded(&error, 512);
                    }),
                    Err(_) => control.update(|state| {
                        state.mode = "blocked";
                        state.error = "Native Test262 worker panicked; run incomplete.".into();
                    }),
                }
                // Publish the last revision before running=false under the same
                // lock used by paint/needs_poll, preserving the final repaint.
                let mut state = control.state.lock().unwrap_or_else(|p| p.into_inner());
                state.revision = state.revision.saturating_add(1);
                control.running.store(false, Ordering::Release);
            })
        {
            self.control.running.store(false, Ordering::Release);
            self.control.update(|state| {
                state.mode = "blocked";
                state.error = error.to_string();
            });
        }
    }
    pub(super) fn event(&mut self, document: &Document, node: u64, kind: &str) -> bool {
        if kind != "click" {
            return false;
        }
        let action = ["run", "stop", "prev", "next", "filter"]
            .into_iter()
            .find(|action| document.find(&format!("t262-{action}")) == Some(node));
        match action {
            Some("run") => self.start(),
            Some("stop") => self.stop(),
            Some("prev") => self.page = self.page.saturating_sub(1),
            Some("next") => {
                let state = self.control.state.lock().unwrap_or_else(|p| p.into_inner());
                let total = if self.only_nonpasses {
                    state.nonpasses.len()
                } else {
                    state.rows.len()
                };
                self.page = (self.page + 1).min(total.saturating_sub(1) / PAGE);
            }
            Some("filter") => {
                self.only_nonpasses = !self.only_nonpasses;
                self.page = 0;
            }
            _ => return false,
        }
        self.painted_revision = 0;
        true
    }
    pub(super) fn snapshot(&self) -> Json {
        let state = self.control.state.lock().unwrap_or_else(|p| p.into_inner());
        snapshot(&state, self.running(), self.reports.as_ref())
    }
    pub(super) fn paint(&mut self, document: &mut Document) -> Result<bool, String> {
        let state = self.control.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.revision == self.painted_revision {
            return Ok(false);
        }
        let mut texts: Vec<(String, String)> = vec![
            ("state".into(), match state.mode {
                "ready" => "Ready to run", "running" => "Running on this device", "stopping" => "Stopping after the current slice",
                "cancelled" => "Stopped · partial run", "complete" => "Run complete", _ => "Run blocked · incomplete",
            }.into()),
            ("progress".into(), format!("{} / {TOTAL} cases completed", state.rows.len())),
            ("pending".into(), format!("Pending: {}", TOTAL - state.rows.len())),
            ("current".into(), if state.current.is_empty() {"No case is running.".into()} else {format!("{} · {}", state.current, state.phase)}),
            ("filter".into(), if self.only_nonpasses {"Show all results"} else {"Show non-passes"}.into()),
            ("summary".into(), if state.error.is_empty() {
                format!("{:.2} seconds active test work · {:.2} MiB peak VM heap. Pending cases are untested.",
                    state.active_micros as f64 / 1e6, state.peak_heap as f64 / 1_048_576.0)
            } else {state.error.clone()}),
            ("detail".into(), "Timeouts use a cooperative six-second active-work deadline. Displayed reasons are capped at 256 UTF-8 bytes; full evidence is saved to the latest native run report.".into()),
        ];
        for (category, title) in [
            ("pass", "Pass"),
            ("fail", "Fail"),
            ("unsupported", "Unsupported"),
            ("resource", "Resource"),
            ("timeout", "Timeout"),
            ("harness", "Harness"),
        ] {
            texts.push((
                category.into(),
                format!(
                    "{title}: {}",
                    state.counts.get(category).copied().unwrap_or(0)
                ),
            ));
        }
        let errors: usize = ["internal", "verification", "protocol"]
            .iter()
            .map(|category| state.counts.get(*category).copied().unwrap_or(0))
            .sum();
        texts.push(("error".into(), format!("Runner errors: {errors}")));
        let total = if self.only_nonpasses {
            state.nonpasses.len()
        } else {
            state.rows.len()
        };
        self.page = self.page.min(total.saturating_sub(1) / PAGE);
        let start = self.page * PAGE;
        texts.push((
            "page".into(),
            if total == 0 {
                "No matching completed results".into()
            } else {
                format!(
                    "Results {}–{} of {total}",
                    start + 1,
                    (start + PAGE).min(total)
                )
            },
        ));
        for i in 0..PAGE {
            let row = if start + i < total {
                let index = if self.only_nonpasses {
                    state.nonpasses[start + i] as usize
                } else {
                    start + i
                };
                let row = &state.rows[index];
                format!(
                    "{} · {}#{}\n{}",
                    row.category.name().to_uppercase(),
                    state.paths[row.source as usize],
                    row.variant.name(),
                    row.reason
                )
            } else {
                String::new()
            };
            texts.push((format!("row-{i}"), row));
        }
        for (id, text) in texts {
            let node = document
                .find(&format!("t262-{id}"))
                .ok_or_else(|| format!("Test262 fixture missing {id}"))?;
            document.set_text(node, &text)?;
        }
        self.painted_revision = state.revision;
        Ok(true)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
fn bounded(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}
fn row_reason(value: &str) -> Box<str> {
    if value.len() <= MAX_REASON_BYTES {
        return value.into();
    }
    let mut end = MAX_REASON_BYTES - 3;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end]).into_boxed_str()
}
fn snapshot(state: &State, running: bool, reports: Option<&PathBuf>) -> Json {
    json!({"state":state.mode,"running":running,"completed":state.rows.len(),"total":TOTAL,
        "pending":TOTAL-state.rows.len(),"runId":state.run_id,"environment":state.environment,"counts":state.counts,"current":state.current,"phase":state.phase,
        "activeMicros":state.active_micros,"peakHeapBytes":state.peak_heap,"error":state.error,
        "reportDirectory":reports,"edition":2025,"testSources":SOURCES,"resources":RESOURCES,
        "corpusCommit":COMMIT,"testTreeSHA256":TEST_SHA,"harnessTreeSHA256":HARNESS_SHA,
        "specificationSHA256":SPEC_SHA,"scopePolicy":POLICY,"scopePolicySHA256":POLICY_SHA,
        "headerSHA256":HEADER_SHA,"bodySHA256":state.body_sha,
        "reportBytes":state.report_bytes,"reportLimitBytes":MAX_REPORT,
        "diagnosticMemory":{"retainedUIBytes":state.ui_bytes(),"uiLimitBytes":MAX_UI_BYTES,
            "sourceBufferBytes":state.source_buffer_bytes,"peakSourceBufferBytes":state.peak_source_buffer_bytes,
            "sourceBufferLimitBytes":MAX_SOURCE_BUFFERS,"uiReasonLimitBytes":MAX_REASON_BYTES,
            "accounting":"Host source/index/JSON buffers are conservative estimates, separate from VM heap; display reasons may truncate, disk evidence does not."},
        "fullRun":state.mode=="complete" && state.rows.len()==TOTAL,
        "profile":{"fuel":10_000_000,"activeMilliseconds":2000,"heapBytes":16*1024*1024},
        "caseDeadline":{"activeMilliseconds":6000,"cooperative":true},"freshRealms":true,
        "harnessPolicy":"modern-separate-scripts-v2",
        "negativePolicy":"modern-phase-and-intrinsic-identity-v2","variantPolicy":"strict-sloppy-raw-module-v1","scope":"es2025"})
}
fn save_summary(control: &Control, directory: &PathBuf) -> Result<(), String> {
    let state = control.state.lock().unwrap_or_else(|p| p.into_inner());
    let report = snapshot(
        &state,
        control.running.load(Ordering::Acquire) && matches!(state.mode, "running" | "stopping"),
        Some(directory),
    );
    drop(state);
    let temp = directory.join("summary.json.tmp");
    std::fs::write(
        &temp,
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(temp, directory.join("summary.json")).map_err(|e| e.to_string())
}
fn run_suite(control: &Control, package: &Path, directory: &PathBuf) -> Result<(), String> {
    // One active native test worker avoids overlap after navigation/reload and
    // keeps the latest report coherent when multiple windows open the fixture.
    let _guard = loop {
        if !control.allowed() {
            control.update(|state| {
                state.mode = "cancelled";
                state.phase = "Stopped before starting".into();
            });
            return Ok(());
        }
        match RUN_GATE.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::Poisoned(error)) => break error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(10))
            }
        }
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        control.update(|state| state.run_id = format!("{}-{nanos}", std::process::id()));
        create_dir_all(directory).map_err(|error| error.to_string())?;
        // Mark the new run incomplete before replacing prior case evidence.
        save_summary(control, directory)?;
        File::create(directory.join("results.jsonl")).map_err(|error| error.to_string())?;
        run_suite_inner(control, package, directory)
    }))
    .unwrap_or_else(|_| Err("Native Test262 worker panicked; run incomplete.".into()));
    control.update(|state| state.source_buffer_bytes = 0);
    if control.cancelled.load(Ordering::Acquire) {
        control.update(|state| {
            state.mode = "cancelled";
            state.phase = "Stopped".into();
        });
    } else if let Err(error) = &result {
        control.update(|state| {
            state.mode = "blocked";
            state.error = bounded(error, 512);
        });
    }
    let saved = save_summary(control, directory);
    if control.cancelled.load(Ordering::Acquire) {
        return saved;
    }
    result.and(saved)
}
fn run_suite_inner(control: &Control, path: &Path, directory: &PathBuf) -> Result<(), String> {
    let mut package = Package::open(path, &mut || control.allowed())?;
    control.try_update(|state| {
        state.body_sha = BODY_SHA.into();
        state.source_buffers(package.peak_buffers)?;
        state.reserve_ui()
    })?;
    let mut output =
        BufWriter::new(File::create(directory.join("results.jsonl")).map_err(|e| e.to_string())?);
    let run_id = control
        .state
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .run_id
        .clone();
    let mut report_bytes = 0usize;
    'sources: while let Some(case) = package.next_test(&mut || control.allowed())? {
        let source_index = control.try_update(|state| {
            state.source_buffers(package.peak_buffers)?;
            state.add_source(case.path())
        })?;
        for &variant in &case.variants {
            if !control.allowed() {
                break 'sources;
            }
            let id = format!("{}#{}", case.path(), variant.name());
            let request = case.request(variant, &package.header)?;
            let encoded = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
            // Account native request serialization, the transient JSON parse,
            // and the retained modern runner source copies independently of VM
            // bytecode/heap accounting. The compiler's own memory is separate.
            let buffers = package.retained_bytes()
                + case.bytes
                + package::json_bytes(&request) * 2
                + encoded.capacity() * 2;
            control.try_update(|state| {
                state.source_buffers(buffers)?;
                state.current = id.clone();
                state.phase = "test_compile".into();
                Ok(())
            })?;
            let mut runner = ModernTest262Runner::start(&encoded)
                .map_err(|e| format!("Modern Test262 request rejected: {e}"))?;
            drop(encoded);
            drop(request);
            let mut evidence = None;
            let mut phase = "";
            while control.allowed() {
                if runner.phase() != phase {
                    phase = runner.phase();
                    control.update(|state| state.phase = phase.into());
                }
                let outcome = runner.step();
                if runner.active_time() > Duration::from_secs(6) {
                    let mut timeout = runner.progress_statistics();
                    timeout["status"] = json!("error");
                    timeout["phase"] = json!(runner.phase());
                    timeout["category"] = json!("timeout");
                    timeout["message"] = json!("Cooperative active-work case deadline exceeded");
                    if let Some(outcome) = outcome {
                        if let Some(stats) = outcome.get("statistics") {
                            timeout["statistics"] = stats.clone();
                        }
                        timeout["terminalOutcome"] = outcome;
                    }
                    evidence = Some(timeout);
                    break;
                }
                if outcome.is_some() {
                    evidence = outcome;
                    break;
                }
            }
            let Some(evidence) = evidence else {
                break 'sources;
            };
            let verdict = if evidence["category"] == "timeout" {
                json!({"category":"timeout","reason":evidence["message"]})
            } else {
                classify_result(case.metadata(), &evidence)
            };
            let category = Category::parse(
                verdict["category"]
                    .as_str()
                    .ok_or("Missing modern verdict category")?,
            )?;
            let reason = verdict["reason"].as_str().unwrap_or("");
            let full_reason = format!("{reason} {}", evidence["message"].as_str().unwrap_or(""));
            let row = Row {
                source: source_index,
                variant,
                category,
                reason: row_reason(&full_reason),
            };
            control.try_update(|state| state.admit_row(&row))?;
            let active = runner.active_time().as_micros().min(u64::MAX as u128) as u64;
            let uses_thread_cpu_time = runner.uses_thread_cpu_time();
            drop(runner);
            let peak = evidence["statistics"]["peakHeapBytes"]
                .as_u64()
                .unwrap_or(0);
            let mut report = json!({"id":id,"path":case.path(),"variant":variant.name(),"sourceSHA256":case.source_sha(),
                "category":category.name(),"reason":reason,"evidence":evidence,"activeMicros":active,
                "usesThreadCPUTime":uses_thread_cpu_time,"runId":run_id,
                "uiReasonTruncated":full_reason.len()>MAX_REASON_BYTES});
            if let Some(negative) = case.metadata().get("negative") {
                report["negative"] = negative.clone();
            }
            let bytes = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
            control.try_update(|state| {
                state.source_buffers(
                    package.retained_bytes()
                        + case.bytes
                        + package::json_bytes(&report)
                        + bytes.capacity(),
                )
            })?;
            let next_bytes = report_bytes.saturating_add(bytes.len() + 1);
            if next_bytes > MAX_REPORT {
                return Err("Test262 evidence exceeded the 128 MiB report limit".into());
            }
            output
                .write_all(&bytes)
                .and_then(|_| output.write_all(b"\n"))
                .map_err(|e| e.to_string())?;
            report_bytes = next_bytes;
            let completed = control.try_update(|state| {
                state.push_row(row);
                state.report_bytes = report_bytes;
                state.active_micros = state.active_micros.saturating_add(active);
                state.peak_heap = state.peak_heap.max(peak);
                state.phase = "completed".into();
                state.source_buffers(package.retained_bytes() + case.bytes)?;
                Ok(state.rows.len())
            })?;
            drop(bytes);
            drop(report);
            if completed.is_multiple_of(100) {
                output.flush().map_err(|e| e.to_string())?;
                save_summary(control, directory)?;
            }
        }
    }
    output.flush().map_err(|e| e.to_string())?;
    if !control.cancelled.load(Ordering::Acquire) {
        control.update(|state| state.phase = "Verifying final resources and package EOF".into());
        package.finish(&mut || control.allowed())?;
        control.try_update(|state| {
            if state.rows.len() != TOTAL
                || state.paths.len() != SOURCES
                || state.counts.values().sum::<usize>() != TOTAL
            {
                return Err(
                    "Test262 completed variant/source counts do not match the pinned inventory"
                        .into(),
                );
            }
            state.mode = "complete";
            state.phase = "All selected cases completed".into();
            Ok(())
        })?;
    }
    Ok(())
}

/// # Safety
/// Handle is live/exclusive. Free the returned JSON with mantle_string_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_test262_snapshot(handle: *mut c_void) -> *mut c_char {
    let value = unsafe { browser(handle) }
        .and_then(|b| b.test262.as_ref())
        .map(Session::snapshot)
        .unwrap_or_else(|| json!({"error":"no Test262 diagnostic session"}));
    string(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    const HTML: &str = include_str!("../../../fixtures/browser/test262/index.html");
    static TEMP_ID: AtomicU64 = AtomicU64::new(0);
    struct Temporary(PathBuf);
    impl Temporary {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "mantle-live-test262-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
            create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn document() -> Document {
        Document::parse(FIXTURE, HTML).unwrap()
    }
    fn text(document: &Document, id: &str) -> String {
        document.web_text(document.find(id).unwrap()).unwrap()
    }

    fn frame(browser: &mut Browser) -> Json {
        browser
            .frame(960.0, 640.0, &mut |text, size, _, width| {
                (
                    (text.chars().count() as f32 * size * 0.5).min(width.max(1.0)),
                    size * 1.3,
                )
            })
            .unwrap()
    }
    fn configured_browser(directory: &Temporary) -> Browser {
        let mut browser = Browser::new();
        browser.open(FIXTURE, HTML).unwrap();
        browser
            .test262
            .as_mut()
            .unwrap()
            .configure(
                directory.0.join("missing-package.gz").to_str().unwrap(),
                directory.0.join("reports").to_str().unwrap(),
                "{}",
            )
            .unwrap();
        browser
    }
    fn wait_until(mut predicate: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !predicate() {
            assert!(
                Instant::now() < deadline,
                "diagnostic worker did not reach the expected state"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn wait_for_exit(control: &Control) {
        wait_until(|| !control.running.load(Ordering::Acquire));
    }
    unsafe fn response_json(response: *mut c_char) -> Json {
        let value =
            serde_json::from_str(unsafe { CStr::from_ptr(response) }.to_str().unwrap()).unwrap();
        unsafe { mantle_string_free(response) };
        value
    }

    #[test]
    fn native_work_active_tracks_real_paused_worker_without_conflating_page_waiting() {
        // Keep this real worker before package admission, sharing the same gate
        // as all other test/production workers. No test corpus is ever loaded.
        let gate = RUN_GATE.lock().unwrap_or_else(|p| p.into_inner());
        let directory = Temporary::new();
        let mut browser = configured_browser(&directory);
        let session = browser.test262.as_mut().unwrap();
        session.active(false);
        session.start();
        let control = session.control.clone();
        assert!(session.running());
        assert!(!session.work_active());
        let paused = frame(&mut browser);
        assert_eq!(paused["runtime_state"], "waiting");
        assert_eq!(paused["native_work_active"], false);
        browser.test262.as_ref().unwrap().active(true);
        let resumed = frame(&mut browser);
        assert_eq!(resumed["runtime_state"], "waiting");
        assert_eq!(resumed["native_work_active"], true);
        assert_eq!(resumed["next_wake_ms"], 100.0);
        browser.test262.as_ref().unwrap().active(false);
        assert_eq!(frame(&mut browser)["native_work_active"], false);
        browser.test262.as_ref().unwrap().active(true);
        assert_eq!(frame(&mut browser)["native_work_active"], true);

        // Hold the terminal publication lock so cancellation is observed while
        // the real worker's running bit is still true. Stop must release work
        // activity before the worker can finish; neither joins on the UI path.
        let terminal = control.state.lock().unwrap_or_else(|p| p.into_inner());
        std::thread::scope(|scope| {
            let session = browser.test262.as_ref().unwrap();
            let stop = scope.spawn(move || session.stop());
            wait_until(|| control.cancelled.load(Ordering::Acquire));
            assert!(session.running());
            assert!(!session.work_active());
            assert!(!browser.native_work_active());
            drop(terminal);
            stop.join().unwrap();
        });
        wait_for_exit(&control);
        drop(gate);
        let stopped = frame(&mut browser);
        assert_eq!(stopped["runtime_state"], "finished");
        assert_eq!(stopped["native_work_active"], false);
        assert!(stopped["next_wake_ms"].is_null());
        assert_eq!(
            browser.test262.as_ref().unwrap().snapshot()["state"],
            "cancelled"
        );
    }

    #[test]
    fn navigation_removes_real_native_work_even_before_old_worker_exits() {
        let gate = RUN_GATE.lock().unwrap_or_else(|p| p.into_inner());
        let directory = Temporary::new();
        let mut browser = configured_browser(&directory);
        let session = browser.test262.as_mut().unwrap();
        session.start();
        let control = session.control.clone();
        assert_eq!(frame(&mut browser)["native_work_active"], true);
        browser
            .open("mantle://fixture/counter/index.html", "<p>New page</p>")
            .unwrap();
        assert!(control.cancelled.load(Ordering::Acquire));
        assert!(browser.test262.is_none());
        assert_eq!(frame(&mut browser)["native_work_active"], false);
        wait_for_exit(&control);
        drop(gate);
    }

    #[test]
    fn missing_package_worker_terminal_and_final_repaint_release_native_work() {
        let gate = RUN_GATE.lock().unwrap_or_else(|p| p.into_inner());
        let directory = Temporary::new();
        let mut browser = configured_browser(&directory);
        let session = browser.test262.as_mut().unwrap();
        session.start();
        let control = session.control.clone();
        assert_eq!(frame(&mut browser)["native_work_active"], true);
        drop(gate);
        wait_for_exit(&control);
        let session = browser.test262.as_ref().unwrap();
        assert!(!session.work_active());
        assert!(
            session.needs_poll(),
            "terminal revision still needs its final repaint"
        );
        assert_eq!(session.snapshot()["state"], "blocked");
        assert_eq!(session.snapshot()["completed"], 0);
        let final_frame = frame(&mut browser);
        assert_eq!(final_frame["native_work_active"], false);
        assert_eq!(final_frame["runtime_state"], "finished");
        assert!(final_frame["next_wake_ms"].is_null());
        assert!(!browser.test262.as_ref().unwrap().needs_poll());
        assert_eq!(frame(&mut browser)["native_work_active"], false);
    }

    #[test]
    fn worker_finishing_during_layout_keeps_final_status_repaint_scheduled() {
        // The old running revision is painted before layout. Releasing the
        // real worker from the first measurement makes its final revision land
        // deterministically between paint and the frame's polling decision.
        let mut gate = Some(RUN_GATE.lock().unwrap_or_else(|p| p.into_inner()));
        let directory = Temporary::new();
        let mut browser = configured_browser(&directory);
        browser.test262.as_mut().unwrap().start();
        let control = browser.test262.as_ref().unwrap().control.clone();
        let first = browser
            .frame(960.0, 640.0, &mut |text, size, _, width| {
                if let Some(held) = gate.take() {
                    drop(held);
                    wait_for_exit(&control);
                }
                (
                    (text.chars().count() as f32 * size * 0.5).min(width.max(1.0)),
                    size * 1.3,
                )
            })
            .unwrap();
        assert!(gate.is_none(), "fixture must reach text measurement");
        assert!(!control.running.load(Ordering::Acquire));
        assert_eq!(
            browser.test262.as_ref().unwrap().snapshot()["state"],
            "blocked"
        );
        assert_eq!(
            text(&browser.document.as_ref().unwrap().borrow(), "t262-state"),
            "Running on this device"
        );
        assert!(browser.test262.as_ref().unwrap().needs_poll());
        assert_eq!(first["native_work_active"], false);
        assert_eq!(first["runtime_state"], "waiting");
        assert_eq!(first["next_wake_ms"], 100.0);

        let final_frame = frame(&mut browser);
        assert_eq!(
            text(&browser.document.as_ref().unwrap().borrow(), "t262-state"),
            "Run blocked · incomplete"
        );
        assert_eq!(final_frame["runtime_state"], "finished");
        assert_eq!(final_frame["native_work_active"], false);
        assert!(final_frame["next_wake_ms"].is_null());
        assert!(!browser.test262.as_ref().unwrap().needs_poll());
    }

    #[test]
    fn absent_and_unconfigured_diagnostic_work_report_false() {
        let mut browser = Browser::new();
        assert_eq!(frame(&mut browser)["native_work_active"], false);
        browser.open(FIXTURE, HTML).unwrap();
        assert_eq!(frame(&mut browser)["native_work_active"], false);
        browser.test262.as_mut().unwrap().start();
        assert_eq!(
            browser.test262.as_ref().unwrap().snapshot()["state"],
            "blocked"
        );
        let blocked = frame(&mut browser);
        assert_eq!(blocked["native_work_active"], false);
        assert!(blocked["next_wake_ms"].is_null());
        browser.test262.as_ref().unwrap().active(false);
        browser.test262.as_ref().unwrap().active(true);
        assert_eq!(frame(&mut browser)["native_work_active"], false);
    }

    #[test]
    fn native_frame_error_responses_also_report_actual_worker_activity() {
        let gate = RUN_GATE.lock().unwrap_or_else(|p| p.into_inner());
        let directory = Temporary::new();
        let mut browser = configured_browser(&directory);
        browser.test262.as_mut().unwrap().start();
        let control = browser.test262.as_ref().unwrap().control.clone();
        let handle = (&mut browser as *mut Browser).cast::<c_void>();
        // A viewport validation error does not terminate the actual diagnostic
        // worker. Its activity flag remains factual even on an error response.
        let unstyled = unsafe { response_json(mantle_frame(handle, 0.0, 600.0, None)) };
        assert_eq!(unstyled["native_work_active"], true);
        assert_eq!(unstyled["error"], "invalid viewport dimensions");
        let styled = unsafe { response_json(mantle_frame_styled(handle, 0.0, 600.0, None)) };
        assert_eq!(styled["native_work_active"], true);
        assert_eq!(styled["error"], "invalid viewport dimensions");
        browser.test262.as_ref().unwrap().stop();
        let stopped = unsafe { response_json(mantle_frame(handle, 0.0, 600.0, None)) };
        assert_eq!(stopped["native_work_active"], false);
        wait_for_exit(&control);
        drop(gate);
        let invalid = unsafe { response_json(mantle_frame(std::ptr::null_mut(), 1.0, 1.0, None)) };
        assert_eq!(invalid["native_work_active"], false);
        let invalid =
            unsafe { response_json(mantle_frame_styled(std::ptr::null_mut(), 1.0, 1.0, None)) };
        assert_eq!(invalid["native_work_active"], false);
    }

    #[test]
    fn counts_filter_and_pagination_preserve_partial_results() {
        let mut session = Session::new();
        session.control.update(|state| {
            state.mode = "cancelled";
            state.reserve_ui().unwrap();
            for index in 0..12 {
                let category = if index == 1 {
                    Category::Resource
                } else {
                    Category::Pass
                };
                let source = state.add_source(&format!("case-{index}")).unwrap();
                let row = Row {
                    source,
                    variant: Variant::Sloppy,
                    category,
                    reason: "evidence".into(),
                };
                state.admit_row(&row).unwrap();
                state.push_row(row);
            }
        });
        let mut document = document();
        assert!(session.paint(&mut document).unwrap());
        assert!(!session.paint(&mut document).unwrap());
        assert_eq!(text(&document, "t262-pass"), "Pass: 11");
        assert_eq!(text(&document, "t262-resource"), "Resource: 1");
        assert_eq!(session.snapshot()["pending"], TOTAL - 12);
        assert_eq!(session.snapshot()["fullRun"], false);
        assert!(session.event(&document, document.find("t262-next").unwrap(), "click"));
        session.paint(&mut document).unwrap();
        assert_eq!(text(&document, "t262-page"), "Results 11–12 of 12");
        assert!(session.event(&document, document.find("t262-filter").unwrap(), "click"));
        session.paint(&mut document).unwrap();
        assert_eq!(text(&document, "t262-page"), "Results 1–1 of 1");
        assert!(text(&document, "t262-row-0").contains("RESOURCE · case-1"));
        assert_eq!(text(&document, "t262-row-1"), "");
    }

    #[test]
    fn compact_ui_retains_every_variant_under_an_explicit_byte_cap() {
        let mut state = State::default();
        state.reserve_ui().unwrap();
        let path = "p".repeat(512);
        for _ in 0..SOURCES {
            state.add_source(&path).unwrap();
        }
        for index in 0..TOTAL {
            let row = Row {
                source: (index % SOURCES) as u32,
                variant: Variant::Strict,
                category: Category::Unsupported,
                reason: "x".repeat(MAX_REASON_BYTES).into_boxed_str(),
            };
            state.admit_row(&row).unwrap();
            state.push_row(row);
        }
        assert_eq!(state.rows.len(), TOTAL);
        assert_eq!(state.paths.len(), SOURCES);
        assert_eq!(state.nonpasses.len(), TOTAL);
        assert_eq!(state.counts["unsupported"], TOTAL);
        assert!(state.ui_bytes() < MAX_UI_BYTES);
        assert!(state.add_source("extra").is_err());
        let row = Row {
            source: 0,
            variant: Variant::Raw,
            category: Category::Pass,
            reason: "".into(),
        };
        assert!(state.admit_row(&row).is_err());
        state.mode = "blocked";
        assert_eq!(snapshot(&state, false, None)["fullRun"], false);
    }

    #[test]
    fn ui_reason_truncation_is_utf8_safe_and_does_not_modify_full_evidence() {
        let full = "語".repeat(200);
        let original = full.clone();
        let abbreviated = row_reason(&full);
        assert!(abbreviated.len() <= MAX_REASON_BYTES);
        assert!(abbreviated.ends_with('…'));
        assert_eq!(full, original);
        assert_eq!(&*row_reason("short"), "short");
        let snapshot = Session::new().snapshot();
        assert_eq!(snapshot["edition"], 2025);
        assert_eq!(snapshot["total"], TOTAL);
        assert_eq!(snapshot["testSources"], SOURCES);
        assert_eq!(snapshot["resources"], RESOURCES);
        assert_eq!(snapshot["bodySHA256"], "");
        assert_eq!(snapshot["headerSHA256"], HEADER_SHA);
        assert_eq!(
            snapshot["diagnosticMemory"]["sourceBufferLimitBytes"],
            MAX_SOURCE_BUFFERS
        );
        assert_eq!(snapshot["diagnosticMemory"]["uiLimitBytes"], MAX_UI_BYTES);
    }

    #[test]
    fn final_worker_revision_requests_one_last_frame() {
        let mut session = Session::new();
        let mut document = document();
        session.paint(&mut document).unwrap();
        session.control.running.store(true, Ordering::Release);
        assert!(session.needs_poll());
        session.control.update(|state| state.mode = "cancelled");
        session.control.running.store(false, Ordering::Release);
        assert!(session.needs_poll());
        session.paint(&mut document).unwrap();
        assert!(!session.needs_poll());
        assert_eq!(text(&document, "t262-state"), "Stopped · partial run");
    }

    #[test]
    fn navigation_revokes_native_diagnostic_session() {
        let mut browser = Browser::new();
        browser.open("https://example.test/", HTML).unwrap();
        assert!(browser.test262.is_none());
        browser.open(FIXTURE, HTML).unwrap();
        let control = browser.test262.as_ref().unwrap().control.clone();
        browser
            .open("mantle://fixture/counter/index.html", "<p>new page</p>")
            .unwrap();
        assert!(browser.test262.is_none());
        assert!(control.cancelled.load(Ordering::Acquire));
        assert!(!control.allowed());
    }

    #[test]
    fn cancellation_wakes_a_background_paused_worker() {
        let session = Session::new();
        session.active(false);
        let control = session.control.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || send.send(control.allowed()).unwrap());
        assert!(receive.recv_timeout(Duration::from_millis(20)).is_err());
        session.stop();
        assert!(!receive.recv_timeout(Duration::from_secs(2)).unwrap());
        worker.join().unwrap();
    }

    #[test]
    fn package_rejects_uncompressed_and_oversized_data() {
        let directory = Temporary::new();
        let path = directory.0.join("package.jsonl");
        let session = Session::new();
        std::fs::write(&path, b"{}\n").unwrap();
        assert!(
            Package::open(&path, &mut || session.control.allowed())
                .err()
                .unwrap()
                .contains("gzip")
        );
        std::fs::write(&path, b"{}").unwrap();
        assert!(
            Package::open(&path, &mut || session.control.allowed())
                .err()
                .unwrap()
                .contains("gzip")
        );
        let file = File::create(&path).unwrap();
        file.set_len(package::MAX_COMPRESSED + 1).unwrap();
        assert!(
            Package::open(&path, &mut || session.control.allowed())
                .err()
                .unwrap()
                .contains("16 MiB")
        );
    }

    #[test]
    fn incomplete_run_writes_an_honest_terminal_summary() {
        let directory = Temporary::new();
        let session = Session::new();
        session.control.running.store(true, Ordering::Release);
        assert!(run_suite(&session.control, &directory.0.join("missing"), &directory.0).is_err());
        let report: Json =
            serde_json::from_slice(&std::fs::read(directory.0.join("summary.json")).unwrap())
                .unwrap();
        assert_eq!(report["state"], "blocked");
        assert_eq!(report["running"], false);
        assert_eq!(report["completed"], 0);
        assert_eq!(report["pending"], TOTAL);
        assert_eq!(report["fullRun"], false);
        session.control.running.store(false, Ordering::Release);
    }
}
