//! Compiler admission and lowering boundaries; async execution is covered by
//! the shared Promise/async semantic fixtures and VM ownership tests.
use rustscript_js::{
    CompileGoal, CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile,
    compile_async_function_measured, compile_async_function_profiled,
    compile_eval_context_profiled, compile_module, compile_profiled,
};
use rustscript_vm::js::{JsConstant, JsEvalContext, JsInstruction as I, verify_js};
use std::sync::Arc;

const URL: &str = "fixture:async-frontend.js";
fn units(source: &str) -> Arc<[u16]> {
    source.encode_utf16().collect::<Vec<_>>().into()
}
fn dynamic(
    parameters: &[&str],
    body: &str,
    limits: CompileLimits,
) -> (
    Result<rustscript_vm::js::JsDynamicFunction, rustscript_js::Diagnostic>,
    rustscript_js::CompileProfile,
) {
    let parameters = parameters.iter().map(|s| units(s)).collect::<Vec<_>>();
    compile_async_function_profiled(
        URL,
        &parameters,
        &units(body),
        SourceTrust::UntrustedDocument,
        limits,
    )
}
fn accepted(parameters: &[&str], body: &str) -> rustscript_vm::js::JsDynamicFunction {
    let (result, profile) = dynamic(parameters, body, CompileLimits::default());
    let compiled = result.unwrap_or_else(|error| panic!("{error:?}"));
    assert!(profile.completed);
    verify_js(&compiled.program).unwrap();
    compiled
}

#[test]
fn every_ordinary_async_function_form_has_its_own_kind() {
    let program = compile(URL, r#"
async function declaration(x=1){return await x;}
var expression=async function named(x){return await x;};
var concise=async x=>await x, block=async(x)=>{return await x;};
var object={async method(x){return await x;}};
class C {async method(x){return await x;} async #private(x){return await x;} static async method(x){return await x;}}
"#, SourceTrust::UntrustedDocument).unwrap();
    verify_js(&program).unwrap();
    let asynchronous = program
        .functions
        .iter()
        .filter(|f| f.async_function)
        .collect::<Vec<_>>();
    assert_eq!(asynchronous.len(), 8);
    assert_eq!(asynchronous.iter().filter(|f| f.arrow).count(), 2);
    for function in asynchronous {
        assert!(!function.generator);
        assert!(function.code.iter().any(|i| matches!(i, I::Await { .. })));
        assert!(!function.code.iter().any(|i| matches!(i, I::GeneratorStart)));
    }
    assert!(!program.functions[program.entry as usize].async_function);
}

#[test]
fn parameter_prologue_and_finally_remain_in_the_async_function() {
    let program = compile(
        URL,
        r#"
async function f({x=defaultValue()},...rest){
  try { for(var value of rest){if(await value)return await x;} }
  catch(error){throw await error;}
  finally { await cleanup(); }
}
"#,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    let function = program.functions.iter().find(|f| f.name == "f").unwrap();
    assert!(function.async_function);
    assert!(function.parameter_plan.as_ref().unwrap().has_expressions);
    let body = function
        .code
        .iter()
        .position(|i| matches!(i, I::EnterFunctionBody))
        .unwrap();
    let awaiting = function
        .code
        .iter()
        .position(|i| matches!(i, I::Await { .. }))
        .unwrap();
    assert!(body < awaiting);
    assert!(
        function
            .code
            .iter()
            .any(|i| matches!(i, I::PushFinally { .. }))
    );
    assert!(
        function
            .code
            .iter()
            .any(|i| matches!(i, I::IteratorClose { .. }))
    );
}

#[test]
fn computed_class_names_suspend_transparently_without_an_extra_promise() {
    let program = compile(
        URL,
        "async function f(){return class { [await key()](){} };}",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    assert_eq!(
        program
            .functions
            .iter()
            .filter(|f| f.async_function)
            .count(),
        1
    );
    let helper = program
        .functions
        .iter()
        .find(|f| f.code.iter().any(|i| matches!(i, I::Await { .. })))
        .unwrap();
    assert!(helper.arrow && helper.strict && !helper.async_function && !helper.generator);
}

#[test]
fn async_iteration_is_admitted_while_module_await_remains_explicit() {
    for source in [
        "async function* f(){yield 1;}",
        "var o={async *f(){yield 1;}};",
        "async function f(){for await(var x of []){}}",
    ] {
        let (result, profile) = compile_profiled(
            URL,
            source,
            SourceTrust::UntrustedDocument,
            CompileGoal::Script,
            CompileLimits::default(),
        );
        let program = result.unwrap();
        verify_js(&program).unwrap();
        assert!(profile.completed);
        assert!(
            program
                .functions
                .iter()
                .any(|function| function.async_function)
        );
        assert!(program.functions.iter().any(|function| {
            function.generator
                || function
                    .code
                    .iter()
                    .any(|i| matches!(i, I::GetAsyncIterator { .. }))
        }));
    }
    // Top-level await makes the module entry an async function, and only then.
    for (source, asynchronous) in [("await 1;", true), ("1;", false)] {
        let program = compile_module(URL, source, SourceTrust::UntrustedDocument).unwrap();
        let module = program.module.as_ref().unwrap();
        assert_eq!(module.top_level_await, asynchronous, "{source}");
        let entry = &program.functions[program.entry as usize];
        assert_eq!(entry.async_function, asynchronous, "{source}");
        assert_eq!(
            entry.code.iter().any(|i| matches!(i, I::Await { .. })),
            asynchronous,
            "{source}"
        );
    }
    // A function inside a module is still not an await context.
    let error = compile_module(
        URL,
        "function f(){await 1;}",
        SourceTrust::UntrustedDocument,
    )
    .unwrap_err();
    assert_eq!(error.kind, DiagnosticKind::Syntax);
}

#[test]
fn await_grammar_does_not_escape_through_parameters_or_direct_eval() {
    for source in [
        "async function f(x=await 1){}",
        "var f=async(x=await 1)=>x;",
        "async function f(){function g(){return await 1;}}",
        "async function f(){class C{field=await 1;}}",
    ] {
        let (result, profile) = compile_profiled(
            URL,
            source,
            SourceTrust::UntrustedDocument,
            CompileGoal::Script,
            CompileLimits::default(),
        );
        assert_eq!(result.unwrap_err().kind, DiagnosticKind::Syntax, "{source}");
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
    }
    // An async caller grants no Await grammar parameter to direct eval's Script.
    for context in [
        JsEvalContext::default(),
        JsEvalContext {
            allow_new_target: true,
            allow_super_property: true,
            strict: true,
            ..JsEvalContext::default()
        },
    ] {
        let (result, profile) = compile_eval_context_profiled(
            URL,
            "await 1",
            SourceTrust::UntrustedDocument,
            &context,
            CompileLimits::default(),
        );
        assert_eq!(result.unwrap_err().kind, DiagnosticKind::Syntax);
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
    }
}

#[test]
fn dynamic_async_target_is_unexecuted_and_has_normal_parameter_metadata() {
    let compiled = accepted(&["x=1", "...rest"], "return await x;");
    assert_ne!(compiled.function, compiled.program.entry);
    let function = &compiled.program.functions[compiled.function as usize];
    assert!(function.async_function && !function.generator && !function.arrow);
    assert_eq!(function.name, "anonymous");
    assert_eq!(function.expected_length(), 0);
    assert!(!function.strict);
    assert!(function.code.iter().any(|i| matches!(i, I::Await { .. })));
    assert!(function.locations.iter().any(|location| location.line == 3));
    let (measured, _) = compile_async_function_measured(
        URL,
        &[units("x")],
        &units("return await x;"),
        SourceTrust::TrustedFixture,
    );
    assert!(
        measured
            .unwrap()
            .program
            .functions
            .iter()
            .any(|f| f.async_function)
    );
    accepted(&["a", "a"], "return await a;");
    accepted(
        &["/*", "*/ x // trailing"],
        "return await x; // closing newline",
    );
}

#[test]
fn dynamic_async_grammar_boundaries_preserve_real_syntax_errors() {
    for (parameters, body) in [
        (vec!["await"], "return 1;"),
        (vec!["x=await 1"], "return x;"),
        (vec!["a", "a"], "'use strict'; return await a;"),
        (vec!["a=1"], "'use strict'; return await a;"),
        (vec!["/*"], "*/ ) {"),
        (
            vec!["){}); changed=1; (async function anonymous("],
            "return 1;",
        ),
        (vec![], "}); changed=1; (async function anonymous(){"),
    ] {
        let (result, profile) = dynamic(&parameters, body, CompileLimits::default());
        assert_eq!(
            result.unwrap_err().kind,
            DiagnosticKind::Syntax,
            "{parameters:?} {body}"
        );
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
    }
}

#[test]
fn dynamic_async_source_admission_preserves_utf16_and_preallocation_limits() {
    let compiled = accepted(&[], r"return await '\uD800';");
    assert!(compiled.program.functions[compiled.function as usize].code.iter().any(|i| matches!(i, I::Constant { value: JsConstant::String(text), .. } if text.as_ref()==[0xd800])));
    let (result, profile) = compile_async_function_profiled(
        URL,
        &[],
        &[0xd800],
        SourceTrust::UntrustedDocument,
        CompileLimits::default(),
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Unsupported);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
    let (_, admitted) = dynamic(&["é"], "return await '😀'+é;", CompileLimits::default());
    let limit = CompileLimits {
        source_bytes: admitted.source_bytes - 1,
        ..CompileLimits::default()
    };
    let (result, profile) = dynamic(&["é"], "return await '😀'+é;", limit);
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
    assert_eq!(profile.parser.as_ref().unwrap().counters.arena_bytes, 0);
}

#[test]
fn dynamic_async_three_passes_share_the_same_parser_and_ast_budget() {
    let (result, profile) = dynamic(&["x"], "return await x;", CompileLimits::default());
    result.unwrap();
    assert_eq!(
        profile
            .phases
            .iter()
            .filter(|p| p.phase == CompilePhase::Parser)
            .count(),
        3
    );
    assert_eq!(
        profile
            .phases
            .iter()
            .filter(|p| p.phase == CompilePhase::Lowering)
            .count(),
        1
    );
    for pair in profile.phases.windows(2) {
        assert!(pair[0].counters.calls <= pair[1].counters.calls);
        assert!(pair[0].counters.arena_bytes <= pair[1].counters.arena_bytes);
    }
    let (result, profile) = dynamic(
        &["x"],
        "return await x;",
        CompileLimits {
            ast_nodes: 4,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert!(!profile.completed);
    assert!(
        !profile
            .phases
            .iter()
            .any(|p| p.phase == CompilePhase::Lowering)
    );
}
