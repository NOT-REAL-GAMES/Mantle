//! Modern Test262 execution, separate from the archived ES5 protocol.
//!
//! A request contains unchanged test source and separately ordered harness
//! scripts. Only strict variants receive the prefix mandated by INTERPRETING.md;
//! diagnostics retain that explicit line/byte offset. One fresh realm executes
//! all harness scripts and the test, under the limit profile the request names
//! in `limitProfile`: the production profile of a page realm unless it asks for
//! `conformance`, the larger budget of `JsLimits::conformance` and the wider
//! compiler bounds of `CompileLimits::conformance`. Every source is compiled
//! under the production bounds first, and under the wider ones only when those
//! refuse it. Every report names its profile, and a conformance report says
//! whether the case stayed within the production one.
//! A module test loads its imports from the request's `resources` (the fixtures
//! of its own directory) and itself; nothing is read from disk. `$262.agent`
//! starts each agent as a separate runtime on its own thread in the test
//! agent's cluster (see `test262_agents.rs`). Async cases
//! require the unchanged harness print protocol after the VM job and microtasks
//! drain; quiescence without notification is an explicit incomplete-test failure. The runner's $262 object exposes its actual realm global and the
//! VM's real buffer-detach operation and branded callable IsHTMLDDA object.
//! Access to remaining host capabilities
//! terminates as unsupported even inside try/catch.
use crate::test262::{
    CompileFailure, Host, bounded, compile_bounded, compile_script_with_limits, runtime_failure,
    statistics, unsupported_evidence,
};
use crate::{CompileGoal, CompileLimits, SourceTrust, compile_profiled};
use rustscript_vm::js::{
    JsActiveClock, JsDynamicFunction, JsError, JsException, JsHost, JsLimits, JsModuleSource,
    JsProgram, JsRunResult, JsRuntime, JsSharedCluster, JsValue,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[path = "test262_agents.rs"]
mod agents;

pub const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
/// Fixtures of one test directory; the largest pinned directory has 85.
const MAX_RESOURCES: usize = 256;
const MAX_SOURCE_BYTES: usize = 1024 * 1024;
const MAX_TOTAL_SOURCE_BYTES: usize = 2 * 1024 * 1024;
const MAX_HARNESS: usize = 64;
const MAX_TIMERS: usize = 256;
const MAX_TIMER_DELAY: Duration = Duration::from_secs(60);
/// How long an idle test agent sleeps before it looks for work again.
const IDLE_SLICE: Duration = Duration::from_millis(20);
const STRICT_PREFIX: &str = "\"use strict\";\n";
const HOST_SOURCE: &str = r#"
Object.defineProperty(globalThis, '$262', {value:{}, writable:true, configurable:true});
Object.defineProperty($262, 'global', {value:globalThis, writable:true, configurable:true});
Object.defineProperty($262, 'detachArrayBuffer', {value:__mantle262Detach, writable:true, configurable:true});
Object.defineProperty($262, 'evalScript', {value:__mantle262EvalScript, writable:true, configurable:true});
Object.defineProperty($262, 'gc', {get:__mantle262MissingHost, configurable:true});
Object.defineProperty($262, 'agent', {value:(function(start, broadcast, getReport, sleep, now, exported, S) {
  return {
    start: function(source) { start(S(source)); },
    broadcast: function(buffer, value) { broadcast(exported(buffer), value); },
    getReport: function() { return getReport(); },
    sleep: function(milliseconds) { sleep(+milliseconds); },
    monotonicNow: function() { return now(); }
  };
})(__mantle262AgentStart, __mantle262AgentBroadcast, __mantle262AgentGetReport, __mantle262AgentSleep,
   __mantle262AgentNow, __mantle262Exported, String), writable:true, configurable:true});
Object.defineProperty($262, 'IsHTMLDDA', {value:__mantle262IsHTMLDDA, writable:true, configurable:true});
Object.defineProperty($262, 'AbstractModuleSource', {get:__mantle262MissingHost, configurable:true});
Object.defineProperty($262, 'createRealm', {value:(function(create, source, detach, missing, agent, dda) {
  return function createRealm() {
    var evaluate = create();
    return evaluate(source)(evaluate, create, source, detach, missing, agent, dda);
  };
})(__mantle262CreateRealm, __mantle262RealmSource, __mantle262Detach, __mantle262MissingHost, $262.agent,
   __mantle262IsHTMLDDA), writable:true, configurable:true});
Object.defineProperty(globalThis, 'print', {value:(function(S, emit) {
  return function print(value) { emit(S(value)); };
})(String, __mantle262Print), writable:true, configurable:true});
delete globalThis.__mantle262MissingHost;
delete globalThis.__mantle262Print;
delete globalThis.__mantle262Detach;
delete globalThis.__mantle262IsHTMLDDA;
delete globalThis.__mantle262AgentStart;
delete globalThis.__mantle262AgentBroadcast;
delete globalThis.__mantle262AgentGetReport;
delete globalThis.__mantle262AgentSleep;
delete globalThis.__mantle262AgentNow;
delete globalThis.__mantle262Exported;
delete globalThis.__mantle262EvalScript;
delete globalThis.__mantle262CreateRealm;
delete globalThis.__mantle262RealmSource;
"#;
/// Evaluated as a Script in every realm `$262.createRealm` makes. Its value
/// is a function of that realm; called with the host capabilities, it builds
/// the realm's own `$262`. The harness files are not loaded there.
const REALM_SOURCE: &str = r#"
(function(evaluate, create, source, detach, missing, agent, dda) {
  var define = Object.defineProperty;
  var host = {};
  define(globalThis, '$262', {value:host, writable:true, configurable:true});
  define(host, 'global', {value:globalThis, writable:true, configurable:true});
  define(host, 'evalScript', {value:evaluate, writable:true, configurable:true});
  define(host, 'createRealm', {value:function createRealm() {
    var next = create();
    return next(source)(next, create, source, detach, missing, agent, dda);
  }, writable:true, configurable:true});
  define(host, 'detachArrayBuffer', {value:detach, writable:true, configurable:true});
  define(host, 'gc', {get:missing, configurable:true});
  define(host, 'agent', {value:agent, writable:true, configurable:true});
  define(host, 'IsHTMLDDA', {value:dda, writable:true, configurable:true});
  define(host, 'AbstractModuleSource', {get:missing, configurable:true});
  return host;
})
"#;
const HOST_URL: &str = "test262:host-setup";
const ERRORS: &[&str] = &[
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
    "AggregateError",
    "SuppressedError",
    "Test262Error",
];

struct Script {
    url: String,
    source: String,
}
struct Request {
    test: Script,
    harness: Vec<Script>,
    /// Module and data fixtures the test may import, by URL.
    resources: Vec<Script>,
    /// The request has a `resources` member, even an empty one.
    resources_delivered: bool,
    harness_names: Vec<String>,
    variant: String,
    metadata: Value,
    flags: Vec<String>,
    host_requirements: Vec<String>,
    limit_profile: LimitProfile,
}
/// The VM limits one case runs under. The sender chooses; nothing about the
/// test, its path or an earlier outcome does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LimitProfile {
    Production,
    Conformance,
}
impl LimitProfile {
    fn name(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Conformance => "conformance",
        }
    }
    fn limits(self) -> JsLimits {
        match self {
            Self::Production => JsLimits::default(),
            Self::Conformance => JsLimits::conformance(),
        }
    }
    fn compile_limits(self) -> CompileLimits {
        match self {
            Self::Production => CompileLimits::default(),
            Self::Conformance => CompileLimits::conformance(),
        }
    }
}
/// Whether a finished case stayed within the production profile, from the
/// runtime's own peaks. Fuel, heap, programs and the RegExp bounds are exact;
/// active time is the measured one.
fn within_production_limits(runtime: &JsRuntime) -> bool {
    let (stats, production) = (runtime.stats(), JsLimits::default());
    stats.max_job_charged_units <= production.fuel
        && u128::from(stats.max_job_active_micros) <= production.active_time.as_micros()
        && stats.peak_heap_bytes <= production.heap_bytes
        && runtime.program_count() <= production.programs
        && stats.peak_regexp_groups <= production.regexp.groups
        && stats.peak_regexp_terms <= production.regexp.terms
        && stats.peak_regexp_nesting <= production.regexp.nesting
        && stats.peak_regexp_states <= production.regexp.states
}
fn string<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value[name]
        .as_str()
        .ok_or_else(|| format!("{name} must be a string"))
}
fn script(value: &Value) -> Result<Script, String> {
    let url = string(value, "url")?;
    let source = string(value, "source")?;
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
fn list(value: &Value, name: &str) -> Result<Vec<String>, String> {
    let Some(items) = value.get(name) else {
        return Ok(vec![]);
    };
    let items = items
        .as_array()
        .ok_or_else(|| format!("{name} must be an array"))?;
    if items.len() > 128 {
        return Err(format!("{name} exceeds 128 entries"));
    }
    items
        .iter()
        .map(|item| {
            let item = item
                .as_str()
                .ok_or_else(|| format!("{name} entries must be strings"))?;
            if item.is_empty() || item.len() > 256 || item.contains('\0') {
                Err(format!(
                    "{name} entries must contain 1..256 bytes without NUL"
                ))
            } else {
                Ok(item.into())
            }
        })
        .collect()
}
fn request(input: &[u8]) -> Result<Request, String> {
    if input.len() > MAX_INPUT_BYTES {
        return Err("JSON request byte limit exceeded".into());
    }
    let value: Value =
        serde_json::from_slice(input).map_err(|e| format!("invalid JSON request: {e}"))?;
    let test = script(&value)?;
    let variant = string(&value, "variant")?;
    if !["sloppy", "strict", "raw", "module"].contains(&variant) {
        return Err("unknown test variant".into());
    }
    let metadata = value
        .get("metadata")
        .filter(|m| m.is_object())
        .ok_or("metadata must be an object")?;
    if metadata.to_string().len() > 64 * 1024 {
        return Err("metadata byte limit exceeded".into());
    }
    let flags = list(metadata, "flags")?;
    let features = list(metadata, "features")?;
    let includes = list(metadata, "includes")?;
    let mut host_requirements = list(metadata, "hostRequirements")?;
    host_requirements.extend(list(&value, "hostRequirements")?);
    if features.iter().any(|f| f == "IsHTMLDDA") {
        host_requirements.push("IsHTMLDDA".into());
    }
    let has = |flag: &str| flags.iter().any(|f| f == flag);
    // Raw/module flags select the execution mode; do not infer invalid flag
    // combinations that the upstream metadata contract does not forbid.
    let valid = if has("module") {
        variant == "module"
    } else if has("raw") {
        variant == "raw"
    } else if has("onlyStrict") {
        variant == "strict"
    } else if has("noStrict") {
        variant == "sloppy"
    } else {
        ["sloppy", "strict"].contains(&variant)
    };
    if !valid {
        return Err("variant conflicts with metadata flags".into());
    }
    if let Some(negative) = metadata.get("negative") {
        let phase = string(negative, "phase")?;
        let kind = string(negative, "type")?;
        if !["parse", "resolution", "runtime"].contains(&phase) || !ERRORS.contains(&kind) {
            return Err("unsupported negative phase or error type".into());
        }
        if phase == "resolution" && variant != "module" {
            return Err("resolution negatives require module flag".into());
        }
    }
    let scripts = value["harness"]
        .as_array()
        .ok_or("harness must be an array")?;
    if scripts.len() > MAX_HARNESS {
        return Err("harness script count exceeded".into());
    }
    let harness = scripts.iter().map(script).collect::<Result<Vec<_>, _>>()?;
    let mut expected = vec![];
    if !has("raw") {
        expected.extend(["assert.js".to_string(), "sta.js".to_string()]);
        if has("async") {
            expected.push("doneprintHandle.js".into());
        }
        expected.extend(includes);
    }
    if expected.len() != harness.len()
        || expected
            .iter()
            .zip(&harness)
            .any(|(name, s)| s.url != *name && !s.url.ends_with(&format!("/{name}")))
    {
        return Err("harness must be assert.js, sta.js, async helper if needed, then exact includes; raw must be empty".into());
    }
    let resources = match value.get("resources") {
        None => Vec::new(),
        Some(items) => {
            let items = items.as_array().ok_or("resources must be an array")?;
            if items.len() > MAX_RESOURCES {
                return Err("resource count exceeded".into());
            }
            items.iter().map(script).collect::<Result<Vec<_>, _>>()?
        }
    };
    let total = test.source.len()
        + harness
            .iter()
            .chain(&resources)
            .map(|s| s.source.len())
            .sum::<usize>();
    if total > MAX_TOTAL_SOURCE_BYTES {
        return Err("combined test/harness source limit exceeded".into());
    }
    if variant == "strict" && test.source.len() + STRICT_PREFIX.len() > MAX_SOURCE_BYTES {
        return Err("strict transformed source exceeds the production source byte limit".into());
    }
    let limit_profile = match value.get("limitProfile").map(Value::as_str) {
        None | Some(Some("production")) => LimitProfile::Production,
        Some(Some("conformance")) => LimitProfile::Conformance,
        Some(_) => return Err("limitProfile must be production or conformance".into()),
    };
    Ok(Request {
        limit_profile,
        test,
        harness,
        resources_delivered: value.get("resources").is_some(),
        resources,
        harness_names: expected,
        variant: variant.into(),
        metadata: metadata.clone(),
        flags,
        host_requirements,
    })
}
fn verdict(category: &str, reason: &str) -> Value {
    json!({"category":category,"reason":reason})
}
/// Exact modern phase and intrinsic-identity classification. Display names,
/// harness exceptions, translation rejections and resource failures never pass
/// a negative test. A `resolution` negative is satisfied only by an error thrown
/// while the module graph loads and links, before any module body runs.
pub fn classify_result(metadata: &Value, result: &Value) -> Value {
    let status = result["status"].as_str().unwrap_or("");
    let phase = result["phase"].as_str().unwrap_or("");
    let category = result["category"].as_str().unwrap_or("");
    if !["ok", "error"].contains(&status)
        || ![
            "input",
            "complete",
            "harness_compile",
            "harness_runtime",
            "test_compile",
            "test_runtime",
            "test_resolution",
            "host_setup",
        ]
        .contains(&phase)
        || (status == "ok" && phase != "complete")
        || (status == "error"
            && (phase == "complete"
                || ![
                    "syntax",
                    "runtime",
                    "unsupported",
                    "resource",
                    "protocol",
                    "internal",
                    "verification",
                    "async",
                ]
                .contains(&category)))
    {
        return verdict("protocol", "Invalid modern driver result envelope");
    }
    if phase.starts_with("harness_") {
        return verdict("harness", category);
    }
    if status == "error"
        && [
            "unsupported",
            "resource",
            "protocol",
            "internal",
            "verification",
        ]
        .contains(&category)
    {
        return verdict(category, result["message"].as_str().unwrap_or(category));
    }
    if !metadata.is_object() {
        return verdict("protocol", "metadata must be an object");
    }
    if result["asyncCompletion"]["failureNotifications"]
        .as_u64()
        .unwrap_or(0)
        != 0
    {
        return verdict("fail", "Async harness reported failure");
    }
    if result["asyncCompletion"]["successNotifications"]
        .as_u64()
        .unwrap_or(0)
        > 1
    {
        return verdict("fail", "Async test reported completion more than once");
    }
    // The pinned async failure-print protocol signals failure regardless of
    // negative metadata; it is not an intrinsic exception identity.
    if category == "async" {
        return verdict(
            "fail",
            result["message"]
                .as_str()
                .unwrap_or("Async completion failed"),
        );
    }
    let Some(negative) = metadata.get("negative") else {
        return if status == "ok" {
            let asynchronous = metadata["flags"]
                .as_array()
                .is_some_and(|flags| flags.iter().any(|flag| flag == "async"));
            let evidence = &result["asyncCompletion"];
            if asynchronous
                && !(evidence["policy"] == "test262-print-closed-queue-quiescence-v1"
                    && evidence["testStarted"] == true
                    && evidence["quiescent"] == true
                    && evidence["successNotifications"].as_u64() == Some(1)
                    && evidence["failureNotifications"].as_u64() == Some(0))
            {
                return verdict("protocol", "Missing or invalid async completion evidence");
            }
            verdict("pass", "completed")
        } else {
            verdict("fail", "unexpected exception")
        };
    };
    let expected_phase = negative["phase"].as_str().unwrap_or("");
    let expected_type = negative["type"].as_str().unwrap_or("");
    if !["parse", "resolution", "runtime"].contains(&expected_phase)
        || !ERRORS.contains(&expected_type)
    {
        return verdict("protocol", "Invalid modern negative metadata");
    }
    if status == "ok" {
        return verdict(
            "fail",
            "Expected an intrinsic exception, but the test completed",
        );
    }
    let actual_phase = if phase == "test_compile"
        && category == "syntax"
        && ["parser", "semantic"].contains(&result["compileStage"].as_str().unwrap_or(""))
        && result["errorType"] == "SyntaxError"
    {
        "parse"
    } else if phase == "test_runtime" && category == "runtime" {
        "runtime"
    } else if phase == "test_resolution" && category == "runtime" {
        "resolution"
    } else {
        return verdict(
            "fail",
            "Negative test did not produce an exception at the expected phase",
        );
    };
    if actual_phase == expected_phase
        && result["errorType"] == expected_type
        && (expected_type != "Test262Error"
            || result["errorIdentity"] == "captured-harness-prototype")
    {
        verdict("pass", "expected intrinsic exception at expected phase")
    } else {
        verdict("fail", "Wrong intrinsic exception type or phase")
    }
}

// Audited against the 42 executable helpers (plus features.yml) at upstream
// 6a73fa8f114611269ce4442e8f19a31239cb3827. This is a conservative full-helper
// admission contract, not a claim that presence proves semantic conformance.
// Optional branch families are required when their omission could silently
// reduce coverage. Intl/Temporal additions to the intrinsic inventory remain
// outside the ES2025 core contract. Sources are neither rewritten nor skipped.
// v2: temporalHelpers.js requires Temporal only for a test that declares the
// Temporal feature (see feature_prerequisites).
const HARNESS_CAPABILITY_POLICY: &str = "test262-6a73fa8f-es2025-helper-prerequisites-v2";
fn harness_prerequisites(name: &str) -> &'static [(&'static str, bool)] {
    // true means callable, false means present non-null data. Inspection never
    // invokes getters. These are trusted intrinsic paths, not authored code.
    match name {
        "isConstructor.js" => &[("Reflect.construct", true)],
        "propertyHelper.js" => &[
            ("Object.defineProperty", true),
            ("Object.getOwnPropertyDescriptor", true),
            ("Object.getOwnPropertyNames", true),
            ("Function.prototype.call", true),
            ("Function.prototype.bind", true),
            ("Object.prototype.hasOwnProperty", true),
            ("Object.prototype.propertyIsEnumerable", true),
        ],
        "nativeFunctionMatcher.js" => &[
            ("Function.prototype.toString", true),
            ("RegExp.prototype.test", true),
            ("JSON.stringify", true),
        ],
        "resizableArrayBufferUtils.js" => &[
            ("ArrayBuffer", true),
            ("ArrayBuffer.prototype.resize", true),
            ("Uint8Array", true),
            ("Int8Array", true),
            ("Uint16Array", true),
            ("Int16Array", true),
            ("Uint32Array", true),
            ("Int32Array", true),
            ("Uint8ClampedArray", true),
            ("Float16Array", true),
            ("Float32Array", true),
            ("Float64Array", true),
            ("BigInt64Array", true),
            ("BigUint64Array", true),
            ("Function", true),
        ],
        "testTypedArray.js" => &[
            ("Float64Array", true),
            ("Float32Array", true),
            ("Float16Array", true),
            ("Int32Array", true),
            ("Int16Array", true),
            ("Int8Array", true),
            ("Uint32Array", true),
            ("Uint16Array", true),
            ("Uint8Array", true),
            ("Uint8ClampedArray", true),
            ("Object.getPrototypeOf", true),
        ],
        "testBigIntTypedArray.js" => &[
            ("Int8Array", true),
            ("BigInt64Array", true),
            ("BigUint64Array", true),
            ("Object.getPrototypeOf", true),
        ],
        "typeCoercion.js" => &[
            ("Symbol", true),
            ("Symbol.toPrimitive", false),
            ("BigInt", true),
            ("Number.isInteger", true),
        ],
        "wellKnownIntrinsicObjects.js" => &[
            ("AggregateError", true),
            ("ArrayBuffer", true),
            ("Atomics", false),
            ("BigInt", true),
            ("BigInt64Array", true),
            ("BigUint64Array", true),
            ("DataView", true),
            ("FinalizationRegistry", true),
            ("Float32Array", true),
            ("Float64Array", true),
            ("Int8Array", true),
            ("Int16Array", true),
            ("Int32Array", true),
            ("Iterator", true),
            ("Map", true),
            ("Promise", true),
            ("Proxy", true),
            ("Reflect", false),
            ("Set", true),
            ("SharedArrayBuffer", true),
            ("Symbol", true),
            ("Symbol.iterator", false),
            ("Symbol.matchAll", false),
            ("Uint8Array", true),
            ("Uint8ClampedArray", true),
            ("Uint16Array", true),
            ("Uint32Array", true),
            ("WeakMap", true),
            ("WeakRef", true),
            ("WeakSet", true),
            ("Function", true),
            ("Object.getPrototypeOf", true),
        ],
        "deepEqual.js" => &[
            ("Map", true),
            ("Set", true),
            ("Symbol.toStringTag", false),
            ("Reflect.ownKeys", true),
            ("Object.getOwnPropertyDescriptor", true),
            ("Object.getPrototypeOf", true),
        ],
        "detachArrayBuffer.js" => &[("$262.detachArrayBuffer", true)],
        "atomicsHelper.js" => &[
            ("$262.agent", false),
            ("Atomics.wait", true),
            ("Promise", true),
        ],
        "testAtomics.js" => &[
            ("ArrayBuffer", true),
            ("SharedArrayBuffer", true),
            ("DataView", true),
            ("Int32Array", true),
            ("Symbol", true),
            ("Atomics", false),
        ],
        "asyncHelpers.js" => &[("Promise", true)],
        "testIntl.js" => &[
            ("Intl.Collator", true),
            ("Intl.NumberFormat", true),
            ("Intl.DateTimeFormat", true),
            ("Symbol.toPrimitive", false),
        ],
        "temporalHelpers.js" => &[("Symbol", true), ("Proxy", true)],
        "sm/non262-TypedArray-shell.js" => &[
            ("Reflect.apply", true),
            ("Reflect.construct", true),
            ("WeakMap", true),
            ("SharedArrayBuffer", true),
            ("Float16Array", true),
            ("Float32Array", true),
            ("Float64Array", true),
            ("Int8Array", true),
            ("Int16Array", true),
            ("Int32Array", true),
            ("Uint8Array", true),
            ("Uint16Array", true),
            ("Uint32Array", true),
            ("Uint8ClampedArray", true),
        ],
        "sm/non262-Set-shell.js" => &[
            ("Reflect.apply", true),
            ("Reflect.defineProperty", true),
            ("Reflect.get", true),
            ("Reflect.getPrototypeOf", true),
            ("Set", true),
            ("Proxy", true),
        ],
        "sm/non262-Reflect-shell.js" => &[
            ("Symbol", true),
            ("Symbol.for", true),
            ("Symbol.iterator", false),
        ],
        "sm/non262-Temporal-PlainMonthDay-shell.js" => &[("Temporal.PlainDate.from", true)],
        // Remaining helpers either use the implemented primitive/core APIs,
        // rethrow dependency failures, or fail translation explicitly. In
        // particular promiseHelper compares records without requiring Promise,
        // compareIterator consumes a supplied iterator without constructing one,
        // and proxyTrapsHelper creates handler objects without requiring Proxy.
        _ => &[],
    }
}
/// Prerequisites of a helper that hold only for a test declaring a feature.
/// temporalHelpers.js also defines generic observers (`toPrimitiveObserver`,
/// `propertyBagObserver`) that tests outside Temporal include, and loading it
/// touches no Temporal intrinsic. A test that declares the Temporal feature
/// still needs the global before any source runs.
fn feature_prerequisites(name: &str, features: &Value) -> &'static [(&'static str, bool)] {
    let declares = |feature: &str| {
        features
            .as_array()
            .is_some_and(|features| features.iter().any(|f| f == feature))
    };
    match name {
        "temporalHelpers.js" if declares("Temporal") => &[("Temporal", false)],
        _ => &[],
    }
}
fn has_harness_intrinsic(runtime: &JsRuntime, path: &str, callable: bool) -> bool {
    let mut parts = path.split('.');
    let mut value = runtime.inspect_global_property(parts.next().expect("intrinsic root"));
    for part in parts {
        let Some(property) = runtime.inspect_own_data_property(&value, part) else {
            return false;
        };
        value = property;
    }
    if callable {
        runtime.inspect_exception(&value).value_type == "function"
    } else {
        !matches!(value, JsValue::Undefined | JsValue::Null)
    }
}

#[derive(Default)]
struct ModernHost {
    compiler: Host,
    /// A capability the case needs and this host lacks, with its message.
    missing: Option<(&'static str, String)>,
    prints: Vec<Vec<u16>>,
    print_units: usize,
    charged: u64,
    async_active: bool,
    async_successes: u16,
    async_failures: u16,
    async_first_failure_print: Option<usize>,
    /// The test and its fixtures by URL: everything a module may import.
    modules: Vec<(String, String)>,
    /// The sender delivers importable files with each case. A sender that
    /// cannot (no `resources` member) makes every other import unsupported
    /// instead of a load failure the test could observe.
    modules_delivered: bool,
    /// The test agent's side of `$262.agent`.
    agents: Option<agents::Agents>,
    /// Set in a started agent's own realm instead.
    agent: Option<agents::AgentSide>,
    /// Pending `setTimeout` callbacks of the test agent, in call order.
    timers: Vec<(Instant, JsValue)>,
    /// Time host calls spent blocked (sleeps and agent handshakes) since the
    /// runner last collected it.
    blocked: Duration,
}
/// Resolves a relative specifier against the URL of the importing file.
fn resolve_specifier(referrer: &str, specifier: &str) -> Option<String> {
    if specifier.contains("://") {
        return Some(specifier.into());
    }
    if !["./", "../", "/"]
        .iter()
        .any(|prefix| specifier.starts_with(prefix))
    {
        return None;
    }
    let authority = referrer.find("://")? + 3;
    let root = authority + referrer[authority..].find('/')? + 1;
    let mut segments: Vec<&str> = if specifier.starts_with('/') {
        Vec::new()
    } else {
        let mut segments: Vec<&str> = referrer[root..].split('/').collect();
        segments.pop();
        segments
    };
    for part in specifier.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            part => segments.push(part),
        }
    }
    Some(format!("{}{}", &referrer[..root], segments.join("/")))
}
impl JsHost for ModernHost {
    fn resolve_module(&mut self, referrer: &str, specifier: &[u16]) -> Result<String, JsException> {
        String::from_utf16(specifier)
            .ok()
            .and_then(|specifier| resolve_specifier(referrer, &specifier))
            .ok_or_else(|| JsException::type_error("cannot resolve the module specifier"))
    }
    fn load_module(&mut self, url: &str, kind: &[u16]) -> Result<JsModuleSource, JsException> {
        let Some((_, source)) = self.modules.iter().find(|(known, _)| known == url) else {
            if !self.modules_delivered {
                let message = "Test262 module resources are not delivered with this case";
                self.missing = Some(("module-resources", message.into()));
                return Err(JsException::resource(message));
            }
            return Err(JsException::type_error(format!(
                "module {} does not exist",
                bounded(url, 256)
            )));
        };
        if kind.is_empty() {
            let source = source.clone();
            self.compiler
                .compile_module_source(&source, url)
                .map(JsModuleSource::Program)
        } else if kind == "json".encode_utf16().collect::<Vec<_>>() {
            Ok(JsModuleSource::Json(source.encode_utf16().collect()))
        } else {
            Err(JsException::type_error("unsupported module type"))
        }
    }
    fn roots(&self) -> Vec<JsValue> {
        let receive = self.agent.as_ref().and_then(|agent| agent.receive.clone());
        self.timers
            .iter()
            .map(|(_, callback)| callback.clone())
            .chain(receive)
            .collect()
    }
    // What the agents of this cluster used is this job's work too: one
    // allowance covers the whole cluster.
    fn take_external_active_time(&mut self) -> Duration {
        let agents = self
            .agents
            .as_ref()
            .map_or(Duration::ZERO, agents::Agents::take_time);
        self.compiler.take_external_active_time() + agents
    }
    fn take_charged_units(&mut self) -> u64 {
        let agents = self.agents.as_ref().map_or(0, agents::Agents::take_units);
        std::mem::take(&mut self.charged).saturating_add(agents)
    }
    fn call(
        &mut self,
        name: &str,
        _this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        if name.starts_with("test262.agent.") {
            if let Some(agent) = &mut self.agent {
                return agent.call(name, args);
            }
            let Some(agents) = &mut self.agents else {
                return Err(JsException::resource("Test262 agents are not available"));
            };
            let started = Instant::now();
            let result = match (name, args) {
                ("test262.agent.start", [JsValue::String(source)]) => {
                    agents.start(String::from_utf16_lossy(source))?;
                    Ok(JsValue::Undefined)
                }
                ("test262.agent.broadcast", [JsValue::Number(token), rest @ ..]) => {
                    let handle = agents
                        .cluster()
                        .take_exported(*token as u64)
                        .ok_or_else(|| JsException::resource("invalid Test262 broadcast"))?;
                    let payload = agents::Payload::from_value(rest.first())?;
                    agents.broadcast(handle, payload)?;
                    Ok(JsValue::Undefined)
                }
                ("test262.agent.getReport", _) => Ok(agents
                    .report()
                    .map_or(JsValue::Null, |text| JsValue::String(text.into()))),
                ("test262.agent.sleep", [JsValue::Number(milliseconds)]) => {
                    agents.sleep(*milliseconds)?;
                    Ok(JsValue::Undefined)
                }
                ("test262.agent.monotonicNow", _) => Ok(JsValue::Number(agents.now())),
                _ => Err(JsException::resource("invalid Test262 agent host input")),
            };
            if !name.ends_with("Now") && !name.ends_with("getReport") {
                self.blocked += started.elapsed();
            }
            return result;
        }
        match name {
            "test262.setTimeout" => {
                let Some(callback) = args.first() else {
                    return Err(JsException::resource("invalid Test262 timer"));
                };
                if self.timers.len() >= MAX_TIMERS {
                    return Err(JsException::resource("Test262 timer limit exceeded"));
                }
                let delay = match args.get(1) {
                    Some(JsValue::Number(delay)) if *delay > 0.0 => {
                        Duration::try_from_secs_f64(delay / 1000.0).unwrap_or(MAX_TIMER_DELAY)
                    }
                    _ => Duration::ZERO,
                };
                self.timers.push((
                    Instant::now() + delay.min(MAX_TIMER_DELAY),
                    callback.clone(),
                ));
                Ok(JsValue::Undefined)
            }
            "test262.missingHost" => {
                let message = "Requested Test262 $262 host capability is not implemented";
                self.missing = Some(("$262", message.into()));
                Err(JsException::resource(message))
            }
            "test262.print" => {
                let Some(JsValue::String(text)) = args.first() else {
                    return Err(JsException::resource("invalid Test262 print host input"));
                };
                self.charged = self.charged.saturating_add(text.len() as u64 + 1);
                if self.prints.len() >= 256 || self.print_units.saturating_add(text.len()) > 65536 {
                    return Err(JsException::resource("Test262 print output limit exceeded"));
                }
                if self.async_active {
                    if text
                        .iter()
                        .copied()
                        .eq("Test262:AsyncTestComplete".encode_utf16())
                    {
                        self.async_successes += 1;
                    } else if text
                        .iter()
                        .copied()
                        .take("Test262:AsyncTestFailure:".len())
                        .eq("Test262:AsyncTestFailure:".encode_utf16())
                    {
                        self.async_failures += 1;
                        self.async_first_failure_print
                            .get_or_insert(self.prints.len());
                    }
                }
                self.print_units += text.len();
                self.prints.push(text.to_vec());
                Ok(JsValue::Undefined)
            }
            _ => Err(JsException::resource(
                "unknown modern Test262 host callback",
            )),
        }
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        self.compiler.compile(source, url)
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compiler.compile_function(parameters, body, url)
    }
    fn compile_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compiler
            .compile_generator_function(parameters, body, url)
    }
    fn compile_async_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compiler.compile_async_function(parameters, body, url)
    }
    fn compile_async_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.compiler
            .compile_async_generator_function(parameters, body, url)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        strict: bool,
    ) -> Result<JsProgram, JsException> {
        self.compiler.compile_eval(source, url, strict)
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &rustscript_vm::js::JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        self.compiler.compile_eval_context(source, url, context)
    }
}
#[derive(Clone, Copy)]
enum Phase {
    CompileTest,
    CompileHost,
    InstallHost,
    RunHost,
    CompileHarness,
    InstallHarness,
    RunHarness,
    InstallTest,
    RunTest,
    Finished,
}
struct CapturedHarnessError {
    prototype: JsValue,
    retained: u64,
}

/// A cancellable modern case variant. Call `step` on a serial worker; no step
/// drains multiple VM slices. Dropping the runner cancels retained execution.
pub struct ModernTest262Runner {
    request: Request,
    phase: Phase,
    test_program: Option<JsProgram>,
    pending_program: Option<JsProgram>,
    runtime: Option<JsRuntime>,
    host: ModernHost,
    harness_error: Option<CapturedHarnessError>,
    harness_index: usize,
    unhandled_rejection_count: u64,
    unhandled_rejections: Vec<Value>,
    active_time: Duration,
    uses_thread_cpu: bool,
    /// The test or a harness file compiled only under bounds wider than the
    /// production ones.
    beyond_default_bounds: bool,
}
impl ModernTest262Runner {
    pub fn start(input: &[u8]) -> Result<Self, Value> {
        let request=request(input).map_err(|message|json!({"status":"error","phase":"input","category":"protocol","message":bounded(&message,2048),"protocolVersion":2}))?;
        let modules = std::iter::once(&request.test)
            .chain(&request.resources)
            .map(|script| (script.url.clone(), script.source.clone()))
            .collect();
        let modules_delivered = request.resources_delivered;
        let compiler = Host::with_limits(request.limit_profile.compile_limits());
        Ok(Self {
            request,
            phase: Phase::CompileTest,
            test_program: None,
            pending_program: None,
            runtime: None,
            host: ModernHost {
                compiler,
                modules,
                modules_delivered,
                ..ModernHost::default()
            },
            harness_error: None,
            harness_index: 0,
            unhandled_rejection_count: 0,
            unhandled_rejections: Vec::new(),
            active_time: Duration::ZERO,
            uses_thread_cpu: JsActiveClock::start().uses_thread_cpu(),
            beyond_default_bounds: false,
        })
    }
    pub fn phase(&self) -> &'static str {
        match self.phase {
            Phase::CompileTest => "test_compile",
            Phase::CompileHost | Phase::InstallHost | Phase::RunHost => "host_setup",
            Phase::CompileHarness => "harness_compile",
            Phase::InstallHarness | Phase::RunHarness => "harness_runtime",
            Phase::InstallTest | Phase::RunTest => "test_runtime",
            Phase::Finished => "complete",
        }
    }
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Finished)
    }
    pub fn active_time(&self) -> Duration {
        self.active_time
    }
    pub fn uses_thread_cpu_time(&self) -> bool {
        self.uses_thread_cpu
    }
    pub fn progress_statistics(&self) -> Value {
        json!({"statistics":self.runtime.as_ref().map(statistics),"hostOutputUnits":self.host.print_units,"harnessScriptsCompleted":self.harness_index})
    }
    pub fn step(&mut self) -> Option<Value> {
        if self.is_finished() {
            return None;
        }
        let clock = JsActiveClock::start();
        let result = self.step_inner();
        self.active_time += clock.elapsed();
        result
    }
    fn compile(
        &mut self,
        url: &str,
        source: &str,
        module: bool,
    ) -> Result<JsProgram, CompileFailure> {
        let limits = self.request.limit_profile.compile_limits();
        let (result, active, wider) = if module {
            compile_bounded(limits, |limits| {
                compile_profiled(
                    url,
                    source,
                    SourceTrust::UntrustedDocument,
                    CompileGoal::Module,
                    limits,
                )
            })
        } else {
            compile_script_with_limits(url, source, limits)
        };
        self.beyond_default_bounds |= wider;
        if self.uses_thread_cpu {
            self.active_time += active
        }
        result
    }
    fn unsupported(&mut self, phase: &str, message: &str, capability: &str) -> Value {
        self.finish(json!({"status":"error","phase":phase,"category":"unsupported","message":message,"missingCapability":capability}))
    }
    fn step_inner(&mut self) -> Option<Value> {
        match self.phase {
            Phase::CompileTest => {
                let source = if self.request.variant == "strict" {
                    format!("{STRICT_PREFIX}{}", self.request.test.source)
                } else {
                    self.request.test.source.clone()
                };
                let url = self.request.test.url.clone();
                let compiled = self.compile(&url, &source, self.request.variant == "module");
                let program = match compiled {
                    Ok(program) => program,
                    Err(error) => return Some(self.finish(error.report("test_compile"))),
                };
                if self.request.metadata["negative"]["phase"] == "parse" {
                    // A parse negative must never evaluate $DONOTEVALUATE or
                    // turn a runtime exception into the expected early error.
                    return Some(
                        self.finish(json!({"status":"ok","phase":"complete","parseOnly":true})),
                    );
                }
                let missing_hosts: Vec<_> = self
                    .request
                    .host_requirements
                    .iter()
                    .filter(|name| {
                        !matches!(
                            name.as_str(),
                            "global"
                                | "$262.global"
                                | "detachArrayBuffer"
                                | "$262.detachArrayBuffer"
                                | "IsHTMLDDA"
                                | "$262.IsHTMLDDA"
                                | "createRealm"
                                | "$262.createRealm"
                                | "evalScript"
                                | "$262.evalScript"
                        )
                    })
                    .collect();
                if !missing_hosts.is_empty() {
                    let reason = format!(
                        "Required Test262 host capabilities are not implemented: {}",
                        missing_hosts
                            .iter()
                            .map(|name| name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    return Some(self.unsupported("test_runtime", &reason, "host"));
                }
                if let Some(flag) = self
                    .request
                    .flags
                    .iter()
                    .find(|f| {
                        ![
                            "onlyStrict",
                            "noStrict",
                            "module",
                            "raw",
                            "non-deterministic",
                            "generated",
                            "async",
                            "CanBlockIsFalse",
                            "CanBlockIsTrue",
                        ]
                        .contains(&f.as_str())
                    })
                    .cloned()
                {
                    return Some(self.unsupported(
                        "test_runtime",
                        &format!("Unsupported Test262 flag: {flag}"),
                        "flag",
                    ));
                }
                self.test_program = Some(program);
                self.phase = Phase::CompileHost;
                None
            }
            Phase::CompileHost => match self.compile(HOST_URL, HOST_SOURCE, false) {
                Ok(program) => {
                    self.pending_program = Some(program);
                    self.phase = Phase::InstallHost;
                    None
                }
                Err(error) => Some(self.finish(error.report("host_setup"))),
            },
            Phase::InstallHost => {
                let limits = self.request.limit_profile.limits();
                let heap_bytes = limits.heap_bytes;
                let mut runtime = JsRuntime::new(limits);
                // The test agent owns its cluster: shared blocks draw on the
                // same heap allowance as its local heap. The agent may block
                // unless the test asks for one that cannot.
                let can_block = !self.request.flags.iter().any(|f| f == "CanBlockIsFalse");
                let cluster = JsSharedCluster::new(heap_bytes);
                self.host.agents = Some(agents::Agents::new(cluster.clone()));
                if let Err(error) = runtime.enable_shared_memory(cluster, true, can_block) {
                    let report = runtime_failure(&runtime, &error, "host_setup");
                    self.runtime = Some(runtime);
                    return Some(self.finish(report));
                }
                for (global, callback) in [
                    ("__mantle262AgentStart", "test262.agent.start"),
                    ("__mantle262AgentBroadcast", "test262.agent.broadcast"),
                    ("__mantle262AgentGetReport", "test262.agent.getReport"),
                    ("__mantle262AgentSleep", "test262.agent.sleep"),
                    ("__mantle262AgentNow", "test262.agent.monotonicNow"),
                ] {
                    runtime.define_global(global, JsValue::HostFunction(callback.into()));
                }
                // atomicsHelper.js replaces a missing setTimeout with a
                // promise loop that polls Date.now(), which spends the whole
                // active-time allowance waiting. Cases that include it get a
                // host timer, as the harness allows; no other case does.
                if self.includes("atomicsHelper.js") {
                    runtime.define_global(
                        "setTimeout",
                        JsValue::HostFunction("test262.setTimeout".into()),
                    );
                }
                match runtime.create_shared_buffer_exporter() {
                    Ok(exported) => runtime.define_global("__mantle262Exported", exported),
                    Err(error) => {
                        let report = runtime_failure(&runtime, &error, "host_setup");
                        self.runtime = Some(runtime);
                        return Some(self.finish(report));
                    }
                }
                runtime.define_global(
                    "__mantle262MissingHost",
                    JsValue::HostFunction("test262.missingHost".into()),
                );
                runtime.define_global(
                    "__mantle262Print",
                    JsValue::HostFunction("test262.print".into()),
                );
                match runtime.create_array_buffer_detacher() {
                    Ok(detach) => runtime.define_global("__mantle262Detach", detach),
                    Err(error) => {
                        let report = runtime_failure(&runtime, &error, "host_setup");
                        self.runtime = Some(runtime);
                        return Some(self.finish(report));
                    }
                }
                match runtime.create_is_html_dda() {
                    Ok(value) => runtime.define_global("__mantle262IsHTMLDDA", value),
                    Err(error) => {
                        let report = runtime_failure(&runtime, &error, "host_setup");
                        self.runtime = Some(runtime);
                        return Some(self.finish(report));
                    }
                }
                // Realms of the test agent: `evalScript` evaluates a Script in
                // the realm it belongs to, `createRealm` makes a realm in
                // this runtime with the same limits and the same heap.
                let realms = runtime.create_script_evaluator().and_then(|evaluate| {
                    runtime.define_global("__mantle262EvalScript", evaluate);
                    runtime.create_realm_creator()
                });
                match realms {
                    Ok(create) => runtime.define_global("__mantle262CreateRealm", create),
                    Err(error) => {
                        let report = runtime_failure(&runtime, &error, "host_setup");
                        self.runtime = Some(runtime);
                        return Some(self.finish(report));
                    }
                }
                runtime.define_global("__mantle262RealmSource", JsValue::string(REALM_SOURCE));
                self.runtime = Some(runtime);
                self.install_pending(Phase::RunHost)
            }
            Phase::RunHost => match self.run_slice("host_setup") {
                None => None,
                Some(Err(report)) => Some(self.finish(report)),
                Some(Ok(())) => {
                    if let Some(report) = self.harness_preflight_failure() {
                        return Some(self.finish(report));
                    }
                    self.next_harness();
                    None
                }
            },
            Phase::CompileHarness => {
                let script = &self.request.harness[self.harness_index];
                let (url, source) = (script.url.clone(), script.source.clone());
                match self.compile(&url, &source, false) {
                    Ok(program) => {
                        self.pending_program = Some(program);
                        self.phase = Phase::InstallHarness;
                        None
                    }
                    Err(error) => Some(self.finish(error.report("harness_compile"))),
                }
            }
            Phase::InstallHarness => self.install_pending(Phase::RunHarness),
            Phase::RunHarness => match self.run_slice("harness_runtime") {
                None => None,
                Some(Err(report)) => Some(self.finish(report)),
                Some(Ok(())) => {
                    if self.harness_index == 1
                        && self.request.metadata["negative"]["type"] == "Test262Error"
                    {
                        // Only the mandatory trusted sta.js defines this
                        // identity. Later includes/test code cannot replace it.
                        self.harness_error = self.capture_harness_error();
                    }
                    self.harness_index += 1;
                    self.next_harness();
                    None
                }
            },
            Phase::InstallTest => {
                if self.request.metadata["negative"]["type"] == "Test262Error"
                    && self.harness_error.is_none()
                {
                    return Some(self.unsupported(
                        "test_runtime",
                        "Could not capture Test262Error identity from the trusted sta.js harness",
                        "harness-negative-identity",
                    ));
                }
                self.host.async_active = self.request.flags.iter().any(|f| f == "async");
                self.pending_program = self.test_program.take();
                if self.request.variant == "module" {
                    return self.install_module();
                }
                self.install_pending(Phase::RunTest)
            }
            Phase::RunTest => match self.run_slice("test_runtime") {
                None => None,
                Some(Err(report)) => Some(self.finish(report)),
                Some(Ok(())) => {
                    let report = self.test_completion();
                    Some(self.finish(report))
                }
            },
            Phase::Finished => None,
        }
    }
    fn test_completion(&self) -> Value {
        if !self.host.async_active {
            return json!({"status":"ok","phase":"complete"});
        }
        // No external event source is admitted by this runner. Once its current
        // job and microtask checkpoint drain, absent completion cannot progress.
        // This is an incomplete-test failure, not a fabricated elapsed timeout.
        if self.host.async_failures != 0 {
            let index = self.host.async_first_failure_print.expect("failure print");
            return json!({"status":"error","phase":"test_runtime","category":"async",
                "message":"Async harness reported failure",
                "asyncFailurePrint":self.host.prints[index]});
        }
        if self.host.async_successes == 0 {
            return json!({"status":"error","phase":"test_runtime","category":"async",
                "message":"Async test reached quiescence without completion notification"});
        }
        if self.host.async_successes != 1 {
            return json!({"status":"error","phase":"test_runtime","category":"async",
                "message":"Async test reported completion more than once"});
        }
        json!({"status":"ok","phase":"complete"})
    }
    fn harness_preflight_failure(&self) -> Option<Value> {
        let runtime = self.runtime.as_ref().expect("fresh modern realm");
        // Check every actually supplied include before executing any harness.
        // A test or earlier helper cannot repair/shadow a missing intrinsic.
        let features = &self.request.metadata["features"];
        for name in &self.request.harness_names {
            let conditional = feature_prerequisites(name, features);
            for (path, callable) in harness_prerequisites(name).iter().chain(conditional) {
                if !has_harness_intrinsic(runtime, path, *callable) {
                    return Some(json!({"status":"error","phase":"host_setup",
                        "category":"unsupported","missingCapability":path,
                        "harnessInclude":name,"harnessPreflight":"unsupported",
                        "message":format!("Pinned harness {name} requires unavailable intrinsic {path}")}));
                }
            }
        }
        None
    }
    fn capture_harness_error(&mut self) -> Option<CapturedHarnessError> {
        let runtime = self.runtime.as_mut()?;
        let constructor = runtime.inspect_global_property("Test262Error");
        if runtime.inspect_exception(&constructor).value_type != "function" {
            return None;
        }
        let prototype = runtime.inspect_own_data_property(&constructor, "prototype")?;
        if !matches!(prototype, JsValue::Object(_)) {
            return None;
        }
        let retained = runtime.retain(prototype.clone());
        Some(CapturedHarnessError {
            prototype,
            retained,
        })
    }
    fn next_harness(&mut self) {
        self.phase = if self.harness_index < self.request.harness.len() {
            Phase::CompileHarness
        } else {
            Phase::InstallTest
        };
    }
    fn install_pending(&mut self, next: Phase) -> Option<Value> {
        let phase = self.phase();
        let runtime = self.runtime.as_mut().expect("fresh modern realm");
        if let Err(error) =
            runtime.install(self.pending_program.take().expect("compiled modern script"))
        {
            let report = runtime_failure(runtime, &error, phase);
            return Some(self.finish(report));
        }
        self.phase = next;
        None
    }
    /// Loads and links the test module and its imports, then queues its
    /// evaluation. A failure here is a module resolution error.
    fn install_module(&mut self) -> Option<Value> {
        let program = self.pending_program.take().expect("compiled test module");
        let runtime = self.runtime.as_mut().expect("fresh modern realm");
        let prepared = runtime.prepare_module(program, &mut self.host);
        let result = match prepared {
            Ok(module) => runtime
                .evaluate_module(module)
                .map_err(|error| (error, "test_runtime")),
            Err(error) => Err((error, "test_resolution")),
        };
        let Err((error, phase)) = result else {
            self.phase = Phase::RunTest;
            return None;
        };
        let report = if let Some((capability, message)) = self.host.missing.take() {
            json!({"status":"error","phase":phase,"category":"unsupported","message":message,"missingCapability":capability})
        } else if let Some(report) = unsupported_evidence(runtime, phase) {
            report
        } else if let Some(failure) = self.host.compiler.dynamic_failure.take() {
            let mut report = failure.report(phase);
            report["dynamicCompilation"] = json!(true);
            report
        } else {
            runtime_failure(runtime, &error, phase)
        };
        Some(self.finish(report))
    }
    fn includes(&self, name: &str) -> bool {
        self.request.metadata["includes"]
            .as_array()
            .is_some_and(|list| list.iter().any(|entry| entry == name))
    }
    fn run_slice(&mut self, phase: &str) -> Option<Result<(), Value>> {
        let runtime = self.runtime.as_mut().expect("installed modern realm");
        let cluster = runtime.shared_cluster();
        let seen = cluster.as_ref().map_or(0, JsSharedCluster::events);
        let before = runtime.stats().external_active_micros;
        let started = Instant::now();
        let result = runtime.run(&mut self.host);
        // A CPU clock does not see time spent blocked. Count it here, so a
        // case that only waits still meets the embedding's case deadline.
        let mut blocked = std::mem::take(&mut self.host.blocked);
        if runtime.is_parked() {
            blocked = blocked.max(started.elapsed());
        }
        if self.uses_thread_cpu {
            self.active_time += blocked
                + Duration::from_micros(
                    runtime
                        .stats()
                        .external_active_micros
                        .saturating_sub(before),
                );
        }
        if matches!(&result, Ok(_) | Err(JsError::Exception { .. }))
            && let Some(report) = unsupported_evidence(runtime, phase)
        {
            return Some(Err(report));
        }
        if let Some((capability, message)) = self.host.missing.take() {
            return Some(Err(
                json!({"status":"error","phase":phase,"category":"unsupported","message":message,"missingCapability":capability}),
            ));
        }
        if let Some(error) = self.host.compiler.dynamic_failure.take() {
            let mut report = error.report(phase);
            report["dynamicCompilation"] = json!(true);
            return Some(Err(report));
        }
        // An idle test agent still has work coming while a timer is pending,
        // a timed Atomics.waitAsync has not expired, or an agent that could
        // notify a waiting promise is alive. Run the timers that are due, or
        // sleep until the next one, a timeout or a notification.
        if matches!(result, Ok(JsRunResult::Idle)) {
            let now = Instant::now();
            if let Some(due) = self.host.timers.iter().position(|(at, _)| *at <= now) {
                let (_, callback) = self.host.timers.remove(due);
                return match runtime.enqueue_call(callback, JsValue::Undefined, Vec::new()) {
                    Ok(()) => None,
                    Err(error) => Some(Err(runtime_failure(runtime, &error, phase))),
                };
            }
            let timer = self.host.timers.iter().map(|(at, _)| *at).min();
            let waiting = runtime.pending_async_waits() != 0
                && self.host.agents.as_ref().is_some_and(|a| a.any_alive());
            let next = [timer, runtime.next_wait_deadline()]
                .into_iter()
                .flatten()
                .min();
            if next.is_some() || waiting {
                let sleep = next.map_or(IDLE_SLICE, |at| {
                    at.saturating_duration_since(now).min(IDLE_SLICE)
                });
                let started = Instant::now();
                match &cluster {
                    Some(cluster) => {
                        cluster.wait_event(seen, sleep);
                    }
                    None => std::thread::sleep(sleep),
                }
                if self.uses_thread_cpu {
                    self.active_time += started.elapsed();
                }
                return None;
            }
        }
        match result {
            Ok(JsRunResult::Idle) => match runtime
                .take_unhandled_rejections(8usize.saturating_sub(self.unhandled_rejections.len()))
            {
                Err(error) => Some(Err(runtime_failure(runtime, &error, phase))),
                Ok((count, rejections)) => {
                    // Test262 deliberately leaves rejected promises unhandled
                    // in both synchronous and async tests. These diagnostics
                    // are not uncaught exceptions or completion notifications.
                    // Preserve the original harness verdict contract globally.
                    self.unhandled_rejection_count =
                        self.unhandled_rejection_count.saturating_add(count as u64);
                    self.unhandled_rejections
                        .extend(rejections.into_iter().map(|info| {
                            json!({"phase":phase,"valueType":info.value_type,
                            "intrinsicErrorType":info.intrinsic_error_type,
                            "reportedName":info.name,"message":info.message,
                            "textTruncated":info.text_truncated,
                            "prototypeDepthExceeded":info.prototype_depth_exceeded})
                        }));
                    Some(Ok(()))
                }
            },
            Ok(JsRunResult::Yielded) => None,
            Err(error) => {
                let mut report = runtime_failure(runtime, &error, phase);
                if let JsError::Exception { value, .. } = &error
                    && let Some(expected) = &self.harness_error
                    && runtime.exception_matches_prototype(value, &expected.prototype)
                {
                    report["errorType"] = json!("Test262Error");
                    report["errorIdentity"] = json!("captured-harness-prototype");
                }
                Some(Err(report))
            }
        }
    }
    fn finish(&mut self, mut report: Value) -> Value {
        // Every agent is stopped and joined before the verdict. An agent that
        // ended in an error fails a case that otherwise completed: its error
        // is not something the test can observe, so it is never a pass.
        if let Some(mut agents) = self.host.agents.take() {
            let (started, failures) = agents.finish();
            if started != 0 {
                let failed = failures.len();
                if report["status"] == "ok"
                    && let Some((category, message)) = failures.into_iter().next()
                {
                    report = json!({"status":"error","phase":"test_runtime","category":category,
                        "message":format!("Test262 agent failed: {message}")});
                }
                report["agents"] = json!({"policy":"test262-agent-threads-joined-v1",
                    "started":started,"failed":failed});
            }
        }
        report["protocolVersion"] = json!(2);
        report["harnessCapabilityPolicy"] = json!(HARNESS_CAPABILITY_POLICY);
        report["variant"] = json!(self.request.variant);
        report["sourceLineOffset"] = json!(u8::from(self.request.variant == "strict"));
        report["sourceByteOffset"] = json!(if self.request.variant == "strict" {
            STRICT_PREFIX.len()
        } else {
            0
        });
        report["harnessScriptsCompleted"] = json!(self.harness_index);
        report["unhandledRejectionPolicy"] = json!("diagnostic-only-pinned-test262-v1");
        report["unhandledRejectionCount"] = json!(self.unhandled_rejection_count);
        report["unhandledRejections"] = json!(std::mem::take(&mut self.unhandled_rejections));
        if self.request.flags.iter().any(|f| f == "async") {
            report["asyncCompletion"] = json!({
                "policy":"test262-print-closed-queue-quiescence-v1",
                "testStarted":self.host.async_active,
                "successNotifications":self.host.async_successes,
                "failureNotifications":self.host.async_failures,
                "quiescent":self.runtime.as_ref().is_some_and(JsRuntime::is_idle),
            });
        }
        report["limitProfile"] = json!(self.request.limit_profile.name());
        if let Some(runtime) = &self.runtime {
            report["statistics"] = statistics(runtime);
        }
        if self.request.limit_profile == LimitProfile::Conformance {
            // A case that ended before a realm existed, such as an expected
            // parse error, used none of the VM's budget.
            let within = !self.beyond_default_bounds
                && !self.host.compiler.beyond_default_bounds
                && self.runtime.as_ref().is_none_or(within_production_limits);
            report["withinProductionLimits"] = json!(within);
        }
        report["printOutput"] = json!(std::mem::take(&mut self.host.prints));
        report["hostOutputUnits"] = json!(self.host.print_units);
        report["verdict"] = classify_result(&self.request.metadata, &report);
        if let Some(expected) = self.harness_error.take()
            && let Some(runtime) = &mut self.runtime
        {
            runtime.release(expected.retained);
        }
        self.runtime = None;
        self.test_program = None;
        self.pending_program = None;
        self.host = ModernHost::default();
        self.request.test.source.clear();
        self.request.harness.clear();
        self.phase = Phase::Finished;
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input(source: &str, variant: &str) -> Value {
        let flags = match variant {
            "raw" => vec!["raw"],
            "module" => vec!["module"],
            _ => vec![],
        };
        let harness = if variant == "raw" {
            vec![]
        } else {
            vec![
                json!({"url":"test262:harness/assert.js","source":"var order='a';function assert(value){if(!value)throw new Error('assertion');}"}),
                json!({"url":"test262:harness/sta.js","source":"order+='s';"}),
            ]
        };
        json!({"url":"test262:test/case.js","source":source,"variant":variant,"metadata":{"flags":flags},"harness":harness})
    }
    fn start(value: Value) -> ModernTest262Runner {
        ModernTest262Runner::start(value.to_string().as_bytes()).unwrap_or_else(|e| panic!("{e}"))
    }
    fn finish(runner: &mut ModernTest262Runner) -> Value {
        for _ in 0..100_000 {
            if let Some(report) = runner.step() {
                assert!(runner.is_finished());
                assert!(runner.step().is_none());
                return report;
            }
        }
        panic!("modern case exceeded test step count")
    }
    fn case(value: Value) -> Value {
        finish(&mut start(value))
    }
    fn category(result: &Value, expected: &str) {
        assert_eq!(result["verdict"]["category"], expected, "{result}");
    }
    fn with_include(mut request: Value, name: &str, source: &str) -> Value {
        request["metadata"]["includes"] = json!([name]);
        request["harness"]
            .as_array_mut()
            .unwrap()
            .push(json!({"url":format!("test262:harness/{name}"),"source":source}));
        request
    }
    const CONSTRUCTOR_PROBE: &str = "function isConstructor(f){try{Reflect.construct(function(){},[],f);}catch(e){return false;}return true;}";

    #[test]
    fn constructor_helper_executes_real_positive_and_negative_slot_probes() {
        let request = with_include(
            input(
                "if(!isConstructor(function(){})||!isConstructor(Symbol)||isConstructor(()=>{}))throw new Error('constructor slot');",
                "sloppy",
            ),
            "isConstructor.js",
            CONSTRUCTOR_PROBE,
        );
        let report = case(request);
        category(&report, "pass");
        assert_eq!(report["harnessScriptsCompleted"], 3);
        assert_eq!(report["harnessCapabilityPolicy"], HARNESS_CAPABILITY_POLICY);
    }

    #[test]
    fn test_and_earlier_harness_cannot_repair_missing_prerequisite_after_preflight() {
        for (name, missing, repair) in [
            ("temporalHelpers.js", "Temporal", "globalThis.Temporal={};"),
            (
                "testIntl.js",
                "Intl.Collator",
                "globalThis.Intl={Collator:function(){},NumberFormat:function(){},DateTimeFormat:function(){}};",
            ),
        ] {
            let mut request = with_include(
                input(&format!("{repair}print('test ran');"), "sloppy"),
                name,
                "throw new Error('must not run');",
            );
            request["harness"][0]["source"] = json!(format!(
                "var order='a';{repair}print('earlier harness ran');"
            ));
            request["metadata"]["features"] = json!(["Temporal"]);
            let report = case(request);
            category(&report, "unsupported");
            assert_eq!(report["phase"], "host_setup");
            assert_eq!(report["harnessInclude"], name);
            assert_eq!(report["harnessScriptsCompleted"], 0);
            assert_eq!(report["missingCapability"], missing);
            assert_eq!(report["printOutput"], json!([]));
            assert_eq!(report["hostOutputUnits"], 0);
        }
    }

    #[test]
    fn prerequisite_checks_do_not_override_parse_negatives_or_raw_harness_suppression() {
        let mut invalid = with_include(
            input("var = ;", "sloppy"),
            "isConstructor.js",
            CONSTRUCTOR_PROBE,
        );
        invalid["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        let report = case(invalid);
        category(&report, "pass");
        assert_eq!(report["phase"], "test_compile");
        let mut valid = with_include(
            input("var x=1;", "sloppy"),
            "isConstructor.js",
            CONSTRUCTOR_PROBE,
        );
        valid["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        let report = case(valid);
        category(&report, "fail");
        assert_eq!(report["parseOnly"], true);
        let mut raw = input("var x=1;", "raw");
        raw["metadata"]["includes"] = json!(["isConstructor.js"]);
        let report = case(raw);
        category(&report, "pass");
        assert_eq!(report["harnessScriptsCompleted"], 0);
    }

    #[test]
    fn helper_admission_covers_optional_family_branches_without_silent_omission() {
        for (name, source) in [
            (
                "resizableArrayBufferUtils.js",
                "var buffer=new ArrayBuffer(16,{maxByteLength:32});var signed=new BigInt64Array(buffer),unsigned=new BigUint64Array(buffer);signed[0]=-1n;buffer.resize(32);if(signed.length!==4||unsigned.length!==4||unsigned[0]!==18446744073709551615n)throw new Error('BigInt resizable views');order+='x';",
            ),
            (
                "testBigIntTypedArray.js",
                "var signed=new BigInt64Array([1n,-1n]),unsigned=new BigUint64Array(signed);if(signed[0]!==1n||signed[1]!==-1n||unsigned[1]!==18446744073709551615n)throw new Error('BigInt typed families');order+='x';",
            ),
            (
                "typeCoercion.js",
                "if(BigInt({valueOf:function(){return '42';}})!==42n||typeof Symbol.toPrimitive!=='symbol'||!Number.isInteger(42))throw new Error('BigInt coercion');order+='x';",
            ),
        ] {
            let report = case(with_include(
                input("if(order!=='asx')throw new Error('order');", "sloppy"),
                name,
                source,
            ));
            category(&report, "pass");
            assert_eq!(report["harnessScriptsCompleted"], 3);
            assert_eq!(report["harnessCapabilityPolicy"], HARNESS_CAPABILITY_POLICY);

            let report = case(with_include(
                input("", "sloppy"),
                name,
                "throw new Error('must not run');",
            ));
            category(&report, "harness");
            assert_eq!(report["phase"], "harness_runtime");
            assert_eq!(report["harnessScriptsCompleted"], 2);
            assert_eq!(report["errorType"], "Error");
            assert_eq!(report["message"], "must not run");
            assert_eq!(report["sourceURL"], format!("test262:harness/{name}"));
        }
        for (name, missing) in [
            ("temporalHelpers.js", "Temporal"),
            ("testIntl.js", "Intl.Collator"),
        ] {
            let mut request = with_include(
                input("", "sloppy"),
                name,
                "throw new Error('must not run');",
            );
            request["metadata"]["features"] = json!(["Temporal"]);
            let report = case(request);
            category(&report, "unsupported");
            assert_eq!(report["missingCapability"], missing, "{report}");
            assert_eq!(report["harnessScriptsCompleted"], 0);
        }
        assert!(harness_prerequisites("testTypedArray.js").contains(&("Float16Array", true)));
        for name in ["resizableArrayBufferUtils.js", "testBigIntTypedArray.js"] {
            assert!(harness_prerequisites(name).contains(&("BigInt64Array", true)));
            assert!(harness_prerequisites(name).contains(&("BigUint64Array", true)));
        }
        assert!(harness_prerequisites("typeCoercion.js").contains(&("BigInt", true)));
        assert!(
            !harness_prerequisites("wellKnownIntrinsicObjects.js")
                .iter()
                .any(|(path, _)| path.starts_with("Intl") || path.starts_with("Temporal"))
        );
    }

    #[test]
    fn temporal_helper_needs_temporal_only_for_a_test_that_declares_the_feature() {
        // Iterator.from tests include the file for its generic observers.
        let helper = "var TemporalHelpers={propertyBagObserver(){return 7;}};";
        let source = "if(TemporalHelpers.propertyBagObserver()!==7)throw new Error('helper');";
        for features in [json!(null), json!([]), json!(["iterator-helpers"])] {
            let mut request = with_include(input(source, "sloppy"), "temporalHelpers.js", helper);
            if !features.is_null() {
                request["metadata"]["features"] = features;
            }
            let report = case(request);
            category(&report, "pass");
            assert_eq!(report["harnessScriptsCompleted"], 3);
        }
        let mut request = with_include(input(source, "sloppy"), "temporalHelpers.js", helper);
        request["metadata"]["features"] = json!(["iterator-helpers", "Temporal"]);
        let report = case(request);
        category(&report, "unsupported");
        assert_eq!(report["missingCapability"], "Temporal");
        assert_eq!(report["harnessInclude"], "temporalHelpers.js");
        assert_eq!(report["harnessScriptsCompleted"], 0);
        // A test that uses Temporal without declaring it fails by itself.
        let report = case(with_include(
            input("Temporal.Now.instant();", "sloppy"),
            "temporalHelpers.js",
            helper,
        ));
        category(&report, "fail");
        assert_eq!(report["errorType"], "ReferenceError");
    }

    #[test]
    fn available_core_helper_and_dependency_free_helpers_still_execute() {
        for name in [
            "testTypedArray.js",
            "propertyHelper.js",
            "promiseHelper.js",
            "proxyTrapsHelper.js",
            "compareIterator.js",
        ] {
            let report = case(with_include(
                input("if(order!=='asx')throw new Error('order');", "sloppy"),
                name,
                "order+='x';",
            ));
            category(&report, "pass");
            assert_eq!(report["harnessScriptsCompleted"], 3);
        }
    }

    #[test]
    fn helper_prerequisite_inspection_does_not_call_getters_or_accept_nonfunctions() {
        let mut runtime = JsRuntime::new(JsLimits::default());
        let (program, _) = crate::test262::compile_script(
            "fixture:prerequisite-inspection.js",
            "var calls=0;Object.defineProperty(globalThis,'Reflect',{get:function(){calls++;return {construct:function(){}};},configurable:true});",
        );
        runtime
            .install(program.unwrap_or_else(|error| panic!("{}", error.diagnostic)))
            .unwrap();
        while runtime.run(&mut rustscript_vm::js::JsEmptyHost).unwrap() != JsRunResult::Idle {}
        assert!(!has_harness_intrinsic(&runtime, "Reflect.construct", true));
        assert_eq!(runtime.get_global("calls"), JsValue::Number(0.0));
        assert!(has_harness_intrinsic(
            &runtime,
            "Object.defineProperty",
            true
        ));
        assert!(!has_harness_intrinsic(&runtime, "Math.PI", true));
        assert!(has_harness_intrinsic(&runtime, "Math.PI", false));
    }

    #[test]
    fn scripts_run_separately_in_order_and_share_one_realm() {
        let mut request = input(
            "assert(order==='asii');assert(typeof helper==='function');",
            "sloppy",
        );
        request["metadata"]["includes"] = json!(["extra.js", "extra.js"]);
        for _ in 0..2 {
            request["harness"].as_array_mut().unwrap().push(
                json!({"url":"test262:harness/extra.js","source":"order+='i';function helper(){}"}),
            );
        }
        let report = case(request);
        category(&report, "pass");
        assert_eq!(report["harnessScriptsCompleted"], 4);
    }
    #[test]
    fn test_directives_are_not_displaced_by_harness_and_strict_variant_is_explicit() {
        let mut own = input("'use strict';missingGlobal=1;", "sloppy");
        own["metadata"]["negative"] = json!({"phase":"runtime","type":"ReferenceError"});
        category(&case(own), "pass");
        let mut strict = input("missingGlobal=1;", "strict");
        strict["harness"][0]["source"] = json!("var order='a';harnessImplicit=1;");
        strict["metadata"]["negative"] = json!({"phase":"runtime","type":"ReferenceError"});
        let report = case(strict);
        category(&report, "pass");
        assert_eq!(report["line"], 2);
        assert_eq!(report["sourceLineOffset"], 1);
        assert_eq!(report["sourceByteOffset"], STRICT_PREFIX.len());
        category(&case(input("missingGlobal=1;", "sloppy")), "pass");
    }
    #[test]
    fn raw_is_unmodified_and_omits_all_harness_files() {
        let report = case(input(
            "'use strict'\n[0]\n'abc'.x=1;if(typeof assert!=='undefined')throw 1;",
            "raw",
        ));
        category(&report, "pass");
        assert_eq!(report["harnessScriptsCompleted"], 0);
        assert_eq!(report["sourceLineOffset"], 0);
        let mut raw = input("var x=1;", "raw");
        raw["harness"] = json!([{"url":"assert.js","source":""}]);
        assert!(ModernTest262Runner::start(raw.to_string().as_bytes()).is_err());
    }
    #[test]
    fn every_variant_receives_a_fresh_realm() {
        let source = "if(typeof test262Prior!=='undefined')throw 'leak';var test262Prior=1;";
        category(&case(input(source, "sloppy")), "pass");
        category(&case(input(source, "strict")), "pass");
        category(&case(input(source, "sloppy")), "pass");
    }
    #[test]
    fn genuine_parse_negatives_precede_harness_and_never_evaluate() {
        let mut invalid = input("var = ;", "sloppy");
        invalid["harness"][0]["source"] = json!("throw new Error('harness must not run');");
        invalid["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        let report = case(invalid);
        category(&report, "pass");
        assert_eq!(report["phase"], "test_compile");
        assert_eq!(report["harnessScriptsCompleted"], 0);
        let mut valid = input("throw new SyntaxError('too late');", "sloppy");
        valid["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        let report = case(valid);
        category(&report, "fail");
        assert_eq!(report["parseOnly"], true);
    }
    #[test]
    fn negative_phase_and_intrinsic_identity_are_exact() {
        for (source, expected) in [
            ("throw new TypeError('real');", "pass"),
            ("throw {name:'TypeError',constructor:TypeError};", "fail"),
            ("throw 'TypeError';", "fail"),
            ("throw new RangeError('wrong');", "fail"),
            ("var = ;", "fail"),
        ] {
            let mut request = input(source, "sloppy");
            request["metadata"]["negative"] = json!({"phase":"runtime","type":"TypeError"});
            category(&case(request), expected);
        }
    }
    #[test]
    fn harness_failures_cannot_satisfy_test_negatives() {
        let mut request = input("throw new TypeError('test');", "sloppy");
        request["harness"][1]["source"] = json!("throw new TypeError('harness');");
        request["metadata"]["negative"] = json!({"phase":"runtime","type":"TypeError"});
        let report = case(request);
        category(&report, "harness");
        assert_eq!(report["phase"], "harness_runtime");
        assert_eq!(report["sourceURL"], "test262:harness/sta.js");
    }
    #[test]
    fn unsupported_lowering_and_dynamic_compilation_are_not_syntax_passes() {
        let mut request = input("var value = @decorator class {};", "sloppy");
        request["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        category(&case(request), "unsupported");
        let report = case(input(
            "try{eval('var value = @decorator class {};');}catch(e){}",
            "sloppy",
        ));
        category(&report, "unsupported");
        assert_eq!(report["dynamicCompilation"], true);
    }
    /// A module request at a hierarchical URL, with importable resources.
    fn module_input(source: &str, resources: &[(&str, &str)]) -> Value {
        let mut request = input(source, "module");
        request["url"] = json!("test262://corpus/test/case.js");
        request["resources"] = resources
            .iter()
            .map(|(name, source)| json!({"url":format!("test262://corpus/test/{name}"),"source":source}))
            .collect();
        request
    }
    fn negative(mut request: Value, phase: &str, kind: &str) -> Value {
        request["metadata"]["negative"] = json!({"phase":phase,"type":kind});
        case(request)
    }
    #[test]
    fn module_parse_resolution_and_runtime_phases_are_distinct() {
        category(
            &negative(input("export {", "module"), "parse", "SyntaxError"),
            "pass",
        );
        let report = case(input("0;", "module"));
        category(&report, "pass");
        assert_eq!(report["harnessScriptsCompleted"], 2);
        // A sender that delivers no module files cannot run an import, and
        // that is neither a pass nor a failure of the engine.
        for (source, phase) in [
            ("import './dep_FIXTURE.js';", "test_resolution"),
            (
                "await import('./dep_FIXTURE.js').catch(function(){});",
                "test_runtime",
            ),
        ] {
            let mut request = input(source, "module");
            request["url"] = json!("test262://corpus/test/case.js");
            let report = case(request);
            category(&report, "unsupported");
            assert_eq!(report["missingCapability"], "module-resources");
            assert_eq!(report["phase"], phase);
        }
        // A module that links and evaluates never satisfies a negative.
        category(
            &negative(input("0;", "module"), "resolution", "SyntaxError"),
            "fail",
        );
        // A missing export is found while linking, before any module runs.
        let missing = "import {absent} from './dep_FIXTURE.js';globalThis.ran=1;";
        let fixture = [("dep_FIXTURE.js", "export var present=1;")];
        let report = negative(module_input(missing, &fixture), "resolution", "SyntaxError");
        category(&report, "pass");
        assert_eq!(report["phase"], "test_resolution");
        category(
            &negative(module_input(missing, &fixture), "runtime", "SyntaxError"),
            "fail",
        );
        category(
            &negative(module_input(missing, &fixture), "resolution", "TypeError"),
            "fail",
        );
        category(&case(module_input(missing, &fixture)), "fail");
        // An evaluation error is a runtime error, never a resolution error.
        let throws = "throw new TypeError('evaluation');";
        let report = negative(module_input(throws, &[]), "runtime", "TypeError");
        category(&report, "pass");
        assert_eq!(report["phase"], "test_runtime");
        category(
            &negative(module_input(throws, &[]), "resolution", "TypeError"),
            "fail",
        );
        // A syntax error in a dependency surfaces while loading the graph.
        let broken = [("dep_FIXTURE.js", "export {")];
        let imports = "import './dep_FIXTURE.js';";
        category(
            &negative(module_input(imports, &broken), "resolution", "SyntaxError"),
            "pass",
        );
        category(
            &negative(module_input(imports, &broken), "parse", "SyntaxError"),
            "fail",
        );
    }
    #[test]
    fn module_imports_come_only_from_the_request_resources() {
        let live = "import {count,bump} from './dep_FIXTURE.js';\
                    import * as ns from './dep_FIXTURE.js';\
                    assert(count===0);bump();assert(count===1&&ns.count===1);\
                    assert(typeof order==='string');";
        let fixture = [(
            "dep_FIXTURE.js",
            "export var count=0;export function bump(){count++;}",
        )];
        category(&case(module_input(live, &fixture)), "pass");
        // The same test without its fixture cannot load, and that is a
        // TypeError from the host, not the SyntaxError a negative may expect.
        let report = case(module_input(live, &[]));
        category(&report, "fail");
        assert_eq!(report["phase"], "test_resolution");
        category(
            &negative(module_input(live, &[]), "resolution", "SyntaxError"),
            "fail",
        );
        // Bare specifiers and files outside the request never resolve.
        for source in ["import 'bare';", "import '../other/dep_FIXTURE.js';"] {
            category(&case(module_input(source, &fixture)), "fail");
        }
        let json = "import value from './data_FIXTURE.json' with {type:'json'};\
                    assert(value.answer===42);";
        let data = [("data_FIXTURE.json", "{\"answer\":42}")];
        category(&case(module_input(json, &data)), "pass");
        let mut request = module_input("0;", &[]);
        request["resources"] =
            json!((0..=MAX_RESOURCES)
            .map(|index| json!({"url":format!("test262://corpus/test/{index}.js"),"source":""}))
            .collect::<Vec<_>>());
        assert!(ModernTest262Runner::start(request.to_string().as_bytes()).is_err());
    }
    #[test]
    fn module_top_level_await_and_dynamic_import_settle_before_the_verdict() {
        let source = "var ns=await import('./dep_FIXTURE.js');assert(ns.default===7);\
                      await Promise.resolve();throw new RangeError('late');";
        let fixture = [("dep_FIXTURE.js", "export default await Promise.resolve(7);")];
        category(
            &negative(module_input(source, &fixture), "runtime", "RangeError"),
            "pass",
        );
        category(&case(module_input(source, &fixture)), "fail");
    }
    #[test]
    fn raw_module_keeps_module_goal_and_omits_harness() {
        // Both combinations exist in the pinned corpus. Raw affects source and
        // harness handling independently of the module parsing goal.
        let mut request = input("#!/usr/bin/env node\nexport {", "module");
        request["metadata"]["flags"] = json!(["module", "raw"]);
        request["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        request["harness"] = json!([]);
        let report = case(request);
        category(&report, "pass");
        assert_eq!(report["sourceLineOffset"], 0);
        let mut request = input("0;", "module");
        request["metadata"]["flags"] = json!(["raw", "module"]);
        request["metadata"]["negative"] = json!({"phase":"resolution","type":"SyntaxError"});
        request["harness"] = json!([]);
        category(&case(request), "fail");
        let mut request = input("if(typeof assert!=='undefined')throw 1;", "module");
        request["metadata"]["flags"] = json!(["raw", "module"]);
        request["harness"] = json!([]);
        let report = case(request);
        category(&report, "pass");
        assert_eq!(report["harnessScriptsCompleted"], 0);
    }
    #[test]
    fn async_requires_notification_and_can_block_flags_set_the_agent() {
        let mut request = input("0;", "sloppy");
        request["metadata"]["flags"] = json!(["async"]);
        request["harness"]
            .as_array_mut()
            .unwrap()
            .push(json!({"url":"doneprintHandle.js","source":""}));
        let report = case(request);
        category(&report, "fail");
        assert_eq!(report["category"], "async");
        assert_eq!(report["asyncCompletion"]["quiescent"], true);
        let mut request = input("0;", "raw");
        request["metadata"]["flags"] = json!(["raw", "async"]);
        category(&case(request), "fail");
        // [[CanBlock]] comes from the flag and defaults to true.
        let wait = "var result;try{result=Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,0);}\
            catch(e){result=e.constructor===TypeError?'TypeError':'other';}";
        for (flags, expected) in [
            (json!(["CanBlockIsFalse"]), "TypeError"),
            (json!(["CanBlockIsTrue"]), "timed-out"),
            (json!([]), "timed-out"),
        ] {
            let source = format!("{wait}if(result!=='{expected}')throw new Error(result);");
            let mut request = input(&source, "sloppy");
            request["metadata"]["flags"] = flags;
            category(&case(request), "pass");
        }
    }
    const AGENT: &str = "$262.agent.receiveBroadcast(function(buffer,amount){\
        var view=new Int32Array(buffer);Atomics.add(view,1,amount);\
        $262.agent.report('woke:'+Atomics.wait(view,0,0));$262.agent.leaving();});";
    #[test]
    fn agents_share_memory_on_their_own_threads_and_are_joined() {
        let source = format!(
            "var buffer=new SharedArrayBuffer(8),view=new Int32Array(buffer);\
            $262.agent.start({AGENT:?});$262.agent.start({AGENT:?});\
            $262.agent.broadcast(buffer,7);\
            while(Atomics.load(view,1)!==14)$262.agent.sleep(1);\
            var woken=0;while(woken<2){{woken+=Atomics.notify(view,0);$262.agent.sleep(1);}}\
            var reports=[];while(reports.length<2){{var report=$262.agent.getReport();\
              if(report===null)$262.agent.sleep(1);else reports.push(report);}}\
            if(reports.join()!=='woke:ok,woke:ok'||$262.agent.getReport()!==null)throw new Error(reports);\
            if(typeof $262.agent.monotonicNow()!=='number'||typeof setTimeout!=='undefined')throw new Error('host');"
        );
        let report = case(input(&source, "sloppy"));
        category(&report, "pass");
        assert_eq!(report["agents"]["started"], 2);
        assert_eq!(report["agents"]["failed"], 0);
        // The agents' work is charged to the test agent's job.
        assert!(
            report["statistics"]["chargedUnits"].as_u64().unwrap()
                > report["statistics"]["instructions"].as_u64().unwrap()
        );
        // A case that starts no agent reports none.
        assert!(case(input("$262.agent;", "sloppy"))["agents"].is_null());
    }
    #[test]
    fn blocked_time_counts_toward_the_case_deadline() {
        // A case that only waits uses no CPU. Its embedding still sees time
        // pass, and dropping the runner ends the wait.
        let mut runner = start(input(
            "Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0);",
            "sloppy",
        ));
        let started = Instant::now();
        while runner.active_time() < Duration::from_millis(100) {
            assert!(runner.step().is_none());
            assert!(started.elapsed() < Duration::from_secs(30));
        }
        drop(runner);
        let mut runner = start(input("$262.agent.sleep(60);", "sloppy"));
        category(&finish(&mut runner), "pass");
        assert!(runner.active_time() >= Duration::from_millis(60));
        let report = case(input("$262.agent.sleep(60001);", "sloppy"));
        category(&report, "resource");
    }
    #[test]
    fn a_failed_agent_fails_a_case_that_otherwise_completed() {
        let wait = "var report;while((report=$262.agent.getReport())===null)$262.agent.sleep(1);";
        let report = case(input(
            &format!(
                "$262.agent.start(\"$262.agent.report('up');throw new RangeError('agent');\");{wait}"
            ),
            "sloppy",
        ));
        category(&report, "fail");
        assert_eq!(report["category"], "runtime");
        assert_eq!(report["agents"]["failed"], 1);
        assert!(report["message"].as_str().unwrap().contains("agent"));
        // An agent that is still blocked when the test ends is stopped, not failed.
        let report = case(input(
            &format!(
                "$262.agent.start(\"$262.agent.report('up');Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0);\");{wait}"
            ),
            "sloppy",
        ));
        category(&report, "pass");
        assert_eq!(report["agents"]["started"], 1);
        // Only a shared buffer and a Number or BigInt cross to an agent.
        for source in [
            "$262.agent.broadcast(new ArrayBuffer(4));",
            "$262.agent.broadcast(new SharedArrayBuffer(4),{});",
        ] {
            let report = case(input(
                &format!(
                    "var threw=false;try{{{source}}}catch(e){{threw=e instanceof TypeError;}}if(!threw)throw new Error('accepted');"
                ),
                "sloppy",
            ));
            category(&report, "pass");
        }
    }
    #[test]
    fn timers_and_timed_async_waits_keep_an_idle_test_agent_running() {
        let request = with_include(
            async_input(
                "var order=[];setTimeout(function(){order.push('late');\
                    $DONE(order.join()==='early,late'?undefined:order.join());},20);\
                setTimeout(function(){order.push('early');},1);",
            ),
            "atomicsHelper.js",
            "",
        );
        let report = case(request);
        category(&report, "pass");
        // The host timer exists only for cases that include atomicsHelper.js.
        category(
            &case(input(
                "if(typeof setTimeout!=='undefined')throw new Error('timer');",
                "sloppy",
            )),
            "pass",
        );
        let report = case(async_input(
            "Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)),0,0,10).value\
                .then(function(value){$DONE(value==='timed-out'?undefined:value);});",
        ));
        category(&report, "pass");
        // Nothing can settle an unbounded wait once no agent is alive.
        let report = case(async_input(
            "Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)),0,0).value.then($DONE);",
        ));
        category(&report, "fail");
        assert_eq!(report["category"], "async");
    }
    fn async_input(source: &str) -> Value {
        let mut request = input(source, "sloppy");
        request["metadata"]["flags"] = json!(["async"]);
        request["harness"].as_array_mut().unwrap().push(json!({
            "url":"doneprintHandle.js",
            // Minimal control harness. Corpus acceptance separately executes
            // the complete pinned original without substituting this helper.
            "source":"function $DONE(e){print(e ? 'Test262:AsyncTestFailure:'+e : 'Test262:AsyncTestComplete');}"
        }));
        request
    }
    #[test]
    fn async_print_protocol_requires_one_exact_test_phase_notification() {
        for source in ["$DONE();", "queueMicrotask(function(){$DONE();});"] {
            let report = case(async_input(source));
            category(&report, "pass");
            assert_eq!(report["asyncCompletion"]["successNotifications"], 1);
            assert_eq!(report["asyncCompletion"]["quiescent"], true);
        }
        for source in [
            "0;",
            "print('Test262:AsyncTestComplete extra');",
            "print('Test262:AsyncTestComplete\\0');",
            "$DONE();$DONE();",
            "$DONE('bad');",
            "$DONE('bad');$DONE();",
            "$DONE();queueMicrotask(function(){$DONE('late');});",
        ] {
            let report = case(async_input(source));
            category(&report, "fail");
            assert_eq!(report["category"], "async");
        }
        let mut request = async_input("0;");
        request["harness"][2]["source"] = json!("print('Test262:AsyncTestComplete');");
        category(&case(request), "fail");
        let mut request = input("print('Test262:AsyncTestComplete');", "raw");
        request["metadata"]["flags"] = json!(["raw", "async"]);
        category(&case(request), "pass");
    }
    #[test]
    fn async_completion_cannot_hide_late_errors_resources_or_missing_hosts() {
        category(
            &case(async_input("$DONE();throw new Error('late');")),
            "fail",
        );
        category(
            &case(async_input(
                "$DONE();queueMicrotask(function(){throw new Error('late');});",
            )),
            "fail",
        );
        category(&case(async_input("$DONE();while(true){}")), "resource");
        category(
            &case(async_input("$DONE();try{$262.gc();}catch(e){}")),
            "unsupported",
        );
    }
    #[test]
    fn promise_rejections_are_diagnostic_after_microtasks_without_forging_runtime_throws() {
        for source in [
            "Promise.reject(7);$DONE();",
            "$DONE();Promise.resolve().then(function(){throw new TypeError('late');});",
            "(async function(){await 0;throw new Error('late');})();$DONE();",
        ] {
            let report = case(async_input(source));
            category(&report, "pass");
            assert_eq!(report["unhandledRejectionCount"], 1);
            assert_eq!(report["asyncCompletion"]["quiescent"], true);
        }
        let report = case(async_input(
            "var p=Promise.reject(7);Promise.resolve().then(function(){p.catch(function(){$DONE();});});",
        ));
        category(&report, "pass");
        let mut request =
            async_input("Promise.reject(new TypeError('rejected, not thrown'));$DONE();");
        request["metadata"]["negative"] = json!({"phase":"runtime","type":"TypeError"});
        let report = case(request);
        category(&report, "fail");
        assert_eq!(
            report["unhandledRejections"][0]["intrinsicErrorType"],
            "TypeError"
        );
        let report = case(input("Promise.reject(7);", "sloppy"));
        category(&report, "pass");
        for source in ["Promise.reject(7);", "new Promise(function(){});"] {
            category(&case(async_input(source)), "fail");
        }
    }
    #[test]
    fn async_positive_classifier_requires_complete_typed_evidence() {
        let metadata = json!({"flags":["async"]});
        let result = json!({"status":"ok","phase":"complete"});
        assert_eq!(classify_result(&metadata, &result)["category"], "protocol");
        let good = json!({"policy":"test262-print-closed-queue-quiescence-v1",
            "testStarted":true,"quiescent":true,"successNotifications":1,"failureNotifications":0});
        let mut result = result;
        result["asyncCompletion"] = good.clone();
        assert_eq!(classify_result(&metadata, &result)["category"], "pass");
        for (key, bad) in [
            ("policy", json!("unknown")),
            ("testStarted", json!(false)),
            ("quiescent", json!(false)),
            ("successNotifications", json!(0)),
            ("successNotifications", json!("1")),
            ("failureNotifications", json!("0")),
        ] {
            result["asyncCompletion"] = good.clone();
            result["asyncCompletion"][key] = bad;
            assert_eq!(
                classify_result(&metadata, &result)["category"],
                "protocol",
                "{result}"
            );
        }
    }
    #[test]
    fn async_failure_print_never_satisfies_negative_metadata() {
        let mut request = async_input("$DONE('TypeError');throw new TypeError('actual');");
        request["metadata"]["negative"] = json!({"phase":"runtime","type":"TypeError"});
        let report = case(request);
        category(&report, "fail");
        assert_eq!(report["errorType"], "TypeError");
        assert_eq!(report["asyncCompletion"]["failureNotifications"], 1);
    }
    #[test]
    fn missing_hosts_are_explicit_even_when_caught_or_computed_dynamically() {
        for source in [
            "try{$262.gc();}catch(e){}",
            "try{globalThis['$'+'262']['g'+'c'];}catch(e){}",
            "try{eval('$262.AbstractModuleSource');}catch(e){}",
            "try{$262.createRealm().gc;}catch(e){}",
            "try{$262.AbstractModuleSource;}catch(e){}",
        ] {
            let report = case(input(source, "sloppy"));
            category(&report, "unsupported");
            assert_eq!(report["missingCapability"], "$262");
        }
        let mut request = input("0;", "sloppy");
        request["metadata"]["hostRequirements"] = json!(["gc"]);
        category(&case(request), "unsupported");
        // Mere text mentioning the API is not scanned or rejected.
        category(&case(input("var text='$262.gc()';", "sloppy")), "pass");
    }

    #[test]
    fn host_global_is_real_and_hidden_detach_capability_is_not_leaked() {
        let source = r#"
            if ($262.global !== globalThis || $262.global.$262 !== $262)
                throw new Error('wrong host realm');
            if (Object.getPrototypeOf($262) !== Object.prototype)
                throw new Error('host is not ordinary');
            if (typeof $262.detachArrayBuffer !== 'function')
                throw new Error('missing detach');
            if ('__mantle262Detach' in globalThis || '__mantle262MissingHost' in globalThis || '__mantle262Print' in globalThis || '__mantle262IsHTMLDDA' in globalThis
                || '__mantle262EvalScript' in globalThis || '__mantle262CreateRealm' in globalThis || '__mantle262RealmSource' in globalThis)
                throw new Error('private host hooks leaked');
            var d = Object.getOwnPropertyDescriptor(globalThis, '$262');
            if (!d.writable || !d.configurable || d.enumerable)
                throw new Error('wrong host descriptor');
            var f = Object.getOwnPropertyDescriptor($262, 'detachArrayBuffer');
            if (!f.writable || !f.configurable || f.enumerable || f.value.length !== 1)
                throw new Error('wrong detach descriptor');
        "#;
        for variant in ["sloppy", "strict", "raw"] {
            category(&case(input(source, variant)), "pass");
        }
    }

    #[test]
    fn detach_helper_operates_on_real_storage_and_invalidates_existing_views() {
        let source = r#"
            var buffer = new ArrayBuffer(8, {maxByteLength:16});
            var view = new DataView(buffer);
            view.setUint32(0, 42);
            $DETACHBUFFER(buffer);
            if (!buffer.detached || buffer.byteLength !== 0 || buffer.maxByteLength !== 0 || !buffer.resizable)
                throw new Error('detach did not change storage');
            if (view.buffer !== buffer || !ArrayBuffer.isView(view))
                throw new Error('detachment changed view identity');
            var failures = 0;
            try { view.getUint32(0); } catch (e) { if (e instanceof TypeError) failures++; }
            try { view.byteLength; } catch (e) { if (e instanceof TypeError) failures++; }
            try { view.byteOffset; } catch (e) { if (e instanceof TypeError) failures++; }
            if (failures !== 3) throw new Error('detached view remained usable');
            if ($262.detachArrayBuffer(buffer) !== undefined) throw new Error('repeat detach');
        "#;
        let helper = "function $DETACHBUFFER(buffer) { if (!$262 || typeof $262.detachArrayBuffer !== 'function') { throw new Test262Error('No method available to detach an ArrayBuffer'); } $262.detachArrayBuffer(buffer); }";
        for variant in ["sloppy", "strict"] {
            let report = case(with_include(
                input(source, variant),
                "detachArrayBuffer.js",
                helper,
            ));
            category(&report, "pass");
            assert_eq!(report["harnessScriptsCompleted"], 3);
        }
    }

    #[test]
    fn detaching_observes_internal_brand_and_key_without_coercion() {
        let report = case(input(
            r#"
            var buffer = new ArrayBuffer(4), view = new DataView(buffer), failures = 0;
            var key = {valueOf:function(){throw 'coerced';}, toString:function(){throw 'coerced';}};
            view.setUint8(0, 99);
            try {$262.detachArrayBuffer(buffer, key);} catch(e) {if(e instanceof TypeError) failures++;}
            if (buffer.detached || view.getUint8(0) !== 99) throw new Error('wrong key detached');
            try {$262.detachArrayBuffer(view);} catch(e) {if(e instanceof TypeError) failures++;}
            try {$262.detachArrayBuffer(Object.create(ArrayBuffer.prototype));} catch(e) {if(e instanceof TypeError) failures++;}
            try {$262.detachArrayBuffer();} catch(e) {if(e instanceof TypeError) failures++;}
            if (failures !== 4) throw new Error('wrong brand/key exceptions');
            Object.freeze(buffer);
            if ($262.detachArrayBuffer.call(null, buffer, undefined) !== undefined || !buffer.detached)
                throw new Error('detach depended on receiver/public writable state');
        "#,
            "sloppy",
        ));
        category(&report, "pass");
    }

    #[test]
    fn native_detachment_during_conversion_rechecks_view_bounds() {
        let report = case(input(
            r#"
            var buffer = new ArrayBuffer(4), view = new DataView(buffer), failed = false;
            try {view.setUint32(0, {valueOf:function(){
                for(var i=0;i<2000;i++){}
                $262.detachArrayBuffer(buffer);
                return 42;
            }});} catch(e) {failed = e instanceof TypeError;}
            if (!failed || !buffer.detached) throw new Error('stale view write');
        "#,
            "sloppy",
        ));
        category(&report, "pass");
    }

    #[test]
    fn supplied_detach_capability_allows_harness_errors_to_remain_errors() {
        let report = case(with_include(
            input("", "sloppy"),
            "detachArrayBuffer.js",
            "throw new TypeError('actual harness error');",
        ));
        category(&report, "harness");
        assert_eq!(report["phase"], "harness_runtime");
    }

    #[test]
    fn supported_explicit_host_requirements_do_not_enable_missing_hosts() {
        let mut request = input(
            "if($262.global!==globalThis)throw new Error('global');$262.detachArrayBuffer(new ArrayBuffer(0));",
            "sloppy",
        );
        request["metadata"]["hostRequirements"] = json!(["$262.global", "detachArrayBuffer"]);
        category(&case(request.clone()), "pass");
        request["metadata"]["hostRequirements"] =
            json!(["$262.detachArrayBuffer", "createRealm", "gc"]);
        let report = case(request);
        category(&report, "unsupported");
        assert_eq!(report["missingCapability"], "host");
        assert!(report["message"].as_str().unwrap().ends_with(": gc"));
    }
    #[test]
    fn print_coercion_is_yieldable_bounded_and_preserves_utf16() {
        let report = case(input(
            "print({toString:function(){for(var i=0;i<3000;i++){}return String.fromCharCode(55296);}});print();",
            "sloppy",
        ));
        category(&report, "pass");
        assert_eq!(
            report["printOutput"],
            json!([[55296], [117, 110, 100, 101, 102, 105, 110, 101, 100]])
        );
        let report = case(input("try{print('x'.repeat(65537));}catch(e){}", "sloppy"));
        category(&report, "resource");
    }
    fn harness_negative(source: &str) -> Value {
        let mut request = input(source, "sloppy");
        request["metadata"]["negative"] = json!({"phase":"runtime","type":"Test262Error"});
        request["harness"][1]["source"] =
            json!("order+='s';function Test262Error(message){this.message=message;}");
        request
    }
    #[test]
    fn real_harness_error_identity_is_distinct_from_forged_names() {
        let report = case(harness_negative("throw new Test262Error('actual');"));
        category(&report, "pass");
        assert_eq!(report["errorIdentity"], "captured-harness-prototype");
        for source in [
            "throw {name:'Test262Error'};",
            "var e=new Error('fake');e.name='Test262Error';throw e;",
            "throw {constructor:Test262Error};",
        ] {
            category(&case(harness_negative(source)), "fail");
        }
        let metadata = json!({"negative":{"phase":"runtime","type":"Test262Error"}});
        let forged = json!({"status":"error","phase":"test_runtime","category":"runtime","errorType":"Test262Error","reportedName":"Test262Error"});
        assert_eq!(classify_result(&metadata, &forged)["category"], "fail");
    }
    #[test]
    fn captured_harness_identity_survives_guest_global_and_prototype_changes() {
        category(
            &case(harness_negative(
                "var Original=Test262Error;Test262Error=function Fake(){};throw new Original();",
            )),
            "pass",
        );
        category(
            &case(harness_negative(
                "Test262Error=function Fake(){};throw new Test262Error();",
            )),
            "fail",
        );
        category(
            &case(harness_negative(
                "Test262Error.prototype={};throw new Test262Error();",
            )),
            "fail",
        );
        let mut request = harness_negative("throw new Test262Error();");
        request["metadata"]["includes"] = json!(["replace.js"]);
        request["harness"]
            .as_array_mut()
            .unwrap()
            .push(json!({"url":"replace.js","source":"Test262Error=function Replacement(){};"}));
        category(&case(request), "fail");
    }
    #[test]
    fn nearer_native_or_harness_prototype_identity_wins() {
        category(
            &case(harness_negative(
                "Object.setPrototypeOf(TypeError.prototype,Test262Error.prototype);throw new TypeError();",
            )),
            "fail",
        );
        // Conversely, a native Error farther up the chain must not replace the
        // actual captured harness identity nearest the thrown instance.
        category(
            &case(harness_negative(
                "Object.setPrototypeOf(Test262Error.prototype,TypeError.prototype);throw new Test262Error();",
            )),
            "pass",
        );
    }
    #[test]
    fn unavailable_harness_identity_is_unsupported_without_running_guest_getters() {
        let mut request = harness_negative("throw new Test262Error();");
        request["harness"][1]["source"] = json!(
            "Object.defineProperty(globalThis,'Test262Error',{get:function(){throw new Error('must not run');}});"
        );
        let report = case(request);
        category(&report, "unsupported");
        assert_eq!(report["missingCapability"], "harness-negative-identity");
    }
    #[test]
    fn captured_harness_prototype_is_a_retained_gc_root() {
        let mut runner = start(harness_negative(
            "Test262Error.prototype={};Test262Error=null;for(var i=0;i<4000;i++){var discarded={n:i};}",
        ));
        while !matches!(runner.phase, Phase::RunTest) {
            assert!(runner.step().is_none());
        }
        let before = runner.runtime.as_ref().unwrap().stats().collections;
        let prototype = runner.harness_error.as_ref().unwrap().prototype.clone();
        let mut observed = false;
        loop {
            if let Some(report) = runner.step() {
                category(&report, "fail");
                break;
            }
            let runtime = runner.runtime.as_ref().unwrap();
            if runtime.stats().collections > before {
                observed = true;
                assert!(
                    runtime
                        .inspect_own_data_property(&prototype, "constructor")
                        .is_some(),
                    "trusted prototype was collected"
                );
            }
        }
        assert!(
            observed,
            "pressure must trigger collection while runner remains alive"
        );
    }
    #[test]
    fn admission_and_harness_order_are_bounded_before_execution() {
        let mut request = input("0;", "sloppy");
        request["harness"].as_array_mut().unwrap().swap(0, 1);
        assert!(ModernTest262Runner::start(request.to_string().as_bytes()).is_err());
        let mut request = input("0;", "sloppy");
        request["variant"] = json!("raw");
        assert!(ModernTest262Runner::start(request.to_string().as_bytes()).is_err());
        let mut request = input("0;", "sloppy");
        request["source"] = json!("x".repeat(MAX_SOURCE_BYTES + 1));
        assert!(ModernTest262Runner::start(request.to_string().as_bytes()).is_err());
        assert!(ModernTest262Runner::start(&vec![b' '; MAX_INPUT_BYTES + 1]).is_err());
        let runner = start(input("var = ;", "sloppy"));
        assert_eq!(runner.active_time(), Duration::ZERO);
        assert!(runner.runtime.is_none());
    }
    #[test]
    fn each_step_preserves_production_limits_and_one_vm_slice() {
        let mut runner = start(input("for(var i=0;i<3000;i++){}", "sloppy"));
        while !matches!(runner.phase, Phase::RunTest) {
            assert!(runner.step().is_none())
        }
        let runtime = runner.runtime.as_ref().unwrap();
        let limits = runtime.limits();
        let expected = JsLimits::default();
        assert_eq!(limits.fuel, expected.fuel);
        assert_eq!(limits.heap_bytes, expected.heap_bytes);
        assert_eq!(limits.active_time, expected.active_time);
        let before = runtime.stats().instructions;
        assert!(runner.step().is_none());
        let used = runner.runtime.as_ref().unwrap().stats().instructions - before;
        assert!(used > 0 && used <= 1024);
        let report = finish(&mut runner);
        category(&report, "pass");
        assert_eq!(report["limitProfile"], "production");
        assert!(report["withinProductionLimits"].is_null());
        assert!(runner.active_time() > Duration::ZERO);
    }

    #[test]
    fn a_request_chooses_the_limit_profile_and_every_report_names_it() {
        let mut request = input("var x=1;", "sloppy");
        request["limitProfile"] = json!("conformance");
        let mut runner = start(request);
        while !matches!(runner.phase, Phase::RunTest) {
            assert!(runner.step().is_none())
        }
        let limits = runner.runtime.as_ref().unwrap().limits().clone();
        let expected = JsLimits::conformance();
        assert_eq!(limits.fuel, expected.fuel);
        assert_eq!(limits.active_time, expected.active_time);
        assert_eq!(limits.heap_bytes, expected.heap_bytes);
        assert_eq!(limits.programs, expected.programs);
        assert!(expected.fuel > JsLimits::default().fuel);
        let report = finish(&mut runner);
        category(&report, "pass");
        assert_eq!(report["limitProfile"], "conformance");
        assert_eq!(report["withinProductionLimits"], true);

        // 12 million code units need more fuel and heap than a page has.
        let large = "var s='ab'.repeat(6000000);if(s.length!==12000000)throw new Error('length');";
        let mut production = input(large, "sloppy");
        production["limitProfile"] = json!("production");
        let report = case(production);
        category(&report, "resource");
        assert_eq!(report["limitProfile"], "production");
        let mut conformance = input(large, "sloppy");
        conformance["limitProfile"] = json!("conformance");
        let report = case(conformance);
        category(&report, "pass");
        assert_eq!(report["withinProductionLimits"], false);
        assert!(report["statistics"]["peakHeapBytes"].as_u64().unwrap() > 16 * 1024 * 1024);

        // A case that never starts a realm is within every profile.
        let mut negative = input("var = ;", "sloppy");
        negative["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        negative["limitProfile"] = json!("conformance");
        let report = case(negative);
        category(&report, "pass");
        assert!(report["statistics"].is_null());
        assert_eq!(report["withinProductionLimits"], true);

        // The profile is the sender's choice of one of two names.
        for unknown in [json!("page"), json!(""), json!(1), json!(null)] {
            let mut request = input("var x=1;", "sloppy");
            request["limitProfile"] = unknown;
            let report = ModernTest262Runner::start(request.to_string().as_bytes())
                .err()
                .unwrap();
            assert_eq!(report["category"], "protocol", "{report}");
        }
    }

    #[test]
    fn the_conformance_profile_widens_structural_bounds_and_says_which_cases_needed_them() {
        let both = |source: &str| {
            ["production", "conformance"].map(|profile| {
                let mut request = input(source, "sloppy");
                request["limitProfile"] = json!(profile);
                case(request)
            })
        };
        let functions = format!("{}{}", "(function(){".repeat(32), "})()".repeat(32));
        let needs_wider_bounds = [
            // 200 capture groups, each inside the one before.
            "var p='';for(var i=0;i<200;i++)p+='(';p+='a';for(i=0;i<200;i++)p+=')';\
             if(new RegExp(p).exec('a').length!==201)throw new Error('groups');"
                .to_owned(),
            // Two live matcher states for each of 3,000 repetitions.
            "if(!/^(?:ab|c)+$/.test('ab'.repeat(3000)))throw new Error('states');".to_owned(),
            // 32 nested function expressions: the test's own source, source
            // given to `eval`, and a `Function` body.
            functions.clone(),
            format!("eval('{functions}');"),
            format!("Function('{functions}')();"),
        ];
        for source in &needs_wider_bounds {
            let [production, conformance] = both(source);
            category(&production, "resource");
            category(&conformance, "pass");
            assert_eq!(conformance["withinProductionLimits"], false, "{source}");
        }
        // Everything a page can already do is compiled and run as a page
        // does, and is reported as within its limits.
        let [production, conformance] = both(
            "var m=/(a)(b)?/.exec('xab');eval('(function(){})()');Function('return 1')();\
             if(m.length!==3)throw new Error('ordinary');",
        );
        category(&production, "pass");
        category(&conformance, "pass");
        assert_eq!(conformance["withinProductionLimits"], true);
        // A RegExp literal is checked against the default bounds when its
        // source is compiled, in either profile.
        let literal = format!("/{}/.test('a');", "(a)".repeat(33));
        for report in both(&literal) {
            category(&report, "resource");
        }
    }
}
