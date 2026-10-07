use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};
fn runtime(source: &str) -> JsRuntime {
    runtime_with_limits(source, JsLimits::default())
}
fn runtime_with_limits(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:array-methods.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) {
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
}
#[test]
fn reduction_getters_and_callbacks_yield_without_losing_accumulator() {
    let mut vm = runtime(
        "var a=[1,2,3];Object.defineProperty(a,'1',{get:function(){for(var i=0;i<3000;i++){}return 20;}});var result=a.reduce(function(sum,v){for(var i=0;i<3000;i++){}return sum+v;},0);",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Number(24.0));
    assert!(vm.stats().yields > 0);
}
#[test]
fn reduction_follows_inherited_indices_and_live_mutations() {
    let mut vm = runtime(
        "var p={1:20},a=Object.create(p);a.length=4;a[0]=1;a[3]=4;var result=Array.prototype.reduce.call(a,function(s,v,k){if(k===0){a[2]=30;delete a[3];}return s+v;},0);",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Number(51.0));
}
#[test]
fn reduction_resource_failure_is_uncatchable() {
    let mut vm = runtime(
        "var caught=false;try{Array.prototype.reduce.call({length:4294967295},function(a,b){return a;},0);}catch(e){caught=true;}",
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(e) => panic!("unexpected {e:?}"),
            Ok(JsRunResult::Idle) => panic!("expected resource limit"),
            Ok(_) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
#[test]
fn es5_reduce_to_uint32_wraps_before_validation() {
    let mut vm = runtime(
        "var result=Array.prototype.reduce.call({0:42,length:4294967297},function(a,b){return a+b;},0);",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
}

#[test]
fn sort_comparator_and_primitive_callbacks_yield() {
    let mut vm = runtime(
        "var a=[3,1,2];a.sort(function(x,y){for(var i=0;i<3000;i++){}return {valueOf:function(){for(var i=0;i<3000;i++){}return x-y;}};});var result=a.join(',');",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::string("1,2,3"));
    assert!(vm.stats().yields > 0);
}
#[test]
fn sort_preserves_undefined_before_sparse_holes() {
    let mut vm = runtime(
        "var a=new Array(6);a[1]=undefined;a[3]=3;a[5]=1;a.sort(function(a,b){return a-b;});var result=a.length===6 && a[0]===1 && a[1]===3 && a.hasOwnProperty('2') && a[2]===undefined && !a.hasOwnProperty('3') && !a.hasOwnProperty('5');",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
#[test]
fn sort_callback_exception_keeps_original_identity() {
    let mut vm = runtime(
        "var marker={},a=[3,2,1],result=false;try{a.sort(function(){throw marker;});}catch(e){result=e===marker && a.join(',')==='3,2,1';}",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
#[test]
fn sort_merge_scratch_is_bounded_and_comparisons_are_subquadratic() {
    let mut vm = runtime(
        "var a=[],calls=0;for(var i=0;i<512;i++)a.push(512-i);a.sort(function(a,b){calls++;return a-b;});var result=a[0]===1 && a[511]===512 && calls<=512*9;",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(
        vm.stats().max_job_charged_units < 2_000_000,
        "{:?}",
        vm.stats()
    );
}

#[test]
fn sort_infinite_comparator_resource_failure_bypasses_catch_and_finally() {
    let mut vm = runtime_with_limits(
        "var caught=false,finalized=false;try{[2,1].sort(function(){while(true){}});}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(error) => panic!("unexpected error: {error:?}"),
            Ok(JsRunResult::Idle) => panic!("expected resource limit"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert!(vm.stats().max_job_charged_units > 30_000);
}
