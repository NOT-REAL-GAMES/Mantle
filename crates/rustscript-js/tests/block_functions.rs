use rustscript_js::{SourceTrust, compile, compile_module};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsInstruction, JsLimits, JsRunResult, JsRuntime, JsValue, verify_js,
};
fn install(vm: &mut JsRuntime, source: &str) {
    vm.install(
        compile(
            "fixture:block-functions",
            source,
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
}
#[test]
fn prior_global_lexical_suppresses_annex_b_without_rejecting_script() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(&mut vm, "let f=7;");
    install(&mut vm, "{function f(){return 42;}}var result=f;");
    assert_eq!(vm.get_global("result"), JsValue::Number(7.0));
}
#[test]
fn nonextensible_global_suppresses_optional_binding() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(&mut vm, "var result;Object.preventExtensions(globalThis);");
    install(
        &mut vm,
        "{result=f();function f(){return 42;}}result+=':'+typeof f;",
    );
    assert_eq!(vm.get_global("result"), JsValue::string("42:undefined"));
}
#[test]
fn module_block_function_remains_lexical() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install_module(
        compile_module(
            "fixture:block-module",
            "{globalThis.result=f();function f(){return 42;}}globalThis.result+=':'+typeof f;",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::string("42:undefined"));
}
#[test]
fn block_closure_survives_collection_and_abrupt_exit() {
    let mut vm = JsRuntime::new(JsLimits::default());
    install(
        &mut vm,
        "function make(){done:{let n=42;try{return f;}finally{for(var i=0;i<3000;i++){var garbage={a:i,b:i};}}function f(){return n;}}}var result=make()();",
    );
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    assert!(vm.stats().gc_entries_visited > 0);
}
#[test]
fn annex_instructions_are_forbidden_in_strict_bytecode() {
    let mut program = compile(
        "fixture:annex-verifier",
        "{function f(){}}",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    assert!(
        program.functions[program.entry as usize]
            .code
            .iter()
            .any(|instruction| matches!(instruction, JsInstruction::DeclareAnnexB { .. }))
    );
    let entry = program.entry as usize;
    program.functions[entry].strict = true;
    assert!(matches!(verify_js(&program), Err(JsError::Verification(_))));
}
