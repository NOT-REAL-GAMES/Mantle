use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let mut runtime = JsRuntime::new(limits);
    runtime
        .install(
            compile(
                "fixture:symbol-properties.js",
                source,
                SourceTrust::UntrustedDocument,
            )
            .unwrap(),
        )
        .unwrap();
    runtime
}
fn finish(runtime: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        match runtime.run(&mut JsEmptyHost)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut runtime = runtime(source, JsLimits::default());
    if let Err(error) = finish(&mut runtime) {
        panic!("{}", runtime.describe_error(&error));
    }
    assert_eq!(runtime.get_global("result"), JsValue::Boolean(true));
    runtime
}

#[test]
fn identity_never_aliases_descriptions_strings_indices_or_length() {
    check(
        r#"
var a=Symbol('0'),b=Symbol('0'),length=Symbol('length'),o=[];
o[a]=10;o[b]=20;o['0']=30;o[length]=99;
var result=a!==b && o[a]===10 && o[b]===20 && o[0]===30 && o[length]===99 && o.length===1 && a in o && b in o;
delete o[a];result=result && !(a in o) && o[b]===20 && o[0]===30;
"#,
    );
}

#[test]
fn own_keys_group_indices_strings_and_symbols_with_delete_reinsert_order() {
    check(
        r#"
var a=Symbol('a'),b=Symbol('b'),o={};o[a]=1;o.z=2;o['10']=3;o[b]=4;o['2']=5;o.a=6;
var keys=Reflect.ownKeys(o),result=keys.length===6 && keys[0]==='2' && keys[1]==='10' && keys[2]==='z' && keys[3]==='a' && keys[4]===a && keys[5]===b;
delete o[a];o[a]=7;keys=Reflect.ownKeys(o);result=result && keys[4]===b && keys[5]===a;
o[b]=8;keys=Reflect.ownKeys(o);result=result && keys[4]===b && keys[5]===a;
"#,
    );
}

#[test]
fn reflection_separates_non_enumerable_symbols_from_names() {
    check(
        r#"
var a=Symbol('a'),b=Symbol('b'),o={x:1};Object.defineProperty(o,a,{value:2});o[b]=3;
var symbols=Object.getOwnPropertySymbols(o),d=Object.getOwnPropertyDescriptor(o,a);
var result=symbols.length===2 && symbols[0]===a && symbols[1]===b && Object.getOwnPropertyNames(o).join(',')==='x' &&
 d.value===2 && !d.writable && !d.enumerable && !d.configurable && o.hasOwnProperty(a) && !o.propertyIsEnumerable(a) && o.propertyIsEnumerable(b);
"#,
    );
}

#[test]
fn string_only_enumeration_omits_symbols_on_own_and_inherited_objects() {
    check(
        r#"
var a=Symbol('own'),b=Symbol('inherited'),p={inherited:2};p[b]=9;var o=Object.create(p);o.x=1;o[a]=7;
var names='';for(var k in o)names+=k+',';
var result=Object.keys(o).join(',')==='x' && Object.values(o).join(',')==='1' && Object.entries(o)[0].join(',')==='x,1' && names==='x,inherited,';
"#,
    );
}

#[test]
fn symbol_accessors_use_original_receiver_and_delete_only_the_matching_key() {
    check(
        r#"
var s=Symbol('value'),p={},calls='',o=Object.create(p);
Object.defineProperty(p,s,{get:function(){calls+='g';return this.saved;},set:function(v){calls+='s';this.saved=v;},configurable:true});
o[s]=8;var value=o[s];var result=value===8 && calls==='sg' && o.saved===8 && !o.hasOwnProperty(s);
Object.defineProperty(o,s,{value:10,configurable:true});result=result && o[s]===10;delete o[s];result=result && o[s]===8;
"#,
    );
}

#[test]
fn symbol_descriptions_cannot_alias_string_exotic_indices() {
    check(
        r#"
var zero=Symbol('0'),length=Symbol('length'),o=new String('ab');o[zero]=3;o[length]=4;
var result=o[0]==='a' && o.length===2 && o[zero]===3 && o[length]===4 && Object.getOwnPropertySymbols(o).length===2 && Object.getOwnPropertyNames(o).join(',')==='0,1,length';
"#,
    );
}

#[test]
fn freeze_and_seal_apply_to_symbol_descriptors() {
    check(
        r#"
var a=Symbol(),o={};o[a]=1;Object.freeze(o);var n=0;
try{(function(){'use strict';o[a]=2;})();}catch(e){if(e instanceof TypeError)n++;}
try{(function(){'use strict';delete o[a];})();}catch(e){if(e instanceof TypeError)n++;}
var b=Symbol(),p={};p[b]=3;Object.seal(p);p[b]=4;
var result=n===2 && o[a]===1 && Object.isFrozen(o) && Object.isSealed(p) && !Object.isFrozen(p) && p[b]===4 && !Object.getOwnPropertyDescriptor(p,b).configurable;
"#,
    );
}

#[test]
fn define_property_object_key_uses_intrinsic_string_hint_before_descriptor_fields() {
    check(
        r#"
var s=Symbol('target'),log='',k={};k[Symbol.toPrimitive]=function(h){log+='k'+h;return s;};
var d={get enumerable(){log+='e';return true;},get configurable(){log+='c';return true;},get value(){log+='v';return 7;},get writable(){log+='w';return true;}};
var o={};Object.defineProperty(o,k,d);var result=log==='kstringecvw' && o[s]===7 && Object.getOwnPropertySymbols(o)[0]===s;
"#,
    );
}

#[test]
fn reflection_object_keys_use_yielding_symbol_conversion() {
    check(
        r#"
var s=Symbol(),o={},log='',key={};o[s]=9;key[Symbol.toPrimitive]=function(h){log+=h+';';return s;};
var result=Object.prototype.hasOwnProperty.call(o,key) && Object.prototype.propertyIsEnumerable.call(o,key) && Object.getOwnPropertyDescriptor(o,key).value===9 && log==='string;string;string;';
"#,
    );
}

#[test]
fn define_properties_normalizes_all_symbol_descriptors_before_mutation() {
    check(
        r#"
var a=Symbol('a'),b=Symbol('b'),o={},definitions={},log='';
Object.defineProperty(definitions,a,{enumerable:true,get:function(){log+='a';return {value:1,enumerable:true};}});
Object.defineProperty(definitions,b,{enumerable:true,get:function(){log+=o.hasOwnProperty(a)?'bad':'b';return {value:2,enumerable:true};}});
Object.defineProperties(o,definitions);var result=log==='ab' && o[a]===1 && o[b]===2;
var target={},bad={};bad[a]={value:3};bad[b]={get:7};try{Object.defineProperties(target,bad);}catch(e){result=result && e instanceof TypeError && !target.hasOwnProperty(a);}
"#,
    );
}

#[test]
fn define_properties_rechecks_symbol_enumerability_after_prior_getter() {
    check(
        r#"
var a=Symbol('a'),b=Symbol('b'),defs={},target={},log='';
Object.defineProperty(defs,a,{enumerable:true,get:function(){log+='a';Object.defineProperty(defs,b,{enumerable:false});return {value:1};}});
Object.defineProperty(defs,b,{enumerable:true,configurable:true,get:function(){log+='b';return {value:2};}});
Object.defineProperties(target,defs);var result=log==='a' && target[a]===1 && !target.hasOwnProperty(b);
"#,
    );
}

#[test]
fn assign_snapshots_all_keys_then_rechecks_each_symbol_enumerability() {
    check(
        r#"
var a=Symbol('a'),b=Symbol('b'),c=Symbol('c'),source={},target={},log='';
Object.defineProperty(source,a,{enumerable:true,get:function(){log+='a';source[c]=3;Object.defineProperty(source,b,{enumerable:false});return 1;}});
Object.defineProperty(source,b,{enumerable:true,configurable:true,get:function(){log+='b';return 2;}});
Object.defineProperty(target,a,{set:function(v){log+='s'+v;}});
var result=Object.assign(target,source)===target && log==='as1' && !target.hasOwnProperty(b) && !target.hasOwnProperty(c);
"#,
    );
}

#[test]
fn object_create_copies_symbol_descriptor_keys() {
    check(
        r#"
var s=Symbol('member'),definitions={};definitions[s]={value:5,enumerable:true};var p={},o=Object.create(p,definitions);
var result=Object.getPrototypeOf(o)===p && o[s]===5 && Object.getOwnPropertySymbols(o)[0]===s && Object.keys(o).length===0;
"#,
    );
}

#[test]
fn json_omits_primitive_symbols_and_symbol_keys_but_preserves_wrappers() {
    check(
        r#"
var s=Symbol('value'),o={keep:1,value:s},calls=0;Object.defineProperty(o,s,{enumerable:true,get:function(){calls++;throw 'symbol key read';}});
var boxed=Object(s);boxed.x=2;
var result=JSON.stringify(s)===undefined && JSON.stringify(o)==='{"keep":1}' && JSON.stringify([s])==='[null]' && JSON.stringify(boxed)==='{"x":2}' && calls===0;
"#,
    );
}

#[test]
fn json_replacer_observes_symbol_values_before_omission() {
    check(
        r#"
var s=Symbol('value'),log='',o={value:s};o[s]=9;
function replacer(k,v){log+=k+';';return typeof v==='symbol'?'converted':v;}
var a=JSON.stringify(o,replacer),b=JSON.stringify(s,replacer),c=JSON.stringify([s],replacer);
var result=a==='{"value":"converted"}' && b==='"converted"' && c==='["converted"]' && log===';value;;;0;';
"#,
    );
}

#[test]
fn json_replacer_array_does_not_stringify_symbol_entries() {
    check(
        r#"
var s=Symbol('x'),o={x:1};o[s]=2;var result=JSON.stringify(o,[s,Object(s)])==='{}';
"#,
    );
}

#[test]
fn primitive_hook_getter_and_call_receive_correct_receiver_and_hint() {
    check(
        r#"
var log='',o={};Object.defineProperty(o,Symbol.toPrimitive,{get:function(){log+='g';return function(h){log+=h+':'+(this===o)+';';return h==='string'?'text':7;};}});
var a=o+1,b=+o,c=String(o);var result=a===8 && b===7 && c==='text' && log==='gdefault:true;gnumber:true;gstring:true;';
"#,
    );
}

#[test]
fn primitive_hook_nullish_falls_back_and_noncallable_or_object_result_throws() {
    check(
        r#"
var o={valueOf:function(){return 7;},toString:function(){return 'text';}},checks=0;o[Symbol.toPrimitive]=null;
var result=+o===7 && String(o)==='text';o[Symbol.toPrimitive]=undefined;result=result && o+1===8;
o[Symbol.toPrimitive]=3;try{+o;}catch(e){if(e instanceof TypeError)checks++;}
o[Symbol.toPrimitive]=function(){return {};};try{String(o);}catch(e){if(e instanceof TypeError)checks++;}
result=result && checks===2;
"#,
    );
}

#[test]
fn primitive_hook_throwing_getter_and_call_preserve_guest_identity() {
    check(
        r#"
var marker={},o={},touched=false,n=0;Object.defineProperty(o,Symbol.toPrimitive,{get:function(){throw marker;},configurable:true});
o.toString=function(){touched=true;return '';};try{String(o);}catch(e){if(e===marker)n++;}
Object.defineProperty(o,Symbol.toPrimitive,{value:function(){throw marker;}});try{+o;}catch(e){if(e===marker)n++;}
var result=n===2 && !touched;
"#,
    );
}

#[test]
fn symbol_conversion_is_not_a_description_based_numeric_or_string_fallback() {
    check(
        r#"
var s=Symbol('7'),n=0;try{+s;}catch(e){if(e instanceof TypeError)n++;}try{s+'';}catch(e){if(e instanceof TypeError)n++;}
try{s<8;}catch(e){if(e instanceof TypeError)n++;}try{new String(s);}catch(e){if(e instanceof TypeError)n++;}
var result=n===4 && s!==Symbol('7') && !(s==true) && !(s=='7') && s==Object(s) && typeof s==='symbol' && !!s;
"#,
    );
}

#[test]
fn boxed_symbol_obeys_overridden_primitive_hook() {
    check(
        r#"
var s=Symbol('x'),o=Object(s),hints='';Object.defineProperty(o,Symbol.toPrimitive,{value:function(h){hints+=h+';';return 9;}});
var result=String(o)==='9' && +o===9 && o==9 && hints==='string;number;default;';
"#,
    );
}

#[test]
fn object_to_string_reads_tag_getter_and_ignores_nonstring_tag() {
    check(
        r#"
var o={},log='';Object.defineProperty(o,Symbol.toStringTag,{configurable:true,get:function(){log+='g';return 'Custom';}});
var first=Object.prototype.toString.call(o);Object.defineProperty(o,Symbol.toStringTag,{value:7});
var result=first==='[object Custom]' && Object.prototype.toString.call(o)==='[object Object]' && log==='g';
"#,
    );
}

#[test]
fn object_to_string_tag_getter_preserves_abrupt_completion() {
    check(
        r#"
var marker={},o={},result=false;Object.defineProperty(o,Symbol.toStringTag,{get:function(){throw marker;}});
try{Object.prototype.toString.call(o);}catch(e){result=e===marker;}
"#,
    );
}

#[test]
fn namespace_and_symbol_tags_are_observable_and_removable() {
    check(
        r#"
var s=Symbol(),result=Object.prototype.toString.call(s)==='[object Symbol]' && Object.prototype.toString.call(Math)==='[object Math]' && Object.prototype.toString.call(JSON)==='[object JSON]';
delete Math[Symbol.toStringTag];delete JSON[Symbol.toStringTag];delete Symbol.prototype[Symbol.toStringTag];
result=result && Object.prototype.toString.call(Math)==='[object Object]' && Object.prototype.toString.call(JSON)==='[object Object]' && Object.prototype.toString.call(s)==='[object Object]';
"#,
    );
}

#[test]
fn date_primitive_protocol_is_generic_and_deletion_changes_default_hint() {
    check(
        r#"
var d=new Date(0),log='';d.valueOf=function(){log+='v';return 7;};d.toString=function(){log+='s';return 'date';};
var first=d+'';delete Date.prototype[Symbol.toPrimitive];var second=d+'';
var result=first==='date' && second==='7' && log==='sv';
"#,
    );
}

#[test]
fn date_primitive_protocol_accepts_only_exact_hints_and_preserves_order() {
    check(
        r#"
var f=Date.prototype[Symbol.toPrimitive],o={valueOf:function(){return 7;},toString:function(){return 'text';}},n=0;
var result=f.call(o,'default')==='text' && f.call(o,'string')==='text' && f.call(o,'number')===7;
try{f.call(o,{toString:function(){throw 'must not coerce';}});}catch(e){if(e instanceof TypeError)n++;}
try{f.call(3,'number');}catch(e){if(e instanceof TypeError)n++;}result=result && n===2;
"#,
    );
}

#[test]
fn computed_symbol_class_methods_and_super_keep_symbol_names() {
    check(
        r#"
var s=Symbol('method'),g=Symbol(),A=class { [s](){return 7;} get [g](){return 8;} },B=class extends A { [s](){return super[s]()+1;} };
var b=new B(),d=Object.getOwnPropertyDescriptor(A.prototype,g);
var result=b[s]()===8 && b[g]===8 && A.prototype[s].name==='[method]' && B.prototype[s].name==='[method]' && d.get.name==='get ';
"#,
    );
}

#[test]
fn property_key_and_wrapper_keep_symbol_identity_across_yielding_collection() {
    let runtime = check(
        r#"
var owner={},wrapper;
(function(){var s=Symbol('\uD800');owner[s]=17;wrapper=Object(s);})();
for(var i=0;i<2500;i++){var garbage={text:'x'.repeat(128)};}
var retained=Object.getOwnPropertySymbols(owner)[0];
var nested={};nested[Symbol.toPrimitive]=function(h){
    for(var i=0;i<2500;i++){var garbage={text:'x'.repeat(128)};}
    var key={};key[Symbol.toPrimitive]=function(){return retained;};
    return Reflect.ownKeys(Object.assign({},owner))[0]===key[Symbol.toPrimitive]() ? retained : 'bad';
};
var result=wrapper.valueOf()===retained && retained.description==='\uD800' && owner[nested]===17;
"#,
    );
    assert!(runtime.stats().yields > 0);
    assert!(runtime.stats().collections > 1);
}

#[test]
fn primitive_hook_fuel_exhaustion_bypasses_guest_catch_and_finally() {
    let mut runtime = runtime(
        r#"
var caught=false,o={};Object.defineProperty(o,Symbol.toPrimitive,{get:function(){while(true){}}});
try{+o;}catch(e){caught=true;}finally{caught=true;}
"#,
        JsLimits {
            fuel: 50000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut runtime), Err(JsError::Resource(_))));
    assert_eq!(runtime.get_global("caught"), JsValue::Boolean(false));
}

#[test]
fn nested_tag_getter_throw_keeps_authored_source_location() {
    let mut runtime = runtime(
        "var o={};\nObject.defineProperty(o,Symbol.toStringTag,{get:function(){throw 123;}});\nObject.prototype.toString.call(o);",
        JsLimits::default(),
    );
    let error = finish(&mut runtime).unwrap_err();
    assert!(
        matches!(error, JsError::Exception { value: JsValue::Number(123.0), ref source_url, location } if source_url=="fixture:symbol-properties.js" && location.line==2)
    );
}

#[test]
fn duplicate_literal_symbol_keys_keep_order_and_replace_accessor_kind() {
    let vm = check(
        r#"var a=Symbol('a'),b=Symbol('b'),o={[a]:1,[b]:2,[a]:3};
        var keys=Reflect.ownKeys(o),result=keys[0]===a && keys[1]===b && o[a]===3;
        o={get [a](){throw 'stale';},[b]:2,[a]:9};keys=Reflect.ownKeys(o);
        result=result && keys[0]===a && keys[1]===b && o[a]===9;
        class A{[a](){return 1;}[b](){return 2;}[a](){return 3;}}
        keys=Object.getOwnPropertySymbols(A.prototype);
        result=result && keys[0]===a && keys[1]===b && new A()[a]()===3;"#,
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
