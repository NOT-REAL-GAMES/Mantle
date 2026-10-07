use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:legacy-builtins",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    vm
}
#[test]
fn legacy_globals_and_utc_alias_have_real_intrinsic_metadata() {
    check(
        r#"
    var result=true;
    for(var i=0;i<2;i++){
        var name=i?'unescape':'escape',f=globalThis[name],d=Object.getOwnPropertyDescriptor(globalThis,name),l=Object.getOwnPropertyDescriptor(f,'length');
        result=result && typeof f==='function' && d.value===f && d.writable && !d.enumerable && d.configurable &&
            l.value===1 && !l.writable && !l.enumerable && l.configurable && f.name===name && !f.hasOwnProperty('prototype');
    }
    var d=Object.getOwnPropertyDescriptor(Date.prototype,'toGMTString');
    result=result && d.value===Date.prototype.toUTCString && d.writable && !d.enumerable && d.configurable &&
        d.value.length===0 && d.value.name==='toUTCString' && !d.value.hasOwnProperty('prototype');
    var n=0;try{new escape('x');}catch(e){if(e instanceof TypeError)n++;}
    try{new unescape('x');}catch(e){if(e instanceof TypeError)n++;}
    try{new Date.prototype.toGMTString();}catch(e){if(e instanceof TypeError)n++;}
    result=result && n===3;
    "#,
    );
}
#[test]
fn escape_uses_code_units_and_exact_legacy_safe_characters() {
    check(
        r#"
    var safe='ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789@*_+-./';
    var value=String.fromCharCode(0,9,32,37,255,256,55296,56320,57343);
    var result=escape(safe)===safe && escape(value)==='%00%09%20%25%FF%u0100%uD800%uDC00%uDFFF' &&
        unescape(escape(value))===value && escape('ðþé')==='%F0%FE%E9' &&
        escape() === 'undefined' && unescape(null)==='null' && escape(true)==='true';
    "#,
    );
}
#[test]
fn unescape_preserves_malformed_sequences_and_does_not_decode_utf8() {
    check(
        r#"
    var result=unescape('%u0041%41%ff%uD800%uDC00')===String.fromCharCode(65,65,255,55296,56320) &&
        unescape('%U0041%u004g%2g%%41%u123%')==='%U0041%u004g%2g%A%u123%' &&
        unescape('%C3%A9')===String.fromCharCode(195,169) && unescape('%2520')==='%20';
    "#,
    );
}
#[test]
fn legacy_coercion_yields_and_nested_calls_keep_their_state() {
    let vm = check(
        r#"
    var log='';var value={get toString(){log+='g';return function(){for(var i=0;i<3000;i++){}log+='s';return escape('é')+' ';};},valueOf:function(){throw 'wrong hint';}};
    var encoded=escape(value);
    var result=encoded==='%25E9%20' && log==='gs' && unescape({toString:function(){return unescape('%25')+'41';}})==='A';
    "#,
    );
    assert!(vm.stats().yields > 0);
}
#[test]
fn legacy_coercion_exceptions_and_receiver_typeerrors_remain_real() {
    check(
        r#"
    var marker={},caught=0;
    try{escape({toString:function(){throw marker;}});}catch(e){if(e===marker)caught++;}
    try{unescape({toString:function(){return {};},valueOf:function(){return {};}});}catch(e){if(e instanceof TypeError)caught++;}
    try{Date.prototype.toGMTString.call({valueOf:function(){return 0;}});}catch(e){if(e instanceof TypeError)caught++;}
    try{Date.prototype.toUTCString.call(null);}catch(e){if(e instanceof TypeError)caught++;}
    try{var absent=undefined;absent.value;}catch(e){if(e instanceof TypeError)caught++;}
    var result=caught===5;
    "#,
    );
}
#[test]
fn large_transforms_survive_collection_and_yield() {
    let vm = check(
        r#"
    var text='\u0100'.repeat(40000)+'\ud800';
    var encoded=escape(text);
    var result=encoded.length===240006 && unescape(encoded)===text;
    "#,
    );
    assert!(vm.stats().collections > 1);
    assert!(vm.stats().yields > 0);
}
#[test]
fn utc_formatting_uses_date_value_and_stable_alias_identity() {
    check(
        r#"
    var f=Date.prototype.toGMTString;
    var result=new Date(0).toUTCString()==='Thu, 01 Jan 1970 00:00:00 GMT' &&
        new Date(-1).toGMTString()==='Wed, 31 Dec 1969 23:59:59 GMT' &&
        new Date(NaN).toGMTString()==='Invalid Date' &&
        new Date(-62198755200000).toGMTString()==='Fri, 01 Jan -0001 00:00:00 GMT' &&
        new Date(-8640000000000000).toGMTString()==='Tue, 20 Apr -271821 00:00:00 GMT' &&
        new Date(8640000000000000).toGMTString()==='Sat, 13 Sep 275760 00:00:00 GMT';
    Date.prototype.toUTCString=function(){throw 'changed';};
    result=result && new Date(0).toGMTString()==='Thu, 01 Jan 1970 00:00:00 GMT' && f===Date.prototype.toGMTString;
    "#,
    );
}
#[test]
fn modern_date_prototype_has_no_date_value_slot() {
    // This intentionally differs from the historical ES5 Date(NaN) prototype.
    check(
        r#"
    var methods=['getTime','valueOf','toUTCString','toGMTString'],caught=0;
    for(var i=0;i<methods.length;i++){
        try{Date.prototype[methods[i]]();}catch(e){if(e instanceof TypeError)caught++;}
    }
    var result=caught===4 && Object.prototype.toString.call(Date.prototype)==='[object Object]' &&
        Object.getPrototypeOf(Date.prototype)===Object.prototype && Date.prototype.constructor===Date &&
        Object.prototype.toString.call(new Date(0))==='[object Date]';
    "#,
    );
}
#[test]
fn utc_roundtrips_canonical_output_and_preserves_iso_parsing() {
    check(
        r#"
    var values=[-8640000000000000,-62198755200000,-62167219200000,-1000,0,Date.UTC(2000,1,29,12,34,56),253402300800000,8640000000000000];
    var result=true;for(var i=0;i<values.length;i++)result=result && Date.parse(new Date(values[i]).toUTCString())===values[i];
    result=result && Date.parse('1970-01-01T00:00:00.001Z')===1 && Date.parse('1970-01-01T02:30:00+02:30')===0;
    "#,
    );
}
#[test]
fn resource_termination_cannot_be_caught_by_legacy_coercion() {
    let mut vm = runtime(
        "var caught=false;try{escape({toString:function(){for(;;){};}});}catch(e){caught=true;}finally{caught=true;}",
        JsLimits {
            fuel: 30000,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(e) => panic!("{}", vm.describe_error(&e)),
            Ok(JsRunResult::Idle) => panic!("expected resource termination"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
