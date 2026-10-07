use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:content-builtins.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(limits);
    runtime.install(program).unwrap();
    runtime
}
#[test]
fn content_builtins_guest_callbacks_yield_and_keep_state() {
    let mut vm = runtime(
        "var target={set x(v){for(var i=0;i<5000;i++){}globalThis.seen=v;}};Object.assign(target,{get x(){for(var i=0;i<5000;i++){}return 42;}});var result=seen;",
        JsLimits::default(),
    );
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    assert!(vm.stats().yields > 0);
}
#[test]
fn huge_padding_rejects_before_output_allocation_and_is_uncatchable() {
    let mut vm = runtime(
        "var caught=false;try{'x'.padStart(1000000000,'!');}catch(e){caught=true;}",
        JsLimits::default(),
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(e) => panic!("wrong error {e:?}"),
            Ok(JsRunResult::Idle) => panic!("expected resource rejection"),
            Ok(_) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert!(vm.stats().peak_heap_bytes < 2 * 1024 * 1024);
}
#[test]
fn expanding_replacement_obeys_heap_limit() {
    let mut vm = runtime(
        "var source='x'.repeat(4096);var replacement='a'.repeat(4096);var caught=false;try{source.replaceAll('x',replacement);}catch(e){caught=true;}",
        JsLimits {
            heap_bytes: 2 * 1024 * 1024,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(e) => panic!("wrong error {e:?}"),
            Ok(JsRunResult::Idle) => panic!("expected resource rejection"),
            Ok(_) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
#[test]
fn custom_regexp_execution_is_an_explicit_unsupported_error() {
    let mut vm = runtime(
        "var re=/x/g;re.exec=function(){return null;};var result;try{'x'.replaceAll(re,'y');}catch(e){result=e.message;}",
        JsLimits::default(),
    );
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(
        vm.get_global("result"),
        JsValue::string("custom regexp exec in replaceAll is not supported")
    );
}

#[test]
fn regexp_dispatch_is_checked_after_guest_coercion() {
    for source in [
        "var re=/x/g;var receiver={toString:function(){re.exec=function(){return null;};return 'x';}};var result;try{String.prototype.replaceAll.call(receiver,re,'y');}catch(e){result=e.message;}",
        "var re=/x/g;var replacement={toString:function(){re.exec=function(){return null;};return 'y';}};var result;try{'x'.replaceAll(re,replacement);}catch(e){result=e.message;}",
    ] {
        let mut vm = runtime(source, JsLimits::default());
        while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
        assert_eq!(
            vm.get_global("result"),
            JsValue::string("custom regexp exec in replaceAll is not supported")
        );
    }
}

#[test]
fn regexp_last_index_reconfiguration_is_checked_after_coercion() {
    let mut vm = runtime(
        "var re=/x/g;var replacement={toString:function(){Object.defineProperty(re,'lastIndex',{writable:false});return 'y';}};var result;try{'x'.replaceAll(re,replacement);}catch(e){result=e.name;}",
        JsLimits::default(),
    );
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::string("TypeError"));
}
