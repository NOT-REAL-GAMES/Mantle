use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsException, JsHost, JsLimits, JsRunResult, JsRuntime, JsValue,
};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:bound-functions.js", source, limits)
}
fn finish(vm: &mut JsRuntime, host: &mut impl JsHost) -> Result<(), JsError> {
    loop {
        if vm.run(host)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm, &mut JsEmptyHost)
        .unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
    vm
}

#[test]
fn own_metadata_has_standard_flags_order_and_no_invented_properties() {
    check(
        r#"
function target(a,b,c){}var b=target.bind(null,1),l=Object.getOwnPropertyDescriptor(b,'length'),n=Object.getOwnPropertyDescriptor(b,'name');
var result=b.length===2 && b.name==='bound target' && !l.writable && !l.enumerable && l.configurable && !n.writable && !n.enumerable && n.configurable &&
Object.getOwnPropertyNames(b).join(',')==='length,name' && Object.keys(b).length===0 && !Object.hasOwn(b,'prototype') && !Object.hasOwn(b,'caller') && !Object.hasOwn(b,'arguments');
"#,
    );
}

#[test]
fn length_and_name_get_once_in_order_with_target_receiver() {
    check(
        r#"
var log='';function target(){}Object.defineProperty(target,'length',{get:function(){log+='L'+(this===target);return 4;}});
Object.defineProperty(target,'name',{get:function(){log+='N'+(this===target);return 'n';}});var b=target.bind(null,1,2);
var result=log==='LtrueNtrue' && b.length===2 && b.name==='bound n';
"#,
    );
}

#[test]
fn missing_own_length_skips_inherited_get_but_name_is_ordinary_get() {
    check(
        r#"
var bind=Function.prototype.bind,log='',p=Object.create(Function.prototype);function target(){}delete target.length;delete target.name;
Object.defineProperty(p,'length',{get:function(){log+='L';throw 'length';}});Object.defineProperty(p,'name',{get:function(){log+='N'+(this===target);return 'inherited';}});
Object.setPrototypeOf(target,p);var b=bind.call(target,null,1);var result=log==='Ntrue' && b.length===0 && b.name==='bound inherited' && Object.getPrototypeOf(b)===p;
"#,
    );
}

#[test]
fn numeric_lengths_use_integer_or_infinity_without_array_or_safe_integer_caps() {
    for (value, expected) in [
        ("NaN", "0"),
        ("-Infinity", "0"),
        ("Infinity", "Infinity"),
        ("-0", "0"),
        ("-1.9", "0"),
        ("0.9", "0"),
        ("1.9", "0"),
        ("3.9", "1"),
        ("2147483648", "2147483646"),
        ("4294967296", "4294967294"),
        ("9007199254740991", "9007199254740989"),
        ("9007199254740992", "9007199254740990"),
        ("1e100", "1e100"),
        ("Number.MAX_VALUE", "Number.MAX_VALUE"),
    ] {
        check(&format!(
            "function target(){{}}Object.defineProperty(target,'length',{{value:{value}}});var b=target.bind(null,1,2);var result=b.length==={expected} && !Object.is(b.length,-0);"
        ));
    }
}

#[test]
fn nonnumeric_lengths_never_attempt_primitive_conversion() {
    check(
        r#"
var hits=0,poison={valueOf:function(){hits++;throw 'valueOf';},toString:function(){hits++;throw 'toString';}};
Object.defineProperty(poison,Symbol.toPrimitive,{get:function(){hits++;throw 'primitive';}});
var values=[undefined,null,true,'17',Symbol(),new Number(17),poison],ok=true;
for(var i=0;i<values.length;i++){var f=function(){};Object.defineProperty(f,'length',{value:values[i]});var b=f.bind(null,1);ok=ok && b.length===0 && !Object.is(b.length,-0);}
var result=ok && hits===0;
"#,
    );
}

#[test]
fn utf16_names_preserve_surrogates_and_nonstring_names_never_convert() {
    check(
        r#"
var hits=0,poison={toString:function(){hits++;throw 'string';},valueOf:function(){hits++;throw 'value';}};Object.defineProperty(poison,Symbol.toPrimitive,{get:function(){hits++;throw 'primitive';}});
var values=[undefined,null,false,42,Symbol(),new String('box'),poison],ok=true;
for(var i=0;i<values.length;i++){var f=function(){};Object.defineProperty(f,'name',{value:values[i]});ok=ok && f.bind(null).name==='bound ';}
function target(){}var name='A\uD800\uDC00\uD801Z';Object.defineProperty(target,'name',{value:name});var b=target.bind(null),c=b.bind(null);
var result=ok && hits===0 && b.name==='bound '+name && c.name==='bound bound '+name && b.name.charCodeAt(9)===0xD801;
"#,
    );
}

#[test]
fn prototype_is_captured_before_observable_metadata_getters() {
    check(
        r#"
var bind=Function.prototype.bind,first={},later={get name(){return 'later';}};function target(v){return this.base+v;}delete target.name;Object.setPrototypeOf(target,first);
Object.defineProperty(target,'length',{get:function(){Object.setPrototypeOf(target,later);return 1;}});var b=bind.call(target,{base:40},2);
var result=Object.getPrototypeOf(b)===first && Object.getPrototypeOf(target)===later && b.name==='bound later' && b.length===0 && b()===42;
"#,
    );
}

#[test]
fn null_internal_prototype_is_retained_while_bound_function_remains_callable() {
    check(
        r#"
var bind=Function.prototype.bind;function target(){return 42;}Object.setPrototypeOf(target,null);
Object.defineProperty(target,'length',{get:function(){Object.setPrototypeOf(target,Function.prototype);return 0;}});var b=bind.call(target,null);
var result=Object.getPrototypeOf(b)===null && b()===42 && b.name==='bound target' && b.length===0;
"#,
    );
}

#[test]
fn later_metadata_mutation_does_not_recompute_length_or_reread_getters() {
    check(
        r#"
function target(){}var log='';Object.defineProperty(target,'length',{get:function(){log+='L';delete target.length;return 8;},configurable:true});
Object.defineProperty(target,'name',{get:function(){log+='N';Object.defineProperty(target,'length',{value:99});return 'n';}});var b=target.bind(null,1,2);
var result=log==='LN' && b.length===6 && b.name==='bound n' && target.length===99;
"#,
    );
}

#[test]
fn target_mutations_after_bind_do_not_change_metadata_snapshot() {
    check(
        r#"
function target(a,b){}var b=target.bind(null,1);Object.defineProperty(target,'length',{value:99});Object.defineProperty(target,'name',{value:'later'});
var result=b.length===1 && b.name==='bound target';
"#,
    );
}

#[test]
fn readonly_metadata_is_configurable_and_does_not_change_invocation() {
    check(
        r#"
function target(a,b){return a+b;}var f=target.bind(null,20),caught=0;f.length=99;f.name='bad';
try{(function(){'use strict';f.length=99;})();}catch(e){if(e instanceof TypeError)caught++;}
try{(function(){'use strict';f.name='bad';})();}catch(e){if(e instanceof TypeError)caught++;}
var unchanged=f.length===1 && f.name==='bound target';Object.defineProperty(f,'length',{value:7,writable:true,enumerable:true});Object.defineProperty(f,'name',{value:'ok',writable:true,enumerable:true});f.length=8;
var replaced=f.length===8 && f.name==='ok' && Object.keys(f).join(',')==='length,name';var deleted=delete f.length && delete f.name;
var result=unchanged && replaced && deleted && caught===2 && !Object.hasOwn(f,'length') && !Object.hasOwn(f,'name') && f(22)===42;
"#,
    );
}

#[test]
fn metadata_throws_preserve_identity_and_skip_later_callbacks() {
    for field in ["length", "name"] {
        check(&format!(
            r#"
var marker={{}},log='',caught=false;function target(){{}}
Object.defineProperty(target,'length',{{get:function(){{log+='L';if('{field}'==='length')throw marker;return 3;}}}});
Object.defineProperty(target,'name',{{get:function(){{log+='N';throw marker;}}}});try{{target.bind(null);}}catch(e){{caught=e===marker;}}
var result=caught && log===('{field}'==='length'?'L':'LN');
"#
        ));
    }
}

#[test]
fn getter_finally_return_replaces_its_pending_completion() {
    check(
        r#"
function target(){}Object.defineProperty(target,'length',{get:function(){try{throw 'old';}finally{return 3;}}});
Object.defineProperty(target,'name',{get:function(){try{return 'old';}finally{return 'new';}}});var b=target.bind(null,1);
var result=b.length===2 && b.name==='bound new';
"#,
    );
}

#[test]
fn reentrant_yielding_getters_keep_nested_bind_states_separate() {
    let vm = check(
        r#"
var log='';function target(){}Object.defineProperty(target,'length',{get:function(){for(var i=0;i<1500;i++){}var b=(function inner(a,b){}).bind(null,1);log+=b.name+':'+b.length+';';return 3;}});
Object.defineProperty(target,'name',{get:function(){for(var i=0;i<1500;i++){}log+=(function other(){}).bind(null).name+';';return 'outer';}});
var b=target.bind(null,1);var result=log==='bound inner:1;bound other;' && b.length===2 && b.name==='bound outer';
"#,
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn bound_values_and_metadata_survive_collection_during_getters() {
    let mut vm = runtime(
        r#"
function target(a){return this.base+a.value;}Object.defineProperty(target,'length',{get:function(){for(var i=0;i<1500;i++){}return 1;}});
Object.defineProperty(target,'name',{get:function(){for(var i=0;i<1500;i++){}return 'kept';}});
var b=target.bind({base:20},{value:22}),result=b()===42 && b.name==='bound kept' && b.length===0;
"#,
        JsLimits::default(),
    );
    let initial = vm.stats().collections;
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
    assert!(vm.stats().collections > initial);
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn authored_getter_exceptions_retain_original_url_and_line() {
    for field in ["length", "name"] {
        let source = format!(
            "var marker={{}};function target(){{}}\nObject.defineProperty(target,'{field}',{{get:function(){{\nthrow marker;\n}}}});\ntarget.bind(null);"
        );
        for url in ["fixture:bind-origin.js", "rustscript:builtin"] {
            let mut vm = runtime_at(url, &source, JsLimits::default());
            match finish(&mut vm, &mut JsEmptyHost).unwrap_err() {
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
fn repeated_binding_keeps_this_argument_order_and_recomputes_from_current_target() {
    check(
        r#"
function target(a,b,c,d){return this.base+a+b+c+d;}var a=target.bind({base:1},2),b=a.bind({base:100},3),c=b.bind(null,4);
Object.defineProperty(c,'name',{value:'custom'});Object.defineProperty(c,'length',{value:10.8});var d=c.bind(null,5);
var result=a.length===3 && b.length===2 && c.length===10.8 && d.length===9 && d.name==='bound custom' && d()===15;
"#,
    );
}

#[test]
fn binding_preserves_strict_primitive_this_and_does_not_coerce_arguments() {
    check(
        r#"
var hits=0,o={get [Symbol.toPrimitive](){hits++;throw 'coercion';}};function target(){'use strict';return this;}
var a=target.bind(o),b=target.bind(null),c=target.bind(7),d=target.bind();
var result=a()===o && b()===null && c()===7 && d()===undefined && hits===0;
"#,
    );
}

#[test]
fn nested_bound_construct_preserves_new_target_and_ignores_bound_this() {
    check(
        r#"
var seen;function Target(a,b,c){seen=new.target;this.sum=a+b+c;}var first=Target.bind({ignored:true},10),second=first.bind(null,20),r=new second(12);
var result=seen===Target && Object.getPrototypeOf(r)===Target.prototype && r.sum===42 && first.length===2 && second.length===1 && second.name==='bound bound Target';
"#,
    );
}

#[test]
fn constructor_prototype_is_read_at_construct_time_and_object_return_wins() {
    check(
        r#"
function Target(v){this.value=v;}var first={},later={};Target.prototype=first;var b=Target.bind(null,42);Target.prototype=later;
var value={};function Returning(){return value;}var c=Returning.bind(null);
var result=Object.getPrototypeOf(new b())===later && new c()===value && !Object.hasOwn(b,'prototype');
"#,
    );
}

#[test]
fn arrows_classes_and_heap_backed_intrinsics_keep_call_and_construct_capabilities() {
    check(
        r#"
var outer={base:40},arrow=(function(){return (v)=>this.base+v;}).call(outer),a=arrow.bind({base:100},2),caught=0;
try{new a();}catch(e){if(e instanceof TypeError)caught++;}
class Target{constructor(a,b){this.sum=a+b;}}var b=Target.bind(null,20),r=new b(22);try{b(22);}catch(e){if(e instanceof TypeError)caught++;}
var maximum=Math.max.bind(null,20),g=Object.getOwnPropertyDescriptor(Array,Symbol.species).get.bind(outer);try{new g();}catch(e){if(e instanceof TypeError)caught++;}
var result=a()===42 && !Object.hasOwn(a,'prototype') && b.name==='bound Target' && b.length===1 && r.sum===42 && r instanceof Target && maximum(22)===22 && maximum.name==='bound max' && maximum.length===1 && g()===outer && caught===3;
"#,
    );
}

#[test]
fn array_subclass_super_and_bound_species_still_construct_correct_targets() {
    check(
        r#"
class Sub extends Array{}Object.setPrototypeOf(Sub,Array.bind(null,20));var a=new Sub(22),seen='',out={};
function Result(prefix,n){seen=prefix+':'+n+':'+(new.target===Result);return out;}var species=Result.bind(null,'p');a.constructor={[Symbol.species]:species};var r=a.slice();
var result=Array.isArray(a) && Object.getPrototypeOf(a)===Sub.prototype && a.join(',')==='20,22' && r===out && r[0]===20 && r[1]===22 && r.length===2 && species.length===1 && species.name==='bound Result' && seen==='p:2:true';
"#,
    );
}

#[test]
fn mutable_global_replacements_do_not_control_intrinsic_binding_metadata() {
    check(
        r#"
var bind=Function.prototype.bind,O=Object,N=Number,S=String,F=Function,has=O.hasOwn,define=O.defineProperty;function target(a,b){return a+b;}var b;
try{Object=function(){throw 'Object';};Number=function(){throw 'Number';};String=function(){throw 'String';};Function=function(){throw 'Function';};O.hasOwn=function(){throw 'hasOwn';};O.defineProperty=function(){throw 'define';};b=bind.call(target,null,20);}
finally{Object=O;Number=N;String=S;Function=F;O.hasOwn=has;O.defineProperty=define;}
var result=b(22)===42 && b.length===1 && b.name==='bound target';
"#,
    );
}

#[test]
fn noncallable_targets_reject_before_any_metadata_read() {
    check(
        r#"
var log='',o={get length(){log+='L';throw 'length';},get name(){log+='N';throw 'name';}},caught=false;
try{Function.prototype.bind.call(o,null);}catch(e){caught=e instanceof TypeError;}var result=caught && log==='';
"#,
    );
}

#[test]
fn fatal_metadata_work_bypasses_guest_catch_and_finally() {
    for field in ["length", "name"] {
        let source = format!(
            "var entered=false,caught=false,finalized=false;function target(){{}}Object.defineProperty(target,'{field}',{{get:function(){{entered=true;while(true){{}}}}}});try{{target.bind(null,{{value:42}});}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
        );
        assert!(
            matches!(finish(&mut vm,&mut JsEmptyHost),Err(JsError::Resource(reason)) if reason.contains("fuel"))
        );
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    }
}

#[test]
fn cancelled_metadata_getter_does_not_resume_or_run_guest_cleanup() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;function target(){}Object.defineProperty(target,'name',{get:function(){entered=true;while(true){}}});try{target.bind(null,{value:42});}catch(e){caught=true;}finally{finalized=true;}",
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
fn oversized_metadata_production_fails_with_fatal_heap_limit() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;function target(){}Object.defineProperty(target,'name',{get:function(){entered=true;var s='x';while(true){s=s+s;}}});try{target.bind(null);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            heap_bytes: 1024 * 1024,
            ..JsLimits::default()
        },
    );
    assert!(
        matches!(finish(&mut vm,&mut JsEmptyHost),Err(JsError::Resource(reason)) if reason.contains("heap"))
    );
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn opaque_host_function_binding_is_explicitly_unsupported_before_native_calls() {
    #[derive(Default)]
    struct Host {
        calls: usize,
        reads: usize,
        keys: usize,
    }
    impl JsHost for Host {
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            self.calls += 1;
            Ok(JsValue::Undefined)
        }
        fn get(&mut self, _: u64, _: &[u16]) -> Result<JsValue, JsException> {
            self.reads += 1;
            Ok(JsValue::Undefined)
        }
        fn keys(&mut self, _: u64) -> Result<Vec<Vec<u16>>, JsException> {
            self.keys += 1;
            Ok(Vec::new())
        }
    }
    let mut vm = runtime(
        "var rejected=false,continued=false;try{Function.prototype.bind.call(native,null,42);}catch(e){rejected=e.name==='UnsupportedError';}continued=true;",
        JsLimits::default(),
    );
    vm.define_global("native", JsValue::HostFunction("opaque".into()));
    let mut host = Host::default();
    finish(&mut vm, &mut host).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("rejected"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("continued"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 1);
    assert_eq!((host.calls, host.reads, host.keys), (0, 0, 0));
}
