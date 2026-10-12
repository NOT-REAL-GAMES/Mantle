//! ES2025 class initialization controls, independent of Test262 score changes.
use rustscript_js::test262_modern::ModernTest262Runner;
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};
use serde_json::{Value, json};

fn check(index: usize) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/js-class-elements.json"
    ))
    .unwrap();
    let case = &fixture["cases"][index];
    let source = format!(
        "{}\nif(result !== true)throw new Error('class semantic control failed');",
        case["source"].as_str().unwrap()
    );
    let request = json!({"url":"fixture:class-elements.js", "source":source, "variant":"raw", "metadata":{"flags":["raw"]}, "harness":[]});
    let mut runner = ModernTest262Runner::start(request.to_string().as_bytes()).unwrap();
    for _ in 0..30_000 {
        if let Some(report) = runner.step() {
            assert_eq!(
                report["verdict"]["category"], "pass",
                "{}: {report}\n{source}",
                case["name"]
            );
            assert!(report.get("unsupportedOperations").is_none(), "{report}");
            return;
        }
    }
    panic!("class control did not finish: {}", case["name"]);
}
macro_rules! cases { ($($name:ident: $index:expr),* $(,)?) => { $(#[test] fn $name() { check($index); })* }; }
cases! {
    computed_order: 0,
    base_before_parameters: 1,
    derived_after_super: 2,
    alternate_super_object: 3,
    return_without_super: 4,
    own_definition: 5,
    duplicate_fields: 6,
    symbol_and_proto: 7,
    outer_capture: 8,
    initializer_context: 9,
    inferred_names: 10,
    method_before_field: 11,
    partial_brand: 12,
    private_accessors: 13,
    private_receivers: 14,
    private_method_write: 15,
    private_updates: 16,
    compound_order: 17,
    private_destructuring: 18,
    brand_in: 19,
    nonextensible_stamp: 20,
    fresh_names: 21,
    private_shadowing: 22,
    outer_private_capture: 23,
    static_brand: 24,
    static_method_order: 25,
    static_var_scope: 26,
    static_function_scope: 27,
    inner_name_strict: 28,
    super_home: 29,
    static_abrupt: 30,
    reentrant_construction: 31,
    field_abrupt: 32,
    private_generator: 33,
    computed_abrupt: 34,
    getter_abrupt: 35,
    private_gc: 36,
    direct_eval: 37,
    initializer_eval: 38,
    indirect_eval: 39,
    heritage_getter: 40,
}

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let mut vm = JsRuntime::new(limits);
    vm.install(
        compile(
            "fixture:class-lifetime.js",
            source,
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    vm
}
#[test]
fn private_graph_survives_collections_and_later_jobs() {
    let mut vm = runtime(
        "class C{#x={n:9};read(){return this.#x.n;}}var c=new C();for(var i=0;i<4000;i++){({a:i});}var result=c.read();",
        JsLimits::default(),
    );
    let collections_before = vm.stats().collections;
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(9.0));
    assert!(vm.stats().collections > collections_before);
    vm.install(
        compile(
            "fixture:next-job.js",
            "var result=c.read();",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(9.0));
}
#[test]
fn initializer_resource_termination_is_uncatchable() {
    let mut vm = runtime(
        "var caught=false,after=false;try{class C{static{while(true){}}}after=true;}catch(e){caught=true;}",
        JsLimits {
            fuel: 2000,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Ok(JsRunResult::Yielded) => {}
            other => panic!("expected resource termination: {other:?}"),
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("after"), JsValue::Boolean(false));
}
#[test]
fn cancelled_initialization_never_resumes_guest_work() {
    let mut vm = runtime(
        "var after=false;class C{static{while(true){}}static after=(after=true);}",
        JsLimits::default(),
    );
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.get_global("after"), JsValue::Boolean(false));
}

#[test]
fn class_early_errors_remain_genuine_syntax_errors() {
    for source in [
        "class C{#x;static #x;}",
        "class C{#constructor;}",
        "class C{#x;read(){delete this.#x;}}",
        "class C{read(){return this.#missing;}}",
        "class C{static{return;}}",
        "class C{static{arguments;}}",
        "class C{static{super();}}",
        "class C{x=arguments;}",
        "class C{x=()=>arguments;}",
    ] {
        let (result, profile) = rustscript_js::compile_profiled(
            "fixture:class-invalid.js",
            source,
            SourceTrust::UntrustedDocument,
            rustscript_js::CompileGoal::Script,
            rustscript_js::CompileLimits::default(),
        );
        let error = result.unwrap_err();
        assert_eq!(
            error.kind,
            rustscript_js::DiagnosticKind::Syntax,
            "{source}: {error}"
        );
        assert!(matches!(
            profile.phases.last().unwrap().phase,
            rustscript_js::CompilePhase::Parser | rustscript_js::CompilePhase::Semantic
        ));
    }
}

#[test]
fn static_computed_prototype_field_throws_after_its_initializer() {
    // ECMA-262 16.0 §§15.7.10,15.7.13,15.7.14 and7.3.32 collect all keys,
    // then run each initializer before attempting CreateDataPropertyOrThrow.
    // Node18/24 reject earlier; their TypeError alone is not the ordering oracle.
    let source = "var log='',caught=false,saved;try{class C{static a=(saved=this,log+='a',1);static ['prototype']=(log+='p',2);static b=(log+='b',3);}}catch(e){caught=e instanceof TypeError;}var result=caught&&log==='ap'&&saved.a===1&&!('b' in saved)&&typeof saved.prototype==='object';";
    let mut vm = runtime(source, JsLimits::default());
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
