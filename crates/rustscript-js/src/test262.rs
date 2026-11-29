//! Incremental execution of one exact Test262 case/variant.
//!
//! The CLI and native fixture share this evidence-producing runner. It neither
//! rewrites the upstream harness nor decides whether a negative test passed.
//! Each step performs at most one top-level compilation, installation, or VM
//! slice. Eval/Function compilation remains part of its originating VM slice.
//! Production compiler and VM limits apply unchanged. The caller owns a wall
//! deadline and may drop the runner between steps to cancel all retained work;
//! a currently executing compilation/native builtin is not forcibly interrupted.
use crate::{
    CompileGoal, CompileLimits, CompilePhase, Diagnostic, DiagnosticKind, SourceTrust,
    compile_eval_context_profiled, compile_profiled,
};
use rustscript_vm::js::{
    JsActiveClock, JsDynamicFunction, JsError, JsEvalContext, JsException, JsHost, JsLimits,
    JsProgram, JsRunResult, JsRuntime, JsValue,
};
use serde_json::{Value, json};
use std::time::Duration;

#[path = "test262_verdict.rs"]
mod verdict;
pub use verdict::{EARLY_ERROR_PATTERN, classify_result};

/// Maximum serialized request size, including JSON escaping.
pub const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_SOURCE_BYTES: usize = 2 * 1024 * 1024;

struct Script {
    url: String,
    source: String,
}
struct Request {
    test: Script,
    harness: Script,
    strict: bool,
    test_start_line: Option<u64>,
}

pub(super) fn bounded(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
fn string_field<'a>(object: &'a Value, field: &str) -> Result<&'a str, String> {
    object[field]
        .as_str()
        .ok_or_else(|| format!("{field} must be a string"))
}
fn script(value: &Value) -> Result<Script, String> {
    let url = string_field(value, "url")?;
    let source = string_field(value, "source")?;
    if url.is_empty() || url.len() > 4096 || url.contains('\0') {
        return Err("script URL must contain 1..4096 bytes without NUL".into());
    }
    if source.len() > MAX_SOURCE_BYTES {
        return Err("script exceeds the production source byte limit".into());
    }
    Ok(Script {
        url: url.into(),
        source: source.into(),
    })
}
fn request(input: &[u8]) -> Result<Request, String> {
    if input.len() > MAX_INPUT_BYTES {
        return Err("JSON request byte limit exceeded".into());
    }
    let value: Value =
        serde_json::from_slice(input).map_err(|error| format!("invalid JSON request: {error}"))?;
    let test = script(&value)?;
    let strict = value["strict"]
        .as_bool()
        .ok_or("strict must be a boolean")?;
    let harness_source = string_field(&value, "harnessSource")?;
    if harness_source.len() > MAX_SOURCE_BYTES || !test.source.starts_with(harness_source) {
        return Err("harnessSource must be the exact bounded prefix of source".into());
    }
    let total = test.source.len() + harness_source.len();
    if total > MAX_TOTAL_SOURCE_BYTES {
        return Err("combined test/harness source limit exceeded".into());
    }
    // The parent preserves the upstream strict-mode prefix and concatenation.
    // `strict` is provenance only; this process never edits test/harness text.
    let harness = Script {
        url: test.url.clone(),
        source: harness_source.into(),
    };
    Ok(Request {
        test,
        harness,
        strict,
        test_start_line: value.get("testStartLine").and_then(Value::as_u64),
    })
}

pub(super) struct CompileFailure {
    pub(super) diagnostic: Diagnostic,
    pub(super) stage: CompilePhase,
}
fn stage_name(stage: CompilePhase) -> &'static str {
    match stage {
        CompilePhase::Source => "source",
        CompilePhase::Worker => "worker",
        CompilePhase::Parser => "parser",
        CompilePhase::AstGuard => "ast_guard",
        CompilePhase::Semantic => "semantic",
        CompilePhase::Lowering => "lowering",
    }
}
impl CompileFailure {
    pub(super) fn is_genuine_syntax(&self) -> bool {
        self.diagnostic.kind == DiagnosticKind::Syntax
            && matches!(self.stage, CompilePhase::Parser | CompilePhase::Semantic)
    }
    pub(super) fn report(&self, phase: &str) -> Value {
        let category = match self.diagnostic.kind {
            DiagnosticKind::Syntax if self.is_genuine_syntax() => "syntax",
            // A lowering rejection (including the currently restricted regexp
            // parser) must not stand in for a grammar/early-error negative pass.
            DiagnosticKind::Syntax | DiagnosticKind::Unsupported => "unsupported",
            DiagnosticKind::Resource => "resource",
            DiagnosticKind::Internal => "internal",
        };
        json!({
            "status":"error", "phase":phase, "category":category,
            "compileStage":stage_name(self.stage),
            "diagnosticKind":format!("{:?}",self.diagnostic.kind).to_lowercase(),
            "errorType":if self.is_genuine_syntax() { Some("SyntaxError") } else { None },
            "sourceURL":bounded(&self.diagnostic.source_url,4096),
            "start":self.diagnostic.start, "end":self.diagnostic.end,
            "message":bounded(&self.diagnostic.message,2048),
        })
    }
}
pub(super) fn compile_script(
    url: &str,
    source: &str,
) -> (Result<JsProgram, CompileFailure>, Duration) {
    let (result, active, _) = compile_context(url, source, None, CompileLimits::default());
    (result, active)
}
/// `compile_script` for a limit profile. The last value says whether the
/// source compiled only under bounds wider than the defaults.
pub(super) fn compile_script_with_limits(
    url: &str,
    source: &str,
    limits: CompileLimits,
) -> (Result<JsProgram, CompileFailure>, Duration, bool) {
    compile_context(url, source, None, limits)
}
fn compile_context(
    url: &str,
    source: &str,
    eval_context: Option<&JsEvalContext>,
    limits: CompileLimits,
) -> (Result<JsProgram, CompileFailure>, Duration, bool) {
    // Profiling supplies the stage boundary without a second parser. It does
    // not enable any language feature or change quota policy.
    compile_bounded(limits, |limits| {
        if let Some(context) = eval_context {
            compile_eval_context_profiled(
                url,
                source,
                SourceTrust::UntrustedDocument,
                context,
                limits,
            )
        } else {
            compile_profiled(
                url,
                source,
                SourceTrust::UntrustedDocument,
                CompileGoal::Script,
                limits,
            )
        }
    })
}
/// One compilation for a limit profile. The default bounds are tried first
/// and `limits` only when they refuse the source, so a case that needed the
/// wider bounds is known as one and every other case is compiled exactly as
/// a page compiles it. Returns the outcome, the worker time of every attempt
/// and whether the wider bounds changed the outcome.
pub(super) fn compile_bounded<T>(
    limits: CompileLimits,
    compile: impl Fn(CompileLimits) -> (Result<T, Diagnostic>, crate::CompileProfile),
) -> (Result<T, CompileFailure>, Duration, bool) {
    let attempt = |limits| {
        let (result, profile) = compile(limits);
        let stage = profile
            .phases
            .last()
            .map_or(CompilePhase::Worker, |phase| phase.phase);
        (
            result.map_err(|diagnostic| CompileFailure { diagnostic, stage }),
            profile.worker_active_time,
        )
    };
    let refused = |result: &Result<T, CompileFailure>| matches!(result, Err(failure) if failure.diagnostic.kind == DiagnosticKind::Resource);
    let defaults = CompileLimits::default();
    let (result, active) = attempt(defaults);
    if limits == defaults || !refused(&result) {
        return (result, active, false);
    }
    let (wider, more) = attempt(limits);
    let changed = !refused(&wider);
    (wider, active.saturating_add(more), changed)
}

#[derive(Default)]
pub(super) struct Host {
    /// Bounds for every source this host compiles: `eval`, `Function` and
    /// imported modules.
    pub(super) limits: CompileLimits,
    /// A source compiled only under bounds wider than the defaults.
    pub(super) beyond_default_bounds: bool,
    compiler_time: Duration,
    pub(super) dynamic_failure: Option<CompileFailure>,
}
impl JsHost for Host {
    fn take_external_active_time(&mut self) -> Duration {
        std::mem::take(&mut self.compiler_time)
    }
    fn call(
        &mut self,
        name: &str,
        _this: &JsValue,
        _args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        Err(JsException::type_error(format!(
            "unknown Test262 host function: {}",
            bounded(name, 128)
        )))
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        self.compile_source(source, url, None)
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Ordinary)
    }
    fn compile_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Generator)
    }
    fn compile_async_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Async)
    }
    fn compile_async_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::AsyncGenerator)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<JsProgram, JsException> {
        self.compile_eval_context(
            source,
            url,
            &JsEvalContext {
                strict: inherited_strict,
                ..JsEvalContext::default()
            },
        )
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        self.compile_source(source, url, Some(context))
    }
}
impl Host {
    pub(super) fn with_limits(limits: CompileLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }
    fn compile_source(
        &mut self,
        source: &[u16],
        url: &str,
        eval_context: Option<&JsEvalContext>,
    ) -> Result<JsProgram, JsException> {
        let failure = |kind, message: &str| CompileFailure {
            diagnostic: Diagnostic {
                kind,
                source_url: bounded(url, 4096),
                start: 0,
                end: 0,
                message: message.into(),
            },
            stage: CompilePhase::Source,
        };
        let result = if source.len() > MAX_SOURCE_BYTES {
            Err(failure(
                DiagnosticKind::Resource,
                "dynamic source byte limit exceeded",
            ))
        } else if let Some((result, active, wider)) = crate::with_dynamic_source(source, |source| {
            compile_context(url, source, eval_context, self.limits)
        }) {
            self.compiler_time += active;
            self.beyond_default_bounds |= wider;
            result
        } else {
            Err(failure(
                DiagnosticKind::Unsupported,
                "dynamic source mixing unpaired surrogates with their private-use stand-ins is unsupported",
            ))
        };
        self.dynamic_result(result)
    }
    /// Compiles an imported module with the same bounded frontend policy as
    /// the test itself. Only a grammar or early error is a SyntaxError.
    pub(super) fn compile_module_source(
        &mut self,
        source: &str,
        url: &str,
    ) -> Result<JsProgram, JsException> {
        let (result, active, wider) = compile_bounded(self.limits, |limits| {
            compile_profiled(
                url,
                source,
                SourceTrust::UntrustedDocument,
                CompileGoal::Module,
                limits,
            )
        });
        self.compiler_time += active;
        self.beyond_default_bounds |= wider;
        self.dynamic_result(result)
    }
    fn dynamic_result<T>(&mut self, result: Result<T, CompileFailure>) -> Result<T, JsException> {
        result.map_err(|error| {
            if error.is_genuine_syntax() {
                JsException::syntax_error(error.diagnostic.to_string())
            } else {
                // Unsupported translation is not a catchable pretend SyntaxError.
                // Preserve its evidence and stop this test through the fatal path.
                let message = error.diagnostic.to_string();
                self.dynamic_failure = Some(error);
                JsException::resource(message)
            }
        })
    }
}

/// Missing capabilities cannot satisfy negative tests or become a passing
/// optional probe merely because guest code caught the UnsupportedError.
pub(super) fn unsupported_evidence(runtime: &JsRuntime, phase: &str) -> Option<Value> {
    runtime.first_unsupported_reason().map(|reason| {
        json!({"status":"error","phase":phase,"category":"unsupported",
            "message":reason,"unsupportedOperations":runtime.unsupported_operations(),
            "unsupportedEvidence":"sticky-realm-operation"})
    })
}

pub(super) fn runtime_failure(runtime: &JsRuntime, error: &JsError, phase: &str) -> Value {
    let mut report = match error {
        JsError::Exception {
            value,
            source_url,
            location,
        } => {
            let info = runtime.inspect_exception(value);
            let primitive = match value {
                JsValue::Undefined => json!({"kind":"undefined"}),
                JsValue::Null => json!({"kind":"null"}),
                JsValue::Boolean(value) => json!({"kind":"boolean","value":value}),
                JsValue::Number(value) => json!({"kind":"number","display":value.to_string()}),
                JsValue::String(value) => {
                    json!({"kind":"string","units":&value[..value.len().min(1024)],"truncated":value.len()>1024})
                }
                _ => json!({"kind":info.value_type}),
            };
            json!({"status":"error","phase":phase,"category":"runtime",
                "errorType":info.intrinsic_error_type,"reportedName":info.name,"message":info.message,
                "textTruncated":info.text_truncated,"prototypeDepthExceeded":info.prototype_depth_exceeded,
                "thrown":primitive,"sourceURL":bounded(source_url,4096),"line":location.line,"column":location.column})
        }
        JsError::Resource(message) => {
            json!({"status":"error","phase":phase,"category":"resource","message":bounded(message,2048)})
        }
        JsError::Unsupported(message) => {
            json!({"status":"error","phase":phase,"category":"unsupported","message":bounded(message,2048)})
        }
        JsError::Verification(message) => {
            json!({"status":"error","phase":phase,"category":"verification","message":bounded(message,2048)})
        }
        JsError::Internal(message) => {
            json!({"status":"error","phase":phase,"category":"internal","message":bounded(message,2048)})
        }
    };
    if let Some(reason) = runtime.first_unsupported_reason() {
        report["unsupportedOperations"] = json!(runtime.unsupported_operations());
        report["firstUnsupportedReason"] = json!(reason);
    }
    report
}
pub(super) fn statistics(runtime: &JsRuntime) -> Value {
    let stats = runtime.stats();
    json!({"instructions":stats.instructions,"chargedUnits":stats.charged_units,
        "jobsCompleted":stats.jobs_completed,"activeMicros":stats.active_micros,
        "externalActiveMicros":stats.external_active_micros,"peakHeapBytes":stats.peak_heap_bytes,
        "maxJobChargedUnits":stats.max_job_charged_units,"maxJobActiveMicros":stats.max_job_active_micros})
}

#[derive(Clone, Copy)]
enum Phase {
    CompileCombined,
    CompileHarness,
    InstallHarness,
    RunHarness,
    InstallTest,
    RunTest,
    Finished,
}

/// An isolated case/variant, suitable for one serial background queue.
///
/// No page host objects or native-call adapters are installed. The two realms
/// run the actual supplied JavaScript harness, using the production compiler,
/// dynamic VM, exception identities and resource limits.
pub struct Test262Runner {
    request: Request,
    phase: Phase,
    combined: Option<Result<JsProgram, CompileFailure>>,
    harness_program: Option<JsProgram>,
    runtime: Option<JsRuntime>,
    host: Host,
    harness_statistics: Option<Value>,
    active_time: Duration,
    uses_thread_cpu_time: bool,
}

impl Test262Runner {
    /// Admit a bounded JSON request without compiling or executing guest code.
    ///
    /// The protocol is the CLI's existing `url`, `source`, `harnessSource`,
    /// `strict`, and optional `testStartLine` object. `source` must begin with
    /// the exact `harnessSource`; strictness is provenance, never injected text.
    /// Invalid input returns the same structured protocol failure as the CLI.
    pub fn start(input: &[u8]) -> Result<Self, Value> {
        let request = request(input).map_err(|message| {
            json!({"status":"error","phase":"input","category":"protocol",
                "message":bounded(&message,2048)})
        })?;
        Ok(Self {
            request,
            phase: Phase::CompileCombined,
            combined: None,
            harness_program: None,
            runtime: None,
            host: Host::default(),
            harness_statistics: None,
            active_time: Duration::ZERO,
            uses_thread_cpu_time: JsActiveClock::start().uses_thread_cpu(),
        })
    }

    /// Current scheduling phase. This is progress metadata, not a verdict.
    pub fn phase(&self) -> &'static str {
        match self.phase {
            Phase::CompileCombined => "test_compile",
            Phase::CompileHarness => "harness_compile",
            Phase::InstallHarness => "harness_install",
            Phase::RunHarness => "harness_runtime",
            Phase::InstallTest => "test_install",
            Phase::RunTest => "test_runtime",
            Phase::Finished => "complete",
        }
    }

    /// True once `step` has emitted its one final evidence object.
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Finished)
    }

    /// Cumulative scheduling-thread work plus compiler-worker active time.
    /// Dynamic compilation is included through the VM's external CPU meter.
    /// On supported Apple/Linux targets descheduling and suspension are excluded;
    /// elsewhere the existing clock falls back to elapsed time. This is an
    /// embedder deadline meter, not a replacement for production VM quotas.
    pub fn active_time(&self) -> Duration {
        self.active_time
    }

    /// Whether the platform meter excludes descheduling/suspension.
    pub fn uses_thread_cpu_time(&self) -> bool {
        self.uses_thread_cpu_time
    }

    /// Current resource evidence for a caller-owned cooperative deadline.
    /// Completed outcomes already contain the same counters after realms drop.
    pub fn progress_statistics(&self) -> Value {
        let mut result = json!({});
        if let Some(stats) = &self.harness_statistics {
            result["harnessStatistics"] = stats.clone();
        }
        if let Some(runtime) = &self.runtime {
            let key = if matches!(self.phase, Phase::RunHarness) {
                "harnessStatistics"
            } else {
                "statistics"
            };
            result[key] = statistics(runtime);
        }
        result
    }

    /// Advance by one compilation, installation, or `JsRuntime::run` call.
    ///
    /// `None` means more work remains, unless `is_finished()` is already true.
    /// A terminal report is emitted exactly once, with protocol version 1 and
    /// the same phase/category/exception evidence as the command-line driver.
    /// There is deliberately no loop that drains yielded guest work here.
    pub fn step(&mut self) -> Option<Value> {
        if self.is_finished() {
            return None;
        }
        let started = JsActiveClock::start();
        let result = self.step_inner();
        self.active_time += started.elapsed();
        result
    }

    fn step_inner(&mut self) -> Option<Value> {
        match self.phase {
            Phase::CompileCombined => {
                let (compiled, active) =
                    compile_script(&self.request.test.url, &self.request.test.source);
                if self.uses_thread_cpu_time {
                    self.active_time += active;
                }
                self.combined = Some(compiled);
                self.phase = Phase::CompileHarness;
                None
            }
            Phase::CompileHarness => {
                let (harness, active) =
                    compile_script(&self.request.harness.url, &self.request.harness.source);
                if self.uses_thread_cpu_time {
                    self.active_time += active;
                }
                if let Some(Err(error)) = &self.combined
                    && error.is_genuine_syntax()
                {
                    let report = if let Err(harness_error) = harness
                        && harness_error.is_genuine_syntax()
                    {
                        harness_error.report("harness_compile")
                    } else {
                        // A combined Script is parsed before any harness code
                        // executes. Only a genuine harness grammar/early error
                        // can displace a genuine combined grammar/early error.
                        let mut report = error.report("test_compile");
                        report["harnessPreflight"] = json!("not_run_due_to_syntax_error");
                        report
                    };
                    return Some(self.finish(report));
                }
                match harness {
                    Ok(program) => {
                        self.harness_program = Some(program);
                        self.phase = Phase::InstallHarness;
                        None
                    }
                    Err(error) => {
                        // Preserve the CLI's fresh-realm statistics even when
                        // harness translation fails before installation.
                        self.runtime = Some(JsRuntime::new(JsLimits::default()));
                        Some(self.fail_harness(error.report("harness_compile")))
                    }
                }
            }
            Phase::InstallHarness => {
                let program = self.harness_program.take().expect("compiled harness");
                self.install(program, true)
            }
            Phase::RunHarness => match self.run_slice("harness_runtime") {
                None => None,
                Some(Err(report)) => Some(self.fail_harness(report)),
                Some(Ok(())) => {
                    self.harness_statistics = Some(statistics(
                        self.runtime.as_ref().expect("installed harness"),
                    ));
                    // Drop all globals, jobs and retained state before creating
                    // the independent realm for the exact combined Script.
                    self.runtime = None;
                    self.host = Host::default();
                    self.phase = Phase::InstallTest;
                    None
                }
            },
            Phase::InstallTest => match self.combined.take().expect("compiled combined script") {
                Ok(program) => self.install(program, false),
                Err(error) => {
                    self.runtime = Some(JsRuntime::new(JsLimits::default()));
                    Some(self.finish_test(error.report("test_compile")))
                }
            },
            Phase::RunTest => self.run_slice("test_runtime").map(|result| {
                self.finish_test(
                    result
                        .err()
                        .unwrap_or_else(|| json!({"status":"ok","phase":"complete"})),
                )
            }),
            Phase::Finished => None,
        }
    }

    fn install(&mut self, program: JsProgram, harness: bool) -> Option<Value> {
        self.runtime = Some(JsRuntime::new(JsLimits::default()));
        self.host = Host::default();
        let runtime = self.runtime.as_mut().expect("fresh realm");
        if let Err(error) = runtime.install(program) {
            let report = runtime_failure(
                runtime,
                &error,
                if harness {
                    "harness_runtime"
                } else {
                    "test_runtime"
                },
            );
            return Some(if harness {
                self.fail_harness(report)
            } else {
                self.finish_test(report)
            });
        }
        self.phase = if harness {
            Phase::RunHarness
        } else {
            Phase::RunTest
        };
        None
    }

    fn run_slice(&mut self, phase: &str) -> Option<Result<(), Value>> {
        let runtime = self.runtime.as_mut().expect("installed realm");
        let compiler_before = runtime.stats().external_active_micros;
        let result = runtime.run(&mut self.host);
        if self.uses_thread_cpu_time {
            self.active_time += Duration::from_micros(
                runtime
                    .stats()
                    .external_active_micros
                    .saturating_sub(compiler_before),
            );
        }
        if matches!(&result, Ok(_) | Err(JsError::Exception { .. }))
            && let Some(report) = unsupported_evidence(runtime, phase)
        {
            return Some(Err(report));
        }
        if let Some(error) = self.host.dynamic_failure.take() {
            let mut report = error.report(phase);
            report["dynamicCompilation"] = json!(true);
            return Some(Err(report));
        }
        match result {
            Ok(JsRunResult::Idle) => Some(Ok(())),
            Ok(JsRunResult::Yielded) => None,
            Err(error) => Some(Err(runtime_failure(runtime, &error, phase))),
        }
    }

    fn fail_harness(&mut self, mut report: Value) -> Value {
        if let Some(Err(error)) = &self.combined {
            report["combinedFailure"] = error.report("test_compile");
        }
        report["harnessPreflight"] = json!("failed");
        report["harnessStatistics"] = statistics(self.runtime.as_ref().expect("harness realm"));
        self.finish(report)
    }

    fn finish_test(&mut self, mut report: Value) -> Value {
        report["harnessPreflight"] = json!("passed");
        report["harnessStatistics"] = self.harness_statistics.take().expect("passed harness");
        report["statistics"] = statistics(self.runtime.as_ref().expect("test realm"));
        self.finish(report)
    }

    fn finish(&mut self, mut report: Value) -> Value {
        report["protocolVersion"] = json!(1);
        report["strict"] = json!(self.request.strict);
        report["testStartLine"] = json!(self.request.test_start_line);
        self.runtime = None;
        self.host = Host::default();
        self.combined = None;
        self.harness_program = None;
        self.harness_statistics = None;
        self.request.test.source = String::new();
        self.request.harness.source = String::new();
        self.phase = Phase::Finished;
        report
    }
}

enum DynamicFunctionKind {
    Ordinary,
    Generator,
    Async,
    AsyncGenerator,
}

impl Host {
    fn compile_dynamic_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
        kind: DynamicFunctionKind,
    ) -> Result<JsDynamicFunction, JsException> {
        let compiler = match kind {
            DynamicFunctionKind::Ordinary => crate::compile_function_profiled,
            DynamicFunctionKind::Generator => crate::compile_generator_function_profiled,
            DynamicFunctionKind::Async => crate::compile_async_function_profiled,
            DynamicFunctionKind::AsyncGenerator => crate::compile_async_generator_function_profiled,
        };
        let (result, active, wider) = compile_bounded(self.limits, |limits| {
            compiler(
                url,
                parameters,
                body,
                SourceTrust::UntrustedDocument,
                limits,
            )
        });
        self.compiler_time = self.compiler_time.saturating_add(active);
        self.beyond_default_bounds |= wider;
        self.dynamic_result(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(harness: &str, test: &str) -> Test262Runner {
        let input = json!({
            "url":"fixture:test262.js", "source":format!("{harness}{test}"),
            "harnessSource":harness, "strict":false, "testStartLine":1,
        });
        Test262Runner::start(input.to_string().as_bytes()).unwrap_or_else(|error| panic!("{error}"))
    }
    fn finish(runner: &mut Test262Runner) -> Value {
        for _ in 0..100_000 {
            if let Some(report) = runner.step() {
                assert!(runner.is_finished());
                assert_eq!(runner.phase(), "complete");
                assert!(
                    runner.step().is_none(),
                    "terminal evidence must be emitted once"
                );
                return report;
            }
        }
        panic!("case exceeded bounded test step count");
    }
    fn case(harness: &str, test: &str) -> Value {
        finish(&mut start(harness, test))
    }

    #[test]
    fn harness_preflight_has_its_own_realm_and_preserves_combined_script_directives() {
        let result = case(
            "if(typeof alreadyRan!=='undefined')throw new Error('realm leaked'); var alreadyRan=1;\n",
            "'use strict'; test262ImplicitGlobal=3; if(alreadyRan!==1)throw new Error('missing harness');",
        );
        assert_eq!(result["status"], "ok", "{result}");
        assert_eq!(result["harnessPreflight"], "passed");
    }

    #[test]
    fn genuine_combined_syntax_precedes_runtime_harness_blocker() {
        let invalid = case("throw new RangeError('harness');\n", "var = ;");
        assert_eq!(invalid["phase"], "test_compile", "{invalid}");
        assert_eq!(invalid["category"], "syntax");
        let blocked = case("throw new RangeError('harness');\n", "var valid=1;");
        assert_eq!(blocked["phase"], "harness_runtime", "{blocked}");
        assert_eq!(blocked["errorType"], "RangeError");
    }

    #[test]
    fn invalid_harness_syntax_cannot_satisfy_a_test_negative() {
        let invalid = case("var = ;\n", "var = ;");
        assert_eq!(invalid["phase"], "harness_compile", "{invalid}");
        assert_eq!(invalid["category"], "syntax");
    }

    #[test]
    fn unsupported_dynamic_source_is_never_a_passing_syntax_exception() {
        let result = case(
            "",
            "try { eval('var value = @decorator class {};'); } catch(e) {};",
        );
        assert_eq!(result["phase"], "test_runtime", "{result}");
        assert_eq!(result["category"], "unsupported");
        assert_eq!(result["dynamicCompilation"], true);
    }

    #[test]
    fn exception_identity_is_not_inferred_from_display_text() {
        let result = case("", "throw {name:'TypeError',message:'SyntaxError'};");
        assert_eq!(result["category"], "runtime", "{result}");
        assert!(result["errorType"].is_null());
        assert_eq!(result["reportedName"], "TypeError");
        let string = case("", "throw 'SyntaxError';");
        assert!(string["errorType"].is_null());
        assert_eq!(string["thrown"]["kind"], "string");
    }

    #[test]
    fn admission_is_bounded_and_performs_no_compile_or_vm_work() {
        let runner = start("", "var = ;");
        assert_eq!(runner.phase(), "test_compile");
        assert_eq!(runner.active_time(), Duration::ZERO);
        assert!(runner.runtime.is_none());
        assert!(runner.combined.is_none());
        for input in [
            br#"{}"#.as_slice(),
            br#"{"url":"fixture:x","source":"x","harnessSource":"y","strict":false}"#,
            br#"{"url":"fixture:x","source":"","harnessSource":"","strict":0}"#,
        ] {
            let report = match Test262Runner::start(input) {
                Ok(_) => panic!("invalid request accepted"),
                Err(report) => report,
            };
            assert_eq!(report["phase"], "input");
            assert_eq!(report["category"], "protocol");
        }
        let oversized = vec![b' '; MAX_INPUT_BYTES + 1];
        assert!(Test262Runner::start(&oversized).is_err());
        let oversized_source = json!({"url":"fixture:x", "source":" ".repeat(MAX_SOURCE_BYTES+1),
            "harnessSource":"", "strict":false});
        assert!(Test262Runner::start(oversized_source.to_string().as_bytes()).is_err());
    }

    #[test]
    fn each_step_runs_only_one_phase_or_vm_quantum() {
        let mut runner = start("", "for(var n=0;n<3000;n++){};");
        for next in [
            "harness_compile",
            "harness_install",
            "harness_runtime",
            "test_install",
            "test_runtime",
        ] {
            assert!(runner.step().is_none());
            assert_eq!(runner.phase(), next);
        }
        let runtime = runner.runtime.as_ref().unwrap();
        let limits = runtime.limits();
        let expected = JsLimits::default();
        assert_eq!(limits.fuel, expected.fuel);
        assert_eq!(limits.active_time, expected.active_time);
        assert_eq!(limits.heap_bytes, expected.heap_bytes);
        assert_eq!(limits.frames, expected.frames);
        assert_eq!(limits.registers, expected.registers);
        assert_eq!(limits.pending_jobs, expected.pending_jobs);
        let before = runtime.stats().instructions;
        let active_before = runner.active_time();
        assert!(
            runner.step().is_none(),
            "a long loop must return after one slice"
        );
        let executed = runner.runtime.as_ref().unwrap().stats().instructions - before;
        assert!(executed > 0 && executed <= 1024, "executed {executed}");
        assert!(runner.active_time() > active_before);
        let report = finish(&mut runner);
        assert_eq!(report["status"], "ok", "{report}");
        assert_eq!(report["protocolVersion"], 1);
        assert_eq!(report["testStartLine"], 1);
        assert_eq!(report["strict"], false);
        assert!(runner.runtime.is_none());
        assert!(runner.combined.is_none());
        assert!(runner.request.test.source.is_empty());
    }

    #[test]
    fn dropping_a_yielded_case_cancels_it_without_leaking_the_realm() {
        fn assert_send<T: Send>() {}
        assert_send::<Test262Runner>();
        let mut runner = start("", "globalThis.cancelledCase=1;for(;;){};");
        while runner.phase() != "test_runtime" {
            assert!(runner.step().is_none());
        }
        assert!(runner.step().is_none());
        assert_eq!(
            runner.runtime.as_ref().unwrap().get_global("cancelledCase"),
            JsValue::Number(1.0)
        );
        drop(runner);
        let report = case("", "if(typeof cancelledCase!=='undefined')throw 'leaked';");
        assert_eq!(report["status"], "ok", "{report}");
    }

    #[test]
    fn resource_termination_and_harness_failure_remain_explicit() {
        let report = case(
            "",
            "try{Array.prototype.reduce.call({length:4294967295},function(a,b){return a+b;});}catch(e){}",
        );
        assert_eq!(report["phase"], "test_runtime", "{report}");
        assert_eq!(report["category"], "resource");
        assert_eq!(report["harnessPreflight"], "passed");
        let report = case(
            "throw new Error('harness');\n",
            "var value = @decorator class {};",
        );
        assert_eq!(report["phase"], "harness_runtime", "{report}");
        assert_eq!(report["harnessPreflight"], "failed");
        assert_eq!(report["combinedFailure"]["category"], "unsupported");
    }

    #[test]
    fn active_meter_includes_initial_and_dynamic_compilation() {
        let mut runner = start("", "eval('var dynamicallyCompiled=1;');");
        assert!(runner.step().is_none());
        let compiled_active = runner.active_time();
        assert!(compiled_active > Duration::ZERO);
        let report = finish(&mut runner);
        assert_eq!(report["status"], "ok", "{report}");
        let external = report["statistics"]["externalActiveMicros"]
            .as_u64()
            .unwrap();
        assert!(external > 0, "{report}");
        assert!(runner.active_time() >= compiled_active + Duration::from_micros(external));
        let final_active = runner.active_time();
        assert!(runner.step().is_none());
        assert_eq!(runner.active_time(), final_active);
    }
}
