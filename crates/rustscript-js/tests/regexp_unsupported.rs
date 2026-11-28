use rustscript_js::test262::Test262Runner;
use rustscript_js::test262_modern::ModernTest262Runner;
use rustscript_js::{DiagnosticKind, SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsInstruction, JsLimits, JsRunResult, JsRuntime, JsValue, verify_js,
};
use serde_json::{Value, json};

fn runtime(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:regexp-admission.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.install(program).unwrap();
    runtime
}
fn finish(runtime: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        match runtime.run(&mut JsEmptyHost)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
fn modern(source: &str, negative: Option<Value>) -> Value {
    let mut input = json!({"url":"test262:regexp-admission.js","source":source,
        "variant":"raw","harness":[],"metadata":{"flags":["raw"]}});
    if let Some(negative) = negative {
        input["metadata"]["negative"] = negative;
    }
    let mut runner = ModernTest262Runner::start(input.to_string().as_bytes()).unwrap();
    for _ in 0..10_000 {
        if let Some(report) = runner.step() {
            return report;
        }
    }
    panic!("modern regex test did not finish");
}

/// A matching protocol the engine still does not implement: a guest-defined
/// `Symbol.replace` hook. It stands in for every remaining unsupported regexp
/// capability in the evidence tests below.
const PROBE: &str =
    "var hook={};hook[Symbol.replace]=function(){return 'wrong';};'t'.replace(hook,'x');";

#[test]
fn every_flag_and_modern_syntax_form_constructs_without_unsupported_evidence() {
    for (pattern, flags) in [
        ("a", "d"),
        ("a", "u"),
        ("a", "v"),
        ("(?<name>a)", ""),
        ("(?<=a)b", ""),
        ("(?<!a)b", ""),
        ("(?i:a)", ""),
        (r"[\1]", ""),
        (r"\1", ""),
        (r"\8", ""),
        (r"\01", ""),
        (r"\xq", ""),
        (r"\u{61}", ""),
        (r"\c0", ""),
        (r"[a-\d]", ""),
    ] {
        let source = format!(
            "var built=false,continued=false;try{{new RegExp({},{});built=true;}}catch(e){{}}continued=true;",
            serde_json::to_string(pattern).unwrap(),
            serde_json::to_string(flags).unwrap()
        );
        let mut vm = runtime(&source);
        finish(&mut vm).unwrap();
        assert_eq!(
            vm.get_global("built"),
            JsValue::Boolean(true),
            "{pattern}/{flags}"
        );
        assert_eq!(vm.get_global("continued"), JsValue::Boolean(true));
        assert_eq!(vm.unsupported_operations(), 0, "{pattern}/{flags}");
        assert!(vm.first_unsupported_reason().is_none());
    }
}

#[test]
fn unimplemented_protocol_probes_catch_distinct_errors_and_continue() {
    let source = format!(
        "var caught=false,finalized=false,continued=false;try{{{PROBE}}}catch(e){{caught=e.name==='UnsupportedError' && e instanceof Error; e.name='SyntaxError';}}finally{{finalized=true;}}continued=true;"
    );
    let mut vm = runtime(&source);
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("continued"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 1);
    assert!(vm.first_unsupported_reason().is_some());
}

#[test]
fn genuine_flag_and_pattern_errors_remain_catchable_syntax_errors() {
    for (pattern, flags) in [
        ("a", "gg"),
        ("a", "q"),
        ("a", "uv"),
        ("a", "uu"),
        ("a", "duq"),
        ("[", ""),
        ("(", ""),
        ("a)", ""),
        ("*", ""),
        ("[z-a]", ""),
        ("a{2,1}", ""),
        ("(?x:a)", ""),
        ("(?>a)", ""),
    ] {
        let source = format!(
            "var result=false;try{{new RegExp({},{});}}catch(e){{result=e instanceof SyntaxError;}}",
            serde_json::to_string(pattern).unwrap(),
            serde_json::to_string(flags).unwrap()
        );
        let mut vm = runtime(&source);
        finish(&mut vm).unwrap();
        assert_eq!(
            vm.get_global("result"),
            JsValue::Boolean(true),
            "{pattern}/{flags}"
        );
        assert_eq!(vm.unsupported_operations(), 0);
    }
}

#[test]
fn supported_forward_backreferences_and_null_escapes_still_execute() {
    let mut vm = runtime(
        r"var result=/\1(a)/.test('a') && /(a)\1/.test('aa') && /\0/.test(String.fromCharCode(0));",
    );
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn recompile_failure_preserves_matcher_and_sticky_evidence_survives_jobs() {
    let source = format!(
        "var r=/old/g;r.lastIndex=4;try{{r.compile('[','u');}}catch(e){{}}try{{{PROBE}}}catch(e){{}}var result=r.source==='old' && r.global && !r.unicode && r.lastIndex===4;"
    );
    let mut vm = runtime(&source);
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 1);
    let first = vm.first_unsupported_reason().unwrap().to_owned();
    vm.install(
        compile(
            "fixture:next.js",
            &format!("try{{{PROBE}}}catch(e){{}}"),
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    finish(&mut vm).unwrap();
    assert_eq!(vm.unsupported_operations(), 2);
    assert_eq!(vm.first_unsupported_reason(), Some(first.as_str()));
    assert_eq!(
        JsRuntime::new(JsLimits::default()).unsupported_operations(),
        0
    );
}

#[test]
fn literal_and_bytecode_admission_separate_syntax_from_resource_bounds() {
    for source in [
        "var r=/a/u;",
        "var r=/a/d;",
        "var r=/a/v;",
        "var r=/(?<name>a)/;",
        r"var r=/[\1]/;",
    ] {
        compile("fixture:literal.js", source, SourceTrust::TrustedFixture)
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
    // A grammar violation is a genuine early SyntaxError.
    let invalid = compile(
        "fixture:literal.js",
        r"var r=/\p{NoSuchProperty}/u;",
        SourceTrust::TrustedFixture,
    )
    .unwrap_err();
    assert_eq!(invalid.kind, DiagnosticKind::Syntax, "{invalid:?}");
    // Exceeding an engine bound is not: it must never read as a syntax error.
    let bounded = format!("var r=/{}/;", "(a)".repeat(33));
    let bounded = compile("fixture:literal.js", &bounded, SourceTrust::TrustedFixture).unwrap_err();
    assert_ne!(bounded.kind, DiagnosticKind::Syntax, "{bounded:?}");

    let program = compile(
        "fixture:bytecode.js",
        "var r=/a/;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let with_flags = |flags: &[u8]| {
        let mut program = program.clone();
        for function in &mut program.functions {
            for instruction in &mut function.code {
                if let JsInstruction::RegExp { flags: slot, .. } = instruction {
                    *slot = flags.iter().copied().map(u16::from).collect();
                }
            }
        }
        verify_js(&program)
    };
    assert!(with_flags(b"u").is_ok());
    assert!(with_flags(b"uv").is_err());
    assert!(with_flags(b"q").is_err());
}

#[test]
fn modern_negative_and_optional_probes_cannot_pass_on_missing_regex_features() {
    for source in [
        PROBE.to_owned(),
        format!("try{{{PROBE}}}catch(e){{}}"),
        format!("try{{{PROBE}}}catch(e){{throw new SyntaxError('masked');}}"),
    ] {
        for negative in [None, Some(json!({"phase":"runtime","type":"SyntaxError"}))] {
            let report = modern(&source, negative);
            assert_eq!(report["verdict"]["category"], "unsupported", "{report}");
            assert_eq!(report["unsupportedOperations"], 1);
        }
    }
    let invalid = modern(
        "new RegExp('[');",
        Some(json!({"phase":"runtime","type":"SyntaxError"})),
    );
    assert_eq!(invalid["verdict"]["category"], "pass", "{invalid}");
    let supported = modern(
        "if(!new RegExp('a','u').unicode)throw new Error('flag');",
        None,
    );
    assert_eq!(supported["verdict"]["category"], "pass", "{supported}");
    assert_eq!(supported["unsupportedOperations"].as_u64().unwrap_or(0), 0);

    // A valid literal cannot satisfy a negative parse test, a grammar error
    // does, and a literal rejected only by an engine bound does not.
    let parse = || Some(json!({"phase":"parse","type":"SyntaxError"}));
    let valid = modern("/a/u;", parse());
    assert_eq!(valid["verdict"]["category"], "fail", "{valid}");
    let early = modern("/(?<a>.)(?<a>.)/;", parse());
    assert_eq!(early["verdict"]["category"], "pass", "{early}");
    let bounded = modern(&format!("/{}/;", "(a)".repeat(33)), parse());
    assert_ne!(bounded["verdict"]["category"], "pass", "{bounded}");
}

#[test]
fn real_resource_failure_is_primary_with_secondary_unsupported_evidence() {
    let report = modern(
        &format!("try{{{PROBE}}}catch(e){{}}new RegExp('x'.repeat(4097));"),
        None,
    );
    assert_eq!(report["verdict"]["category"], "resource", "{report}");
    assert_eq!(report["unsupportedOperations"], 1);
    assert!(report["firstUnsupportedReason"].as_str().is_some());
}

#[test]
fn legacy_runner_also_rejects_caught_unsupported_probe_as_conformance_success() {
    let input = json!({"url":"test262:legacy-regexp.js","source":format!("try{{{PROBE}}}catch(e){{}}"),
        "harnessSource":"", "strict":false,"testStartLine":1});
    let mut runner = Test262Runner::start(input.to_string().as_bytes()).unwrap();
    for _ in 0..10_000 {
        if let Some(report) = runner.step() {
            assert_eq!(report["category"], "unsupported", "{report}");
            assert_eq!(report["unsupportedOperations"], 1);
            return;
        }
    }
    panic!("legacy regex test did not finish");
}
