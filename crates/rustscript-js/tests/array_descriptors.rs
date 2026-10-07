use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn run(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:array-descriptors.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.install(program).unwrap();
    while runtime.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    runtime
}

#[test]
fn every_array_has_a_real_length_descriptor() {
    let vm = run(
        "var result=[[],new Array(3),Array.prototype].every(function(a){var d=Object.getOwnPropertyDescriptor(a,'length');return d.value===a.length && d.writable && !d.enumerable && !d.configurable && Object.getOwnPropertyNames(a).filter(function(k){return k==='length';}).length===1;});",
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn failed_shrink_deletes_descending_and_commits_readonly() {
    let vm = run(
        "var a=[0,1,2,3,4,5];Object.defineProperty(a,'2',{configurable:false});Object.defineProperty(a,'4',{configurable:false});var error;try{Object.defineProperty(a,'length',{value:1,writable:false});}catch(e){error=e.name;}var result=error==='TypeError' && a.length===5 && !(5 in a) && (3 in a) && (2 in a) && !Object.getOwnPropertyDescriptor(a,'length').writable;",
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn sparse_maximum_length_truncation_is_bounded_by_stored_properties() {
    let vm = run(
        "var a=[];a[4294967294]=7;a[4294967295]=8;var before=a.length;Object.defineProperty(a,'length',{value:0});var result=before===4294967295 && a.length===0 && !(4294967294 in a) && a[4294967295]===8;",
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(
        vm.stats().max_job_charged_units < 100_000,
        "{:?}",
        vm.stats()
    );
    assert!(vm.stats().peak_heap_bytes < 2 * 1024 * 1024);
}

#[test]
fn readonly_length_blocks_index_growth_but_not_existing_range() {
    let vm = run(
        "var a=new Array(3);Object.defineProperty(a,'length',{writable:false});a[1]=42;a[3]=99;var error;try{Object.defineProperty(a,'5',{value:5});}catch(e){error=e.name;}var result=a.length===3 && a[1]===42 && !(3 in a) && !(5 in a) && error==='TypeError';",
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn frozen_array_mutators_throw_even_for_sloppy_callers() {
    let vm = run(
        "var a=Object.freeze([1]);var count=0;try{a.push(2);}catch(e){if(e.name==='TypeError')count++;}try{a.pop();}catch(e){if(e.name==='TypeError')count++;}try{Object.freeze([]).pop();}catch(e){if(e.name==='TypeError')count++;}var result=count===3 && a.length===1 && a[0]===1 && Object.isFrozen(a);",
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn strict_super_receiver_uses_the_same_array_rules() {
    let vm = run(
        "class Base{}class Writer extends Base{put(k,v){super[k]=v;}}var a=[0,1,2];Object.defineProperty(a,'1',{configurable:false});var failed=false;try{Writer.prototype.put.call(a,'length',0);}catch(e){failed=e.name==='TypeError';}var result=failed && a.length===2 && !(2 in a);Object.defineProperty(a,'length',{writable:false});try{Writer.prototype.put.call(a,'2',42);result=false;}catch(e){result=result && e.name==='TypeError' && !(2 in a);}",
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
