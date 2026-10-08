use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let mut vm = JsRuntime::new(limits);
    vm.install(
        compile(
            "fixture:math-coercion.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        match vm.run(&mut JsEmptyHost)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    if let Err(error) = finish(&mut vm) {
        panic!("{}", vm.describe_error(&error));
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    vm
}

#[test]
fn all_unary_methods_convert_only_the_first_argument_with_number_hint() {
    check(
        r#"
var names=['abs','floor','ceil','round','trunc','sqrt','sin','cos','tan','asin','acos','atan','exp','log','log10','sign'],result=true;
for(var i=0;i<names.length;i++){var name=names[i],calls='',o={};o[Symbol.toPrimitive]=function(h){calls+=h;return 0.5;};
var expected=Math[name](0.5),actual=Math[name](o,Symbol('ignored'),{valueOf:function(){throw 'unused';}});
result=result && calls==='number' && (actual===expected || actual!==actual&&expected!==expected);}
"#,
    );
}

#[test]
fn binary_math_converts_left_to_right_and_ignores_surplus_arguments() {
    check(
        r#"
var names=['pow','atan2'],result=true;
for(var i=0;i<names.length;i++){var log='',a={},b={};a[Symbol.toPrimitive]=function(h){log+='a'+h;return 2;};b[Symbol.toPrimitive]=function(h){log+='b'+h;return 3;};
var actual=Math[names[i]](a,b,Symbol('ignored'));result=result && actual===Math[names[i]](2,3) && log==='anumberbnumber';}
"#,
    );
}

#[test]
fn min_and_max_convert_all_arguments_even_after_nan() {
    check(
        r#"
var names=['min','max'],result=true;
for(var i=0;i<names.length;i++){var log='',a={},b={},c={};a[Symbol.toPrimitive]=function(){log+='a';return NaN;};b[Symbol.toPrimitive]=function(){log+='b';return 2;};c[Symbol.toPrimitive]=function(){log+='c';return 3;};
var actual=Math[names[i]](a,b,c);result=result && actual!==actual && log==='abc';}
"#,
    );
}

#[test]
fn a_symbol_after_nan_still_throws_for_all_argument_consumers() {
    check(
        r#"
var n=0;try{Math.min(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}try{Math.max(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}
try{Math.pow(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}try{Math.atan2(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}var result=n===4;
"#,
    );
}

#[test]
fn random_never_coerces_arguments() {
    check(
        r#"
var touched=false,bad={};bad[Symbol.toPrimitive]=function(){touched=true;throw 'unused';};var value=Math.random(Symbol(),bad);var result=!touched && value>=0 && value<1;
"#,
    );
}

#[test]
fn missing_arguments_and_zero_argument_minmax_keep_intrinsic_defaults() {
    check(
        r#"
var a=Math.abs(),p=Math.pow(2),t=Math.atan2(2);var result=a!==a && p!==p && t!==t && Math.min()===Infinity && Math.max()===-Infinity && Math.abs(undefined)!==Math.abs(undefined);
"#,
    );
}

#[test]
fn ordinary_number_conversion_getters_and_fallback_order_are_observable() {
    check(
        r#"
var log='',o={get valueOf(){log+='v';return function(){log+='V';return {};};},get toString(){log+='s';return function(){log+='S';return '-3';};}};
var result=Math.abs(o)===3 && log==='vVsS';
"#,
    );
}

#[test]
fn conversion_is_intrinsic_and_captured_math_function_survives_mutation() {
    check(
        r#"
var f=Math.pow,log='',a={},b={};a[Symbol.toPrimitive]=function(h){log+='a';Math.pow=function(){throw 'changed';};Number=function(){throw 'global Number';};return 2;};b[Symbol.toPrimitive]=function(h){log+='b';return 3;};
var result=f(a,b)===8 && log==='ab';
"#,
    );
}

#[test]
fn abrupt_conversion_preserves_identity_and_skips_later_arguments() {
    check(
        r#"
var marker={},a={},b={},log='',result=false;a[Symbol.toPrimitive]=function(){log+='a';throw marker;};b[Symbol.toPrimitive]=function(){log+='b';return 2;};
try{Math.max(a,b);}catch(e){result=e===marker && log==='a';}
var c={};Object.defineProperty(c,Symbol.toPrimitive,{get:function(){throw marker;}});try{Math.abs(c);}catch(e){result=result && e===marker;}
"#,
    );
}

#[test]
fn a_late_throw_after_nan_remains_observable() {
    check(
        r#"
var marker={},late={},calls=0,result=false;late[Symbol.toPrimitive]=function(){calls++;throw marker;};
try{Math.min(NaN,late);}catch(e){result=e===marker && calls===1;}
"#,
    );
}

#[test]
fn private_argument_storage_ignores_poisoned_numeric_array_prototypes() {
    check(
        r#"
var calls='',a={},b={};a[Symbol.toPrimitive]=function(){calls+='a';return 7;};b[Symbol.toPrimitive]=function(){calls+='b';return 2;};
Object.defineProperty(Array.prototype,'0',{configurable:true,get:function(){throw 'scratch get';},set:function(){throw 'scratch set';}});
Object.defineProperty(Array.prototype,'1',{configurable:true,get:function(){throw 'scratch get';},set:function(){throw 'scratch set';}});
var value=Math.min(a,b);delete Array.prototype[0];delete Array.prototype[1];var result=value===2 && calls==='ab';
"#,
    );
}

#[test]
fn nested_math_calls_keep_conversion_state_separate() {
    check(
        r#"
var log='',a={},b={},inner={};inner[Symbol.toPrimitive]=function(){log+='i';return 4;};a[Symbol.toPrimitive]=function(){log+='a';return Math.sqrt(inner);};b[Symbol.toPrimitive]=function(){log+='b';return 3;};
var result=Math.pow(a,b)===8 && log==='aib';
"#,
    );
}

#[test]
fn boxed_symbols_throw_unless_their_primitive_hook_is_overridden() {
    check(
        r#"
var o=Object(Symbol()),n=0;try{Math.abs(o);}catch(e){if(e instanceof TypeError)n++;}
Object.defineProperty(o,Symbol.toPrimitive,{value:function(h){return h==='number'?-9:99;}});var result=n===1 && Math.abs(o)===9;
"#,
    );
}

#[test]
fn yielding_callbacks_and_gc_preserve_all_pending_math_arguments() {
    let vm = check(
        r#"
var a={},b={},log='';a[Symbol.toPrimitive]=function(h){
    for(var i=0;i<2500;i++){var garbage={text:'x'.repeat(128)};}
    log+='a';return 7;
};b[Symbol.toPrimitive]=function(h){log+='b';return 2;};
var result=Math.min(a,b)===2 && log==='ab';
"#,
    );
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > 1);
}
#[test]
fn math_conversion_resource_exhaustion_is_fatal_not_catchable() {
    let mut vm = runtime(
        r#"
var caught=false,a={};a[Symbol.toPrimitive]=function(){while(true){}};
try{Math.max(NaN,a);}catch(e){caught=true;}finally{caught=true;}
"#,
        JsLimits {
            fuel: 50000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
#[test]
fn primitive_symbol_math_error_points_to_the_authored_callsite() {
    let mut vm = runtime(
        "var symbol=Symbol();\nMath.abs(symbol);",
        JsLimits::default(),
    );
    let error = finish(&mut vm).unwrap_err();
    assert!(
        matches!(error,JsError::Exception{ref source_url,location,..} if source_url=="fixture:math-coercion.js" && location.line==2)
    );
}
