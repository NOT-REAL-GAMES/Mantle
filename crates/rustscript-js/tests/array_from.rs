use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:array-from.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn result(source: &str, expected: JsValue) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), expected, "{source}");
}

#[test]
fn metadata_and_intrinsic_fallback_match_array_from() {
    result(
        "var d=Object.getOwnPropertyDescriptor(Array,'from');var a=Array.from.call(()=>0,{0:42,length:1});var result=Array.from.name==='from' && Array.from.length===1 && d.writable && d.configurable && !d.enumerable && Array.isArray(a) && a[0]===42 && a.length===1;",
        JsValue::Boolean(true),
    );
}

#[test]
fn mapper_validation_precedes_input_hooks_but_class_call_failure_is_deferred() {
    result(
        "var reads=0,closed=0,klass=false,invalid=false;var source={get [Symbol.iterator](){reads++;return function(){return {next:function(){return {value:1,done:false};},return:function(){closed++;return {};}};};}};try{Array.from(source,null);}catch(e){invalid=e.name==='TypeError' && reads===0;}try{Array.from(source,class {});}catch(e){klass=e.name==='TypeError' && reads===1 && closed===1;}var result=invalid && klass;",
        JsValue::Boolean(true),
    );
}

#[test]
fn captured_iterator_method_is_called_after_zero_argument_construction() {
    result(
        "var log='',source={},iterator={get next(){log+='N';return function(){log+='D';return {done:true};};}};Object.defineProperty(source,Symbol.iterator,{get:function(){log+='G';return function(){log+='I';if(this!==source || arguments.length!==0)throw 'receiver';return iterator;};},configurable:true});function C(){log+='C'+arguments.length;Object.defineProperty(source,Symbol.iterator,{value:function(){throw 'changed';}});}var a=Array.from.call(C,source);var result=log+':'+a.length+':'+(a instanceof C);",
        JsValue::string("GC0IND:0:true"),
    );
}

#[test]
fn array_like_length_coercion_precedes_construction_and_snapshots_length() {
    result(
        "var log='',source={get length(){log+='L';return {valueOf:function(){log+='V';return 2.9;}};},get 0(){log+='A';source[1]=20;return 10;}};function C(n){log+='C'+n+':'+arguments.length;source.length=0;}var a=Array.from.call(C,source,function(v,k){log+='M'+k;return v+k;});var result=log+':'+a[0]+':'+a[1]+':'+a.length;",
        JsValue::string("LVC2:1AM0M1:10:21:2"),
    );
}

#[test]
fn array_like_lengths_keep_safe_integer_range_and_intrinsic_array_limits() {
    for (length, expected) in [
        ("-1", "0"),
        ("NaN", "0"),
        ("3.9", "3"),
        ("4294967296", "4294967296"),
        ("Infinity", "9007199254740991"),
    ] {
        result(
            &format!(
                "var marker={{}},seen;function C(n){{seen=n;throw marker;}}try{{Array.from.call(C,{{length:{length}}});}}catch(e){{if(e!==marker)throw e;}}var result=''+seen;"
            ),
            JsValue::string(expected),
        );
    }
    result(
        "var got=false,read=false;try{Array.from.call(null,{length:4294967296,get 0(){read=true;return 1;}});}catch(e){got=e.name==='RangeError';}var result=got && !read;",
        JsValue::Boolean(true),
    );
}

#[test]
fn own_data_definition_bypasses_inherited_and_replaces_configurable_properties() {
    for iterable in [false, true] {
        let input = if iterable { "[42]" } else { "{0:42,length:1}" };
        result(
            &format!(
                "var poisoned=0;function C(){{Object.defineProperty(this,'0',{{value:1,writable:false,configurable:true}});this.length=0;Object.preventExtensions(this);}}Object.defineProperty(C.prototype,'0',{{set:function(v){{poisoned++;throw 'setter';}},configurable:true}});var a=Array.from.call(C,{input});var d=Object.getOwnPropertyDescriptor(a,'0');var result=a[0]===42 && a.length===1 && poisoned===0 && d.writable && d.enumerable && d.configurable;"
            ),
            JsValue::Boolean(true),
        );
        result(
            &format!(
                "var poisoned=0;function C(){{}}Object.defineProperty(C.prototype,'0',{{set:function(v){{poisoned++;throw 'setter';}}}});var a=Array.from.call(C,{input});var result=a[0]===42 && poisoned===0 && Object.getOwnPropertyDescriptor(a,'0').value===42;"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn definition_failures_close_unfinished_iterator_and_preserve_the_original_error() {
    for constructor in [
        "function C(){Object.defineProperty(this,'0',{value:1,writable:true,configurable:false});}",
        "function C(){Object.preventExtensions(this);}",
        "function C(){return new String('x');}",
        "function C(){var a=[];Object.defineProperty(a,'length',{writable:false});return a;}",
    ] {
        result(
            &format!(
                "var closed=0,caught=false;var source={{next:function(){{return {{value:42,done:false}};}},return:function(){{closed++;throw 'close';}}}};source[Symbol.iterator]=function(){{return this;}};{constructor}try{{Array.from.call(C,source);}}catch(e){{caught=e.name==='TypeError';}}var result=caught && closed===1;"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn mapped_arguments_result_definitions_update_parameter_cells() {
    result(
        "function f(a){var destination=arguments;function C(){return destination;}var output=Array.from.call(C,[42]);return a+':'+output[0]+':'+output.length;}var result=f(1);",
        JsValue::string("42:42:1"),
    );
}

#[test]
fn mapper_receives_exact_arguments_and_code_point_values() {
    result(
        r#"var receiver={},log='';var a=Array.from('A\ud83d\ude00\ud800',function(value,index){'use strict';log+=(this===receiver)+':'+arguments.length+':'+index+':'+value.length+';';return value;},receiver);var result=log+':'+a.length+':'+a[1].length+':'+a[2].charCodeAt(0);"#,
        JsValue::string("true:2:0:1;true:2:1:2;true:2:2:1;:3:2:55296"),
    );
}

#[test]
fn step_failures_never_close_and_final_length_set_follows_exhaustion() {
    for next in [
        "function(){throw marker;}",
        "function(){return {get done(){throw marker;}};}",
        "function(){return {done:false,get value(){throw marker;}};}",
    ] {
        result(
            &format!(
                "var marker={{}},closed=0,caught=false;var source={{next:{next},return:function(){{closed++;return {{}};}}}};source[Symbol.iterator]=function(){{return this;}};try{{Array.from(source);}}catch(e){{caught=e===marker;}}var result=caught && closed===0;"
            ),
            JsValue::Boolean(true),
        );
    }
    result(
        "var marker={},closed=0,calls=0,seen;function C(){Object.defineProperty(this,'length',{set:function(v){seen=v;throw marker;}});}var source={next:function(){return ++calls===1?{value:42,done:false}:{done:true};},return:function(){closed++;return {};}};source[Symbol.iterator]=function(){return this;};var caught=false;try{Array.from.call(C,source);}catch(e){caught=e===marker;}var result=caught && seen===1 && calls===2 && closed===0;",
        JsValue::Boolean(true),
    );
}

#[test]
fn mapper_throw_location_and_identity_survive_failing_close() {
    let source = "var marker={};\nvar source={next:function(){return {value:42,done:false};},get return(){throw 'close';}};source[Symbol.iterator]=function(){return this;};\nfunction mapper(){\n throw marker;\n}\nArray.from(source,mapper);";
    let mut vm = runtime(source, JsLimits::default());
    match finish(&mut vm).unwrap_err() {
        JsError::Exception {
            value,
            source_url,
            location,
        } => {
            assert_eq!(value, vm.get_global("marker"));
            assert_eq!(source_url, "fixture:array-from.js");
            assert_eq!(location.line, 4);
        }
        error => panic!("unexpected {error:?}"),
    }
}

#[test]
fn constructor_mapper_and_length_setter_survive_yields_and_collection() {
    let source = "var value=0,finished=0;function waste(){for(var j=0;j<2000;j++){var temporary={a:j,b:j,c:j};}}function C(){waste();Object.defineProperty(this,'length',{set:function(n){waste();finished=n;}});}var source={next:function(){waste();return value<2?{value:++value,done:false}:{done:true};}};source[Symbol.iterator]=function(){return this;};var a=Array.from.call(C,source,function(n){waste();return Array.from([n],function(x){return x+20;})[0];});var result=a[0]+a[1];";
    let mut vm = runtime(source, JsLimits::default());
    let collections = vm.stats().collections;
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Number(43.0));
    assert_eq!(vm.get_global("finished"), JsValue::Number(2.0));
    assert!(vm.stats().collections > collections);
    assert!(vm.stats().yields > 0);
}

#[test]
fn fatal_resources_and_cancellation_bypass_iterator_close_and_guest_cleanup() {
    let prefix = "var closed=false,finalized=false,caught=false,entered=false;var source={next:function(){return {value:42,done:false};},return:function(){closed=true;return {};}};source[Symbol.iterator]=function(){return this;};";
    for (mapper, limits, expected_resource) in [
        (
            "function(){entered=true;while(true){}}",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
            "fuel",
        ),
        (
            "function(){entered=true;return {payload:42};}",
            JsLimits {
                heap_bytes: 1024 * 1024,
                ..JsLimits::default()
            },
            "heap",
        ),
    ] {
        let source = format!(
            "{prefix}try{{Array.from(source,{mapper});}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(&source, limits);
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(message) => assert!(message.contains(expected_resource), "{message}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        for name in ["closed", "finalized", "caught"] {
            assert_eq!(vm.get_global(name), JsValue::Boolean(false), "{name}");
        }
    }
    let source = format!(
        "{prefix}try{{Array.from(source,function(){{entered=true;while(true){{}}}});}}catch(e){{caught=true;}}finally{{finalized=true;}}"
    );
    let mut vm = runtime(&source, JsLimits::default());
    while vm.get_global("entered") != JsValue::Boolean(true) {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    }
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    for name in ["closed", "finalized", "caught"] {
        assert_eq!(vm.get_global(name), JsValue::Boolean(false), "{name}");
    }
}
