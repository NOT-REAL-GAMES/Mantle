use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const METHODS: &str = "['setYear','setTime','setFullYear','setUTCFullYear','setMonth','setUTCMonth','setDate','setUTCDate','setHours','setUTCHours','setMinutes','setUTCMinutes','setSeconds','setUTCSeconds','setMilliseconds','setUTCMilliseconds']";
const COUNTS: &str = "[1,1,3,3,2,2,1,1,4,4,3,3,2,2,1,1]";
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let mut vm = JsRuntime::new(limits);
    vm.install(
        compile(
            "fixture:date-coercion.js",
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
fn date_constructor_copies_internal_value_without_observing_conversion_hooks() {
    let vm = check(
        r#"
    var source=new Date(1438560000000),calls=0;
    source.toString=function(){calls++;throw 'toString';};
    source.valueOf=function(){calls++;throw 'valueOf';};
    var first=new Date(source);
    Object.defineProperty(source,Symbol.toPrimitive,{
        get:function(){calls++;throw 'symbol getter';},configurable:true
    });
    var second=new Date(source);
    Object.defineProperty(source,Symbol.toPrimitive,{
        value:function(){calls++;throw 'symbol method';},configurable:true
    });
    var third=new Date(source);
    source.setTime(1);
    var result=calls===0 && first!==source && second!==first && third!==second &&
        first.getTime()===1438560000000 && second.getTime()===1438560000000 &&
        third.getTime()===1438560000000 && source.getTime()===1;
    "#,
    );
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn date_constructor_copies_nan_and_branded_values_after_prototype_changes() {
    let vm = check(
        r#"
    var invalid=new Date(NaN),source=new Date(42),calls=0,parent={};
    Object.setPrototypeOf(invalid,null);
    Object.defineProperty(parent,Symbol.toPrimitive,{get:function(){calls++;throw 'hook';}});
    Object.defineProperty(parent,'valueOf',{get:function(){calls++;throw 'valueOf';}});
    Object.defineProperty(parent,'toString',{get:function(){calls++;throw 'toString';}});
    Object.setPrototypeOf(source,parent);
    var copiedInvalid=new Date(invalid),copy=new Date(source);
    var result=copiedInvalid!==invalid && copiedInvalid.getTime()!==copiedInvalid.getTime() &&
        copy!==source && copy.getTime()===42 && calls===0 &&
        Object.getPrototypeOf(copy)===Date.prototype;
    "#,
    );
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn date_constructor_preserves_conversion_admission_for_objects_without_date_slots() {
    let vm = check(
        r#"
    var result=(new Date(Object(42))).getTime()===42,called=0,rejected=0;
    var inherited=Object.create(new Date(123));
    var custom={valueOf:function(){called++;return 456;}};
    var tagged={};tagged[Symbol.toStringTag]='Date';
    var taggedCopy=new Date(tagged);
    result=result && taggedCopy.getTime()!==taggedCopy.getTime();
    var inputs=[inherited,custom];
    for(var i=0;i<inputs.length;i++){
        try{new Date(inputs[i]);}
        catch(e){if(e.name==='UnsupportedError')rejected++;}
    }
    result=result && rejected===2 && called===0;
    "#,
    );
    // These ordinary objects still require the existing unsupported synchronous
    // conversion path; inheriting a Date or its display tag is not a Date slot.
    assert_eq!(vm.unsupported_operations(), 2);
}

#[test]
fn all_sixteen_setters_capture_the_date_before_argument_callbacks() {
    check(&format!(
        r#"
    var methods={METHODS},result=true;
    for(var i=0;i<methods.length;i++){{
        var name=methods[i],date=new Date(1592051696789),expected=new Date(1592051696789);
        var value=name==='setYear'||name==='setFullYear'||name==='setUTCFullYear'?2001:1;
        var wanted=expected[name](value),calls=0;
        var actual=date[name]({{valueOf:function(){{calls++;date.setTime(NaN);return value;}}}});
        result=result && calls===1 && actual===wanted && date.getTime()===wanted;
    }}
    "#
    ));
}

#[test]
fn invalid_snapshot_returns_without_overwriting_conversion_mutations_except_recovery_setters() {
    check(&format!(
        r#"
    var methods={METHODS},result=true;
    for(var i=0;i<methods.length;i++){{
        var name=methods[i],date=new Date(NaN),expected=new Date(NaN),calls=0;
        var wanted=expected[name](2001);
        var actual=date[name]({{valueOf:function(){{calls++;date.setTime(123456);return 2001;}}}});
        var recovers=name==='setYear'||name==='setFullYear'||name==='setUTCFullYear'||name==='setTime';
        result=result && calls===1 && (recovers?actual===wanted&&date.getTime()===wanted:actual!==actual&&date.getTime()===123456);
    }}
    "#
    ));
}

#[test]
fn receiver_brand_precedes_any_argument_access_and_number_hint_is_intrinsic() {
    check(&format!(
        r#"
    var methods={METHODS},touched=0,checks=0;
    for(var i=0;i<methods.length;i++){{
        var f=Date.prototype[methods[i]],bad={{valueOf:function(){{touched++;return 1;}}}};
        var receivers=[null,undefined,1,'date',{{}},Date.prototype,Object.create(Date.prototype)];
        for(var j=0;j<receivers.length;j++){{try{{f.call(receivers[j],bad);}}catch(e){{if(e instanceof TypeError)checks++;}}}}
    }}
    var log='',date=new Date(0),value={{get valueOf(){{log+='v';return function(){{log+='V';return {{}};}};}},get toString(){{log+='s';return function(){{log+='S';return '7';}};}}}};
    Number=function(){{throw 'global Number';}};
    var result=checks===methods.length*7 && touched===0 && date.setTime(value)===7 && log==='vVsS';
    "#
    ));
}

#[test]
fn consumed_arguments_convert_in_order_even_after_nan_and_ignore_surplus_values() {
    check(&format!(
        r#"
    var methods={METHODS},counts={COUNTS},result=true;
    function argument(index){{return {{valueOf:function(){{log+=index;return index===0?NaN:1;}}}};}}
    for(var i=0;i<methods.length;i++){{
        var log='',date=new Date(0),args=[argument(0),argument(1),argument(2),argument(3),argument(4)];
        var actual=Date.prototype[methods[i]].apply(date,args);
        result=result && actual!==actual && log==='0123'.slice(0,counts[i]);
    }}
    "#
    ));
}

#[test]
fn conversion_throw_preserves_identity_prior_mutation_and_skips_remaining_arguments() {
    check(
        r#"
    var date=new Date(0),marker={},log='',result=false;
    var first={valueOf:function(){log+='a';date.setTime(123456);return 2000;}};
    var second={get valueOf(){log+='b';throw marker;}};
    var third={valueOf:function(){log+='c';return 1;}};
    try{date.setFullYear(first,second,third);}catch(e){result=e===marker && date.getTime()===123456 && log==='ab';}
    var other=new Date(0);
    try{other.setYear({valueOf:function(){other.setTime(77);throw marker;}});}catch(e){result=result && e===marker && other.getTime()===77;}
    "#,
    );
}

#[test]
fn optional_absence_differs_from_explicit_undefined_and_setyear_adjusts_only_legacy_years() {
    check(
        r#"
    var a=new Date(0),b=new Date(0),c=new Date(0),d=new Date(0);
    var result=a.setUTCFullYear(1)===-62135596800000 && a.getUTCFullYear()===1 &&
        b.setUTCFullYear(2000,undefined)!==b.getTime() && c.setTime(-0)===0 && 1/c.getTime()===Infinity;
    d.setYear(0);result=result && d.getFullYear()===1900;
    d.setYear(99);result=result && d.getFullYear()===1999;
    d.setYear(100);result=result && d.getFullYear()===100;
    d.setYear();result=result && d.getTime()!==d.getTime();
    "#,
    );
}

#[test]
fn reentrant_setters_and_yielding_collection_keep_independent_snapshots() {
    let vm = check(
        r#"
    var date=new Date(0),other=new Date(0),log='';
    var actual=date.setUTCFullYear({valueOf:function(){
        log+='a';date.setUTCFullYear(2010);other.setYear({valueOf:function(){log+='b';return 2002;}});
        for(var i=0;i<2500;i++){var discarded={text:'x'.repeat(128)};}
        log+='c';return 2001;
    }});
    var result=actual===978307200000 && date.getTime()===actual && other.getFullYear()===2002 && log==='abc';
    result=result && (new Date(0)).setUTCFullYear({valueOf:function(){for(var i=0;i<2500;i++){var x={text:'q'.repeat(128)};}return 2001;}})===978307200000;
    "#,
    );
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > 1);
}

#[test]
fn helper_conversion_errors_and_guest_throw_keep_authored_source_provenance() {
    let mut vm = runtime(
        "var date=new Date(0),value={valueOf:function(){return {};},toString:function(){return {};}};\ndate.setYear(value);",
        JsLimits::default(),
    );
    let error = finish(&mut vm).unwrap_err();
    let JsError::Exception {
        source_url,
        location,
        ..
    } = error
    else {
        panic!("expected exception")
    };
    assert_eq!(source_url, "fixture:date-coercion.js");
    assert_eq!(location.line, 2);
    assert_eq!(location.column, 1);
    let mut vm = runtime(
        "var date=new Date(0);\ndate.setTime({get valueOf(){\n  throw 'marker';\n}});",
        JsLimits::default(),
    );
    let error = finish(&mut vm).unwrap_err();
    let JsError::Exception {
        source_url,
        location,
        value,
        ..
    } = error
    else {
        panic!("expected exception")
    };
    assert_eq!(source_url, "fixture:date-coercion.js");
    assert_eq!(location.line, 3);
    assert_eq!(value, JsValue::string("marker"));
}

#[test]
fn fuel_and_heap_exhaustion_during_conversion_bypass_catch_and_finally() {
    for (source, limits) in [
        (
            "var caught=false,finalized=false;try{(new Date(0)).setYear({valueOf:function(){while(true){}}});}catch(e){caught=true;}finally{finalized=true;}",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
        ),
        (
            "var caught=false,finalized=false;try{(new Date(0)).setTime({valueOf:function(){var large='x'.repeat(1000000);return 1;}});}catch(e){caught=true;}finally{finalized=true;}",
            JsLimits {
                heap_bytes: 512 * 1024,
                ..JsLimits::default()
            },
        ),
    ] {
        let mut vm = runtime(source, limits);
        assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}
