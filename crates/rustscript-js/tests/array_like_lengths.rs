use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:array-like-lengths.js", source, limits)
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    vm
}

#[test]
fn searches_return_exact_safe_integer_indices_without_dense_admission() {
    let vm = check(
        r#"
var M=9007199254740991,o={length:M};o[M-2]='first';o[M-1]='last';
var result=Array.prototype.indexOf.call(o,'first',M-3)===M-2 &&
 Array.prototype.indexOf.call(o,'last',-1)===M-1 &&
 Array.prototype.lastIndexOf.call(o,'last')===M-1 &&
 Array.prototype.lastIndexOf.call(o,'first',M-2)===M-2 &&
 Array.prototype.indexOf.call(o,'absent',M)===-1 &&
 Array.prototype.lastIndexOf.call(o,'absent',-M-1)===-1;
"#,
    );
    assert!(vm.stats().instructions < 10_000, "{:?}", vm.stats());
}

#[test]
fn length_clamps_infinity_and_numbers_above_max_safe_integer_instead_of_wrapping() {
    check(
        r#"
var M=9007199254740991,lengths=[Infinity,1e100,M+1,M,4294967297],ok=true;
for(var i=0;i<lengths.length;i++){
 var end=i===4?4294967296:M-1,o={length:lengths[i]};o[end]=42;
 ok=ok && Array.prototype.indexOf.call(o,42,end)===end && Array.prototype.lastIndexOf.call(o,42)===end;
}
var result=ok;
"#,
    );
}

#[test]
fn length_snapshot_precedes_from_index_coercion_and_later_mutation() {
    check(
        r#"
var M=9007199254740991,log='',o={get length(){log+='L';return {[Symbol.toPrimitive]:function(h){log+=h;return M;}};}};
var from={[Symbol.toPrimitive]:function(h){log+='F'+h;Object.defineProperty(o,'length',{value:0,configurable:true});o[M-1]=42;return -1;}};
var n=Array.prototype.indexOf.call(o,42,from);
var result=n===M-1 && log==='LnumberFnumber' && o.length===0;
"#,
    );
}

#[test]
fn empty_search_lengths_skip_from_index_conversion() {
    check(
        r#"
var bad={get [Symbol.toPrimitive](){throw 'from';}},lengths=[undefined,null,false,NaN,-Infinity,-1,-0,0,0.9],ok=true;
for(var i=0;i<lengths.length;i++){
 var o={get 0(){throw 'index';},length:lengths[i]};
 ok=ok && Array.prototype.indexOf.call(o,1,bad)===-1 && Array.prototype.lastIndexOf.call(o,1,Symbol('from'))===-1 && Array.prototype.includes.call(o,1,bad)===false;
}
var result=ok;
"#,
    );
}

#[test]
fn from_index_fraction_and_infinity_are_normalized_without_narrowing() {
    check(
        r#"
var M=9007199254740991,o={length:M,0:7};o[M-1]=42;
var result=Array.prototype.indexOf.call(o,42,-1.9)===M-1 && Array.prototype.lastIndexOf.call(o,42,-1.9)===M-1 &&
 Array.prototype.indexOf.call(o,42,Infinity)===-1 && Array.prototype.lastIndexOf.call(o,42,-Infinity)===-1 &&
 Array.prototype.indexOf.call(o,7,-Infinity)===0 && Array.prototype.lastIndexOf.call(o,7,NaN)===0 &&
 Array.prototype.indexOf.call(o,7,-0.9)===0 && Array.prototype.lastIndexOf.call(o,7,-0.9)===0;
"#,
    );
}

#[test]
fn searches_read_live_inherited_high_indices_and_keep_equality_distinctions() {
    check(
        r#"
var M=9007199254740991,p={},log='';Object.defineProperty(p,String(M-1),{get:function(){log+='G';return NaN;}});
var o=Object.create(p);o.length=M;
var result=Array.prototype.indexOf.call(o,NaN,M-1)===-1 && Array.prototype.lastIndexOf.call(o,NaN,0)===-1 &&
 Array.prototype.includes.call(o,NaN,M-1)===true && log==='GG';
"#,
    );
}

#[test]
fn length_errors_precede_from_coercion_and_keep_guest_exception_identity() {
    check(
        r#"
var marker={},log='',a={get length(){log+='L';throw marker;}},from={valueOf:function(){log+='F';throw 'from';}},first=false,second=false;
try{Array.prototype.indexOf.call(a,1,from);}catch(e){first=e===marker;}
try{Array.prototype.lastIndexOf.call({length:Symbol('length')},1,from);}catch(e){second=e instanceof TypeError;}
var result=first && second && log==='L';
"#,
    );
}

#[test]
fn reduce_right_starts_at_the_full_high_index_and_stops_on_callback_throw() {
    check(
        r#"
var M=9007199254740991,marker={},o={length:M},calls=0,observed=false;o[M-1]=42;
try{Array.prototype.reduceRight.call(o,function(a,v,k,r){calls++;observed=a===7 && v===42 && k===M-1 && r===o;throw marker;},7);}catch(e){var result=e===marker && observed && calls===1;}
"#,
    );
}

#[test]
fn unseeded_reduce_right_reads_first_live_value_before_the_next_callback() {
    check(
        r#"
var M=9007199254740991,marker={},log='',o={length:M};
Object.defineProperty(o,String(M-1),{get:function(){log+='A';o[M-2]=5;return 10;}});
try{Array.prototype.reduceRight.call(o,function(a,v,k,r){log+='C';if(a!==10 || v!==5 || k!==M-2 || r!==o)throw 'wrong';throw marker;});}catch(e){var result=e===marker && log==='AC';}
"#,
    );
}

#[test]
fn reductions_validate_callbacks_after_length_coercion_and_before_index_access() {
    check(
        r#"
var log='',o={get length(){log+='L';return {valueOf:function(){log+='N';return 9007199254740991;}};}};
Object.defineProperty(o,'9007199254740990',{get:function(){log+='I';throw 'index';}});
var rejected=false;try{Array.prototype.reduceRight.call(o,null,1);}catch(e){rejected=e instanceof TypeError;}
var result=rejected && log==='LN';
"#,
    );
}

#[test]
fn sparse_callbacks_visit_safe_integer_keys_and_reconsider_mutations() {
    let vm = check(
        r#"
var M=9007199254740991,o={length:M,0:1},log='';o[M-3]=3;o[M-1]=9;o['01']='bad';o['1.0']='bad';o[Symbol('2')]='bad';
var a=Array.prototype.filter.call(o,function(v,k,r){log+=k+':'+v+';';if(k===0){delete o[M-1];o[M-2]=4;}return r===o;});
var result=a.length===3 && a[0]===1 && a[1]===3 && a[2]===4 && log==='0:1;9007199254740988:3;9007199254740989:4;';
"#,
    );
    assert!(vm.stats().instructions < 20_000, "{:?}", vm.stats());
}

#[test]
fn short_circuit_callbacks_use_large_lengths_without_visiting_later_getters() {
    check(
        r#"
var M=9007199254740991,o={length:M,0:42},calls=0;
Object.defineProperty(o,String(M-1),{get:function(){throw 'late';}});
var yes=Array.prototype.some.call(o,function(v,k,r){calls++;return v===42 && k===0 && r===o;});
var no=Array.prototype.every.call(o,function(){calls++;return false;});
var result=yes && !no && calls===2;
"#,
    );
}

#[test]
fn map_distinguishes_valid_sparse_array_length_from_invalid_array_allocation() {
    check(
        r#"
var o={length:4294967295};o[4294967294]=7;var calls=0;
var a=Array.prototype.map.call(o,function(v,k,r){calls++;return v+k-4294967294;});
var rejected=false;try{Array.prototype.map.call({length:4294967296},function(){calls++;});}catch(e){rejected=e instanceof RangeError;}
var result=a.length===4294967295 && a[4294967294]===7 && !Object.hasOwn(a,'0') && calls===1 && rejected;
"#,
    );
}

#[test]
fn push_accepts_full_logical_length_and_checks_safe_integer_overflow_before_writes() {
    check(
        r#"
var M=9007199254740991,o={length:M-1},value={};
var n=Array.prototype.push.call(o,value),writes=0,p={get length(){return M;},set length(v){writes++;}};
Object.defineProperty(p,String(M),{set:function(){writes++;}});
var rejected=false;try{Array.prototype.push.call(p,1);}catch(e){rejected=e instanceof TypeError;}
var result=n===M && o.length===M && o[M-1]===value && rejected && writes===0;
"#,
    );
}

#[test]
fn no_argument_push_still_sets_normalized_length_and_observes_its_setter() {
    check(
        r#"
var M=9007199254740991,log='',seen,o={get length(){log+='L';return {[Symbol.toPrimitive]:function(h){log+=h;return Infinity;}};},set length(v){log+='S';seen=v;}};
var result=Array.prototype.push.call(o)===M && seen===M && log==='LnumberS';
"#,
    );
}

#[test]
fn push_uses_captured_length_and_observes_index_setters_before_final_length() {
    check(
        r#"
var M=9007199254740991,log='',o={get length(){log+='L';return M-2;},set length(v){log+='Z';if(v!==M)throw 'length';}};
Object.defineProperty(o,String(M-2),{set:function(v){log+='A'+v;Object.defineProperty(o,String(M-1),{set:function(v){log+='B'+v;},configurable:true});}});
var n=Array.prototype.push.call(o,'x','y');var result=n===M && log==='LAxByZ';
"#,
    );
}

#[test]
fn push_on_maximal_real_array_retains_the_property_before_length_range_error() {
    check(
        r#"
var a=[];a.length=4294967295;var rejected=false;
try{Array.prototype.push.call(a,'tail');}catch(e){rejected=e instanceof RangeError;}
var result=rejected && a.length===4294967295 && a['4294967295']==='tail' && Object.hasOwn(a,'4294967295');
"#,
    );
}

#[test]
fn native_mutators_near_the_end_only_touch_the_needed_high_indices() {
    check(
        r#"
var M=9007199254740991,o={length:M};o[M-1]=42;
var popped=Array.prototype.pop.call(o),p={length:M-1};p[M-2]='x';
var tail=Array.prototype.slice.call(p,-1);var before=p.length;var n=Array.prototype.unshift.call(p);
var result=popped===42 && o.length===M-1 && !Object.hasOwn(o,String(M-1)) && tail.length===1 && tail[0]==='x' && n===before && p.length===before;
"#,
    );
}

#[test]
fn apply_reads_length_then_indices_as_a_list_and_never_requests_an_iterator() {
    check(
        r#"
var log='',source={get length(){log+='L';return {valueOf:function(){log+='N';return 3;}};},get 0(){log+='A';return 1;},get 1(){log+='B';return 2;},get 2(){log+='C';return 3;},get [Symbol.iterator](){throw 'iterator';}};
function f(){log+='F';return this===source && arguments.length===3 && arguments[0]===1 && arguments[2]===3;}
var result=f.apply(source,source) && log==='LNABCF';
"#,
    );
}

#[test]
fn huge_apply_length_does_not_replace_an_immediate_index_exception_with_dense_admission() {
    check(
        r#"
var marker={},log='',source={get length(){log+='L';return 9007199254740991;},get 0(){log+='I';throw marker;}},called=false;
function f(){called=true;}
try{f.apply(null,source);}catch(e){var result=e===marker && log==='LI' && !called;}
"#,
    );
}

#[test]
fn pending_high_index_search_keeps_values_across_yields_and_collection() {
    let mut vm = runtime(
        r#"
var M=9007199254740991,wanted={},o={length:M},calls=0;
Object.defineProperty(o,String(M-1),{get:function(){for(var i=0;i<3000;i++){var garbage={i:i};}calls++;return wanted;}});
var from={valueOf:function(){for(var i=0;i<3000;i++){var garbage={i:i};}return -1;}};
var result=Array.prototype.indexOf.call(o,wanted,from)===M-1 && calls===1;
"#,
        JsLimits::default(),
    );
    let initial = vm.stats().collections;
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > initial);
}

#[test]
fn apply_list_roots_values_that_only_survive_inside_pending_private_storage() {
    let mut vm = runtime(
        r#"
var source={length:2,get 0(){return {marker:42};},get 1(){for(var i=0;i<3000;i++){var garbage={i:i};}return 7;}};
function f(a,b){return a.marker===42 && b===7;}
var result=f.apply(null,source);
"#,
        JsLimits::default(),
    );
    let initial = vm.stats().collections;
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > initial);
}

#[test]
fn high_index_guest_getter_errors_retain_authored_source_origin() {
    for url in ["fixture:array-length-origin.js", "rustscript:builtin"] {
        let source = "var marker={},o={length:9007199254740991};\nObject.defineProperty(o,'9007199254740990',{get:function(){\n throw marker;\n}});\nArray.prototype.indexOf.call(o,1,-1);";
        let mut vm = runtime_at(url, source, JsLimits::default());
        match finish(&mut vm).unwrap_err() {
            JsError::Exception {
                value,
                location,
                source_url,
                ..
            } => {
                assert_eq!(value, vm.get_global("marker"));
                assert_eq!(location.line, 3);
                assert_eq!(source_url, url);
            }
            error => panic!("unexpected {error:?}"),
        }
    }
}

#[test]
fn large_length_algorithms_meter_guest_work_without_entering_cleanup() {
    for operation in [
        "Array.prototype.indexOf.call({length:9007199254740991,get 0(){entered=true;while(true){}}},1)",
        "Array.prototype.reduceRight.call({length:9007199254740991,9007199254740990:1},function(a,b){entered=true;while(true){}},0)",
    ] {
        let source = format!(
            "var entered=false,caught=false,finalized=false;try{{{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
        );
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(message) => assert!(message.contains("fuel"), "{message}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}

#[test]
fn huge_apply_materialization_is_bounded_without_catchable_failure_or_invocation() {
    let mut vm = runtime(
        "var source={length:9007199254740991},entered=false,called=false,caught=false,finalized=false;function f(){called=true;}try{entered=true;f.apply(null,source);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("called"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn cancellation_discards_an_active_high_index_getter_and_pending_algorithm() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false,o={length:9007199254740991};Object.defineProperty(o,'9007199254740990',{get:function(){entered=true;while(true){}}});try{Array.prototype.lastIndexOf.call(o,1);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    while vm.get_global("entered") != JsValue::Boolean(true) {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    }
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}
