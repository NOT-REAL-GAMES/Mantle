//! Pinned ES2025 Annex B.3.6 and Test262 INTERPRETING.md host controls.
//! Ordinary Node has no real IsHTMLDDA object; these use the actual branded VM
//! value, never undefined or a JavaScript emulation of the host capability.
use rustscript_js::test262_modern::ModernTest262Runner;
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};
use serde_json::{Value, json};

fn request(source: &str, variant: &str) -> Value {
    let flags = if variant == "raw" {
        vec!["raw"]
    } else {
        vec![]
    };
    let harness = if variant == "raw" {
        vec![]
    } else {
        vec![
            json!({"url":"assert.js","source":""}),
            json!({"url":"sta.js","source":""}),
        ]
    };
    json!({
        "url":"fixture:is-html-dda.js", "source":source, "variant":variant,
        "metadata":{"flags":flags,"features":["IsHTMLDDA"]}, "harness":harness
    })
}
fn report(input: Value) -> Value {
    let mut runner = ModernTest262Runner::start(input.to_string().as_bytes())
        .unwrap_or_else(|error| panic!("{error}"));
    for _ in 0..30_000 {
        if let Some(report) = runner.step() {
            assert!(runner.is_finished());
            return report;
        }
    }
    panic!("bounded IsHTMLDDA case did not finish");
}
fn pass(source: &str) {
    let source = format!(
        "var h=$262.IsHTMLDDA;\n{source}\nif(result!==true)throw new Error('IsHTMLDDA positive control');"
    );
    let report = report(request(&source, "raw"));
    assert_eq!(report["status"], "ok", "{report}\n{source}");
    assert_eq!(report["verdict"]["category"], "pass", "{report}\n{source}");
    assert!(report.get("unsupportedOperations").is_none(), "{report}");
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:is-html-dda-lifetime.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let mut vm = JsRuntime::new(limits);
    let value = vm.create_is_html_dda().unwrap();
    vm.define_global("h", value);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    while vm.run(&mut JsEmptyHost)? != JsRunResult::Idle {}
    Ok(())
}

#[test]
fn host_binding_is_real_mutable_data_and_private_staging_is_removed() {
    let source = r#"
var h=$262.IsHTMLDDA,d=Object.getOwnPropertyDescriptor($262,'IsHTMLDDA');
if(h===undefined||h===null||Object(h)!==h||h()!==null||h('')!==null)
    throw new Error('missing real host object');
if(d.value!==h||!d.writable||!d.configurable||d.enumerable||'get' in d)
    throw new Error('host property descriptor');
if('__mantle262IsHTMLDDA' in globalThis)throw new Error('private hook leaked');
h.answer=42; if(h.answer!==42)throw new Error('object properties');
var key=Symbol('copied'),gets=0;
Object.defineProperty(h,'observed',{enumerable:true,get:function(){gets++;return 9;}});
h[key]=h;
var copy=Object.assign({},null,undefined,h);
if(copy.answer!==42||copy.observed!==9||copy[key]!==h||gets!==1)
    throw new Error('falsy object source was skipped or copied incorrectly');
$262.IsHTMLDDA=17;
if($262.IsHTMLDDA!==17||h()!==null)throw new Error('mutable host binding');
"#;
    for variant in ["sloppy", "strict", "raw"] {
        let value = report(request(source, variant));
        assert_eq!(value["verdict"]["category"], "pass", "{variant}: {value}");
    }
}

#[test]
fn boolean_and_typeof_are_special_without_inheriting_the_brand() {
    pass(
        r#"
var conversions=0;
h[Symbol.toPrimitive]=function(){conversions++;throw 'must not coerce';};
var branch=0;if(h)branch++;while(h)branch++;
var derived=Object.create(h),fake={};fake[Symbol.toStringTag]='undefined';
var flags={};Object.defineProperty(flags,'x',{value:1,writable:h,enumerable:h,configurable:h});
var d=Object.getOwnPropertyDescriptor(flags,'x');
var result=typeof h==='undefined' && !h && Boolean(h)===false &&
    new Boolean(h).valueOf()===false && branch===0 && (h?1:2)===2 &&
    (h&&7)===h && (h||7)===7 && conversions===0 &&
    Boolean(derived)===true && typeof derived==='object' && derived!=null && !(derived==h) &&
    Boolean(fake)===true && typeof fake==='object' &&
    !d.writable && !d.enumerable && !d.configurable;
"#,
    );
}

#[test]
fn loose_nullish_equality_never_coerces_but_other_equality_does() {
    pass(
        r#"
var count=0,marker={},caught=false;
h[Symbol.toPrimitive]=function(){count++;throw marker;};
var nullish=h==null && null==h && h==undefined && undefined==h;
var exact=h!==null && h!==undefined && h!==false && h===h && Object.is(h,h) &&
    !Object.is(h,undefined) && !Object.is(h,null) && !(h!=null) && !(undefined!=h);
if(count!==0)throw new Error('nullish equality coerced');
try{h==0;}catch(e){caught=e===marker;}
var result=nullish && exact && caught && count===1;
"#,
    );
}

#[test]
fn exact_undefined_defaults_keep_the_object() {
    pass(
        r#"
var count=0;
function init(){count++;return 99;}
function f(x=init()){return x;}
var [a=init()]=[h];var {x:b=init()}={x:h};
var result=f(h)===h && a===h && b===h && count===0 &&
    f(undefined)===99 && count===1 && [h].includes(h) &&
    ![h].includes(undefined) && [h].indexOf(h)===0;
"#,
    );
}

#[test]
// The Test262 host contract fixes the no-argument/empty-string return. The
// VM embedder additionally specifies Undefined for other inputs, without
// coercion, and no [[Construct]]; this test checks that chosen host policy.
fn call_apply_bind_and_construct_checks_use_actual_slots() {
    pass(
        r#"
var b=Function.prototype.bind.call(h,null,''),failures=0,coercions=0,prototypeGets=0;
Object.defineProperty(h,'prototype',{get:function(){prototypeGets++;throw 'must not get prototype';}});
var arg={toString:function(){coercions++;return '';},valueOf:function(){coercions++;return 0;}};
if(h(arg)!==undefined)throw new Error('host call coerced an argument');
try{new h();}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)failures++;}
try{Reflect.construct(function(){},[],h);}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)failures++;}
try{new b();}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)failures++;}
var result=Function.prototype.call.call(h,null,'')===null &&
    Function.prototype.apply.call(h,null,[])===null && Reflect.apply(h,null,[''])===null &&
    b()===null && typeof b==='function' && failures===3 && coercions===0 && prototypeGets===0;
"#,
    );
}

#[test]
fn descriptors_accept_callable_falsy_getters_and_setters() {
    pass(
        r#"
var object={};Object.defineProperty(object,'x',{get:h,set:h,configurable:true});
var d=Object.getOwnPropertyDescriptor(object,'x');object.x=42;
var copy={};Object.defineProperties(copy,{y:{get:h,enumerable:true}});
var result=d.get===h && d.set===h && object.x===null && copy.y===null &&
    Reflect.get(object,'x',17)===null && Reflect.set(object,'x',17,23)===true;
"#,
    );
}

#[test]
fn normal_to_primitive_invokes_object_hooks_and_checks_object_results() {
    pass(
        r#"
var hints='',receiver=true;
h[Symbol.toPrimitive]=function(hint){receiver=receiver&&this===h;hints+=hint+',';return hint==='string'?'key':7;};
var n=+h,s=String(h),sum=h+1,o={};o[h]=42;
var conversions=hints==='number,string,default,string,' && receiver;
var invalid={};invalid[Symbol.toPrimitive]=function(){return h;};
var caught=false;try{String(invalid);}catch(e){caught=Object.getPrototypeOf(e)===TypeError.prototype;}
var ordinary={valueOf:function(){return h;},toString:function(){return '12';}};
var result=n===7 && s==='key' && sum===8 && o.key===42 && conversions && caught && +ordinary===12;
"#,
    );
}

#[test]
fn callable_falsy_ordinary_conversion_methods_are_not_skipped() {
    pass(
        r#"
var numeric={valueOf:h,toString:function(){throw 'skipped valueOf';}};
var text={toString:h,valueOf:function(){throw 'skipped toString';}};
var result=+numeric===0 && String(text)==='null';
"#,
    );
}

#[test]
fn array_and_typed_array_callback_admission_does_not_use_typeof() {
    pass(
        r#"
var mapped=['',''].map(h),from=Array.from([''],h),typed=Uint8Array.from([''],h);
var result=mapped.length===2 && mapped[0]===null && mapped[1]===null &&
    from.length===1 && from[0]===null && typed.length===1 && typed[0]===0 &&
    [''].filter(h).length===0 && [''].every(h)===false && [''].some(h)===false &&
    ['', ''].toSorted(h).join('|')==='|';
"#,
    );
}

#[test]
fn json_uses_callability_and_observable_to_json_before_omission() {
    pass(
        r#"
var ordinary=JSON.stringify(h)===undefined && JSON.stringify([h])==='[null]' &&
    JSON.stringify({x:h})==='{}' && JSON.stringify({x:1},h)==='null' &&
    JSON.parse('{"x":1}',h)===null;
var seen='';h.toJSON=function(key){if(this!==h)throw 'receiver';seen+=key;return 7;};
var result=ordinary && JSON.stringify({x:h})==='{"x":7}' && seen==='x';
"#,
    );
}

#[test]
fn iterator_method_that_emulates_undefined_is_called() {
    pass(
        r#"
var source={length:0};source[Symbol.iterator]=h;var errors=0;
try{Array.from(source);}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)errors++;}
try{new Uint8Array(source);}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)errors++;}
try{for(var x of source){throw 'unexpected iteration';}}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)errors++;}
var result=errors===3;
"#,
    );
}

#[test]
fn iterator_result_is_still_an_object_and_done_uses_boolean_semantics() {
    pass(
        r#"
var source={},steps=0,closed=0;source[Symbol.iterator]=function(){return {
    next:function(){steps++;return {value:42,done:h};},
    return:function(){closed++;return {};}
};};
var value=0;for(var x of source){value=x;break;}
h.done=true;
var empty={};empty[Symbol.iterator]=function(){return {next:function(){return h;}};};
var result=value===42 && steps===1 && closed===1 && Array.from(empty).length===0;
"#,
    );
}

#[test]
fn iterator_close_calls_falsy_return_and_preserves_original_throw() {
    pass(
        r#"
var gets=0,source={};source[Symbol.iterator]=function(){return {
    next:function(){return {value:1,done:false};},
    get return(){gets++;return h;}
};};
var normal=false,thrown=false,marker={};
try{for(var x of source){break;}}catch(e){normal=Object.getPrototypeOf(e)===TypeError.prototype;}
try{for(var x of source){throw marker;}}catch(e){thrown=e===marker;}
var destructure=false;try{var [first]=source;}catch(e){destructure=Object.getPrototypeOf(e)===TypeError.prototype;}
var result=normal && thrown && destructure && gets===3;
"#,
    );
}

#[test]
fn generator_delegation_keeps_object_results_and_calls_falsy_abrupt_methods() {
    pass(
        r#"
var iterable={};iterable[Symbol.iterator]=function(){return {
    next:function(){return {done:false,value:1};},return:h,throw:h
};};
function* g(){yield* iterable;}
var a=g(),b=g(),errors=0;a.next();b.next();
try{a.return();}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)errors++;}
try{b.throw();}catch(e){if(Object.getPrototypeOf(e)===TypeError.prototype)errors++;}
h.done=false;h.value=17;
var objectResult={};objectResult[Symbol.iterator]=function(){return {next:function(){return h;}};};
function* delegate(){return yield* objectResult;}
var i=delegate(),same=i.next()===h;h.done=true;h.value=23;var end=i.next();
var result=errors===2 && same && end.done===true && end.value===23;
"#,
    );
}

#[test]
fn explicit_feature_and_host_requirements_admit_only_the_actual_capability() {
    for name in ["IsHTMLDDA", "$262.IsHTMLDDA"] {
        let mut input = request("if($262.IsHTMLDDA()!==null)throw new Error('call');", "raw");
        input["metadata"]["hostRequirements"] = json!([name]);
        let value = report(input);
        assert_eq!(value["verdict"]["category"], "pass", "{value}");
    }
    let mut input = request("0;", "raw");
    input["metadata"]["hostRequirements"] = json!(["IsHTMLDDA", "createRealm"]);
    let value = report(input);
    assert_eq!(value["verdict"]["category"], "unsupported", "{value}");
    assert_eq!(value["missingCapability"], "host");
    assert!(value["message"].as_str().unwrap().ends_with("createRealm"));
}

#[test]
fn unrelated_missing_hosts_remain_unsupported_even_when_caught() {
    for source in [
        "try{$262.createRealm();}catch(e){}",
        "try{$262['eval'+'Script'];}catch(e){}",
        "try{$262.gc();}catch(e){}",
        "try{$262.agent;}catch(e){}",
        "try{$262.AbstractModuleSource;}catch(e){}",
    ] {
        let value = report(request(source, "raw"));
        assert_eq!(value["verdict"]["category"], "unsupported", "{value}");
        assert_eq!(value["missingCapability"], "$262");
    }
}

#[test]
fn parse_negative_precedence_does_not_install_or_run_host_code() {
    for (source, expected) in [("var = ;", "pass"), ("throw 'must not run';", "fail")] {
        let mut input = request(source, "raw");
        input["metadata"]["negative"] = json!({"phase":"parse","type":"SyntaxError"});
        input["metadata"]["hostRequirements"] = json!(["IsHTMLDDA", "createRealm"]);
        let value = report(input);
        assert_eq!(value["verdict"]["category"], expected, "{value}");
        assert_eq!(value["harnessScriptsCompleted"], 0);
        assert_eq!(value["printOutput"], json!([]));
        if expected == "pass" {
            assert_eq!(value["phase"], "test_compile");
        } else {
            assert_eq!(value["parseOnly"], true);
        }
    }
}

#[test]
fn values_are_fresh_per_creation_and_per_realm_without_global_exposure() {
    let mut first = JsRuntime::new(JsLimits::default());
    let mut second = JsRuntime::new(JsLimits::default());
    assert_eq!(first.get_global("$262"), JsValue::Undefined);
    assert_eq!(first.get_global("document"), JsValue::Undefined);
    let a = first.create_is_html_dda().unwrap();
    let b = first.create_is_html_dda().unwrap();
    let c = second.create_is_html_dda().unwrap();
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_ne!(b, c);
    first.define_global("a", a);
    first.define_global("b", b);
    first
        .install(
            compile(
                "fixture:brand-identity.js",
                "var result=a!==b&&!(a==b)&&a==null&&b==null&&a()===null&&b()===null;",
                SourceTrust::TrustedFixture,
            )
            .unwrap(),
        )
        .unwrap();
    finish(&mut first).unwrap();
    assert_eq!(first.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn suspended_property_coercion_keeps_the_branded_object_alive_through_gc() {
    let mut vm = runtime(
        r#"
var result=(function(value){
  h=undefined;
  value[Symbol.toPrimitive]=function(hint){
    for(var i=0;i<3000;i++){}
    if(this!==value||hint!=='number')throw new Error('coercion receiver');
    return 42;
  };
  return +value===42 && typeof value==='undefined' && !value && value()===null;
})(h);
"#,
        JsLimits::default(),
    );
    let before = vm.stats().collections;
    let mut yields = 0;
    loop {
        match vm
            .run(&mut JsEmptyHost)
            .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)))
        {
            JsRunResult::Idle => break,
            JsRunResult::Yielded => {
                yields += 1;
                let pressure = vm.create_object().unwrap();
                vm.define_property(&pressure, "temporary", JsValue::string("x".repeat(132_000)))
                    .unwrap();
            }
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(yields > 0);
    assert!(vm.stats().collections > before);
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn resource_and_cancellation_do_not_run_guest_cleanup_or_erase_global_identity() {
    let source = "var entered=false,caught=false,finalized=false;h[Symbol.toPrimitive]=function(){entered=true;try{while(true){}}catch(e){caught=true;}finally{finalized=true;}};+h;";
    let mut vm = runtime(
        source,
        JsLimits {
            fuel: 50_000,
            ..JsLimits::default()
        },
    );
    let saved = vm.get_global("h");
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("h"), saved);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);

    let mut vm = runtime(source, JsLimits::default());
    let saved = vm.get_global("h");
    let mut entered = false;
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm.get_global("entered") == JsValue::Boolean(true) {
            entered = true;
            break;
        }
    }
    assert!(entered);
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("h"), saved);
}
