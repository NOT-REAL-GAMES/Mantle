use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn check(source: &str) {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(
        compile(
            "fixture:string-exotic",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn characters_are_immutable_utf16_own_properties() {
    check(
        r#"
        var s = new String('A\uD800\uDC00\uDFFF');
        var d = Object.getOwnPropertyDescriptor(s, '1');
        var l = Object.getOwnPropertyDescriptor(s, 'length');
        var result = s.length === 4 && d.value === '\uD800' && d.enumerable &&
            !d.writable && !d.configurable && l.value === 4 && !l.writable &&
            !l.enumerable && !l.configurable && s.hasOwnProperty('2') &&
            s.propertyIsEnumerable('2') && ('3' in s) && !('4' in s);
    "#,
    );
}

#[test]
fn string_enumeration_includes_characters_and_shadowing() {
    check(
        r#"
        var s = new String('ab'); s['01'] = 3; s[4] = 4;
        var names = Object.getOwnPropertyNames(s).join(',');
        var own = Object.keys(s).join(',');
        var o = Object.create(s); Object.defineProperty(o, '0', {value: 9});
        var keys = ''; for (var k in o) keys += k + ',';
        var result = names === '0,1,4,length,01' && own === '0,1,4,01' &&
            keys === '1,4,01,' && o[1] === 'b';
    "#,
    );
}

#[test]
fn immutable_characters_reject_assign_delete_and_redefinition() {
    check(
        r#"
        var s = new String('ab'); s[0] = 'x'; s.length = 0;
        var count = 0;
        try { (function(){'use strict'; s[0] = 'x';})(); } catch(e) {if(e instanceof TypeError)count++;}
        try { (function(){'use strict'; delete s[1];})(); } catch(e) {if(e instanceof TypeError)count++;}
        try { Object.defineProperty(s, '0', {value:'x'}); } catch(e) {if(e instanceof TypeError)count++;}
        try { Object.defineProperty(s, '1', {get:function(){return 'b';}}); } catch(e) {if(e instanceof TypeError)count++;}
        Object.preventExtensions(s); Object.defineProperty(s, '0', {value:'a'});
        var result = count === 4 && s[0] === 'a' && s.length === 2 &&
            !(delete s[0]) && !(delete s.length) && Object.isFrozen(s);
    "#,
    );
}

#[test]
fn primitive_characters_shadow_prototype_accessors() {
    check(
        r#"
        Object.defineProperty(String.prototype, '0', {get:function(){throw 'wrong';}, configurable:true});
        var s = 'ab'; var result = s[0] === 'a' && !(delete s[0]) && !(delete s.length);
    "#,
    );
}

#[test]
fn generic_array_algorithms_visit_string_characters() {
    check(
        r#"
        var s = new String('ab');
        var result = Array.prototype.reduce.call(s, function(a,b){return a+b;}, '') === 'ab' &&
            Array.prototype.reduceRight.call('ab', function(a,b){return a+b;}, '') === 'ba';
    "#,
    );
}

#[test]
fn primitive_enumeration_includes_inherited_enumerable_properties() {
    check(
        r#"
        String.prototype.extra = 9;
        var keys = ''; for (var k in 'ab') keys += k + ',';
        var result = keys === '0,1,extra,' && Object.keys('ab').join(',') === '0,1';
    "#,
    );
}
