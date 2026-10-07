//! Bundled diagnostic fixture. One background worker executes fresh JS realms;
//! it never touches a document or exposes a guest native-call capability.
use super::*;
use rustscript_js::test262::{Test262Runner, classify_result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, create_dir_all};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub(super) const FIXTURE: &str = "mantle://fixture/test262/index.html";
const COMMIT: &str = "7da91bceb9ce7613f87db47ddd1292a2dda58b42";
const SUITE_SHA: &str = "68112b3f9e2bd04212b056daf66b92b6883bebc31873681be24561cd938f3ea9";
const BODY_SHA: &str = "795c5d690f7d094cf89667682eadfe7d3672cfc071054dd239ace91881863625";
const HARNESS_SHA: &str = "e2fe3c7da0f49b19f7b1ea4b1d0f1fed7014236dc146736f3c081397cc5388e6";
// Serialize diagnostic workers (and latest-report writes) across windows and
// navigation. Cancellation never joins a worker on the UI thread.
static RUN_GATE: Mutex<()> = Mutex::new(());
const TOTAL: usize = 11_552;
const PAGE: usize = 10;
const MAX_LINE: u64 = 2 * 1024 * 1024;
const MAX_PACKAGE: u64 = 16 * 1024 * 1024;
const MAX_REPORT: usize = 128 * 1024 * 1024;

#[derive(Default)]
struct Row {
    path: String,
    category: String,
    reason: String,
}
struct State {
    revision: u64,
    run_id: String,
    environment: Json,
    mode: &'static str,
    counts: BTreeMap<String, usize>,
    rows: Vec<Row>,
    nonpasses: Vec<usize>,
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
            nonpasses: Vec::new(),
            current: String::new(),
            phase: String::new(),
            active_micros: 0,
            peak_heap: 0,
            error: String::new(),
            body_sha: String::new(),
        }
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
            ("detail".into(), "Timeouts use a cooperative six-second active-work deadline. Full diagnostic evidence is saved to the latest native run report.".into()),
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
                    state.nonpasses[start + i]
                } else {
                    start + i
                };
                let row = &state.rows[index];
                format!(
                    "{} · {}\n{}",
                    row.category.to_uppercase(),
                    row.path,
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
fn snapshot(state: &State, running: bool, reports: Option<&PathBuf>) -> Json {
    json!({"state":state.mode,"running":running,"completed":state.rows.len(),"total":TOTAL,
        "pending":TOTAL-state.rows.len(),"runId":state.run_id,"environment":state.environment,"counts":state.counts,"current":state.current,"phase":state.phase,
        "activeMicros":state.active_micros,"peakHeapBytes":state.peak_heap,"error":state.error,
        "reportDirectory":reports,"corpusCommit":COMMIT,"suiteSHA256":SUITE_SHA,"bodySHA256":state.body_sha,
        "fullRun":state.mode=="complete" && state.rows.len()==TOTAL,
        "profile":{"fuel":10_000_000,"activeMilliseconds":2000,"heapBytes":16*1024*1024},
        "caseDeadline":{"activeMilliseconds":6000,"cooperative":true},"freshRealms":true,
        "harnessPolicy":"legacy-exact-concatenation-with-independent-preflight-v1",
        "negativePolicy":"phase-and-intrinsic-identity-v1","unmarkedMode":"non_strict","scope":"primary"})
}
fn line(reader: &mut BufReader<File>) -> Result<Option<Json>, String> {
    let mut bytes = Vec::new();
    let n = reader
        .by_ref()
        .take(MAX_LINE + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    if n as u64 > MAX_LINE || bytes.last() != Some(&b'\n') {
        return Err("Test262 package line is incomplete or too large".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("Invalid Test262 package JSON: {e}"))
}
fn open_package(path: &PathBuf, control: &Control) -> Result<(BufReader<File>, Json), String> {
    let file = File::open(path).map_err(|e| format!("Test262 package unavailable: {e}"))?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_PACKAGE {
        return Err("Test262 package exceeds 16 MiB".into());
    }
    let mut reader = BufReader::new(file);
    let header = line(&mut reader)?.ok_or("Test262 package is empty")?;
    if header["format"] != "mantle-test262-es5-v1"
        || header["commit"] != COMMIT
        || header["suiteSHA256"] != SUITE_SHA
        || header["variants"] != TOTAL
        || header["scope"] != "primary"
        || header["unmarkedMode"] != "non_strict"
        || header["bodySHA256"] != BODY_SHA
        || header["harness"].as_str().is_none_or(|s| {
            s.len() > 1024 * 1024 || format!("{:x}", Sha256::digest(s.as_bytes())) != HARNESS_SHA
        })
    {
        return Err(
            "Test262 package provenance or harness does not match the pinned ES5 suite".into(),
        );
    }
    let start = reader.stream_position().map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut bytes = [0u8; 32768];
    loop {
        if !control.allowed() {
            return Err("Run cancelled while validating package".into());
        }
        let n = reader.read(&mut bytes).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
    }
    let actual = format!("{:x}", hash.finalize());
    if header["bodySHA256"] != actual {
        return Err("Test262 package checksum mismatch".into());
    }
    reader
        .seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    Ok((reader, header))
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
fn run_suite(control: &Control, package: &PathBuf, directory: &PathBuf) -> Result<(), String> {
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
fn run_suite_inner(
    control: &Control,
    package: &PathBuf,
    directory: &PathBuf,
) -> Result<(), String> {
    create_dir_all(directory)
        .map_err(|e| format!("Cannot create Test262 report directory: {e}"))?;
    let (mut reader, header) = open_package(package, control)?;
    control
        .update(|state| state.body_sha = header["bodySHA256"].as_str().unwrap_or_default().into());
    let harness = header["harness"].as_str().expect("validated header");
    let mut output =
        BufWriter::new(File::create(directory.join("results.jsonl")).map_err(|e| e.to_string())?);
    let mut report_bytes = 0usize;
    let mut previous = String::new();
    for index in 0..TOTAL {
        if !control.allowed() {
            break;
        }
        let case = line(&mut reader)?.ok_or("Test262 package ended before all cases were read")?;
        let path = case["path"].as_str().ok_or("Test262 case has no path")?;
        let strict = case["strict"]
            .as_bool()
            .ok_or("Test262 case has no strictness")?;
        let source = case["test"].as_str().ok_or("Test262 case has no source")?;
        if path.is_empty()
            || path.len() > 512
            || path <= previous.as_str()
            || source.len() > 1024 * 1024
            || case
                .get("negative")
                .is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 256))
        {
            return Err("Test262 case metadata, ordering or source length is invalid".into());
        }
        previous = path.into();
        let id = format!("{path}#{}", if strict { "strict" } else { "non_strict" });
        let prefix = if strict {
            "\"use strict\";\nvar strict_mode = true;\n"
        } else {
            "var strict_mode = false; \n"
        };
        let harness_source = format!("{prefix}{harness}");
        let request = json!({"url":format!("test262://{COMMIT}/{path}"),"source":format!("{harness_source}{source}\n"),
            "testStartLine":harness_source.split('\n').count(),"harnessSource":harness_source,"strict":strict});
        control.update(|state| {
            state.current = id.clone();
            state.phase = "compile".into();
        });
        let mut runner =
            Test262Runner::start(&serde_json::to_vec(&request).map_err(|e| e.to_string())?)
                .map_err(|e| format!("Test262 request rejected: {e}"))?;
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
                    for key in ["statistics", "harnessStatistics"] {
                        if let Some(value) = outcome.get(key) {
                            timeout[key] = value.clone();
                        }
                    }
                    timeout["terminalOutcome"] = outcome;
                }
                evidence = Some(timeout);
                break;
            }
            if let Some(outcome) = outcome {
                evidence = Some(outcome);
                break;
            }
        }
        let Some(evidence) = evidence else {
            break;
        };
        let verdict = if evidence["category"] == "timeout" {
            json!({"category":"timeout","reason":evidence["message"]})
        } else {
            classify_result(&case, &evidence)
        };
        let category = verdict["category"]
            .as_str()
            .ok_or("invalid Test262 verdict")?;
        let reason = verdict["reason"].as_str().unwrap_or("");
        let active = runner.active_time().as_micros().min(u64::MAX as u128) as u64;
        let peak = evidence["statistics"]["peakHeapBytes"]
            .as_u64()
            .unwrap_or(0)
            .max(
                evidence["harnessStatistics"]["peakHeapBytes"]
                    .as_u64()
                    .unwrap_or(0),
            );
        let mut report = json!({"id":id,"path":path,"strict":strict,
            "category":category,"reason":reason,"evidence":evidence,"activeMicros":active,
            "usesThreadCPUTime":runner.uses_thread_cpu_time()});
        if let Some(negative) = case.get("negative") {
            report["negative"] = negative.clone();
        }
        report["runId"] = json!(
            control
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .run_id
        );
        let bytes = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
        report_bytes = report_bytes.saturating_add(bytes.len() + 1);
        if report_bytes > MAX_REPORT {
            return Err("Test262 evidence exceeded the 128 MiB report limit".into());
        }
        output
            .write_all(&bytes)
            .and_then(|_| output.write_all(b"\n"))
            .map_err(|e| e.to_string())?;
        control.update(|state| {
            *state.counts.entry(category.into()).or_default() += 1;
            if category != "pass" {
                state.nonpasses.push(state.rows.len());
            }
            state.rows.push(Row {
                path: id,
                category: category.into(),
                reason: bounded(
                    &format!("{reason} {}", evidence["message"].as_str().unwrap_or("")),
                    256,
                ),
            });
            state.active_micros = state.active_micros.saturating_add(active);
            state.peak_heap = state.peak_heap.max(peak);
            state.phase = "completed".into();
        });
        if (index + 1) % 100 == 0 {
            output.flush().map_err(|e| e.to_string())?;
            save_summary(control, directory)?;
        }
    }
    output.flush().map_err(|e| e.to_string())?;
    if !control.cancelled.load(Ordering::Acquire) {
        if line(&mut reader)?.is_some() {
            return Err("Test262 package has extra cases".into());
        }
        control.update(|state| {
            state.mode = "complete";
            state.phase = "All selected cases completed".into();
        });
    }
    Ok(())
}

/// Configure only the current bundled Test262 document. No guest can call this.
/// # Safety
/// Handle is live/exclusive; paths are borrowed NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_test262_configure(
    handle: *mut c_void,
    generation: u64,
    package: *const c_char,
    reports: *const c_char,
    environment: *const c_char,
) -> i32 {
    let Some(browser) = (unsafe { browser(handle) }) else {
        return 0;
    };
    if browser.generation != generation {
        return 0;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let session = browser
            .test262
            .as_mut()
            .ok_or("not the bundled Test262 fixture")?;
        session.configure(
            unsafe { input(package)? },
            unsafe { input(reports)? },
            unsafe { input(environment)? },
        )
    }))
    .unwrap_or_else(|_| Err("Test262 configuration failed".into()));
    result(browser, outcome)
}
/// Pause worker slices while the native app is inactive.
/// # Safety
/// Handle is live/exclusive on its creating thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mantle_test262_active(handle: *mut c_void, active: i32) {
    if let Some(browser) = unsafe { browser(handle) }
        && let Some(session) = &browser.test262
    {
        session.active(active != 0);
    }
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

    #[test]
    fn counts_filter_and_pagination_preserve_partial_results() {
        let mut session = Session::new();
        session.control.update(|state| {
            state.mode = "cancelled";
            for index in 0..12 {
                let category = if index == 1 { "resource" } else { "pass" };
                *state.counts.entry(category.into()).or_default() += 1;
                if category != "pass" {
                    state.nonpasses.push(index);
                }
                state.rows.push(Row {
                    path: format!("case-{index}"),
                    category: category.into(),
                    reason: "evidence".into(),
                });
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
    fn package_rejects_malformed_and_unpinned_data() {
        let directory = Temporary::new();
        let path = directory.0.join("package.jsonl");
        let session = Session::new();
        std::fs::write(&path, b"{}\n").unwrap();
        assert!(
            open_package(&path, &session.control)
                .err()
                .unwrap()
                .contains("provenance")
        );
        std::fs::write(&path, b"{}").unwrap();
        assert!(
            open_package(&path, &session.control)
                .err()
                .unwrap()
                .contains("incomplete")
        );
        std::fs::write(&path, vec![b' '; MAX_LINE as usize + 1]).unwrap();
        assert!(
            open_package(&path, &session.control)
                .err()
                .unwrap()
                .contains("too large")
        );
        let file = File::create(&path).unwrap();
        file.set_len(MAX_PACKAGE + 1).unwrap();
        assert!(
            open_package(&path, &session.control)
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
