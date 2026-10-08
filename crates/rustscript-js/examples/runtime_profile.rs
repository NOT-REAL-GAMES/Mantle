//! Opt-in interpreter measurements; unchanged production compiler and VM limits.
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsConstant, JsError, JsException, JsHost, JsInstruction, JsLimits, JsProgram, JsRunResult,
    JsRuntime, JsStats, JsValue,
};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

const MAX_INPUT_BYTES: usize = 1_048_576;
const MAX_WORKLOADS: usize = 16;
const MAX_ITERATIONS: u64 = 32;

struct Host;
impl JsHost for Host {
    fn call(
        &mut self,
        _name: &str,
        _this: &JsValue,
        _args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        Err(JsException::unsupported(
            "runtime profiling has no host services",
        ))
    }
}

fn read_bounded(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take((MAX_INPUT_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
        })
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(format!("{} exceeds the 1 MiB input bound", path.display()));
    }
    String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8", path.display()))
}

// A deterministic mismatch detector, not authentication. External evidence also
// hashes the original manifest, fixture files, and executable with SHA-256.
fn fingerprint(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    format!("fnv1a64:{hash:016x}")
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value[name]
        .as_str()
        .ok_or_else(|| format!("missing string field {name}"))
}

fn checksum(value: &JsValue) -> Option<Value> {
    match value {
        JsValue::Boolean(value) => Some(json!({"type":"boolean", "value":value})),
        JsValue::Number(value) if value.is_finite() => Some(json!({
            "type":"number", "value":if *value == 0.0 { 0.0 } else { *value },
            "negativeZero":*value == 0.0 && value.is_sign_negative()
        })),
        _ => None,
    }
}

fn valid_expected(value: &Value) -> bool {
    match value["type"].as_str() {
        Some("boolean") => value["value"].is_boolean(),
        Some("number") => value["value"].as_f64().is_some_and(|number| {
            number.is_finite()
                && value["negativeZero"]
                    .as_bool()
                    .is_some_and(|negative| !negative || number == 0.0)
        }),
        _ => false,
    }
}

fn same_checksum(actual: &Value, expected: &Value) -> bool {
    actual["type"] == expected["type"]
        && match actual["type"].as_str() {
            Some("number") => {
                actual["value"].as_f64() == expected["value"].as_f64()
                    && actual["negativeZero"] == expected["negativeZero"]
            }
            Some("boolean") => actual["value"] == expected["value"],
            _ => false,
        }
}

fn profile(limits: &JsLimits) -> Value {
    json!({
        "fuel":limits.fuel, "activeMicros":limits.active_time.as_micros() as u64,
        "heapBytes":limits.heap_bytes, "frames":limits.frames,
        "registers":limits.registers, "pendingJobs":limits.pending_jobs
    })
}

fn code_counts(program: &JsProgram) -> Value {
    let mut instructions = 0usize;
    let mut constants = 0usize;
    let mut string_constants = 0usize;
    let mut string_units = 0usize;
    let mut registers = 0usize;
    for function in &program.functions {
        instructions += function.code.len();
        registers += usize::from(function.register_count);
        for instruction in &function.code {
            if let JsInstruction::Constant { value, .. } = instruction {
                constants += 1;
                if let JsConstant::String(units) = value {
                    string_constants += 1;
                    string_units += units.len();
                }
            }
        }
    }
    json!({
        "functions":program.functions.len(), "instructions":instructions,
        "constantInstructions":constants, "stringConstantInstructions":string_constants,
        "stringConstantLogicalUtf16Units":string_units, "registersSummed":registers,
        "instructionSizeBytes":std::mem::size_of::<JsInstruction>(),
        "logicalInlineCodeBytes":instructions * std::mem::size_of::<JsInstruction>()
    })
}

fn delta(before: &JsStats, after: &JsStats) -> Value {
    json!({
        "activeMicros":after.active_micros.saturating_sub(before.active_micros),
        "instructions":after.instructions.saturating_sub(before.instructions),
        "chargedUnits":after.charged_units.saturating_sub(before.charged_units),
        "argumentChargedUnits":after.argument_charged_units.saturating_sub(before.argument_charged_units),
        "stringChargedUnits":after.string_charged_units.saturating_sub(before.string_charged_units),
        "regexChargedUnits":after.regex_charged_units.saturating_sub(before.regex_charged_units),
        "hostChargedUnits":after.host_charged_units.saturating_sub(before.host_charged_units),
        "externalActiveMicros":after.external_active_micros.saturating_sub(before.external_active_micros),
        "jobsCompleted":after.jobs_completed.saturating_sub(before.jobs_completed),
        "yields":after.yields.saturating_sub(before.yields),
        "collections":after.collections.saturating_sub(before.collections),
        "gcActiveMicros":after.gc_active_micros.saturating_sub(before.gc_active_micros),
        "gcEntriesVisited":after.gc_entries_visited.saturating_sub(before.gc_entries_visited),
        "retainedBeforeBytes":before.owned_heap_bytes, "retainedAfterBytes":after.owned_heap_bytes,
        "cumulativePeakAccountedBytes":after.peak_heap_bytes,
        "gcMarkMetadataBytes":after.gc_mark_metadata_bytes,
        "usesThreadCpuTime":after.uses_thread_cpu_time
    })
}

fn runtime_error(runtime: &JsRuntime, error: &JsError) -> Value {
    let kind = match error {
        JsError::Verification(_) => "verification",
        JsError::Resource(_) => "resource",
        JsError::Unsupported(_) => "unsupported",
        JsError::Exception { .. } => "exception",
        JsError::Internal(_) => "internal",
    };
    json!({"kind":kind, "message":runtime.describe_error(error)})
}

fn measure_job(runtime: &mut JsRuntime, host: &mut Host, warm: bool, expected: &Value) -> Value {
    let before = runtime.stats().clone();
    let started = Instant::now();
    let run = (|| {
        if warm {
            runtime.enqueue_call(
                runtime.get_global("benchmark"),
                JsValue::Undefined,
                Vec::new(),
            )?;
        }
        while runtime.run(host)? != JsRunResult::Idle {}
        Ok::<(), JsError>(())
    })();
    // Stop wall measurement before checksum inspection and report serialization.
    let wall_nanos = started.elapsed().as_nanos() as u64;
    let mut result = json!({"wallNanos":wall_nanos, "stats":delta(&before, runtime.stats())});
    if let Err(error) = run {
        result["error"] = runtime_error(runtime, &error);
    } else if runtime.unsupported_operations() != 0 {
        result["error"] =
            json!({"kind":"unsupported", "message":runtime.first_unsupported_reason()});
    } else {
        let value = if warm {
            runtime.last_result().clone()
        } else {
            runtime.get_global("result")
        };
        let actual = checksum(&value);
        result["checksum"] = actual.clone().unwrap_or(Value::Null);
        result["checksumMatches"] = json!(
            actual
                .as_ref()
                .is_some_and(|value| same_checksum(value, expected))
        );
        if result["checksumMatches"] != true {
            result["error"] = json!({"kind":"checksum", "message":"expected finite numeric or boolean checksum differs", "expected":expected});
        } else if result["stats"]["jobsCompleted"] != 1 {
            result["error"] =
                json!({"kind":"job-count", "message":"workload must finish exactly one job"});
        }
    }
    result
}

fn workload(base: &Path, entry: &Value, iterations: u64) -> Result<Value, String> {
    let name = field(entry, "name")?;
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("workload name must be 1..64 lowercase ASCII letters/digits/hyphens".into());
    }
    let relative = Path::new(field(entry, "source")?);
    if relative.components().count() != 1
        || !matches!(relative.components().next(), Some(Component::Normal(_)))
    {
        return Err("source must be one filename relative to the manifest".into());
    }
    if !valid_expected(&entry["expected"]) {
        return Err(format!("{name}: invalid checksum expectation"));
    }
    let source = read_bounded(&base.join(relative))?;
    let source_fingerprint = fingerprint(source.as_bytes());
    if entry["sourceBytes"].as_u64() != Some(source.len() as u64)
        || field(entry, "sourceFingerprint")? != source_fingerprint
    {
        return Err(format!("{name}: source does not match frozen manifest"));
    }
    let mut report = json!({
        "name":name, "source":entry["source"], "sourceBytes":source.len(),
        "sourceFingerprint":source_fingerprint, "manifestSourceSHA256":entry["sourceSHA256"],
        "expected":entry["expected"], "iterations":iterations, "status":"failed"
    });
    let started = Instant::now();
    let compiled = compile(
        &format!("benchmark:interpreter/{name}.js"),
        &source,
        SourceTrust::TrustedFixture,
    );
    report["compileWallNanos"] = json!(started.elapsed().as_nanos() as u64);
    let program = match compiled {
        Ok(program) => program,
        Err(error) => {
            report["error"] = json!({"phase":"compile", "message":error.to_string()});
            return Ok(report);
        }
    };
    report["program"] = code_counts(&program);
    let started = Instant::now();
    let mut runtime = JsRuntime::new(JsLimits::default());
    report["initializeWallNanos"] = json!(started.elapsed().as_nanos() as u64);
    report["profile"] = profile(runtime.limits());
    let before_install = runtime.stats().clone();
    let started = Instant::now();
    let installed = runtime.install(program);
    report["installWallNanos"] = json!(started.elapsed().as_nanos() as u64);
    report["installStats"] = delta(&before_install, runtime.stats());
    if let Err(error) = installed {
        report["error"] = json!({"phase":"install", "detail":runtime_error(&runtime, &error)});
        return Ok(report);
    }
    let mut host = Host;
    let cold = measure_job(&mut runtime, &mut host, false, &entry["expected"]);
    let cold_failed = cold.get("error").is_some();
    report["cold"] = cold;
    if cold_failed {
        return Ok(report);
    }
    let mut warm = Vec::with_capacity(iterations as usize);
    for iteration in 0..iterations {
        let mut sample = measure_job(&mut runtime, &mut host, true, &entry["expected"]);
        sample["iteration"] = json!(iteration + 1);
        let failed = sample.get("error").is_some();
        warm.push(sample);
        if failed {
            report["warm"] = json!(warm);
            return Ok(report);
        }
    }
    report["warm"] = json!(warm);
    report["status"] = json!("complete");
    Ok(report)
}

fn run() -> Result<Value, String> {
    let mut manifest_path = PathBuf::from("benchmarks/interpreter/manifest.json");
    let mut selected = None;
    let mut requested_iterations = None;
    let mut args = std::env::args().skip(1);
    while let Some(option) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("missing value after {option}"))?;
        match option.as_str() {
            "--manifest" => manifest_path = PathBuf::from(value),
            "--workload" => selected = Some(value),
            "--iterations" => {
                requested_iterations = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| "invalid iteration count")?,
                )
            }
            _ => return Err(format!("unknown option {option}")),
        }
    }
    let manifest_source = read_bounded(&manifest_path)?;
    let manifest: Value =
        serde_json::from_str(&manifest_source).map_err(|error| error.to_string())?;
    if manifest["format"] != "mantle-interpreter-profile-v1" {
        return Err("unknown manifest format".into());
    }
    let iterations = requested_iterations
        .or_else(|| manifest["defaultIterations"].as_u64())
        .ok_or("missing iteration count")?;
    if !(1..=MAX_ITERATIONS).contains(&iterations) {
        return Err("iterations must be in 1..=32".into());
    }
    let entries = manifest["workloads"]
        .as_array()
        .ok_or("missing workloads")?;
    if entries.is_empty() || entries.len() > MAX_WORKLOADS {
        return Err("manifest must contain 1..=16 workloads".into());
    }
    let base = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let mut reports = Vec::new();
    for entry in entries {
        if selected
            .as_deref()
            .is_some_and(|name| entry["name"].as_str() != Some(name))
        {
            continue;
        }
        let report = workload(base, entry, iterations)?;
        let failed = report["status"] != "complete";
        reports.push(report);
        if failed {
            break;
        }
    }
    if reports.is_empty() {
        return Err("no matching workload".into());
    }
    Ok(json!({
        "format":"mantle-interpreter-profile-result-v1",
        "manifestFingerprint":fingerprint(manifest_source.as_bytes()),
        "manifestBaselineCommit":manifest["baselineCommit"],
        "buildMode":if cfg!(debug_assertions) { "debug" } else { "release" },
        "architecture":std::env::consts::ARCH, "os":std::env::consts::OS,
        "complete":reports.iter().all(|report| report["status"] == "complete"),
        "workloads":reports
    }))
}

fn main() {
    let report = match run() {
        Ok(report) => report,
        Err(error) => {
            json!({"format":"mantle-interpreter-profile-result-v1", "complete":false, "error":error})
        }
    };
    println!("{report}");
    if report["complete"] != true {
        std::process::exit(1);
    }
}
