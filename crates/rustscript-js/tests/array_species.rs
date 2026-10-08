use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:array-species.js", source, limits)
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
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
    vm
}
const METHODS: [(&str, &str); 5] = [
    ("map", "a.map(function(v){return v;})"),
    ("filter", "a.filter(function(){return true;})"),
    ("slice", "a.slice()"),
    ("splice", "a.splice(0,2)"),
    ("concat", "a.concat()"),
];

#[test]
fn array_species_accessor_metadata_receiver_and_nonconstruction() {
    check(
        r#"
var d=Object.getOwnPropertyDescriptor(Array,Symbol.species),g=d.get,l=Object.getOwnPropertyDescriptor(g,'length'),n=Object.getOwnPropertyDescriptor(g,'name'),o={},s=Symbol(),caught=0;
try{new g();}catch(e){if(e instanceof TypeError)caught++;}
var b=g.bind(Array);try{new b();}catch(e){if(e instanceof TypeError)caught++;}
var result=d.set===undefined && !d.enumerable && d.configurable && g.length===0 && g.name==='get [Symbol.species]' && !Object.hasOwn(g,'prototype') &&
 !l.writable && !l.enumerable && l.configurable && !n.writable && !n.enumerable && n.configurable && caught===2 &&
 g.call(Array)===Array && g.call(o)===o && g.call(s)===s && g.call(null)===null && g.call(undefined)===undefined && g.call(7)===7;
"#,
    );
}

#[test]
fn every_species_method_uses_one_get_sequence_and_one_length_argument() {
    for (method, expression) in METHODS {
        let length = if matches!(method, "filter" | "concat") {
            0
        } else {
            2
        };
        check(&format!(
            r#"
var a=[20,22],log='',target={{}},holder={{}},C=function(n){{log+='N'+n+':'+arguments.length+':'+(new.target===C);return target;}};
Object.defineProperty(a,'constructor',{{get:function(){{log+='C'+(this===a);return holder;}}}});
Object.defineProperty(holder,Symbol.species,{{get:function(){{log+='S'+(this===holder);return C;}}}});
var r={expression};var result=r===target && r[0]===20 && r[1]===22 && log==='CtrueStrueN{length}:1:true';
"#
        ));
    }
}

#[test]
fn nonarray_receivers_ignore_constructor_and_species_properties() {
    check(
        r#"
var calls=0,holder={get [Symbol.species](){calls++;throw 'species';}},o={0:42,length:1,get constructor(){calls++;return holder;}};
var a=Array.prototype.map.call(o,function(v){return v;}),b=Array.prototype.filter.call(o,function(){return true;}),c=Array.prototype.slice.call(o),d=Array.prototype.splice.call(o,0,0),e=Array.prototype.concat.call(o);
var result=calls===0 && Array.isArray(a) && a[0]===42 && b[0]===42 && c[0]===42 && d.length===0 && e[0]===o;
"#,
    );
}

#[test]
fn undefined_constructor_defaults_but_null_and_other_primitives_reject() {
    for (_, expression) in METHODS {
        check(&format!(
            r#"
var values=[null,1,false,'x',Symbol('constructor')],rejected=0,a=[20,22];a.constructor=undefined;
var defaults=Array.isArray({expression});
for(var i=0;i<values.length;i++){{a=[20,22];a.constructor=values[i];try{{{expression};}}catch(e){{if(e instanceof TypeError)rejected++;}}}}
var result=defaults && rejected===5;
"#
        ));
    }
}

#[test]
fn nullish_species_defaults_but_other_nonconstructors_reject_without_coercion() {
    for (_, expression) in METHODS {
        check(&format!(
            r#"
var defaults=0,rejected=0,calls=0,a,values=[null,undefined];
for(var i=0;i<values.length;i++){{a=[20,22];a.constructor={{[Symbol.species]:values[i]}};if(Array.isArray({expression}))defaults++;}}
values=[{{valueOf:function(){{calls++;return Array;}}}},1,false,'x',Symbol(),()=>({{}})];
for(var i=0;i<values.length;i++){{a=[20,22];a.constructor={{[Symbol.species]:values[i]}};try{{{expression};}}catch(e){{if(e instanceof TypeError)rejected++;}}}}
var result=defaults===2 && rejected===6 && calls===0;
"#
        ));
    }
}

#[test]
fn map_and_filter_callback_validation_precedes_constructor_access() {
    check(
        r#"
var a=[1],calls=0,caught=0;Object.defineProperty(a,'constructor',{get:function(){calls++;throw 'constructor';}});
try{a.map(null);}catch(e){if(e instanceof TypeError)caught++;}
try{a.filter({});}catch(e){if(e instanceof TypeError)caught++;}
var result=caught===2 && calls===0;
"#,
    );
}

#[test]
fn index_coercion_precedes_species_and_constructor_mutations_are_live() {
    check(
        r#"
var a=[1,2,3],log='',holder={},target={};
Object.defineProperty(a,'constructor',{get:function(){log+='C';return holder;}});
Object.defineProperty(holder,Symbol.species,{get:function(){log+='S';return function(n){log+='N'+n;a[1]=42;return target;};}});
var r=a.slice({valueOf:function(){log+='A';return 1;}},{valueOf:function(){log+='B';return 2;}});
var result=r===target && r[0]===42 && r.length===1 && log==='ABCSN1';
"#,
    );
}

#[test]
fn zero_length_inputs_still_construct_and_empty_frozen_targets_expose_length_policy() {
    for (method, _) in METHODS {
        let expression = match method {
            "map" => "a.map(function(){throw 'callback';})",
            "filter" => "a.filter(function(){throw 'callback';})",
            "slice" => "a.slice()",
            "splice" => "a.splice()",
            _ => "a.concat()",
        };
        let requires_length = !matches!(method, "map" | "filter");
        check(&format!(
            r#"
var a=[],target=Object.freeze({{}}),calls=0,caught=false,r;
a.constructor={{[Symbol.species]:function(n){{calls++;if(n!==0)throw 'length';return target;}}}};
try{{r={expression};}}catch(e){{caught=e instanceof TypeError;}}
var result=calls===1 && caught==={requires_length} && ({requires_length} || r===target);
"#
        ));
    }
}

#[test]
fn map_and_filter_do_not_set_or_read_custom_result_length() {
    for expression in [
        "a.map(function(v){return v;})",
        "a.filter(function(){return true;})",
    ] {
        check(&format!(
            r#"
var a=[20,22],target={{get length(){{throw 'read';}},set length(v){{throw 'write';}}}};
a.constructor={{[Symbol.species]:function(){{return target;}}}};var r={expression};
var result=r===target && r[0]===20 && r[1]===22;
"#
        ));
    }
}

#[test]
fn slice_and_concat_set_final_length_after_creating_data_and_holes() {
    for expression in ["a.slice()", "a.concat()"] {
        check(&format!(
            r#"
var a=[20,,22,,],log='',target={{set length(v){{log+=v+':'+this[0]+':'+this[2];}}}};
a.constructor={{[Symbol.species]:function(){{return target;}}}};var r={expression};
var result=r===target && log==='4:20:22' && !Object.hasOwn(r,'1') && !Object.hasOwn(r,'3');
"#
        ));
    }
}

#[test]
fn splice_sets_removed_length_before_mutating_source_and_propagates_failure() {
    check(
        r#"
var a=[1,2,3],marker={},log='',target={set length(v){log+=v+':'+a.join(',')+':'+this[0];throw marker;}};
a.constructor={[Symbol.species]:function(){return target;}};var caught=false;
try{a.splice(1,1,9);}catch(e){caught=e===marker;}
var result=caught && log==='1:1,2,3:2' && a.join(',')==='1,2,3' && target[0]===2;
"#,
    );
}

#[test]
fn result_definition_uses_full_own_data_and_never_an_inherited_setter() {
    for (_, expression) in METHODS {
        check(&format!(
            r#"
var calls=0,p={{set 1(v){{calls++;throw 'setter';}}}},target=Object.create(p),a=[20,22];
Object.defineProperty(target,'0',{{value:7,writable:false,enumerable:false,configurable:true}});
a.constructor={{[Symbol.species]:function(){{return target;}}}};var r={expression},d=Object.getOwnPropertyDescriptor(r,'0');
var result=r===target && d.value===20 && d.writable && d.enumerable && d.configurable && r[1]===22 && Object.hasOwn(r,'1') && calls===0;
"#
        ));
    }
}

#[test]
fn nonconfigurable_or_nonextensible_custom_results_fail_at_definition() {
    for (_, expression) in METHODS {
        for preparation in [
            "Object.defineProperty(target,'0',{value:7,writable:true,enumerable:true,configurable:false});",
            "Object.preventExtensions(target);",
        ] {
            check(&format!(
                r#"
var a=[20,22],target={{}},caught=false;{preparation}
a.constructor={{[Symbol.species]:function(){{return target;}}}};
try{{{expression};}}catch(e){{caught=e instanceof TypeError;}}
var result=caught && !Object.hasOwn(target,'1');
"#
            ));
        }
    }
}

#[test]
fn species_can_return_mapped_arguments_and_definition_updates_live_parameter() {
    check(
        r#"
function f(x){var target=arguments,a=[42];a.constructor={[Symbol.species]:function(){return target;}};var r=a.map(function(v){return v;});return r===target && x===42 && r[0]===42;}
var result=f(1);
"#,
    );
}

#[test]
fn bound_and_ordinary_species_constructors_preserve_construct_semantics() {
    check(
        r#"
var target={},seen='',C=function(prefix,n){seen=prefix+':'+n+':'+(new.target===C);return target;},a=[20,22];
a.constructor={[Symbol.species]:C.bind(null,'bound')};var r=a.slice();
function D(n){this.request=n;return 7;}a.constructor={[Symbol.species]:D};var d=a.map(function(v){return v;});
var result=r===target && seen==='bound:2:true' && Object.getPrototypeOf(d)===D.prototype && d.request===2 && d[0]===20 && !Object.hasOwn(d,'length');
"#,
    );
}

#[test]
fn array_subclasses_have_real_array_slots_and_default_species_prototypes() {
    check(
        r#"
class Sub extends Array {}var a=new Sub(20,22),mapped=a.map(function(v){return v;}),filtered=a.filter(function(){return true;}),sliced=a.slice(),removed=a.splice(0,0),concatenated=a.concat([7]);
var values=[a,mapped,filtered,sliced,removed,concatenated],ok=true;
for(var i=0;i<values.length;i++){ok=ok && Array.isArray(values[i]) && Object.getPrototypeOf(values[i])===Sub.prototype;}
var holey=new Sub(3),caught=false;try{new Sub(1.5);}catch(e){caught=e instanceof RangeError;}
var result=ok && mapped[0]===20 && concatenated[2]===7 && holey.length===3 && !Object.hasOwn(holey,'0') && caught;
"#,
    );
}

#[test]
fn array_subclasses_override_species_and_dynamic_bound_super_keeps_new_target() {
    check(
        r#"
var target={},seen='';function Result(n){seen+='N'+n;return target;}
class Sub extends Array {static get [Symbol.species](){seen+='S';return Result;}}
var a=new Sub(20,22),r=a.map(function(v){return v;});
class Other extends Array {}Object.setPrototypeOf(Other,Array.bind(null,1,2));var other=new Other(3);
var result=r===target && r[0]===20 && seen==='SN2' && Array.isArray(other) && Object.getPrototypeOf(other)===Other.prototype && other.join(',')==='1,2,3';
"#,
    );
}

#[test]
fn global_array_and_symbol_mutations_do_not_replace_intrinsic_defaults_or_keys() {
    check(
        r#"
var A=Array,S=Symbol,a=[20,22],slice=A.prototype.slice,map=A.prototype.map,concat=A.prototype.concat,target={},species=S.species,spread=S.isConcatSpreadable;
a.constructor=undefined;var b=[42];b.constructor={[species]:function(){return target;}};var o={0:7,length:1,[spread]:true};
Array=function(){throw 'Array';};Symbol=function(){throw 'Symbol';};
var x=slice.call(a),y=map.call(b,function(v){return v;}),z=concat.call([],o);
var result=A.isArray(x) && x[0]===20 && y===target && y[0]===42 && z[0]===7;
"#,
    );
}

#[test]
fn concat_spreadability_truthiness_defaults_and_primitive_shortcut_are_observable() {
    check(
        r#"
var calls=0,flag={get [Symbol.toPrimitive](){calls++;throw 'coerce';}},o={0:42,length:1,[Symbol.isConcatSpreadable]:flag},a=[1];a[Symbol.isConcatSpreadable]=false;
Object.defineProperty(Number.prototype,Symbol.isConcatSpreadable,{get:function(){calls++;throw 'number';},configurable:true});
var r=[].concat(a,o,7);delete Number.prototype[Symbol.isConcatSpreadable];
var absent={0:9,length:1},empty={get length(){throw 'length';},[Symbol.isConcatSpreadable]:null},q=[].concat(absent,empty);
var result=r.length===3 && r[0]===a && r[1]===42 && r[2]===7 && q[0]===absent && q[1]===empty && calls===0;
"#,
    );
}

#[test]
fn concat_species_precedes_spreadability_and_later_input_hooks_are_live() {
    check(
        r#"
var log='',target={},a=[1],later={0:3,length:1,[Symbol.isConcatSpreadable]:false};
a.constructor={get [Symbol.species](){log+='S';return function(n){log+='N'+n;return target;};}};
Object.defineProperty(a,Symbol.isConcatSpreadable,{get:function(){log+='A';return true;}});
var first={length:1,[Symbol.isConcatSpreadable]:true,get 0(){log+='G';later[Symbol.isConcatSpreadable]=true;return 2;}};
var r=a.concat(first,later);var result=r===target && r.length===3 && r[0]===1 && r[1]===2 && r[2]===3 && log==='SN0AG';
"#,
    );
}

#[test]
fn spreadable_ordinary_sources_keep_holes_utf16_and_live_length_snapshot() {
    check(
        r#"
var p={1:22},o=Object.create(p);o.length=3;o[Symbol.isConcatSpreadable]=true;o[0]=20;
var s=Object('A\uD83D\uDE00\uD800');s[Symbol.isConcatSpreadable]=true;var a=[].concat(o,s);
var live={length:2,[Symbol.isConcatSpreadable]:true,get 0(){this[1]=42;this[2]='later';this.length=3;return 1;}},b=[].concat(live);
var result=a.length===7 && a[0]===20 && a[1]===22 && !Object.hasOwn(a,'2') && a[4].charCodeAt(0)===0xD83D && a[5].charCodeAt(0)===0xDE00 && a[6].charCodeAt(0)===0xD800 && b.length===2 && b[1]===42;
"#,
    );
}

#[test]
fn sparse_array_maximum_length_custom_map_and_filter_do_not_materialize_holes() {
    let vm = check(
        r#"
var a=[];a.length=4294967295;a[4294967294]=42;var requests='',target={},calls=0;
a.constructor={[Symbol.species]:function(n){requests+=n+';';return target;}};
var mapped=a.map(function(v,k){calls++;return v;});var high=mapped[4294967294];
var filtered=a.filter(function(){calls++;return true;});
var result=mapped===target && filtered===target && high===42 && target[0]===42 && !Object.hasOwn(target,'length') && requests==='4294967295;0;' && calls===2;
"#,
    );
    assert!(vm.stats().instructions < 30_000, "{:?}", vm.stats());
    assert!(
        vm.stats().peak_heap_bytes < 2 * 1024 * 1024,
        "{:?}",
        vm.stats()
    );
}

#[test]
fn logical_spread_length_growth_and_first_get_are_distinct_from_dense_output_admission() {
    check(
        r#"
var M=9007199254740991,marker={},log='',o={length:M,[Symbol.isConcatSpreadable]:true,get 0(){log+='G';throw marker;}},overflow=false,first=false;
try{[1].concat(o);}catch(e){overflow=e instanceof TypeError;}
try{[].concat(o);}catch(e){first=e===marker;}
var result=overflow && first && log==='G';
"#,
    );
}

#[test]
fn yielding_species_constructor_and_callback_retain_private_result_through_gc() {
    let mut vm = runtime(
        r#"
var a=[20,22];a.constructor={get [Symbol.species](){for(var i=0;i<3000;i++){var garbage={i:i};}return function(n){for(var j=0;j<3000;j++){var garbage={j:j};}var b=[7];b.constructor={[Symbol.species]:function(){return {};}};var nested=b.slice();return {marker:{value:nested[0]}};};}};
var r=a.map(function(v){for(var i=0;i<3000;i++){var garbage={i:i};}return {value:v};});
var result=r.marker.value===7 && r[0].value===20 && r[1].value===22 && !Object.hasOwn(r,'length');
"#,
        JsLimits::default(),
    );
    let initial = vm.stats().collections;
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > initial);
}

#[test]
fn guest_species_and_spreadability_errors_preserve_original_source_locations() {
    for source in [
        "var marker={},a=[1];\nObject.defineProperty(a,'constructor',{get:function(){\nthrow marker;\n}});\na.slice();",
        "var marker={},a=[1];\na.constructor={get [Symbol.species](){\nthrow marker;\n}};\na.slice();",
        "var marker={},a=[1];\na.constructor={[Symbol.species]:function(){\nthrow marker;\n}};\na.slice();",
        "var marker={},o={\nget [Symbol.isConcatSpreadable](){\nthrow marker;\n}};\n[].concat(o);",
        "var marker={},a=[1],target={\nset length(v){\nthrow marker;\n}};a.constructor={[Symbol.species]:function(){return target;}};\na.slice();",
    ] {
        for url in ["fixture:species-origin.js", "rustscript:builtin"] {
            let mut vm = runtime_at(url, source, JsLimits::default());
            match finish(&mut vm).unwrap_err() {
                JsError::Exception {
                    value,
                    source_url,
                    location,
                    ..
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
fn fatal_species_work_bypasses_guest_catch_and_finally() {
    for setup in [
        "a.constructor={get [Symbol.species](){entered=true;while(true){}}};",
        "a.constructor={[Symbol.species]:function(){entered=true;while(true){}}};",
        "Object.defineProperty(a,Symbol.isConcatSpreadable,{get:function(){entered=true;while(true){}}});",
    ] {
        let source = format!(
            "var a=[1],entered=false,caught=false,finalized=false;{setup}try{{a.concat();}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
        );
        let error = finish(&mut vm).unwrap_err();
        assert!(matches!(error, JsError::Resource(message) if message.contains("fuel")));
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}

#[test]
fn cancellation_drops_pending_species_construction_without_guest_cleanup() {
    let mut vm = runtime(
        "var a=[1],entered=false,caught=false,finalized=false;a.constructor={[Symbol.species]:function(){entered=true;while(true){}}};try{a.slice();}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm.get_global("entered") == JsValue::Boolean(true) {
            break;
        }
    }
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    let instructions = vm.stats().instructions;
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.stats().instructions, instructions);
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn nonarray_large_length_uses_intrinsic_array_range_check_not_custom_constructor() {
    check(
        r#"
var calls=0,reads=0,o={length:4294967296,get 0(){reads++;throw 'index';},get constructor(){calls++;return {[Symbol.species]:function(){calls++;return {};}};}},caught=false;
try{Array.prototype.map.call(o,function(){reads++;});}catch(e){caught=e instanceof RangeError;}
var result=caught && calls===0 && reads===0;
"#,
    );
}

#[test]
fn result_accessor_is_replaced_without_invocation_and_string_exotic_rejects() {
    check(
        r#"
var calls=0,target={},a=[42];Object.defineProperty(target,'0',{get:function(){calls++;throw 'getter';},set:function(v){calls++;throw 'setter';},configurable:true});
a.constructor={[Symbol.species]:function(){return target;}};var r=a.map(function(v){return v;}),d=Object.getOwnPropertyDescriptor(r,'0');
a.constructor={[Symbol.species]:function(){return Object('x');}};var caught=false;try{a.map(function(v){return v;});}catch(e){caught=e instanceof TypeError;}
var result=r===target && d.value===42 && d.writable && d.enumerable && d.configurable && !Object.hasOwn(d,'get') && calls===0 && caught;
"#,
    );
}

#[test]
fn large_constructor_allocation_fails_fatally_without_running_guest_cleanup() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false,a=[1];a.constructor={[Symbol.species]:function(){entered=true;var text='x';while(true){text=text+text;}}};try{a.slice();}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    let error = finish(&mut vm).unwrap_err();
    assert!(matches!(error, JsError::Resource(_)), "{error:?}");
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn function_metadata_prevents_illegal_prototype_getters_without_freezing_writable_value() {
    check(
        r#"
function f(a,b){}var arrow=(x)=>x,bound=f.bind(null,1);class C {constructor(x){this.x=x;}}
var values=[f,arrow,C],ok=true;
for(var i=0;i<values.length;i++){var n=Object.getOwnPropertyDescriptor(values[i],'name'),l=Object.getOwnPropertyDescriptor(values[i],'length');ok=ok && !n.writable && !n.enumerable && n.configurable && !l.writable && !l.enumerable && l.configurable;}
var p=Object.getOwnPropertyDescriptor(f,'prototype'),caught=false,calls=0;
try{Object.defineProperty(f,'prototype',{get:function(){calls++;return {};}});}catch(e){caught=e instanceof TypeError;}
var deleted=delete f.prototype,replacement={};f.prototype=replacement;
var result=ok && p.writable && !p.enumerable && !p.configurable && caught && !deleted && calls===0 && f.prototype===replacement && !Object.hasOwn(arrow,'prototype') && !Object.hasOwn(bound,'prototype');
"#,
    );
}
