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

#[test]
fn optional_constructor_probes_catch_distinct_errors_and_continue() {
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
            "var caught=false,finalized=false,continued=false;try{{new RegExp({},{});}}catch(e){{caught=e.name==='UnsupportedError' && e instanceof Error; e.name='SyntaxError';}}finally{{finalized=true;}}continued=true;",
            serde_json::to_string(pattern).unwrap(),
            serde_json::to_string(flags).unwrap()
        );
        let mut vm = runtime(&source);
        finish(&mut vm).unwrap();
        assert_eq!(
            vm.get_global("caught"),
            JsValue::Boolean(true),
            "{pattern}/{flags}"
        );
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("continued"), JsValue::Boolean(true));
        assert_eq!(vm.unsupported_operations(), 1);
        assert!(vm.first_unsupported_reason().is_some());
    }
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
    let mut vm = runtime(
        "var r=/old/g;r.lastIndex=4;try{r.compile('new','u');}catch(e){}var result=r.source==='old' && r.global && r.lastIndex===4;",
    );
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    let first = vm.first_unsupported_reason().unwrap().to_owned();
    vm.install(
        compile(
            "fixture:next.js",
            "try{new RegExp('x','d');}catch(e){}",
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
fn literal_and_bytecode_admission_preserve_unsupported_classification() {
    for source in [
        "var r=/a/u;",
        "var r=/a/d;",
        "var r=/a/v;",
        "var r=/(?<name>a)/;",
        r"var r=/[\1]/;",
    ] {
        let error = compile("fixture:literal.js", source, SourceTrust::TrustedFixture).unwrap_err();
        assert_eq!(
            error.kind,
            DiagnosticKind::Unsupported,
            "{source}: {error:?}"
        );
    }
    let mut program = compile(
        "fixture:bytecode.js",
        "var r=/a/;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    for function in &mut program.functions {
        for instruction in &mut function.code {
            if let JsInstruction::RegExp { flags, .. } = instruction {
                *flags = vec![u16::from(b'u')];
            }
        }
    }
    assert!(matches!(verify_js(&program), Err(JsError::Unsupported(_))));
}

#[test]
fn modern_negative_and_optional_probes_cannot_pass_on_missing_regex_features() {
    for source in [
        "new RegExp('a','u');",
        "try{new RegExp('a','u');}catch(e){}",
        "try{new RegExp('a','d');}catch(e){throw new SyntaxError('masked');}",
    ] {
        for negative in [None, Some(json!({"phase":"runtime","type":"SyntaxError"}))] {
            let report = modern(source, negative);
            assert_eq!(report["verdict"]["category"], "unsupported", "{report}");
            assert_eq!(report["unsupportedOperations"], 1);
        }
    }
    let invalid = modern(
        "new RegExp('[');",
        Some(json!({"phase":"runtime","type":"SyntaxError"})),
    );
    assert_eq!(invalid["verdict"]["category"], "pass", "{invalid}");
    let literal = modern("/a/u;", Some(json!({"phase":"parse","type":"SyntaxError"})));
    assert_eq!(literal["verdict"]["category"], "unsupported", "{literal}");
}

#[test]
fn real_resource_failure_is_primary_with_secondary_unsupported_evidence() {
    let report = modern(
        "try{new RegExp('a','u');}catch(e){}new RegExp('x'.repeat(4097));",
        None,
    );
    assert_eq!(report["verdict"]["category"], "resource", "{report}");
    assert_eq!(report["unsupportedOperations"], 1);
    assert!(report["firstUnsupportedReason"].as_str().is_some());
}

#[test]
fn legacy_runner_also_rejects_caught_unsupported_probe_as_conformance_success() {
    let input = json!({"url":"test262:legacy-regexp.js","source":"try{new RegExp('a','u');}catch(e){}",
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
