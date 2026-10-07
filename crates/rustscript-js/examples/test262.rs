//! One Test262 case/variant per process; the parent runner owns its deadline.
//! The exact upstream harness/test concatenation executes in a fresh realm.
//! A separate disposable realm preflights the unchanged harness for diagnostics.
//! This reports evidence, never decides whether a negative test passed.
use rustscript_js::{
    CompileGoal, CompileLimits, CompilePhase, Diagnostic, DiagnosticKind, SourceTrust,
    compile_eval_profiled, compile_profiled,
};
use rustscript_vm::js::{
    JsError, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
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

fn bounded(text: &str, limit: usize) -> String {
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
fn request() -> Result<Request, String> {
    let mut input = Vec::new();
    std::io::stdin()
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(|error| format!("could not read request: {error}"))?;
    if input.len() > MAX_INPUT_BYTES {
        return Err("JSON request byte limit exceeded".into());
    }
    let value: Value =
        serde_json::from_slice(&input).map_err(|error| format!("invalid JSON request: {error}"))?;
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

struct CompileFailure {
    diagnostic: Diagnostic,
    stage: CompilePhase,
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
    fn is_genuine_syntax(&self) -> bool {
        self.diagnostic.kind == DiagnosticKind::Syntax
            && matches!(self.stage, CompilePhase::Parser | CompilePhase::Semantic)
    }
    fn report(&self, phase: &str) -> Value {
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
fn compile_script(url: &str, source: &str) -> (Result<JsProgram, CompileFailure>, Duration) {
    compile_context(url, source, None)
}
fn compile_context(
    url: &str,
    source: &str,
    strict_eval: Option<bool>,
) -> (Result<JsProgram, CompileFailure>, Duration) {
    // Profiling supplies the stage boundary without a second parser or relaxed
    // limits. It does not enable any language feature or change quota policy.
    let (result, profile) = if let Some(inherited_strict) = strict_eval {
        compile_eval_profiled(
            url,
            source,
            SourceTrust::UntrustedDocument,
            inherited_strict,
            CompileLimits::default(),
        )
    } else {
        compile_profiled(
            url,
            source,
            SourceTrust::UntrustedDocument,
            CompileGoal::Script,
            CompileLimits::default(),
        )
    };
    let stage = profile
        .phases
        .last()
        .map_or(CompilePhase::Worker, |phase| phase.phase);
    (
        result.map_err(|diagnostic| CompileFailure { diagnostic, stage }),
        profile.worker_active_time,
    )
}

#[derive(Default)]
struct Host {
    compiler_time: Duration,
    dynamic_failure: Option<CompileFailure>,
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
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<JsProgram, JsException> {
        self.compile_source(source, url, Some(inherited_strict))
    }
}
impl Host {
    fn compile_source(
        &mut self,
        source: &[u16],
        url: &str,
        strict_eval: Option<bool>,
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
        } else if let Ok(source) = String::from_utf16(source) {
            let (result, active) = compile_context(url, &source, strict_eval);
            self.compiler_time += active;
            result
        } else {
            Err(failure(
                DiagnosticKind::Unsupported,
                "dynamic source containing lone UTF-16 surrogates is unsupported",
            ))
        };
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

fn runtime_failure(runtime: &JsRuntime, error: &JsError, phase: &str) -> Value {
    match error {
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
        JsError::Verification(message) => {
            json!({"status":"error","phase":phase,"category":"verification","message":bounded(message,2048)})
        }
        JsError::Internal(message) => {
            json!({"status":"error","phase":phase,"category":"internal","message":bounded(message,2048)})
        }
    }
}
fn execute_program(
    runtime: &mut JsRuntime,
    host: &mut Host,
    program: JsProgram,
    runtime_phase: &str,
) -> Result<(), Value> {
    runtime
        .install(program)
        .map_err(|error| runtime_failure(runtime, &error, runtime_phase))?;
    loop {
        let result = runtime.run(host);
        if let Some(error) = host.dynamic_failure.take() {
            let mut report = error.report(runtime_phase);
            report["dynamicCompilation"] = json!(true);
            return Err(report);
        }
        match result {
            Ok(JsRunResult::Idle) => return Ok(()),
            Ok(JsRunResult::Yielded) => {}
            Err(error) => return Err(runtime_failure(runtime, &error, runtime_phase)),
        }
    }
}

fn statistics(runtime: &JsRuntime) -> Value {
    let stats = runtime.stats();
    json!({"instructions":stats.instructions,"chargedUnits":stats.charged_units,
        "jobsCompleted":stats.jobs_completed,"activeMicros":stats.active_micros,
        "externalActiveMicros":stats.external_active_micros,"peakHeapBytes":stats.peak_heap_bytes,
        "maxJobChargedUnits":stats.max_job_charged_units,"maxJobActiveMicros":stats.max_job_active_micros})
}

fn run_case(request: &Request) -> Value {
    let combined = compile_script(&request.test.url, &request.test.source).0;
    if let Err(error) = &combined
        && error.is_genuine_syntax()
    {
        if let Err(harness_error) = compile_script(&request.harness.url, &request.harness.source).0
            && harness_error.is_genuine_syntax()
        {
            return harness_error.report("harness_compile");
        }
        // A combined Script is parsed before any harness code can execute. Do
        // not hide genuine grammar/early errors behind a runtime harness blocker.
        let mut result = error.report("test_compile");
        result["harnessPreflight"] = json!("not_run_due_to_syntax_error");
        return result;
    }
    let mut harness_runtime = JsRuntime::new(JsLimits::default());
    let mut harness_host = Host::default();
    let harness_result = compile_script(&request.harness.url, &request.harness.source)
        .0
        .map_err(|error| error.report("harness_compile"))
        .and_then(|program| {
            execute_program(
                &mut harness_runtime,
                &mut harness_host,
                program,
                "harness_runtime",
            )
        });
    let harness_statistics = statistics(&harness_runtime);
    // Realm ownership, jobs, globals and retained state cannot leak into actual
    // execution; its exact combined Script must initialize its own harness.
    drop(harness_runtime);
    drop(harness_host);
    if let Err(mut result) = harness_result {
        if let Err(error) = combined {
            result["combinedFailure"] = error.report("test_compile");
        }
        result["harnessPreflight"] = json!("failed");
        result["harnessStatistics"] = harness_statistics;
        return result;
    }
    let mut runtime = JsRuntime::new(JsLimits::default());
    let mut host = Host::default();
    let mut result = match combined {
        Err(error) => error.report("test_compile"),
        Ok(program) => execute_program(&mut runtime, &mut host, program, "test_runtime")
            .err()
            .unwrap_or_else(|| json!({"status":"ok","phase":"complete"})),
    };
    result["harnessPreflight"] = json!("passed");
    result["harnessStatistics"] = harness_statistics;
    result["statistics"] = statistics(&runtime);
    result
}

fn main() {
    let request = match request() {
        Ok(request) => request,
        Err(message) => {
            println!(
                "{}",
                json!({"status":"error","phase":"input","category":"protocol","message":bounded(&message,2048)})
            );
            return;
        }
    };
    let mut result = run_case(&request);
    result["protocolVersion"] = json!(1);
    result["strict"] = json!(request.strict);
    result["testStartLine"] = json!(request.test_start_line);
    println!("{result}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(harness: &str, test: &str) -> Value {
        run_case(&Request {
            test: Script {
                url: "fixture:test262.js".into(),
                source: format!("{harness}{test}"),
            },
            harness: Script {
                url: "fixture:test262.js".into(),
                source: harness.into(),
            },
            strict: false,
            test_start_line: None,
        })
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
        let result = case("", "try { eval('function f(...args) {}'); } catch(e) {};");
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
}
