use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:string-construction.js",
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
fn string_constructor_observes_inherited_conversion_in_string_hint_order() {
    assert_eq!(
        result(
            r#"
            var trace='';
            var prototype={
                get toString(){trace+='g';return function(){trace+='s';return {};};},
                valueOf:function(){trace+='v';return 'converted';}
            };
            var actual=new String(Object.create(prototype));
            var result=trace==='gsv' && typeof actual==='object' &&
                Object.getPrototypeOf(actual)===String.prototype && actual.valueOf()==='converted';
            "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn string_constructor_preserves_thrown_values_and_conversion_failures() {
    assert_eq!(
        result(
            r#"
            var marker={}, caught, fallback=false;
            try { new String({toString:function(){throw marker;},valueOf:function(){fallback=true;return 1;}}); }
            catch(e) { caught=e; }
            var trace='', failed=false;
            try { new String({toString:function(){trace+='s';return {};},valueOf:function(){trace+='v';return {};}}); }
            catch(e) { failed=e instanceof TypeError; }
            var result=caught===marker && !fallback && failed && trace==='sv';
            "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn string_constructor_boxes_the_converted_value_without_mutable_global_lookup() {
    assert_eq!(
        result(
            r#"
            var nativeObject=Object;
            var input=new String('old');
            input.toString=function(){Object=function(){throw 'mutated global';};return '\ud800x';};
            var actual=new String(input);
            var result=actual!==input && actual.valueOf()==='\ud800x' && actual.length===2 &&
                nativeObject.getPrototypeOf(actual)===String.prototype && input.valueOf()==='old';
            "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn missing_string_constructor_argument_differs_from_explicit_undefined() {
    assert_eq!(
        result(
            r#"
            var empty=new String(), explicit=new String(undefined);
            var result=empty.valueOf()==='' && empty.length===0 &&
                explicit.valueOf()==='undefined' && explicit.length===9 &&
                new String({toString:function(){return undefined;}}).valueOf()==='undefined' &&
                String()==='' && String(undefined)==='undefined';
            "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn string_constructor_coercion_yields_without_resetting_resource_budget() {
    let mut vm = runtime(
        "var actual=new String({toString:function(){for(var i=0;i<5000;i++){}return 'done';}});var result=actual.valueOf();",
        JsLimits::default(),
    );
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::string("done"));
    assert!(vm.stats().yields > 0);

    let mut vm = runtime(
        "var caught=false;try{new String({toString:function(){while(true){}}});}catch(e){caught=true;}",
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
