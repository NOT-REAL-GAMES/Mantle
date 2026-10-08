use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn run(vm: &mut JsRuntime, source: &str) {
    let program = compile(
        "fixture:arguments-iterator.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    vm.install(program).unwrap();
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => return,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}\n{source}", vm.describe_error(&error)),
        }
    }
}

fn result(source: &str, expected: JsValue) {
    let mut vm = JsRuntime::new(JsLimits::default());
    run(&mut vm, source);
    assert_eq!(vm.get_global("result"), expected, "{source}");
}

#[test]
fn mapped_and_unmapped_arguments_have_the_canonical_own_iterator_descriptor() {
    for directive in ["", "'use strict';"] {
        result(
            &format!(
                "function f(a){{{directive}var d=Object.getOwnPropertyDescriptor(arguments,Symbol.iterator);return d.value===Array.prototype.values && d.value===Array.prototype[Symbol.iterator] && d.writable===true && d.enumerable===false && d.configurable===true && !('get' in d);}}var result=f(42);"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn arguments_iterator_intrinsic_is_independent_of_mutable_array_prototype_properties() {
    for directive in ["", "'use strict';"] {
        result(
            &format!(
                "var original=Array.prototype.values;Array.prototype.values=function(){{throw 'replacement';}};delete Array.prototype[Symbol.iterator];function f(a){{{directive}var sum=0;for(var item of arguments){{sum+=item;}}return arguments[Symbol.iterator]===original && sum===42;}}var result=f(17,25);"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn canonical_arguments_iterator_survives_collection_without_guest_references() {
    let mut vm = JsRuntime::new(JsLimits::default());
    run(
        &mut vm,
        "var captured=Array.prototype.values;delete Array.prototype.values;delete Array.prototype[Symbol.iterator];",
    );
    // An unretained copy is an identity assertion only; the runtime must keep its
    // own intrinsic root after every guest-visible reference has been removed.
    let canonical = vm.get_global("captured");
    vm.define_global("captured", JsValue::Undefined);
    let collections = vm.stats().collections;
    run(
        &mut vm,
        "for(var i=0;i<3000;i++){var waste={a:i,b:i,c:i};}function f(){return arguments[Symbol.iterator];}var result=f();var total=0;function sum(){for(var n of arguments){total+=n;}}sum(19,23);",
    );
    assert!(vm.stats().collections > collections);
    assert_eq!(vm.get_global("result"), canonical);
    assert_eq!(vm.get_global("total"), JsValue::Number(42.0));
}

#[test]
fn arguments_iteration_observes_parameter_mapping_and_live_length() {
    for (directive, expected) in [("", "12:23:30:true"), ("'use strict';", "1:23:30:true")] {
        result(
            &format!(
                "function f(a,b){{{directive}var it=arguments[Symbol.iterator]();a=12;var first=it.next().value;arguments[1]=23;var second=it.next().value;arguments[2]=30;arguments.length=3;var third=it.next().value;arguments.length=0;var done=it.next().done;arguments.length=4;return first+':'+second+':'+third+':'+(done && it.next().done);}}var result=f(1,2);"
            ),
            JsValue::string(expected),
        );
    }
    result(
        "function f(a){var it=arguments[Symbol.iterator]();Object.defineProperty(arguments,'0',{value:41,writable:false});a=99;return it.next().value+':'+a;}var result=f(1);",
        JsValue::string("41:99"),
    );
}

#[test]
fn arguments_own_iterator_can_be_replaced_and_deleted() {
    for directive in ["", "'use strict';"] {
        result(
            &format!(
                "function f(){{{directive}var calls=0;arguments[Symbol.iterator]=function(){{calls++;return {{next:function(){{return {{done:true}};}}}};}};for(var n of arguments){{throw 'entered';}}var removed=delete arguments[Symbol.iterator];return calls===1 && removed && Object.getOwnPropertyDescriptor(arguments,Symbol.iterator)===undefined && arguments[Symbol.iterator]===undefined;}}var result=f(42);"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn inherited_iterator_accessors_do_not_intercept_arguments_creation() {
    for directive in ["", "'use strict';"] {
        result(
            &format!(
                "var poison=0;Object.defineProperty(Object.prototype,Symbol.iterator,{{get:function(){{poison++;throw 'getter';}},set:function(v){{poison++;throw 'setter';}},configurable:true}});Object.defineProperty(Array.prototype,'values',{{get:function(){{poison++;throw 'values';}},configurable:true}});function f(a){{{directive}var sum=0;for(var n of arguments){{sum+=n;}}return sum;}}var result=f(17,25)===42 && poison===0;"
            ),
            JsValue::Boolean(true),
        );
    }
}
