//! The conformance profile's structural bounds: a deeper parser and tree for
//! `CompileLimits::conformance()`, and more capture groups, terms, nesting and
//! matcher states for a RegExp built under `JsLimits::conformance()`. The
//! defaults, which every page uses, do not move.
use rustscript_js::{CompileLimits, DiagnosticKind, SourceTrust, compile, compile_with_limits};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsLimits, JsRegExpLimits, JsRunResult, JsRuntime, JsValue,
};

const URL: &str = "fixture:conformance-structure.js";

fn nested(open: &str, core: &str, close: &str, depth: usize) -> String {
    format!("{}{core}{}", open.repeat(depth), close.repeat(depth))
}
fn kind(source: &str, limits: CompileLimits) -> Option<DiagnosticKind> {
    compile_with_limits(URL, source, SourceTrust::UntrustedDocument, limits)
        .err()
        .map(|diagnostic| diagnostic.kind)
}
fn run(source: &str, limits: JsLimits) -> Result<JsRuntime, String> {
    let mut vm = JsRuntime::new(limits);
    vm.install(compile(URL, source, SourceTrust::UntrustedDocument).unwrap())
        .unwrap();
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(JsError::Resource(message)) => return Err(message),
            Err(error) => panic!("{}\n{source}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    Ok(vm)
}
/// The resource message that ends `source` under the default limits.
fn refused(source: &str) -> String {
    run(source, JsLimits::default())
        .err()
        .expect("the default bounds refuse this")
}

#[test]
fn conformance_compile_limits_admit_the_two_test262_shapes_the_defaults_refuse() {
    let (page, wide) = (CompileLimits::default(), CompileLimits::conformance());
    assert_eq!(
        (page.parser_depth, page.lowering_depth, page.parser_calls),
        (512, 128, 1_000_000)
    );
    assert_eq!(
        (wide.parser_depth, wide.lowering_depth, wide.parser_calls),
        (1024, 256, 2_000_000)
    );
    // Nothing else differs.
    assert_eq!(
        CompileLimits {
            parser_depth: page.parser_depth,
            lowering_depth: page.lowering_depth,
            parser_calls: page.parser_calls,
            ..wide
        },
        page
    );
    // `S13.2.1_A1_T1`: 32 function expressions, each called inside the last.
    let functions = nested("(function(){", "", "})()", 32);
    assert_eq!(kind(&functions, page), Some(DiagnosticKind::Resource));
    assert_eq!(kind(&functions, wide), None);
    // `bigint-arithmetic`: the parser's work grows with the square of the
    // digits of a BigInt literal.
    let digits = format!(
        "var x = [{}];",
        vec![format!("0x{}n", "f".repeat(600)); 4].join(",")
    );
    assert_eq!(kind(&digits, page), Some(DiagnosticKind::Resource));
    assert_eq!(kind(&digits, wide), None);
}

#[test]
fn every_nesting_shape_ends_in_a_program_or_a_resource_diagnostic() {
    // At, around and far past the bounds of both profiles: the bounds must
    // stop the parser, the tree walk and the lowering before the compiler
    // thread's stack does. That stack grows with the depth bounds.
    let shapes: [(&str, &str, &str); 14] = [
        ("(", "1", ")"),
        ("[", "", "]"),
        ("{", "", "}"),
        ("!", "1", ""),
        ("x=>", "1", ""),
        ("(function(){", "", "})()"),
        ("function f(){", "", "}"),
        ("if(1)", ";", ""),
        ("for(;;)", ";", ""),
        ("x={a:", "1", "}"),
        ("f(", "", ")"),
        ("`${", "1", "}`"),
        ("a?b:", "c", ""),
        ("class A{m(){", "", "}}"),
    ];
    for limits in [CompileLimits::default(), CompileLimits::conformance()] {
        for (open, core, close) in shapes {
            for depth in [
                8, 100, 127, 128, 200, 255, 256, 400, 511, 512, 1000, 1023, 1024, 4000,
            ] {
                let source = nested(open, core, close, depth);
                let outcome = kind(&source, limits);
                assert!(
                    matches!(outcome, None | Some(DiagnosticKind::Resource)),
                    "{open}{core}{close} at depth {depth}: {outcome:?}"
                );
                if depth == 8 {
                    assert_eq!(outcome, None, "{open}{core}{close}");
                }
                if depth == 4000 {
                    assert_eq!(outcome, Some(DiagnosticKind::Resource), "{open}");
                }
            }
        }
    }
}

#[test]
fn a_regexp_built_at_run_time_follows_the_runtime_bounds_and_leaves_its_peaks() {
    let groups = "var p='';for(var i=0;i<200;i++)p+='(';p+='a';for(i=0;i<200;i++)p+=')';\
        var m=new RegExp(p).exec('xa');var result=m.length===201&&m.index===1&&m[200]==='a';";
    assert!(refused(groups).contains("capture limit"));
    let vm = run(groups, JsLimits::conformance()).unwrap();
    let stats = vm.stats();
    assert_eq!(
        (
            stats.peak_regexp_groups,
            stats.peak_regexp_terms,
            stats.peak_regexp_nesting
        ),
        (200, 201, 200)
    );
    // The same bounds hold for `RegExp()` and `compile`.
    for build in ["RegExp(p)", "/x/.compile(p)"] {
        let source = format!(
            "var p='';for(var i=0;i<40;i++)p+='(a)';var r={build};var result=r.exec('{}').length===41;",
            "a".repeat(40)
        );
        assert!(run(&source, JsLimits::default()).is_err(), "{build}");
        let vm = run(&source, JsLimits::conformance()).unwrap();
        assert_eq!(vm.stats().peak_regexp_groups, 40, "{build}");
    }
    // A search holds two states for each repetition here.
    let states = "var result=/^(?:ab|c)+$/.test('ab'.repeat(3000));";
    assert!(refused(states).contains("state limit"));
    let vm = run(states, JsLimits::conformance()).unwrap();
    assert_eq!(vm.stats().peak_regexp_states, 6001);
    // An ordinary script stays far inside the defaults and says so.
    let vm = run(
        "var result=/(a)(b)?/.exec('xab').length===3&&'a,b'.split(/,/).length===2;",
        JsLimits::conformance(),
    )
    .unwrap();
    let (stats, page) = (vm.stats(), JsRegExpLimits::default());
    assert!(stats.peak_regexp_groups == 2 && stats.peak_regexp_terms <= page.terms);
    assert!(stats.peak_regexp_nesting <= 1 && stats.peak_regexp_states <= 8);
}

#[test]
fn a_regexp_literal_keeps_the_default_bounds_in_every_profile() {
    // A literal is validated when its source is compiled and when the
    // program is verified, before any runtime's limits are known.
    let literal = format!("var result=/{}/.test('a');", "(a)".repeat(33));
    for limits in [CompileLimits::default(), CompileLimits::conformance()] {
        assert_eq!(kind(&literal, limits), Some(DiagnosticKind::Resource));
    }
    let within = format!(
        "var result=/{}/.test('{}');",
        "(a)".repeat(32),
        "a".repeat(32)
    );
    run(&within, JsLimits::default()).unwrap();
}
