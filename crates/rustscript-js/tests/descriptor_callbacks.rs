use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:descriptor-callbacks.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(limits);
    runtime.install(program).unwrap();
    runtime
}
fn result(source: &str) -> JsValue {
    let mut runtime = runtime(source, JsLimits::default());
    loop {
        match runtime.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => return runtime.get_global("result"),
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", runtime.describe_error(&error)),
        }
    }
}

#[test]
fn descriptor_fields_and_key_coercion_follow_observable_order() {
    assert_eq!(
        result(
            r#"
            var trace = '';
            var target = {};
            var property = {toString:function(){trace+='k';return 'answer';}};
            var descriptor = {
                get enumerable(){trace+='e';return {};},
                get configurable(){trace+='c';return 1;},
                get value(){trace+='v';return 42;},
                get writable(){trace+='w';return '';}
            };
            Object.defineProperty(target, property, descriptor);
            var actual = Object.getOwnPropertyDescriptor(target, 'answer');
            var result = trace === 'kecvw' && actual.value === 42 &&
                actual.enumerable && actual.configurable && !actual.writable;
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn invalid_accessors_stop_before_reading_later_fields() {
    assert_eq!(
        result(
            r#"
            var trace = '';
            var ok = false;
            try { Object.defineProperty({}, 'x', {
                get get(){trace+='g';return 1;},
                get set(){trace+='s';return undefined;}
            }); } catch(e) { ok = e instanceof TypeError; }
            var target = {};
            try { Object.defineProperty(target, 'x', {
                get value(){trace+='v';return 1;},
                get get(){trace+='G';return function(){};},
                get set(){trace+='S';return undefined;}
            }); ok = false; } catch(e) { ok = ok && e instanceof TypeError; }
            var result = ok && trace === 'gvGS' && !('x' in target);
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn inherited_fields_are_observed_after_prior_getter_mutations() {
    assert_eq!(
        result(
            r#"
            var descriptor;
            var prototype = {
                get enumerable(){delete descriptor.value; descriptor.writable = true; return true;},
                get value(){return 42;}
            };
            descriptor = Object.create(prototype);
            Object.defineProperty(descriptor, 'value', {value: 9, configurable: true});
            var target = {};
            Object.defineProperty(target, 'x', descriptor);
            var d = Object.getOwnPropertyDescriptor(target, 'x');
            var result = target.x === 42 && d.writable && d.enumerable && !d.configurable;
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn define_properties_converts_all_descriptors_before_any_target_mutation() {
    assert_eq!(
        result(
            r#"
            var target = {};
            var trace = '';
            var marker = {};
            var caught;
            try { Object.defineProperties(target, {
                get first(){trace+='a';return {get value(){trace+='A';return 1;}};},
                get second(){trace+='b';throw marker;}
            }); } catch(e) { caught=e; }
            var result = caught === marker && trace === 'aAb' && !('first' in target);
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn invalid_later_descriptor_prevents_apply_but_apply_errors_keep_prior_changes() {
    assert_eq!(
        result(
            r#"
            var target = {};
            var ok = false;
            try { Object.defineProperties(target, {first:{value:1},second:{value:2,get:undefined}}); }
            catch(e) { ok=e instanceof TypeError; }
            ok = ok && !('first' in target);
            Object.defineProperty(target, 'fixed', {value:1});
            try { Object.defineProperties(target, {first:{value:3},fixed:{value:2}});ok=false; }
            catch(e) { ok=ok&&e instanceof TypeError; }
            var result = ok && target.first === 3 && target.fixed === 1;
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn object_create_uses_the_same_descriptor_pipeline_and_checks_enumerability_late() {
    assert_eq!(
        result(
            r#"
            var descriptors = {
                get first(){Object.defineProperty(descriptors,'second',{enumerable:false});return {value:42};},
                get second(){throw 'must not be read';}
            };
            var prototype = {inherited:7};
            var target = Object.create(prototype, descriptors);
            var result = target.first===42 && !target.hasOwnProperty('second') && target.inherited===7;
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn normalized_records_do_not_inherit_poisoned_descriptor_fields() {
    assert_eq!(
        result(
            r#"
            var reads = 0;
            var descriptor = Object.create(null);
            descriptor.value = 42;
            Object.defineProperty(Object.prototype,'get',{get:function(){reads++;return undefined;},configurable:true});
            var target = {};
            Object.defineProperty(target,'x',descriptor);
            var result = target.x===42 && reads===0;
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn invalid_target_precedes_key_coercion_and_descriptor_conversion() {
    assert_eq!(
        result(
            r#"
            var touched = false;
            var result = false;
            try { Object.defineProperty(1,{toString:function(){touched=true;return 'x';}},{}); }
            catch(e) { result=e instanceof TypeError && !touched; }
        "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn descriptor_getters_yield_and_resource_termination_is_uncatchable() {
    let mut vm = runtime(
        "var target={}; Object.defineProperty(target,'x',{get value(){for(var i=0;i<5000;i++){}return 42;}});var result=target.x;",
        JsLimits::default(),
    );
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    assert!(vm.stats().yields > 0);

    let mut vm = runtime(
        "var caught=false;try{Object.defineProperty({},'x',{get value(){while(true){}}});}catch(e){caught=true;}",
        JsLimits {
            fuel: 500,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(error) => panic!("unexpected error: {}", vm.describe_error(&error)),
            Ok(JsRunResult::Idle) => panic!("expected resource termination"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
