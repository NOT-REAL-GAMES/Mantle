//! The structural bounds every page has: parser depth and work, tree depth,
//! and the capture groups, terms, nesting and matcher states of a RegExp.
//! Each was raised once, for six files of the pinned Test262 ES2025 corpus,
//! and each still ends an oversized input as a resource failure.
use rustscript_js::{CompileLimits, DiagnosticKind, SourceTrust, compile, compile_with_limits};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const URL: &str = "fixture:structural-bounds.js";

fn nested(open: &str, core: &str, close: &str, depth: usize) -> String {
    format!("{}{core}{}", open.repeat(depth), close.repeat(depth))
}
fn kind(source: &str, limits: CompileLimits) -> Option<DiagnosticKind> {
    compile_with_limits(URL, source, SourceTrust::UntrustedDocument, limits)
        .err()
        .map(|diagnostic| diagnostic.kind)
}
/// Run `source` under the page limits; `Err` is the resource message.
fn run(source: &str) -> Result<(), String> {
    let mut vm = JsRuntime::new(JsLimits::default());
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
    Ok(())
}

#[test]
fn default_compile_limits_admit_the_two_test262_shapes_the_earlier_bounds_refused() {
    let page = CompileLimits::default();
    assert_eq!(
        (page.parser_depth, page.lowering_depth, page.parser_calls),
        (1024, 256, 2_000_000)
    );
    let earlier = CompileLimits {
        parser_depth: 512,
        lowering_depth: 128,
        parser_calls: 1_000_000,
        ..page
    };
    // `S13.2.1_A1_T1`: 32 function expressions, each called inside the last.
    let functions = nested("(function(){", "", "})()", 32);
    assert_eq!(kind(&functions, earlier), Some(DiagnosticKind::Resource));
    assert_eq!(kind(&functions, page), None);
    // `bigint-arithmetic`: the parser's work grows with the square of the
    // digits of a BigInt literal.
    let digits = format!(
        "var x = [{}];",
        vec![format!("0x{}n", "f".repeat(600)); 4].join(",")
    );
    assert_eq!(kind(&digits, earlier), Some(DiagnosticKind::Resource));
    assert_eq!(kind(&digits, page), None);
    // Both still have an end.
    let functions = nested("(function(){", "", "})()", 64);
    assert_eq!(kind(&functions, page), Some(DiagnosticKind::Resource));
    let digits = format!(
        "var x = [{}];",
        vec![format!("0x{}n", "f".repeat(600)); 40].join(",")
    );
    assert_eq!(kind(&digits, page), Some(DiagnosticKind::Resource));
}

#[test]
fn every_nesting_shape_ends_in_a_program_or_a_resource_diagnostic() {
    // At, around and far past the bounds: they must stop the parser, the
    // tree walk and the lowering before the compiler thread's stack does.
    // That stack grows with the depth bounds, so a request twice as deep as
    // the defaults is held to the same rule.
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
    let page = CompileLimits::default();
    let doubled = CompileLimits {
        parser_depth: 2 * page.parser_depth,
        lowering_depth: 2 * page.lowering_depth,
        ..page
    };
    for limits in [page, doubled] {
        for (open, core, close) in shapes {
            for depth in [
                8, 100, 127, 128, 200, 255, 256, 400, 511, 512, 1000, 1023, 1024, 2047, 2048, 4000,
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
fn a_regexp_takes_the_same_bounds_however_a_script_builds_it() {
    // `S15.10.2.8_A3_T15`: 200 capture groups, each inside the one before.
    run(
        "var p='';for(var i=0;i<200;i++)p+='(';p+='a';for(i=0;i<200;i++)p+=')';\
         var m=new RegExp(p).exec('xa');var result=m.length===201&&m.index===1&&m[200]==='a';",
    )
    .unwrap();
    for build in ["new RegExp(p)", "RegExp(p)", "/x/.compile(p)"] {
        let source = |groups: usize| {
            format!(
                "var p='';for(var i=0;i<{groups};i++)p+='()';var r={build};\
                 var result=r.exec('').length==={};",
                groups + 1
            )
        };
        run(&source(256)).unwrap();
        assert!(
            run(&source(257)).unwrap_err().contains("capture limit"),
            "{build}"
        );
    }
    // A literal is checked when its source is compiled.
    let literal = |groups: usize| format!("var result=/{}/.test('');", "()".repeat(groups));
    run(&literal(256)).unwrap();
    assert_eq!(
        kind(&literal(257), CompileLimits::default()),
        Some(DiagnosticKind::Resource)
    );
    // Nesting past 32 is built on a stack of its own; lookarounds stop at 32.
    run(&format!(
        "var result=/{}/.test('a');",
        nested("(?:", "a", ")", 200)
    ))
    .unwrap();
    run(&format!(
        "var result=/{}/.test('a');",
        nested("(?=", "a", ")", 32)
    ))
    .unwrap();
    assert!(
        run(&format!(
            "var result=new RegExp('{}').test('a');",
            nested("(?=", "a", ")", 33)
        ))
        .unwrap_err()
        .contains("parse nesting")
    );
    // A search holds two states for each repetition here, and one more.
    run("var result=/^(?:ab|c)+$/.test('ab'.repeat(3000));").unwrap();
    assert!(
        run("var result=/^(?:ab|c)+$/.test('ab'.repeat(5000));")
            .unwrap_err()
            .contains("state limit")
    );
}
