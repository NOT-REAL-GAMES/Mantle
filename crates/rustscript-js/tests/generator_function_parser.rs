use rustscript_js::{
    CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile_function_profiled,
    compile_generator_function_measured, compile_generator_function_profiled,
};
use rustscript_vm::js::{JsConstant, JsDynamicFunction, JsInstruction, verify_js};
use std::sync::Arc;

const URL: &str = "fixture:dynamic-generator.js";
fn utf16(source: &str) -> Arc<[u16]> {
    source.encode_utf16().collect::<Vec<_>>().into()
}
fn compile(
    parameters: &[&str],
    body: &str,
    limits: CompileLimits,
) -> (
    Result<JsDynamicFunction, rustscript_js::Diagnostic>,
    rustscript_js::CompileProfile,
) {
    compile_generator_function_profiled(
        URL,
        &parameters.iter().map(|s| utf16(s)).collect::<Vec<_>>(),
        &utf16(body),
        SourceTrust::UntrustedDocument,
        limits,
    )
}
fn accepted(parameters: &[&str], body: &str) -> JsDynamicFunction {
    let (result, profile) = compile(parameters, body, CompileLimits::default());
    let compiled = result.unwrap_or_else(|error| panic!("{error:?}"));
    assert!(profile.completed);
    verify_js(&compiled.program).unwrap();
    compiled
}

#[test]
fn generator_goal_returns_the_direct_verified_target_and_authored_positions() {
    let compiled = accepted(&["a=1", "...rest"], "yield a;\nyield* rest;return 42;");
    assert_ne!(compiled.function, compiled.program.entry);
    let function = &compiled.program.functions[compiled.function as usize];
    assert!(function.generator);
    assert!(!function.arrow);
    assert_eq!(function.name, "anonymous");
    assert_eq!(function.expected_length(), 0);
    let start = function
        .code
        .iter()
        .position(|i| matches!(i, JsInstruction::GeneratorStart))
        .unwrap();
    let body = function
        .code
        .iter()
        .position(|i| matches!(i, JsInstruction::EnterFunctionBody))
        .unwrap();
    assert!(body < start);
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, JsInstruction::GeneratorStart))
            .count(),
        1
    );
    assert!(
        function
            .code
            .iter()
            .zip(&function.locations)
            .any(|(i, location)| matches!(i, JsInstruction::Yield { .. }) && location.line == 3)
    );
    assert!(
        function
            .code
            .iter()
            .zip(&function.locations)
            .any(
                |(i, location)| matches!(i, JsInstruction::YieldDelegate { .. })
                    && location.line == 4
            )
    );
}

#[test]
fn ordinary_and_generator_goals_keep_distinct_yield_grammar() {
    let (_, profile) = compile(&[], "yield 1;", CompileLimits::default());
    assert!(profile.completed);
    let (ordinary, profile) = compile_function_profiled(
        URL,
        &[],
        &utf16("yield 1;"),
        SourceTrust::UntrustedDocument,
        CompileLimits::default(),
    );
    assert_eq!(ordinary.unwrap_err().kind, DiagnosticKind::Syntax);
    assert!(matches!(
        profile.phases.last().unwrap().phase,
        CompilePhase::Parser | CompilePhase::Semantic
    ));
    accepted(&["x", "x"], "yield x;");
    let normal = accepted(&[], "var yieldValue=1;yield yieldValue;");
    assert!(normal.program.functions[normal.function as usize].generator);
}

#[test]
fn generator_fragment_admission_rejects_breakout_and_early_errors() {
    for (parameters, body) in [
        (vec!["/*"], "*/ ) {"),
        (vec!["){}); touched=1; (function* anonymous("], "yield 1;"),
        (vec![], "}); touched=1; (function* anonymous(){"),
        (vec!["yield"], "yield 1;"),
        (vec!["x=yield 1"], "yield x;"),
        (vec!["x", "x=1"], "yield x;"),
        (vec!["x=1"], "'use strict';yield x;"),
        (vec!["...x"], "'use strict';yield x;"),
        (vec!["x"], "let x;yield x;"),
    ] {
        let (result, profile) = compile(&parameters, body, CompileLimits::default());
        assert_eq!(
            result.unwrap_err().kind,
            DiagnosticKind::Syntax,
            "{parameters:?}: {body}"
        );
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
    }
}

#[test]
fn generator_wrappers_preserve_lf_boundaries_and_escaped_utf16() {
    accepted(&["x // trailing comment"], "yield x;// no final newline");
    accepted(&["/*", "*/ x"], "yield x;");
    let compiled = accepted(&[], r"yield '\uD800\0\uDFFF';");
    assert!(compiled.program.functions[compiled.function as usize].code.iter().any(|i| matches!(i, JsInstruction::Constant { value: JsConstant::String(value), .. } if value.as_ref() == [0xd800, 0, 0xdfff])));
    let (result, profile) = compile_generator_function_profiled(
        URL,
        &[],
        &[0xd800],
        SourceTrust::UntrustedDocument,
        CompileLimits::default(),
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Unsupported);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
    assert_eq!(profile.parser.unwrap().counters.calls, 0);
}

#[test]
fn generator_goal_shares_source_parser_and_lowering_limits() {
    let (_, profile) = compile(&["é=1"], "yield '😀'+é;", CompileLimits::default());
    let limit = profile.source_bytes;
    assert!(
        compile(
            &["é=1"],
            "yield '😀'+é;",
            CompileLimits {
                source_bytes: limit,
                ..CompileLimits::default()
            }
        )
        .0
        .is_ok()
    );
    let (result, profile) = compile(
        &["é=1"],
        "yield '😀'+é;",
        CompileLimits {
            source_bytes: limit - 1,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
    let (result, _) = compile(
        &[],
        "yield 1;",
        CompileLimits {
            instructions: 2,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    let (result, _) = compile(
        &[],
        "yield 1;",
        CompileLimits {
            tokens: 2,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    let (result, _) = compile_generator_function_measured(
        URL,
        &[],
        &utf16("yield 1;"),
        SourceTrust::TrustedFixture,
    );
    assert!(result.is_ok());
}

#[test]
fn generator_goal_admits_nested_async_but_keeps_deferred_grammar_explicit() {
    let compiled = accepted(&[], "async function f(){return await 1;};yield f;");
    assert!(compiled.program.functions[compiled.function as usize].generator);
    assert!(
        compiled
            .program
            .functions
            .iter()
            .any(|function| function.async_function)
    );
    for body in [
        "async function* f(){yield 1;};yield f;",
        "async function f(){for await(var x of []){}};yield f;",
    ] {
        let compiled = accepted(&[], body);
        assert!(compiled.program.functions[compiled.function as usize].generator);
        assert!(
            compiled
                .program
                .functions
                .iter()
                .any(|function| function.async_function)
        );
    }
    let (result, profile) = compile(&[], "yield @decorator class {};", CompileLimits::default());
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Unsupported);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Lowering);
}
