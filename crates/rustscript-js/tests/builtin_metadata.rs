use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn result(source: &str) -> JsValue {
    let program = compile(
        "fixture:builtin-metadata.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.install(program).unwrap();
    loop {
        match runtime.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", runtime.describe_error(&error)),
        }
    }
    runtime.get_global("result")
}

#[test]
fn intrinsic_lengths_names_and_property_attributes() {
    assert_eq!(
        result(
            r#"
            var ok = true;
            var checks = [
                [Object, 1, 'Object'], [Date, 7, 'Date'], [Date.UTC, 7, 'UTC'],
                [RegExp, 2, 'RegExp'], [TypeError, 1, 'TypeError'],
                [Function.prototype, 0, ''], [Function.prototype.apply, 2, 'apply'],
                [Function.prototype.bind, 1, 'bind'], [parseInt, 2, 'parseInt'],
                [Object.defineProperty, 3, 'defineProperty'],
                [Object.create, 2, 'create'], [Array.prototype.push, 1, 'push'],
                [Array.prototype.pop, 0, 'pop'], [Array.prototype.splice, 2, 'splice'],
                [Array.prototype.map, 1, 'map'], [String.prototype.indexOf, 1, 'indexOf'],
                [String.prototype.slice, 2, 'slice'], [String.fromCharCode, 1, 'fromCharCode'],
                [String.prototype.padStart, 1, 'padStart'], [Math.max, 2, 'max'],
                [Math.random, 0, 'random'], [Number.prototype.toFixed, 1, 'toFixed']
            ];
            for (var i = 0; i < checks.length; i++) {
                var f = checks[i][0];
                var length = Object.getOwnPropertyDescriptor(f, 'length');
                var name = Object.getOwnPropertyDescriptor(f, 'name');
                ok = ok && length.value === checks[i][1] && !length.writable &&
                    !length.enumerable && length.configurable &&
                    name.value === checks[i][2] && !name.writable &&
                    !name.enumerable && name.configurable;
            }
            // Follow current ECMAScript: metadata is read-only but configurable.
            Object.defineProperty(Math.abs, 'length', {value: 4});
            ok = ok && Math.abs.length === 4;
            var method = Object.getOwnPropertyDescriptor(Array.prototype, 'push');
            var result = ok && method.writable && !method.enumerable && method.configurable;
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn intrinsic_globals_and_constructor_prototypes_have_standard_attributes() {
    assert_eq!(
        result(
            r#"
            var ok = true;
            var names = ['Object', 'Function', 'Array', 'String', 'Number', 'Boolean',
                'Date', 'RegExp', 'Error', 'TypeError', 'ReferenceError', 'SyntaxError',
                'RangeError', 'URIError', 'EvalError'];
            for (var i = 0; i < names.length; i++) {
                var global = Object.getOwnPropertyDescriptor(this, names[i]);
                var prototype = Object.getOwnPropertyDescriptor(this[names[i]], 'prototype');
                ok = ok && global.writable && !global.enumerable && global.configurable &&
                    !prototype.writable && !prototype.enumerable && !prototype.configurable;
            }
            var immutable = ['undefined', 'NaN', 'Infinity'];
            for (var j = 0; j < immutable.length; j++) {
                var d = Object.getOwnPropertyDescriptor(this, immutable[j]);
                ok = ok && !d.writable && !d.enumerable && !d.configurable;
            }
            var guest = 1;
            var result = ok && Object.prototype.propertyIsEnumerable.call(this, 'guest');
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn numeric_constants_are_complete_and_immutable() {
    assert_eq!(
        result(
            r#"
            var ok = Number.MAX_VALUE === 1.7976931348623157e308 &&
                Number.MIN_VALUE === 5e-324 && Number.MIN_VALUE / 2 === 0 &&
                Number.NaN !== Number.NaN && Number.POSITIVE_INFINITY === Infinity &&
                Number.NEGATIVE_INFINITY === -Infinity;
            var math = ['E', 'LN10', 'LN2', 'LOG2E', 'LOG10E', 'PI', 'SQRT1_2', 'SQRT2'];
            for (var i = 0; i < math.length; i++) {
                var d = Object.getOwnPropertyDescriptor(Math, math[i]);
                ok = ok && typeof d.value === 'number' && !d.writable &&
                    !d.enumerable && !d.configurable;
            }
            var numbers = ['MAX_VALUE', 'MIN_VALUE', 'NaN', 'NEGATIVE_INFINITY', 'POSITIVE_INFINITY'];
            for (var j = 0; j < numbers.length; j++) {
                var n = Object.getOwnPropertyDescriptor(Number, numbers[j]);
                ok = ok && !n.writable && !n.enumerable && !n.configurable;
            }
            Number.MAX_VALUE = 1;
            Math.PI = 1;
            var result = ok && Number.MAX_VALUE > 1e308 && Math.PI > 3;
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn methods_and_function_prototype_are_not_constructors() {
    assert_eq!(
        result(
            r#"
            var ok = true;
            var methods = [Math.abs, Math.random, Array.prototype.push, Object.keys,
                Object.create, Function.prototype, String.fromCharCode, Number.isNaN];
            for (var i = 0; i < methods.length; i++) {
                try { new methods[i](1); ok = false; }
                catch (error) { ok = ok && error instanceof TypeError; }
            }
            var target = {};
            try { new Object.defineProperty(target, 'x', {value: 1}); ok = false; }
            catch (error) { ok = ok && error instanceof TypeError; }
            var argumentEffects = 0;
            try { new Math.abs(argumentEffects++); ok = false; }
            catch (error) { ok = ok && error instanceof TypeError; }
            var bound = Array.prototype.push.bind([]);
            try { new bound(1); ok = false; }
            catch (error) { ok = ok && error instanceof TypeError; }
            var result = ok && !('x' in target) && argumentEffects === 1 &&
                new Array(2).length === 2 && new Error('x') instanceof Error &&
                new Number(3).valueOf() === 3 && new Boolean(true).valueOf() === true;
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn restricted_arguments_thrower_has_immutable_metadata_and_is_not_extensible() {
    assert_eq!(
        result(
            r#"
            function strictArguments(){'use strict';return arguments;}
            var restricted = Object.getOwnPropertyDescriptor(strictArguments(), 'callee');
            var thrower = restricted.get;
            var another = Object.getOwnPropertyDescriptor(strictArguments(), 'callee').get;
            var length = Object.getOwnPropertyDescriptor(thrower, 'length');
            var name = Object.getOwnPropertyDescriptor(thrower, 'name');
            var threw = false;
            try { thrower(); } catch(e) { threw = e instanceof TypeError; }
            var result = threw && thrower === restricted.set && thrower === another &&
                !Object.isExtensible(thrower) && length.value === 0 &&
                !length.writable && !length.enumerable && !length.configurable &&
                name.value === '' && !name.writable && !name.enumerable && !name.configurable;
            "#,
        ),
        JsValue::Boolean(true)
    );
}
