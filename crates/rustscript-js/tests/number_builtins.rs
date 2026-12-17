use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:number-builtins.js", source, limits)
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    vm
}

#[test]
fn constants_have_exact_values_and_immutable_nonaccessor_descriptors() {
    check(
        r#"
var names=['EPSILON','MAX_SAFE_INTEGER','MIN_SAFE_INTEGER'];
var values=[2.220446049250313e-16,9007199254740991,-9007199254740991],ok=true;
for(var i=0;i<names.length;i++){
 var d=Object.getOwnPropertyDescriptor(Number,names[i]);
 ok=ok && d.value===values[i] && d.writable===false && d.enumerable===false && d.configurable===false &&
    !Object.hasOwn(d,'get') && !Object.hasOwn(d,'set');
}
var result=ok && 1+Number.EPSILON>1 && 1+Number.EPSILON/2===1 &&
 Number.MAX_SAFE_INTEGER+1===9007199254740992 && Number.MIN_SAFE_INTEGER-1===-9007199254740992;
"#,
    );
}

#[test]
fn constants_ignore_sloppy_writes_and_reject_strict_writes_deletion_and_redefinition() {
    check(
        r#"
var names=['EPSILON','MAX_SAFE_INTEGER','MIN_SAFE_INTEGER'],ok=true;
function strictWrite(n){'use strict';Number[n]=17;}
function strictDelete(n){'use strict';delete Number[n];}
for(var i=0;i<names.length;i++){
 var n=names[i],before=Number[n],rejected=0;
 Number[n]=17;ok=ok && Number[n]===before && delete Number[n]===false;
 try{strictWrite(n);}catch(e){if(e instanceof TypeError)rejected++;}
 try{strictDelete(n);}catch(e){if(e instanceof TypeError)rejected++;}
 try{Object.defineProperty(Number,n,{value:17});}catch(e){if(e instanceof TypeError)rejected++;}
 Object.defineProperty(Number,n,{value:before,writable:false,enumerable:false,configurable:false});
 ok=ok && rejected===3 && Number[n]===before;
}
var result=ok;
"#,
    );
}

#[test]
fn numeric_statics_have_standard_metadata_and_reject_construction_with_valid_arguments() {
    check(
        r#"
var names=['isFinite','isNaN','isInteger','isSafeInteger','parseInt','parseFloat'],ok=true;
for(var i=0;i<names.length;i++){
 var n=names[i],f=Number[n],p=Object.getOwnPropertyDescriptor(Number,n),
   l=Object.getOwnPropertyDescriptor(f,'length'),d=Object.getOwnPropertyDescriptor(f,'name');
 ok=ok && typeof f==='function' && p.value===f && p.writable && !p.enumerable && p.configurable &&
  f.name===n && f.length===(n==='parseInt'?2:1) && !Object.hasOwn(f,'prototype') &&
  !l.writable && !l.enumerable && l.configurable && !d.writable && !d.enumerable && d.configurable;
 var rejected=false;try{new f('12',10);}catch(e){rejected=e instanceof TypeError;}
 ok=ok && rejected;
}
var result=ok;
"#,
    );
}

#[test]
fn parser_aliases_share_intrinsic_identity_without_following_mutable_global_properties() {
    check(
        r#"
var N=Number,pi=parseInt,pf=parseFloat,ok=N.parseInt===pi && N.parseFloat===pf;
parseInt=function(){throw 'changed global int';};parseFloat=function(){throw 'changed global float';};
ok=ok && N.parseInt('15',16)===21 && N.parseFloat('1.25tail')===1.25;
N.parseInt=function(){throw 'changed Number int';};N.parseFloat=function(){throw 'changed Number float';};
ok=ok && pi('15',16)===21 && pf('1.25tail')===1.25;
var removed=delete N.parseInt && delete N.parseFloat;
var result=ok && removed && !Object.hasOwn(N,'parseInt') && !Object.hasOwn(N,'parseFloat') && pi('-0')===0 && pf('2e2')===200;
"#,
    );
}

#[test]
fn safe_integer_checks_number_identity_and_boundaries_without_any_coercion() {
    check(
        r#"
var f=Number.isSafeInteger,seen=0,bad={get [Symbol.toPrimitive](){seen++;throw 'coercion';},get valueOf(){seen++;throw 'valueOf';},get toString(){seen++;throw 'toString';}};
var accepted=[0,-0,1,-1,9007199254740991,-9007199254740991,4503599627370496];
var rejected=[NaN,Infinity,-Infinity,0.5,-0.5,Number.MIN_VALUE,9007199254740992,-9007199254740992,1e100,
 undefined,null,true,false,'1',Symbol('1'),Object(1),Object(Symbol('x')),bad,[],function(){}];
var ok=true;for(var i=0;i<accepted.length;i++)ok=ok && f(accepted[i],bad,Symbol('unused'));
for(var j=0;j<rejected.length;j++)ok=ok && !f(rejected[j],bad);
var result=ok && !f() && seen===0;
"#,
    );
}

#[test]
fn existing_number_predicates_stay_noncoercing_and_do_not_inherit_safe_range_limits() {
    check(
        r#"
var bad={get [Symbol.toPrimitive](){throw 'coercion';}},n=Object(1),s=Symbol('x');
var result=!Number.isFinite(bad) && !Number.isNaN(bad) && !Number.isInteger(bad) &&
 !Number.isFinite(n) && !Number.isNaN(n) && !Number.isInteger(n) &&
 !Number.isFinite(s) && !Number.isNaN(s) && !Number.isInteger(s) &&
 Number.isNaN(NaN) && !Number.isNaN('NaN') && Number.isFinite(Number.MAX_VALUE) &&
 Number.isInteger(1e100) && !Number.isSafeInteger(1e100) && Number.isInteger(-0);
"#,
    );
}

#[test]
fn parse_int_obeys_sign_radix_prefix_longest_prefix_and_signed_zero_rules() {
    check(
        r#"
var rows=[['42tail',undefined,42],['010',undefined,10],['0x10',undefined,16],['-0Xf',0,-15],
 ['+0x10',16,16],['0x10',10,0],['0b11',0,0],['0o11',0,0],['1012',2,5],['zZ!',36,1295],
 ['1.9',10,1],['1e3',10,1],['-1.9',10,-1],['0x',16,NaN],['+',10,NaN],['- 1',10,NaN],
 ['',10,NaN],['Infinity',10,NaN],['2',2,NaN],['12',1,NaN],['12',37,NaN],['12',-2,NaN]];
var ok=true;for(var i=0;i<rows.length;i++)ok=ok && Object.is(parseInt(rows[i][0],rows[i][1]),rows[i][2]);
var result=ok && Object.is(parseInt('-0'),-0) && Object.is(parseInt('-000junk',10),-0) &&
 Object.is(parseInt('-0x0',0),-0) && Object.is(parseInt('+0',10),0) && Number.isNaN(parseInt());
"#,
    );
}

#[test]
fn parse_int_radix_uses_to_int32_after_input_conversion() {
    check(
        r#"
var rows=[[undefined,16],[null,16],[false,16],[0,16],[-0,16],[NaN,16],[Infinity,16],[-Infinity,16],
 ['16',16],[16.9,16],[4294967296,16],[4294967312,16],[-4294967280,16]];
var ok=true;for(var i=0;i<rows.length;i++)ok=ok && parseInt('0x10',rows[i][0])===rows[i][1];
var result=ok && parseInt('11',4294967298)===3 && parseInt('11',-4294967294)===3 &&
 Number.isNaN(parseInt('11',4294967295)) && Number.isNaN(parseInt('11',true));
"#,
    );
}

#[test]
fn parse_float_consumes_exact_decimal_prefix_infinity_and_preserves_negative_zero() {
    check(
        r#"
var rows=[['1.25tail',1.25],['.5',0.5],['5.',5],['+1.25e2x',125],['1e',1],['1e+',1],['1e-',1],
 ['1e+2.3',100],['-0x10',-0],['0b11',0],['0o11',0],['1_2',1],['Infinitytail',Infinity],
 ['+Infinityx',Infinity],['-Infinity!',-Infinity],['infinity',NaN],['Inf',NaN],['.',NaN],
 ['+.',NaN],['- 1',NaN],['',NaN],['1e309',Infinity],['-1e309',-Infinity],['-1e-999',-0],
 ['5e-324',Number.MIN_VALUE],['-5e-324',-Number.MIN_VALUE],['2.2250738585072014e-308',2.2250738585072014e-308]];
var ok=true;for(var i=0;i<rows.length;i++)ok=ok && Object.is(parseFloat(rows[i][0]),rows[i][1]);
var result=ok && Number.isNaN(parseFloat()) && Object.is(parseFloat('-0.000e9tail'),-0);
"#,
    );
}

#[test]
fn both_parsers_use_ecmascript_whitespace_including_bom_but_excluding_nel_and_mvs() {
    check(
        r#"
var accepted=[9,10,11,12,13,32,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288,65279];
var rejected=[133,6158,8203,65533],ok=true;
for(var i=0;i<accepted.length;i++){var s=String.fromCharCode(accepted[i]);
 ok=ok && parseInt(s+s+'-17tail',10)===-17 && parseFloat(s+s+'-1.75tail')===-1.75;}
for(var j=0;j<rejected.length;j++){var s=String.fromCharCode(rejected[j]);
 ok=ok && Number.isNaN(parseInt(s+'17',10)) && Number.isNaN(parseFloat(s+'1.75'));}
var result=ok && parseInt('\uFEFF\u2028+0x2a',0)===42 && parseFloat('\uFEFF\u2029+2.5e1tail')===25 &&
 parseInt('12\uFEFF34')===12 && parseFloat('1.2\uFEFF34')===1.2;
"#,
    );
}

#[test]
fn parser_prefixes_are_utf16_code_unit_sequences_and_never_accept_surrogate_digits() {
    check(
        r#"
var units=['\uD800','\uDC00','\uD83D\uDE00'],ok=true;
for(var i=0;i<units.length;i++){var s=units[i];
 ok=ok && Number.isNaN(parseInt(s+'12',10)) && Number.isNaN(parseFloat(s+'1.5')) &&
 parseInt('12'+s+'34',10)===12 && parseFloat('1.5'+s+'8')===1.5;}
var result=ok && Number.isNaN(parseInt('１２',10)) && Number.isNaN(parseFloat('١٢')) &&
 parseInt({toString:function(){return '42\uD800';}})===42;
"#,
    );
}

#[test]
fn integer_parsing_rounds_binary64_ties_without_incremental_accumulator_bias() {
    check(
        r#"
var rows=[['9007199254740991',10,9007199254740991],['9007199254740993',10,9007199254740992],
 ['9007199254740995',10,9007199254740996],['-9007199254740993',10,-9007199254740992],
 ['18446744073709551615',10,18446744073709551616],['20000000000001',16,9007199254740992],
 ['20000000000003',16,9007199254740996],['1'+'0'.repeat(52)+'1',2,9007199254740992],
 ['1'+'0'.repeat(26)+'1',4,18014398509481984],['1'+'0'.repeat(17)+'1',8,18014398509481984],
 ['1'+'0'.repeat(13)+'1',16,72057594037927936],['1'+'0'.repeat(10)+'1',32,36028797018963968]];
var ok=true;for(var i=0;i<rows.length;i++)ok=ok && Object.is(parseInt(rows[i][0],rows[i][1]),rows[i][2]);
var result=ok && parseInt('9'.repeat(400),10)===Infinity && parseInt('-'+'9'.repeat(400),10)===-Infinity;
"#,
    );
}

#[test]
fn input_string_hint_precedes_radix_number_hint_even_for_an_invalid_numeric_prefix() {
    check(
        r#"
var texts=['','garbage','-','0x','19'],ok=true;
for(var i=0;i<texts.length;i++){
 var log='',s={get [Symbol.toPrimitive](){log+='s';return function(h){log+='S'+h;return texts[i];};}},
  r={get [Symbol.toPrimitive](){log+='r';return function(h){log+='R'+h;return 10;};}};
 var n=parseInt(s,r);ok=ok && log==='sSstringrRnumber' && Object.is(n,i===3?0:i===4?19:NaN);
}
var result=ok;
"#,
    );
}

#[test]
fn ordinary_conversion_getters_use_string_then_number_hints_and_current_properties() {
    check(
        r#"
var log='',input={get toString(){log+='s';return function(){log+='S';return {};};},
 get valueOf(){log+='v';return function(){log+='V';Object.defineProperty(radix,'valueOf',{value:function(){log+='R';return 16;},configurable:true});return 'ff';};}},
 radix={get valueOf(){throw 'stale radix';},toString:function(){throw 'radix fallback';}};
var a=parseInt(input,radix);
var b=parseFloat({toString:function(){log+='F';return {};},valueOf:function(){log+='B';return '2.5tail';}});
var result=a===255 && b===2.5 && log==='sSvVRFB';
"#,
    );
}

#[test]
fn abrupt_getters_and_callbacks_preserve_identity_and_skip_later_conversions() {
    check(
        r#"
var marker={},log='',caught=0,radix={valueOf:function(){log+='R';throw 'late';}};
try{parseInt({get toString(){log+='G';throw marker;}},radix);}catch(e){if(e===marker)caught++;}
try{parseInt({toString:function(){log+='S';throw marker;}},radix);}catch(e){if(e===marker)caught++;}
try{parseInt({toString:function(){log+='P';return '';}},{valueOf:function(){log+='V';throw marker;}});}catch(e){if(e===marker)caught++;}
try{parseFloat({get [Symbol.toPrimitive](){log+='F';throw marker;}});}catch(e){if(e===marker)caught++;}
var result=caught===4 && log==='GSPVF';
"#,
    );
}

#[test]
fn symbol_conversions_throw_but_surplus_arguments_are_not_converted() {
    check(
        r#"
var log='',caught=0,bad={get [Symbol.toPrimitive](){log+='bad';throw 'unused';}};
try{parseInt(Symbol('input'),bad);}catch(e){if(e instanceof TypeError)caught++;}
try{parseFloat(Symbol('input'),bad);}catch(e){if(e instanceof TypeError)caught++;}
try{parseInt({toString:function(){log+='S';return '1';}},Symbol('radix'));}catch(e){if(e instanceof TypeError)caught++;}
try{parseInt({[Symbol.toPrimitive]:function(){return Symbol('result');}},bad);}catch(e){if(e instanceof TypeError)caught++;}
var a=parseInt('12',10,bad,Symbol('ignored')),b=parseFloat('1.25',bad,Symbol('ignored'));
var result=caught===4 && log==='S' && a===12 && b===1.25;
"#,
    );
}

#[test]
fn primitive_conversion_rejects_objects_and_noncallable_hooks_without_masking_errors() {
    check(
        r#"
var objects=[{[Symbol.toPrimitive]:1},{[Symbol.toPrimitive]:function(){return {}; }},
 {toString:function(){return {};},valueOf:function(){return {};}}],ok=true;
for(var i=0;i<objects.length;i++){
 var a=false,b=false,c=false;
 try{parseInt(objects[i]);}catch(e){a=e instanceof TypeError;}
 try{parseFloat(objects[i]);}catch(e){b=e instanceof TypeError;}
 try{parseInt('1',objects[i]);}catch(e){c=e instanceof TypeError;}
 ok=ok && a && b && c;
}
var result=ok;
"#,
    );
}

#[test]
fn parser_conversion_is_intrinsic_even_when_callbacks_poison_globals() {
    check(
        r#"
var pi=Number.parseInt,pf=Number.parseFloat,safe=Number.isSafeInteger,log='';
var source={toString:function(){log+='S';String=function(){throw 'String';};Number=function(){throw 'Number';};
 parseInt=function(){throw 'parseInt';};parseFloat=function(){throw 'parseFloat';};return 'ff';}},
 radix={valueOf:function(){log+='R';return 16;}};
var a=pi(source,radix),b=pf({toString:function(){log+='F';return '1.5';}});
var result=a===255 && b===1.5 && safe(a) && log==='SRF';
"#,
    );
}

#[test]
fn reentrant_parser_callbacks_keep_pending_values_and_aliases_separate() {
    check(
        r#"
var pi=Number.parseInt,pf=Number.parseFloat,log='',nested;
var input={[Symbol.toPrimitive]:function(h){log+='A'+h;nested=pf({toString:function(){log+='B';return '2.5x';}});return '101';}},
 radix={[Symbol.toPrimitive]:function(h){log+='C'+h;return pi({toString:function(){log+='D';return '2';}},10);}};
var value=pi(input,radix);var result=value===5 && nested===2.5 && log==='AstringBCnumberD';
"#,
    );
}

#[test]
fn converted_input_and_saved_intrinsic_aliases_survive_yields_and_collection() {
    let mut vm = runtime(
        r#"
var pi=Number.parseInt,pf=Number.parseFloat;delete Number.parseInt;delete Number.parseFloat;delete globalThis.parseInt;delete globalThis.parseFloat;
var nested=0,input={toString:function(){return '0'.repeat(10000)+'123';}},radix={valueOf:function(){
 for(var i=0;i<3000;i++){var discarded={a:i,b:'garbage'};}nested=pf({toString:function(){return '4.5tail';}});return 10;}};
var value=pi(input,radix);var result=value===123 && nested===4.5;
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
                let temporary = vm.create_object().unwrap();
                vm.define_property(&temporary, "pressure", JsValue::string("x".repeat(132_000)))
                    .unwrap();
            }
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(yields > 0);
    assert!(vm.stats().collections > before);
}

#[test]
fn throwing_input_and_radix_callbacks_keep_original_guest_source_locations() {
    let sources = [
        "var marker={};\nvar input={get toString(){\n throw marker;\n}};\nparseInt(input,10);",
        "var marker={};\nvar input={toString:function(){\n throw marker;\n}};\nparseFloat(input);",
        "var marker={};\nvar radix={get valueOf(){\n throw marker;\n}};\nparseInt('10',radix);",
    ];
    for url in ["fixture:number-builtins.js", "rustscript:builtin"] {
        for source in sources {
            let mut vm = runtime_at(url, source, JsLimits::default());
            match finish(&mut vm).unwrap_err() {
                JsError::Exception {
                    value,
                    source_url,
                    location,
                } => {
                    assert_eq!(value, vm.get_global("marker"));
                    assert_eq!(source_url, url);
                    assert_eq!(location.line, 3);
                }
                error => panic!("unexpected {error:?}"),
            }
        }
    }
}

#[test]
fn resource_termination_during_parser_callbacks_bypasses_guest_cleanup() {
    for (operation, limits, reason) in [
        (
            "parseInt({toString:function(){entered=true;while(true){}}},10)",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
            "fuel",
        ),
        (
            "parseInt('1',{valueOf:function(){entered=true;while(true){}}})",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
            "fuel",
        ),
        (
            "parseFloat({toString:function(){entered=true;var s='abcdef';while(true){s=s+s;}}})",
            JsLimits {
                heap_bytes: 1024 * 1024,
                ..JsLimits::default()
            },
            "heap",
        ),
    ] {
        let source = format!(
            "var entered=false,caught=false,finalized=false;try{{{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(&source, limits);
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(message) => assert!(message.contains(reason), "{message}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}

#[test]
fn long_primitive_inputs_charge_parser_work_without_catchable_exhaustion() {
    for operation in ["parseInt(input,2)", "parseFloat(input)"] {
        let source = format!(
            "var entered=false,caught=false,finalized=false;try{{entered=true;{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 20_000,
                ..JsLimits::default()
            },
        );
        vm.define_global("input", JsValue::string("1".repeat(100_000)));
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(message) => assert!(message.contains("fuel"), "{message}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}

#[test]
fn cancellation_of_a_pending_radix_conversion_discards_parser_continuation() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;try{parseInt('1',{valueOf:function(){entered=true;while(true){}}});}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    while vm.get_global("entered") != JsValue::Boolean(true) {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    }
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn primitive_string_to_number_uses_ecmascript_whitespace_on_both_ends() {
    check(
        r#"
var codes=[9,10,11,12,13,32,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288,65279],ok=true;
for(var i=0;i<codes.length;i++){
 var w=String.fromCharCode(codes[i]),s=w+'42'+w;
 ok=ok && Number(s)===42 && +s===42 && Math.pow(s,1)===42 && Object.is(Number(w),0) && Object.is(+w,0);
}
var invalid=[133,6158,8203,65533,55296,56320];
for(var j=0;j<invalid.length;j++){
 var c=String.fromCharCode(invalid[j]);
 ok=ok && Number.isNaN(Number(c+'42')) && Number.isNaN(+(c+'42')) && Number.isNaN(Math.pow('42'+c,1));
}
var result=ok && Number.isNaN(Number('1\uFEFF2')) && Object.is(Number('\uFEFF-0\uFEFF'),-0);
"#,
    );
}

#[test]
fn primitive_string_to_number_requires_full_numeric_grammar_not_a_parser_prefix() {
    check(
        r#"
var rows=[['',0],['  ',0],['-0',-0],['+0',0],['-0.0e+1',-0],['.5',0.5],['1.',1],['1.e2',100],
 ['+Infinity',Infinity],['-Infinity',-Infinity],['Infinity',Infinity],['1e309',Infinity],['-1e-400',-0],
 ['0x10',16],['0Xf',15],['0b101',5],['0B11',3],['0o17',15],['0O10',8],['010',10],
 ['42tail',NaN],['1e',NaN],['1e+',NaN],['1e- 2',NaN],['Infinitytail',NaN],['inf',NaN],['+',NaN],['.',NaN],
 ['0x',NaN],['0b2',NaN],['0o8',NaN],['0x1g',NaN],['0b10tail',NaN],['+0x10',NaN],['-0x10',NaN],
 ['+0b1',NaN],['-0o1',NaN],['1_0',NaN],['0x1_0',NaN],['0b1_0',NaN],['0o1_0',NaN],['1n',NaN],['\uFF11',NaN]];
var ok=true;
for(var i=0;i<rows.length;i++){
 var s=rows[i][0],n=rows[i][1];
 ok=ok && Object.is(Number(s),n) && Object.is(+s,n) && Object.is(Math.pow(s,1),n);
}
var result=ok && parseFloat('42tail')===42 && parseInt('0x1g',0)===1 && Number.isNaN(Number('42tail'));
"#,
    );
}

#[test]
fn primitive_nondecimal_strings_beyond_u64_round_once_to_binary64() {
    check(
        r#"
var rows=[['0b1'+'0'.repeat(100),Math.pow(2,100)],['0x1'+'0'.repeat(25),Math.pow(2,100)],
 ['0o1'+'0'.repeat(34),Math.pow(2,102)],['0b1'+'0'.repeat(52)+'1',9007199254740992],
 ['0b1'+'0'.repeat(51)+'11',9007199254740996],['0x20000000000001',9007199254740992],
 ['0x20000000000003',9007199254740996],['0xFFFFFFFFFFFFFFFF',18446744073709551616],
 ['0o400000000000000001',9007199254740992],['0x'+'f'.repeat(400),Infinity],
 ['0b'+'0'.repeat(1000)+'1',1],['0x'+'0'.repeat(1000)+'1',1],['0o'+'0'.repeat(1000)+'1',1],
 ['0b1'+'0'.repeat(100)+'x',NaN],['0x'+'f'.repeat(400)+'g',NaN],['0o'+'7'.repeat(400)+'8',NaN]];
var ok=true;for(var i=0;i<rows.length;i++){
 var s=rows[i][0],n=rows[i][1];ok=ok && Object.is(Number(s),n) && Object.is(+s,n) && Object.is(Math.pow(s,1),n);
}
var result=ok;
"#,
    );
}

#[test]
fn long_primitive_string_numeric_conversion_is_metered_across_consumers() {
    for operation in [
        "Number(input)",
        "+input",
        "Math.pow(input,1)",
        "parseInt('1',input)",
    ] {
        let source = format!(
            "var entered=false,caught=false,finalized=false;try{{entered=true;{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 20_000,
                ..JsLimits::default()
            },
        );
        vm.define_global(
            "input",
            JsValue::string(format!("0b{}", "1".repeat(100_000))),
        );
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(message) => assert!(message.contains("fuel"), "{message}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}

#[test]
fn number_formatting_rounds_exact_ties_up_and_validates_in_specified_order() {
    check(
        r#"
var range=0;
try{(1).toFixed(101);}catch(e){range+=e instanceof RangeError;}
try{(1).toExponential(-1);}catch(e){range+=e instanceof RangeError;}
try{(1).toPrecision(0);}catch(e){range+=e instanceof RangeError;}
try{(1).toString(37);}catch(e){range+=e instanceof RangeError;}
try{(1).toString(1);}catch(e){range+=e instanceof RangeError;}
var result=range===5 &&
 (0.5).toFixed(0)==='1' && (2.5).toFixed(0)==='3' && (1.005).toFixed(2)==='1.00' &&
 (-1.5).toFixed(0)==='-2' && (1e21).toFixed(2)==='1e+21' && (0).toFixed(2)==='0.00' &&
 (123456).toExponential(2)==='1.23e+5' && (123456).toExponential()==='1.23456e+5' &&
 (0).toExponential()==='0e+0' && NaN.toExponential(1000)==='NaN' &&
 (123.456).toPrecision(4)==='123.5' && (0.0000001234).toPrecision(2)==='1.2e-7' &&
 (123456).toPrecision(2)==='1.2e+5' && (1.25).toPrecision()==='1.25' &&
 Infinity.toPrecision(1000)==='Infinity' &&
 (255).toString(16)==='ff' && (0.5).toString(2)==='0.1' && (-0.75).toString(4)==='-0.3' &&
 NaN.toString(2)==='NaN' && (-Infinity).toString(36)==='-Infinity' &&
 Math.pow(2,70).toString(16)==='400000000000000000' &&
 Number.prototype.toExponential.length===1 && Number.prototype.toPrecision.length===1;
"#,
    );
}

#[test]
fn math_additions_keep_signed_zero_integer_and_special_value_results() {
    check(
        r#"
function neg(v){return v===0 && 1/v===-Infinity;}
function pos(v){return v===0 && 1/v===Infinity;}
var result=
 Math.clz32(1)===31 && Math.clz32(0)===32 && Math.clz32(-1)===0 && Math.clz32(4294967296)===32 &&
 Math.imul(0xffffffff,5)===-5 && Math.imul(2,4)===8 && Math.imul.length===2 &&
 Math.fround(5.5)===5.5 && Math.fround(5.05)!==5.05 && Math.f16round(1.337)===1.3369140625 &&
 Math.hypot()===0 && Math.hypot(3,4)===5 && Math.hypot(NaN,Infinity)===Infinity && Math.hypot.length===2 &&
 Math.cbrt(27)===3 && neg(Math.cbrt(-0)) && Math.log2(8)===3 && Math.log1p(0)===0 && Math.expm1(0)===0 &&
 neg(Math.asinh(-0)) && neg(Math.sinh(-0)) && neg(Math.tanh(-0)) && neg(Math.atanh(-0)) &&
 Math.cosh(0)===1 && Math.acosh(1)===0 && Math.acosh(0)!==Math.acosh(0) && Math.tanh(Infinity)===1 &&
 neg(Math.round(-0)) && neg(Math.round(-0.5)) && Math.round(0.49999999999999994)===0 && Math.round(2.5)===3 &&
 neg(Math.min(0,-0)) && pos(Math.max(-0,0)) &&
 Math.pow(1,NaN)!==Math.pow(1,NaN) && Math.pow(-1,Infinity)!==Math.pow(-1,Infinity) &&
 (1)**NaN!==(1)**NaN && (-1)**-Infinity!==(-1)**-Infinity && 2**10===1024;
var order='';
Math.hypot({valueOf(){order+='a';return 3;}},{valueOf(){order+='b';return 4;}});
result=result && order==='ab';
"#,
    );
}
