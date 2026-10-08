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
fn reduce_does_not_wrap_positive_length_at_the_uint32_boundary() {
    let mut vm = runtime(
        "var marker={},calls=0,result=false,o={0:42,get 1(){throw marker;},length:4294967297};try{Array.prototype.reduce.call(o,function(a,b){calls++;return a+b;},0);}catch(e){result=e===marker && calls===1;}",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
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

#[test]
fn callback_methods_snapshot_length_and_use_guest_getters() {
    for method in ["forEach", "map", "filter", "every", "some"] {
        let source = format!(
            "var calls=0,o={{get length(){{calls++;return {{valueOf:function(){{for(var i=0;i<1500;i++){{}}return 2;}}}};}},get 0(){{for(var i=0;i<1500;i++){{}}return 42;}},1:2}};Array.prototype.{method}.call(o,function(v){{return true;}});var result=calls;"
        );
        let mut vm = runtime(&source);
        finish(&mut vm);
        assert_eq!(vm.get_global("result"), JsValue::Number(1.0), "{method}");
        assert!(vm.stats().yields > 0, "{method}");
    }
}
#[test]
fn callback_methods_use_modern_logical_length_with_actual_array_length_limits() {
    let mut vm = runtime(
        "var o={0:42,4294967296:84,length:4294967297},rejected=false,calls=0;try{Array.prototype.map.call(o,function(x){calls++;return x+1;});}catch(e){rejected=e instanceof RangeError;}var b=Array.prototype.filter.call(o,function(){return true;});var result=rejected && calls===0 && b.length===2 && b[0]===42 && b[1]===84 && Array.prototype.indexOf.call(o,42)===0 && Array.prototype.lastIndexOf.call(o,84)===4294967296;",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
#[test]
fn searches_yield_during_index_getters_and_from_coercion() {
    let mut vm = runtime(
        "var o={length:2,0:1,get 1(){for(var i=0;i<3000;i++){}return 42;}};var from={valueOf:function(){for(var i=0;i<3000;i++){}return 1;}};var result=Array.prototype.indexOf.call(o,42,from)+Array.prototype.lastIndexOf.call(o,42);",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Number(2.0));
    assert!(vm.stats().yields > 0);
}
#[test]
fn empty_search_does_not_coerce_from_index() {
    let mut vm = runtime(
        "var from={valueOf:function(){throw 'unexpected';}};var result=[].indexOf(1,from)===-1 && [].lastIndexOf(1,from)===-1;",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
#[test]
fn map_results_bypass_prototype_setters() {
    let mut vm = runtime(
        "var calls=0;Object.defineProperty(Array.prototype,'0',{set:function(){calls++;},configurable:true});var result,a,b;try{a=[42].map(function(x){return x+1;});b=[42].filter(function(){return true;});}finally{delete Array.prototype[0];}result=calls===0 && a[0]===43 && b[0]===42;",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
#[test]
fn infinite_array_index_getter_is_uncatchably_bounded() {
    let mut vm = runtime_with_limits(
        "var caught=false;try{Array.prototype.indexOf.call({length:1,get 0(){while(true){}}},1);}catch(e){caught=true;}",
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(e) => panic!("{e:?}"),
            Ok(JsRunResult::Idle) => panic!("expected resource termination"),
            Ok(_) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}

#[test]
fn sort_result_conversion_observes_symbol_hint_once_and_keeps_receiver() {
    let mut vm = runtime(
        "var a=[3,1,2],calls=0,conversions=0,good=true; a.sort(function(x,y){calls++; var o={};Object.defineProperty(o,Symbol.toPrimitive,{get:function(){good=good && this===o; return function(h){conversions++;good=good && this===o && h==='number';for(var i=0;i<1500;i++){}return ''+(x-y);};}});return o;});var result=good && calls===conversions && a.join(',')==='1,2,3';",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
}

#[test]
fn sort_result_symbol_rejection_and_nan_stability_remain_intrinsic() {
    let mut vm = runtime(
        "var a=[2,1],calls=0,caught=false;Number=function(){throw 'global';};try{a.sort(function(){calls++;return Symbol();});}catch(e){caught=e instanceof TypeError;}var b=[3,2,1];b.sort(function(){return undefined;});var result=caught && calls===1 && a.join(',')==='2,1' && b.join(',')==='3,2,1';",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
