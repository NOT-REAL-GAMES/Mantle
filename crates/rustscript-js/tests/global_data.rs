use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn check(source: &str) {
    let program = compile(
        "fixture:global-data.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn existing_writable_global_remains_assignable_when_nonextensible() {
    check(
        "var result=false;globalThis.slot=1;Object.preventExtensions(globalThis);slot=42;result=slot===42;",
    );
}

#[test]
fn global_descriptor_replacement_and_property_order_never_leave_a_stale_slot() {
    check(
        "globalThis.slot=1;globalThis.other=9;var reads=0,writes=0;Object.defineProperty(globalThis,'slot',{get:function(){reads++;return 20;},set:function(v){writes+=v;},configurable:true});slot=2;var first=slot;delete globalThis.slot;globalThis.slot=22;var result=reads===1 && writes===2 && first+slot===42 && other===9;",
    );
}

#[test]
fn global_accessors_can_yield_and_replace_their_descriptor() {
    check(
        "var reads=0;Object.defineProperty(globalThis,'slot',{get:function(){for(var i=0;i<1500;i++){}reads++;Object.defineProperty(globalThis,'slot',{value:22,writable:true,configurable:true});return 20;},configurable:true});var a=slot;var result=a+slot===42 && reads===1;",
    );
}

#[test]
fn lexical_tdz_and_undefined_shadow_global_data() {
    check(
        "globalThis.slot=42;var tdz=false,shadow=false;{try{slot;}catch(e){tdz=e.name==='ReferenceError';}let slot;shadow=slot===undefined;}var result=tdz && shadow && slot===42;",
    );
}
