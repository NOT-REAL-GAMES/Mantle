//! Async iteration grammar and bytecode control boundaries. The root-owned
//! shared semantic fixtures separately exercise VM request queues/completions.
use rustscript_js::{
    CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile,
    compile_async_generator_function_measured, compile_async_generator_function_profiled,
    compile_eval_context_profiled, compile_module,
};
use rustscript_vm::js::{JsConstant, JsEvalContext, JsInstruction as I, verify_js};
use std::sync::Arc;

const URL: &str = "fixture:async-generator-frontend.js";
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
    let parameters = parameters
        .iter()
        .map(|source| units(source))
        .collect::<Vec<_>>();
    compile_async_generator_function_profiled(
        URL,
        &parameters,
        &units(body),
        SourceTrust::UntrustedDocument,
        limits,
    )
}

#[test]
fn declarations_expressions_and_all_method_forms_keep_both_kind_flags() {
    let program = compile(
        URL,
        r#"
async function* declaration(x){yield await x;}
var expression=async function* named(){yield* [];};
var object={async *method(){yield 1;}};
class C {
  async *method(){yield 1;}
  static async *method(){yield 1;}
  async *#private(){yield 1;}
  static async *#privateStatic(){yield 1;}
}
"#,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    let generators = program
        .functions
        .iter()
        .filter(|f| f.generator)
        .collect::<Vec<_>>();
    assert_eq!(generators.len(), 7);
    for function in generators {
        assert!(function.async_function && !function.arrow);
        assert_eq!(
            function
                .code
                .iter()
                .filter(|i| matches!(i, I::GeneratorStart))
                .count(),
            1
        );
        assert!(
            function
                .code
                .iter()
                .any(|i| matches!(i, I::Yield { .. } | I::YieldDelegate { .. }))
        );
    }
    let entry = &program.functions[program.entry as usize];
    assert!(!entry.generator && !entry.async_function);
}

#[test]
fn async_generator_parameter_initialization_precedes_lazy_body_boundary() {
    let program = compile(
        URL,
        "async function* g({x=initialize()},...rest){function bodyHoist(){} yield x;}",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    let function = program.functions.iter().find(|f| f.name == "g").unwrap();
    assert!(function.parameter_plan.as_ref().unwrap().has_expressions);
    let start = function
        .code
        .iter()
        .position(|i| matches!(i, I::GeneratorStart))
        .unwrap();
    assert!(
        function.code[..start]
            .iter()
            .any(|i| matches!(i, I::EnterFunctionBody))
    );
    assert!(
        function.code[..start]
            .iter()
            .any(|i| matches!(i, I::RestArguments { .. }))
    );
    assert!(
        !function.code[..start]
            .iter()
            .any(|i| matches!(i, I::Await { .. } | I::Yield { .. }))
    );
    assert!(
        function.code[start + 1..]
            .iter()
            .any(|i| matches!(i, I::Yield { .. }))
    );
}

#[test]
fn for_await_uses_async_records_with_binding_and_body_only_inside_close_handler() {
    let program = compile(
        URL,
        r#"
async function f(source){
  outer: alias: for await (let {value=initialize()} of source) {
    if(value===0)continue alias;
    for await (const inner of source) {
      if(inner===1)continue outer;
      if(inner===2)break outer;
      try { await work(inner); } finally { await cleanup(); }
    }
  }
}
"#,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    let function = program.functions.iter().find(|f| f.name == "f").unwrap();
    assert!(!function.generator && function.async_function);
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::GetAsyncIterator { .. }))
            .count(),
        2
    );
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::AsyncIteratorStep { .. }))
            .count(),
        2
    );
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::AsyncIteratorClose { .. }))
            .count(),
        2
    );
    for (pc, instruction) in function.code.iter().enumerate() {
        if matches!(instruction, I::AsyncIteratorStep { .. }) {
            assert!(matches!(function.code[pc + 1], I::JumpIfFalse { .. }));
            assert!(matches!(function.code[pc + 2], I::IteratorValue { .. }));
            assert!(matches!(function.code[pc + 3], I::PushFinally { .. }));
        }
        if matches!(instruction, I::AsyncIteratorClose { .. }) {
            assert!(matches!(function.code[pc + 1], I::EndFinally));
        }
    }
}

#[test]
fn sync_loop_inside_async_generator_keeps_sync_iterator_closing() {
    let program = compile(URL,
        "async function* g(source){for(const item of source){yield item;}for await(const item of source){yield item;}}",
        SourceTrust::UntrustedDocument).unwrap();
    verify_js(&program).unwrap();
    let function = program.functions.iter().find(|f| f.name == "g").unwrap();
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::GetIterator { .. }))
            .count(),
        1
    );
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::IteratorClose { .. }))
            .count(),
        1
    );
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::GetAsyncIterator { .. }))
            .count(),
        1
    );
    assert_eq!(
        function
            .code
            .iter()
            .filter(|i| matches!(i, I::AsyncIteratorClose { .. }))
            .count(),
        1
    );
}

#[test]
fn async_generator_return_expression_awaits_before_return_completion_and_finally() {
    let program = compile(URL,
        "async function* g(){try{return pending();}finally{yield cleanup();}}async function* bare(){return;}async function ordinary(){return pending();}",
        SourceTrust::UntrustedDocument).unwrap();
    verify_js(&program).unwrap();
    let generator = program.functions.iter().find(|f| f.name == "g").unwrap();
    let awaiting = generator
        .code
        .iter()
        .position(|i| matches!(i, I::Await { .. }))
        .unwrap();
    let I::Await { dst, .. } = generator.code[awaiting] else {
        unreachable!()
    };
    assert!(matches!(generator.code[awaiting + 1], I::Return { value } if value == dst));
    let yielded = generator
        .code
        .iter()
        .position(|i| matches!(i, I::Yield { .. }))
        .unwrap();
    assert!(awaiting < yielded);
    for name in ["bare", "ordinary"] {
        let function = program.functions.iter().find(|f| f.name == name).unwrap();
        assert!(
            !function.code.iter().any(|i| matches!(i, I::Await { .. })),
            "{name}"
        );
    }
}

#[test]
fn computed_class_names_suspend_in_transparent_helpers_of_async_generator() {
    let program = compile(
        URL,
        "async function* g(){class C{[await key()](){} [yield name()](){}}yield C;}",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    assert_eq!(
        program
            .functions
            .iter()
            .filter(|f| f.async_function && f.generator)
            .count(),
        1
    );
    for function in program.functions.iter().filter(|f| f.arrow) {
        assert!(!function.async_function && !function.generator);
    }
    assert!(
        program
            .functions
            .iter()
            .any(|f| f.arrow && f.code.iter().any(|i| matches!(i, I::Await { .. })))
    );
    assert!(
        program
            .functions
            .iter()
            .any(|f| f.arrow && f.code.iter().any(|i| matches!(i, I::Yield { .. })))
    );
}

#[test]
fn async_iteration_grammar_does_not_leak_into_parameters_fields_or_eval() {
    for source in [
        "async function* g(x=await 1){}",
        "async function* g(x=yield 1){}",
        "async function* g(){function f(){for await(var x of []){}}}",
        "async function* g(){var f=()=>yield 1;}",
        "async function* g(){class C{field=await 1;}}",
        "async function* g(){class C{static{for await(var x of []){}}}}",
    ] {
        let error = compile(URL, source, SourceTrust::UntrustedDocument).unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Syntax, "{source}: {error:?}");
    }
    for source in ["for await(var x of []){}", "await 1", "yield 1"] {
        let (result, profile) = compile_eval_context_profiled(
            URL,
            source,
            SourceTrust::UntrustedDocument,
            &JsEvalContext {
                strict: true,
                allow_new_target: true,
                ..JsEvalContext::default()
            },
            CompileLimits::default(),
        );
        assert_eq!(result.unwrap_err().kind, DiagnosticKind::Syntax, "{source}");
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            CompilePhase::Parser | CompilePhase::Semantic
        ));
    }
    // At module top level `for await` is top-level await.
    let program = compile_module(
        URL,
        "for await(var x of []){}",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    assert!(program.module.as_ref().unwrap().top_level_await);
    assert!(program.functions[program.entry as usize].async_function);
}

#[test]
fn dynamic_async_generator_goal_returns_exact_kind_and_shares_three_passes() {
    let (result, profile) = dynamic(
        &["x=1", "...rest"],
        "yield await x;for await(var value of rest){yield value;}return x;",
        CompileLimits::default(),
    );
    let compiled = result.unwrap();
    verify_js(&compiled.program).unwrap();
    let function = &compiled.program.functions[compiled.function as usize];
    assert_ne!(compiled.function, compiled.program.entry);
    assert!(function.generator && function.async_function && !function.arrow);
    assert_eq!(function.name, "anonymous");
    assert_eq!(function.expected_length(), 0);
    assert!(function.code.iter().any(|i| matches!(i, I::GeneratorStart)));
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
    let (measured, _) = compile_async_generator_function_measured(
        URL,
        &[],
        &units("yield 1;"),
        SourceTrust::TrustedFixture,
    );
    assert!(
        measured
            .unwrap()
            .program
            .functions
            .iter()
            .any(|f| f.generator && f.async_function)
    );
}

#[test]
fn dynamic_async_generator_fragments_cannot_cross_separate_grammar_boundaries() {
    for (parameters, body) in [
        (vec!["await"], "yield 1;"),
        (vec!["yield"], "yield 1;"),
        (vec!["x=await 1"], "yield x;"),
        (vec!["x=yield 1"], "yield x;"),
        (vec!["a", "a"], "'use strict';yield a;"),
        (vec!["x=1"], "'use strict';yield x;"),
        (vec!["/*"], "*/ ) {"),
        (
            vec!["){}); changed=1; (async function* anonymous("],
            "yield 1;",
        ),
        (vec![], "}); changed=1; (async function* anonymous(){"),
    ] {
        let (result, profile) = dynamic(&parameters, body, CompileLimits::default());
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
fn dynamic_async_generator_preserves_utf16_values_and_existing_admission_limits() {
    let (result, _) = dynamic(&[], r"yield '\uD800';", CompileLimits::default());
    let compiled = result.unwrap();
    assert!(compiled.program.functions[compiled.function as usize].code.iter().any(|i|
        matches!(i, I::Constant { value: JsConstant::String(text), .. } if text.as_ref()==[0xd800])));
    let (result, profile) = compile_async_generator_function_profiled(
        URL,
        &[],
        &[0xd800],
        SourceTrust::UntrustedDocument,
        CompileLimits::default(),
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Unsupported);
    assert_eq!(profile.phases.last().unwrap().phase, CompilePhase::Source);
    let (_, profile) = dynamic(&["x"], "yield await x;", CompileLimits::default());
    let (result, denied) = dynamic(
        &["x"],
        "yield await x;",
        CompileLimits {
            source_bytes: profile.source_bytes - 1,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert_eq!(denied.phases.last().unwrap().phase, CompilePhase::Source);
    assert_eq!(denied.parser.as_ref().unwrap().counters.arena_bytes, 0);
    let (result, denied) = dynamic(
        &["x"],
        "yield await x;",
        CompileLimits {
            ast_nodes: 4,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert!(
        !denied
            .phases
            .iter()
            .any(|p| p.phase == CompilePhase::Lowering)
    );
}
