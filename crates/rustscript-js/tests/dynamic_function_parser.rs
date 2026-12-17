use rustscript_js::{
    CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile_function_measured,
    compile_function_profiled,
};
use rustscript_vm::js::{JsConstant, JsInstruction, verify_js};
use std::sync::Arc;

const URL: &str = "fixture:dynamic-function.js";
fn utf16(source: &str) -> Arc<[u16]> {
    source.encode_utf16().collect::<Vec<_>>().into()
}
fn compile(
    parameters: &[&str],
    body: &str,
    limits: CompileLimits,
) -> (
    Result<rustscript_vm::js::JsDynamicFunction, rustscript_js::Diagnostic>,
    rustscript_js::CompileProfile,
) {
    let parameters = parameters
        .iter()
        .map(|value| utf16(value))
        .collect::<Vec<_>>();
    compile_function_profiled(
        URL,
        &parameters,
        &utf16(body),
        SourceTrust::UntrustedDocument,
        limits,
    )
}
fn accepted(parameters: &[&str], body: &str) -> rustscript_vm::js::JsDynamicFunction {
    let (result, profile) = compile(parameters, body, CompileLimits::default());
    let function = result.unwrap_or_else(|error| panic!("{error:?}"));
    assert!(profile.completed);
    verify_js(&function.program).unwrap();
    function
}

#[test]
fn returns_a_direct_function_target_without_requiring_script_execution() {
    let compiled = accepted(&["a", "b"], "return a+b;");
    assert_ne!(compiled.function, compiled.program.entry);
    let function = &compiled.program.functions[compiled.function as usize];
    assert_eq!(function.name, "anonymous");
    assert_eq!(function.params, ["a", "b"]);
    assert!(!function.strict);
    assert_eq!(compiled.program.source_url, URL);
    assert!(function.locations.iter().any(|location| location.line == 3));
    // The target itself must resolve an identifier named anonymous in its
    // enclosing global environment, not via an executed named-wrapper binding.
    let compiled = accepted(&[], "return anonymous;");
    assert!(
        compiled.program.functions[compiled.function as usize]
            .code
            .iter()
            .any(|instruction| {
                matches!(instruction, JsInstruction::GetName { name, .. } if name == "anonymous")
            })
    );
}

#[test]
fn mandatory_boundary_newlines_admit_trailing_and_html_comments() {
    for parameters in ["\n-->", "<!--", "// empty", "x // trailing", "x\n<!--"] {
        accepted(&[parameters], "return 1;// trailing");
    }
    accepted(&[], "<!-- body comment\nreturn 2;\n--> final comment");
    accepted(&[], "return 3; // no original final line terminator");
}

#[test]
fn parameter_arguments_form_one_list_before_fragment_validation() {
    let compiled = accepted(&["/*", "*/ x"], "return x;");
    assert_eq!(
        compiled.program.functions[compiled.function as usize].params,
        ["x"]
    );
    let compiled = accepted(&["a,b", "c"], "return a+b+c;");
    assert_eq!(
        compiled.program.functions[compiled.function as usize].params,
        ["a", "b", "c"]
    );
}

#[test]
fn rejects_cross_fragment_comments_and_delimiter_breakout_as_genuine_syntax() {
    for (parameters, body) in [
        (vec!["/*"], "*/ ) {"),
        (vec![], "}); touched=1; (function anonymous(){"),
        (vec!["){}); touched=1; (function anonymous("], "return 1;"),
        (vec!["a) { return 1; } /*"], "*/"),
    ] {
        let (result, profile) = compile(&parameters, body, CompileLimits::default());
        let error = result.unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Syntax, "{error:?}");
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
        assert!(!profile.completed);
    }
}

#[test]
fn combined_early_errors_are_rejected_before_parameter_lowering() {
    accepted(&["a", "a"], "return a;");
    accepted(&["eval", "arguments"], "return eval;");
    for (parameters, body) in [
        (vec!["a", "a"], "'use strict'; return a;"),
        (vec!["eval"], "'use strict';"),
        (vec!["a"], "let a;"),
        (vec!["a=1"], "'use strict';"),
        (vec!["...a"], "'use strict';"),
    ] {
        let (result, profile) = compile(&parameters, body, CompileLimits::default());
        assert_eq!(result.unwrap_err().kind, DiagnosticKind::Syntax);
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
    }
    let compiled = accepted(&[], "'use strict'; return this;");
    assert!(compiled.program.functions[compiled.function as usize].strict);
}

#[test]
fn parameter_plans_are_admitted_while_unsupported_body_syntax_stays_explicit() {
    for (parameter, expressions) in [("...a", false), ("a=1", true)] {
        let compiled = accepted(&[parameter], "return a;");
        let function = &compiled.program.functions[compiled.function as usize];
        assert_eq!(function.expected_length(), 0);
        assert_eq!(
            function.parameter_plan.as_ref().unwrap().has_expressions,
            expressions
        );
    }
    let (result, profile) = compile(&[], "return @decorator class {};", CompileLimits::default());
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Unsupported);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Lowering);
}

#[test]
fn utf16_source_admission_is_strict_but_escaped_surrogates_remain_values() {
    let compiled = accepted(&[], r"return '\uD800';");
    assert!(compiled.program.functions[compiled.function as usize].code.iter().any(|instruction| {
        matches!(instruction, JsInstruction::Constant { value: JsConstant::String(units), .. } if units.as_ref() == [0xd800])
    }));
    for (parameters, body) in [
        (vec![Arc::from([0xd800])], utf16("")),
        (vec![], Arc::from([0xdc00])),
    ] {
        let (result, profile) = compile_function_profiled(
            URL,
            &parameters,
            &body,
            SourceTrust::UntrustedDocument,
            CompileLimits::default(),
        );
        assert_eq!(result.unwrap_err().kind, DiagnosticKind::Unsupported);
        assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
        assert_eq!(profile.parser.as_ref().unwrap().counters.calls, 0);
    }
    accepted(&["é"], "return '😀'+é;");
}

#[test]
fn source_byte_limit_is_checked_before_constructing_any_wrapper() {
    let (_, profile) = compile(&["é"], "return '😀'+é;", CompileLimits::default());
    let bytes = profile.source_bytes;
    let exact = CompileLimits {
        source_bytes: bytes,
        ..CompileLimits::default()
    };
    assert!(compile(&["é"], "return '😀'+é;", exact).0.is_ok());
    let (result, profile) = compile(
        &["é"],
        "return '😀'+é;",
        CompileLimits {
            source_bytes: bytes - 1,
            ..exact
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
    assert_eq!(profile.parser.as_ref().unwrap().counters.arena_bytes, 0);

    let parameters = vec![Arc::<[u16]>::from([]); 200];
    let (result, _) = compile_function_profiled(
        URL,
        &parameters,
        &[],
        SourceTrust::TrustedFixture,
        CompileLimits {
            source_bytes: 64,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
}

#[test]
fn three_passes_share_parser_and_ast_budgets_with_monotonic_profiles() {
    let (result, profile) = compile(&["a", "b"], "return a+b;", CompileLimits::default());
    result.unwrap();
    assert_eq!(
        profile
            .phases
            .iter()
            .filter(|phase| phase.phase == CompilePhase::Parser)
            .count(),
        3
    );
    assert_eq!(
        profile
            .phases
            .iter()
            .filter(|phase| phase.phase == CompilePhase::Lowering)
            .count(),
        1
    );
    for phases in profile.phases.windows(2) {
        assert!(phases[1].counters.calls >= phases[0].counters.calls);
        assert!(phases[1].counters.token_quota_units >= phases[0].counters.token_quota_units);
        assert!(phases[1].counters.arena_bytes >= phases[0].counters.arena_bytes);
    }
    let first = profile
        .phases
        .iter()
        .find(|phase| phase.phase == CompilePhase::Semantic)
        .unwrap();
    let (result, limited) = compile(
        &["a", "b"],
        "return a+b;",
        CompileLimits {
            tokens: first.counters.token_quota_units,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(
        limited
            .phases
            .iter()
            .filter(|phase| phase.phase == CompilePhase::Parser)
            .count(),
        2
    );
    let (result, _) = compile(
        &["a", "b"],
        "return a+b;",
        CompileLimits {
            ast_nodes: profile.ast.nodes - 1,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(
        profile.phases.last().unwrap().counters,
        profile.parser.as_ref().unwrap().counters
    );
}

#[test]
fn quota_unwinding_does_not_poison_the_next_compilation() {
    for limits in [
        CompileLimits {
            parser_depth: 2,
            ..CompileLimits::default()
        },
        CompileLimits {
            parser_calls: 3,
            ..CompileLimits::default()
        },
        CompileLimits {
            arena_bytes: 8,
            ..CompileLimits::default()
        },
        CompileLimits {
            ast_nodes: 1,
            ..CompileLimits::default()
        },
        CompileLimits {
            instructions: 1,
            ..CompileLimits::default()
        },
    ] {
        assert_eq!(
            compile(&[], "return 1;", limits).0.unwrap_err().kind,
            DiagnosticKind::Resource
        );
        accepted(&[], "return 1;");
    }
}

#[test]
fn measured_and_profiled_entry_points_produce_the_same_program() {
    let (profiled, profile) = compile(&["a"], "return a;", CompileLimits::default());
    let (measured, _) = compile_function_measured(
        URL,
        &[utf16("a")],
        &utf16("return a;"),
        SourceTrust::TrustedFixture,
    );
    assert_eq!(
        format!("{:?}", profiled.unwrap()),
        format!("{:?}", measured.unwrap())
    );
    assert!(profile.completed);
}
