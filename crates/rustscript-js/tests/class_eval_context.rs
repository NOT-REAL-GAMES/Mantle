//! Direct-eval context admission is checked independently of class result tests.
use rustscript_js::{
    CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile_eval_context_profiled,
    test262_modern::ModernTest262Runner,
};
use rustscript_vm::js::JsEvalContext;
use serde_json::json;

fn compiled(source: &str, context: &JsEvalContext) -> rustscript_vm::js::JsProgram {
    compile_eval_context_profiled(
        "fixture:context-eval.js",
        source,
        SourceTrust::UntrustedDocument,
        context,
        CompileLimits::default(),
    )
    .0
    .unwrap_or_else(|error| panic!("{source}: {error}"))
}
fn rejected(
    source: &str,
    context: &JsEvalContext,
    limits: CompileLimits,
    kind: DiagnosticKind,
    phase: CompilePhase,
) {
    let (result, profile) = compile_eval_context_profiled(
        "fixture:context-eval.js",
        source,
        SourceTrust::UntrustedDocument,
        context,
        limits,
    );
    let error = result.unwrap_err();
    assert_eq!(error.kind, kind, "{source}: {error}");
    assert_eq!(error.source_url, "fixture:context-eval.js");
    assert_eq!(profile.phases.last().unwrap().phase, phase, "{error}");
    assert!(!profile.completed);
}

#[test]
fn private_context_does_not_grant_outer_new_target() {
    let context = JsEvalContext {
        strict: true,
        private_names: vec!["x".into()],
        ..Default::default()
    };
    rejected(
        "new.target",
        &context,
        CompileLimits::default(),
        DiagnosticKind::Syntax,
        CompilePhase::Parser,
    );
    compiled("function f(){return new.target;}", &context);
}
#[test]
fn new_target_context_does_not_grant_outer_return() {
    let context = JsEvalContext {
        allow_new_target: true,
        ..Default::default()
    };
    compiled("new.target", &context);
    compiled("function f(){return 1;}", &context);
    for source in ["return 1;", "if(true){return 1;}"] {
        rejected(
            source,
            &context,
            CompileLimits::default(),
            DiagnosticKind::Syntax,
            CompilePhase::Semantic,
        );
    }
}
#[test]
fn sloppy_eval_retains_legacy_octal_and_strict_eval_rejects_it() {
    let mut context = JsEvalContext {
        allow_new_target: true,
        ..Default::default()
    };
    compiled("var value=010;value", &context);
    context.strict = true;
    rejected(
        "var value=010;value",
        &context,
        CompileLimits::default(),
        DiagnosticKind::Syntax,
        CompilePhase::Semantic,
    );
}
#[test]
fn private_context_admits_only_captured_or_locally_declared_names() {
    let context = JsEvalContext {
        strict: true,
        private_names: vec!["x".into()],
        ..Default::default()
    };
    compiled("object.#x", &context);
    compiled("class C{#y;read(){return this.#y;}}", &context);
    rejected(
        "object.#missing",
        &context,
        CompileLimits::default(),
        DiagnosticKind::Syntax,
        CompilePhase::Semantic,
    );
    rejected(
        "object.#x",
        &JsEvalContext::default(),
        CompileLimits::default(),
        DiagnosticKind::Syntax,
        CompilePhase::Semantic,
    );
}
#[test]
fn context_names_obey_source_and_node_admission_limits() {
    let context = JsEvalContext {
        private_names: vec!["too_long_for_budget".into()],
        ..Default::default()
    };
    rejected(
        "0",
        &context,
        CompileLimits {
            source_bytes: 4,
            ..Default::default()
        },
        DiagnosticKind::Resource,
        CompilePhase::Source,
    );
    let context = JsEvalContext {
        private_names: vec!["a".into(), "b".into(), "c".into()],
        ..Default::default()
    };
    rejected(
        "0",
        &context,
        CompileLimits {
            ast_nodes: 4,
            ..Default::default()
        },
        DiagnosticKind::Resource,
        CompilePhase::Source,
    );
}
#[test]
fn semantic_context_nodes_share_the_authored_ast_budget() {
    let context = JsEvalContext {
        allow_new_target: true,
        ..Default::default()
    };
    rejected(
        "0",
        &context,
        CompileLimits {
            ast_nodes: 4,
            ..Default::default()
        },
        DiagnosticKind::Resource,
        CompilePhase::Semantic,
    );
}

fn raw(source: &str) {
    let source = format!(
        "{source}\nif(result !== true)throw new Error('eval context semantic control failed');"
    );
    let request = json!({"url":"fixture:class-eval-runtime.js", "source":source,
        "variant":"raw", "metadata":{"flags":["raw"]}, "harness":[]});
    let mut runner = ModernTest262Runner::start(request.to_string().as_bytes()).unwrap();
    for _ in 0..30_000 {
        if let Some(report) = runner.step() {
            assert_eq!(report["verdict"]["category"], "pass", "{report}\n{source}");
            assert!(report.get("unsupportedOperations").is_none(), "{report}");
            return;
        }
    }
    panic!("context control did not finish");
}
#[test]
fn field_and_static_block_eval_reject_arguments_as_syntax() {
    raw(
        "var count=0;class C{x=(()=>{try{eval('arguments');}catch(e){if(e instanceof SyntaxError)count++;}})();static{try{eval('arguments');}catch(e){if(e instanceof SyntaxError)count++;}}}new C();var result=count===2;",
    );
}
#[test]
fn nested_ordinary_functions_reset_initializer_arguments_restriction() {
    raw(
        "class C{x=(function(a){return eval('arguments[0]');})(7);static{function f(a){return eval('arguments[0]');}this.y=f(9);}}var result=new C().x===7&&C.y===9;",
    );
}
#[test]
fn arrow_eval_super_binds_derived_this_and_initializes_fields_once() {
    raw(
        "var count=0;class B{constructor(v){this.v=v;}}class D extends B{x=(count++,this.v+1);constructor(){var run=()=>eval('super(7)');run();}}var d=new D();var result=d.v===7&&d.x===8&&count===1;",
    );
}
#[test]
fn ordinary_sloppy_and_strict_function_eval_preserve_new_target() {
    raw(
        "function f(){return eval('new.target');}function s(){'use strict';return eval('new.target');}function octal(){return eval('010');}var result=f()===undefined&&s()===undefined&&new f()===f&&new s()===s&&octal()===8;",
    );
}
