use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsException, JsHost, JsLimits, JsRunResult, JsRuntime, JsValue,
};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:regexp-properties.js", source, limits)
}
fn finish(vm: &mut JsRuntime, host: &mut impl JsHost) -> Result<(), JsError> {
    loop {
        if vm.run(host)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn result(source: &str, expected: JsValue) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm, &mut JsEmptyHost)
        .unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), expected, "{source}");
}

#[test]
fn prototype_accessors_have_standard_metadata_and_instances_only_own_last_index() {
    result(
        r#"var names=['source','flags','global','ignoreCase','multiline','sticky','dotAll','hasIndices','unicode','unicodeSets'],p=RegExp.prototype,ok=true;
        for(var i=0;i<names.length;i++){var n=names[i],d=Object.getOwnPropertyDescriptor(p,n),g=d.get,
          l=Object.getOwnPropertyDescriptor(g,'length'),nm=Object.getOwnPropertyDescriptor(g,'name');
          ok=ok && typeof g==='function' && d.set===undefined && !d.enumerable && d.configurable &&
            g.length===0 && g.name==='get '+n && !Object.hasOwn(g,'prototype') &&
            !l.writable && !l.enumerable && l.configurable && !nm.writable && !nm.enumerable && nm.configurable;}
        var values=[/a/gi,new RegExp('b','s'),new RegExp(/c/y)];
        for(var j=0;j<values.length;j++){var r=values[j],all=Object.getOwnPropertyDescriptors(r),d=all.lastIndex;
          ok=ok && Reflect.ownKeys(r).join(',')==='lastIndex' && Object.keys(all).join(',')==='lastIndex' &&
            Object.getPrototypeOf(r)===p && Object.is(d.value,0) && d.writable && !d.enumerable && !d.configurable;}
        var constructor=Object.getOwnPropertyDescriptor(RegExp,'prototype');
        var result=ok && constructor.value===p && !constructor.writable && !constructor.enumerable && !constructor.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn branded_getters_distinguish_instances_exact_prototype_and_unbranded_values() {
    result(
        r#"var p=RegExp.prototype,r=/a/gimsy,names=['global','ignoreCase','multiline','sticky','dotAll','hasIndices','unicode','unicodeSets'],ok=true;
        var invalid=[undefined,null,true,1,'x',Symbol('x'),{},Object.create(p),function(){}];
        for(var i=0;i<names.length;i++){var g=Object.getOwnPropertyDescriptor(p,names[i]).get;
          ok=ok && g.call(r)===(i<5) && g.call(p)===undefined;
          for(var j=0;j<invalid.length;j++){var caught=false;try{g.call(invalid[j]);}catch(e){caught=e instanceof TypeError;}ok=ok&&caught;}}
        var source=Object.getOwnPropertyDescriptor(p,'source').get;
        for(var j=0;j<invalid.length;j++){var caught=false;try{source.call(invalid[j]);}catch(e){caught=e instanceof TypeError;}ok=ok&&caught;}
        var execRejected=false;try{p.exec('');}catch(e){execRejected=e instanceof TypeError;}
        var result=ok && source.call(r)==='a' && source.call(p)==='(?:)' && p.flags==='' && p.toString()==='/(?:)/' &&
          Object.getPrototypeOf(p)===Object.prototype && !Object.hasOwn(p,'lastIndex') && execRejected;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn inherited_accessors_follow_ordinary_shadowing_assignment_and_deletion_rules() {
    result(
        r#"var r=/a/,p=RegExp.prototype,g=Object.getOwnPropertyDescriptor(p,'global').get,s=Object.getOwnPropertyDescriptor(p,'source').get;
        r.global=true;r.source='ignored';var untouched=!Object.hasOwn(r,'global') && r.global===false && r.source==='a';
        function strict(){'use strict';r.global=true;}var rejected=false;try{strict();}catch(e){rejected=e instanceof TypeError;}
        Object.defineProperty(r,'global',{value:'shadow',writable:true,enumerable:true,configurable:true});
        Object.defineProperty(r,'source',{value:'custom',writable:true,configurable:true});
        var shadowed=r.flags==='g' && r.toString()==='/custom/g' && g.call(r)===false && s.call(r)==='a';
        var keys=Reflect.ownKeys(r).join(',');delete r.global;delete r.source;
        var result=untouched && rejected && shadowed && keys==='lastIndex,global,source' && r.flags==='' && r.toString()==='/a/';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn saved_intrinsic_getters_work_after_public_prototype_properties_change() {
    result(
        r#"var p=RegExp.prototype,source=Object.getOwnPropertyDescriptor(p,'source').get,global=Object.getOwnPropertyDescriptor(p,'global').get,r=/a/g;
        delete p.source;Object.defineProperty(p,'global',{get:function(){throw 'public getter';},configurable:true});
        var result=source.call(r)==='a' && global.call(r)===true && source.call(p)==='(?:)' && global.call(p)===undefined && !Object.hasOwn(r,'source');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn source_escaping_is_deterministic_preserves_utf16_and_roundtrips_supported_patterns() {
    result(
        r#"var patterns=['/','a/b','[/]','\\/','\n','\r','\u2028','\u2029','\uD800','\uDC00'],inputs=['/','a/b','/','/','\n','\r','\u2028','\u2029','\uD800','\uDC00'],ok=true;
        var source=Object.getOwnPropertyDescriptor(RegExp.prototype,'source').get;
        for(var i=0;i<patterns.length;i++){var r=new RegExp(patterns[i]),shown=source.call(r),copy=new RegExp(shown),compiled=/old/;
          compiled.compile(patterns[i]);ok=ok && shown===source.call(r) && shown===compiled.source && r.test(inputs[i]) && copy.test(inputs[i]) &&
            shown.indexOf('\n')<0 && shown.indexOf('\r')<0 && shown.indexOf('\u2028')<0 && shown.indexOf('\u2029')<0;}
        var slash=new RegExp('/').source;
        var result=ok && slash!=='/' && new RegExp('').source==='(?:)' && /\uD800/.test('\uD800') && !/\uD800/.test('\uFFFD');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn generic_flags_gets_all_eight_properties_in_order_and_only_applies_to_boolean() {
    result(
        r#"var names=['hasIndices','global','ignoreCase','multiline','dotAll','unicode','unicodeSets','sticky'],log='',o={};
        for(var i=0;i<names.length;i++){(function(name){Object.defineProperty(o,name,{get:function(){log+=name+',';return {get [Symbol.toPrimitive](){throw 'conversion';}};}});})(names[i]);}
        var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get;
        var value=f.call(o);var result=value==='dgimsuvy' && log===names.join(',')+',' && f.call({})==='';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn generic_flags_observes_mutations_and_stops_at_the_first_abrupt_get() {
    result(
        r#"var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get,log='',marker={};
        var o={get hasIndices(){log+='d';Object.defineProperty(o,'global',{get:function(){log+='g';return true;},configurable:true});return false;},
          get global(){throw 'stale';},get ignoreCase(){log+='i';throw marker;},get multiline(){throw 'late';}};
        var caught=false;try{f.call(o);}catch(e){caught=e===marker;}var result=caught && log==='dgi';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn generic_to_string_gets_and_converts_source_before_getting_flags() {
    result(
        r#"var log='',f=RegExp.prototype.toString,o={get source(){log+='S';return {[Symbol.toPrimitive]:function(hint){log+='s'+hint;
          Object.defineProperty(o,'flags',{get:function(){log+='F';return {[Symbol.toPrimitive]:function(hint){log+='f'+hint;return 'custom';}};},configurable:true});return '\uD800/x';}};},
          get flags(){throw 'stale flags';}};
        var text=f.call(o);var result=log==='SsstringFfstring' && text==='/\uD800/x/custom' && text.charCodeAt(1)===55296 &&
          f.call({source:undefined,flags:null})==='/undefined/null' && f.call(function(){})==='/undefined/undefined';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn generic_receivers_reject_primitives_and_source_symbol_failure_precedes_flags() {
    result(
        r#"var f=RegExp.prototype.toString,flags=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get,values=[undefined,null,true,1,'x',Symbol('x')],ok=true;
        for(var i=0;i<values.length;i++){var a=false,b=false;try{f.call(values[i]);}catch(e){a=e instanceof TypeError;}try{flags.call(values[i]);}catch(e){b=e instanceof TypeError;}ok=ok&&a&&b;}
        var reads=0,caught=false;try{f.call({source:Symbol('source'),get flags(){reads++;throw 'late';}});}catch(e){caught=e instanceof TypeError;}
        var fCaught=false;try{f.call({source:'x',flags:Symbol('flags')});}catch(e){fCaught=e instanceof TypeError;}
        var constructorFlags=false,constructorString=false;try{new flags();}catch(e){constructorFlags=e instanceof TypeError;}try{new f();}catch(e){constructorString=e instanceof TypeError;}
        var result=ok && caught && fCaught && reads===0 && constructorFlags && constructorString;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn generic_helpers_do_not_use_mutable_global_string_or_regexp_constructors() {
    result(
        r#"var f=RegExp.prototype.toString,g=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get;
        String=function(){throw 'String';};RegExp=function(){throw 'RegExp';};Object.keys=function(){throw 'keys';};
        var result=f.call({source:42,flags:true})==='/42/true' && g.call({global:1,ignoreCase:0,dotAll:{},sticky:'yes'})==='gsy';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn compile_mutates_internal_slots_without_reading_or_replacing_shadow_properties() {
    result(
        r#"var p=RegExp.prototype,source=Object.getOwnPropertyDescriptor(p,'source').get,global=Object.getOwnPropertyDescriptor(p,'global').get,
          ignoreCase=Object.getOwnPropertyDescriptor(p,'ignoreCase').get,r=/old/g,pattern=/new/i,reads=0,names=['source','flags','global','ignoreCase','multiline','sticky','dotAll','hasIndices','unicode','unicodeSets'];
        var poison=function(){reads++;throw 'property read';};
        for(var i=0;i<names.length;i++){Object.defineProperty(r,names[i],{get:poison,configurable:false});Object.defineProperty(pattern,names[i],{get:poison,configurable:false});}
        r.lastIndex=7;pattern.lastIndex=9;var returned=p.compile.call(r,pattern);
        var result=returned===r && source.call(r)==='new' && !global.call(r) && ignoreCase.call(r) &&
          r.lastIndex===0 && pattern.lastIndex===9 && reads===0 && Object.getOwnPropertyDescriptor(r,'source').get===poison &&
          Reflect.ownKeys(r).join(',')==='lastIndex,'+names.join(',');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn compile_initializes_slots_before_immutable_last_index_failure_and_preserves_shadows() {
    result(
        r#"var r=/old/g,p=RegExp.prototype,source=Object.getOwnPropertyDescriptor(p,'source').get,global=Object.getOwnPropertyDescriptor(p,'global').get,
          ignoreCase=Object.getOwnPropertyDescriptor(p,'ignoreCase').get;r.lastIndex=7;Object.defineProperty(r,'source',{value:'shadow',configurable:false});Object.freeze(r);
        var caught=false;try{p.compile.call(r,'new','i');}catch(e){caught=e instanceof TypeError;}
        var d=Object.getOwnPropertyDescriptor(r,'lastIndex');var result=caught && r.source==='shadow' && source.call(r)==='new' &&
          !global.call(r) && ignoreCase.call(r) && r.lastIndex===7 && !d.writable && !d.enumerable && !d.configurable && Object.isFrozen(r);"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn compile_brand_and_argument_errors_preserve_slot_and_shadow_state() {
    result(
        r#"var p=RegExp.prototype,source=Object.getOwnPropertyDescriptor(p,'source').get,r=/old/g,log='',marker={},count=0;
        Object.defineProperty(r,'source',{value:'shadow',configurable:true});r.lastIndex=7;
        var poison={toString:function(){log+='bad';throw marker;}};
        try{p.compile.call(p,poison,poison);}catch(e){if(e instanceof TypeError)count++;}
        try{p.compile.call(r,/new/,poison);}catch(e){if(e instanceof TypeError)count++;}
        try{r.compile({toString:function(){log+='P';return 'new';}},{toString:function(){log+='F';throw marker;}});}catch(e){if(e===marker)count++;}
        try{r.compile('[');}catch(e){if(e instanceof SyntaxError)count++;}
        var result=count===4 && log==='PF' && source.call(r)==='old' && r.source==='shadow' && r.global && r.lastIndex===7;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn generic_getters_accept_native_objects_without_inventing_regexp_slots() {
    #[derive(Default)]
    struct Host {
        reads: Vec<String>,
    }
    impl JsHost for Host {
        fn get(&mut self, id: u64, key: &[u16]) -> Result<JsValue, JsException> {
            let key = String::from_utf16(key).unwrap();
            self.reads.push(format!("{id}:{key}"));
            if id == 1 {
                return match key.as_str() {
                    "source" => Ok(JsValue::string("native")),
                    "flags" => Ok(JsValue::string("gy")),
                    _ => Err(JsException::type_error("unexpected native string read")),
                };
            }
            assert_eq!(id, 2);
            Ok(JsValue::Boolean(matches!(
                key.as_str(),
                "hasIndices" | "ignoreCase" | "dotAll" | "sticky"
            )))
        }
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            Err(JsException::type_error("unexpected native call"))
        }
    }
    let mut vm = runtime(
        "var p=RegExp.prototype,flags=Object.getOwnPropertyDescriptor(p,'flags').get;var text=p.toString.call(native);var value=flags.call(nativeFlags);var rejected=0;try{Object.getOwnPropertyDescriptor(p,'source').get.call(native);}catch(e){if(e instanceof TypeError)rejected++;}try{Object.getOwnPropertyDescriptor(p,'global').get.call(native);}catch(e){if(e instanceof TypeError)rejected++;}var result=text+':'+value+':'+rejected;",
        JsLimits::default(),
    );
    vm.define_global("native", JsValue::HostObject(1));
    vm.define_global("nativeFlags", JsValue::HostObject(2));
    let mut host = Host::default();
    finish(&mut vm, &mut host).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(
        vm.get_global("result"),
        JsValue::string("/native/gy:disy:2")
    );
    assert_eq!(
        host.reads,
        [
            "1:source",
            "1:flags",
            "2:hasIndices",
            "2:global",
            "2:ignoreCase",
            "2:multiline",
            "2:dotAll",
            "2:unicode",
            "2:unicodeSets",
            "2:sticky"
        ]
    );
}

#[test]
fn callbacks_can_yield_collect_and_reenter_generic_getters_and_compile() {
    let mut vm = runtime(
        r#"function waste(){for(var j=0;j<1500;j++){var temporary={a:j,b:j,c:j};}}
        var p=RegExp.prototype,text=p.toString,flags=Object.getOwnPropertyDescriptor(p,'flags').get,r=/old/,nested='';
        var o={get source(){waste();return {[Symbol.toPrimitive]:function(hint){waste();nested=text.call({source:'nested',flags:'g'});return 'outer';}};},
          get flags(){waste();r.compile({toString:function(){waste();return 'new';}},'i');return flags.call(r);}};
        var output=text.call(o);var result=output==='/outer/i' && nested==='/nested/g' && r.source==='new';"#,
        JsLimits::default(),
    );
    let collections = vm.stats().collections;
    finish(&mut vm, &mut JsEmptyHost)
        .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > collections);
}

#[test]
fn converted_source_remains_rooted_while_flags_callback_yields_and_heap_is_collected() {
    let mut vm = runtime(
        "var text=RegExp.prototype.toString.call({get source(){return 'x'.repeat(10000);},get flags(){for(var i=0;i<3000;i++){}return 'g';}});var result=text.length===10003 && text.charAt(0)==='/' && text.slice(-2)==='/g';",
        JsLimits::default(),
    );
    let collections = vm.stats().collections;
    let mut yields = 0;
    loop {
        match vm
            .run(&mut JsEmptyHost)
            .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)))
        {
            JsRunResult::Idle => break,
            JsRunResult::Yielded => {
                yields += 1;
                let transient = vm.create_object().unwrap();
                vm.define_property(&transient, "pressure", JsValue::string("x".repeat(132_000)))
                    .unwrap();
            }
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(yields > 0);
    assert!(vm.stats().collections > collections);
}

#[test]
fn authored_getter_and_conversion_exceptions_keep_their_original_location() {
    for url in ["fixture:regexp-properties.js", "rustscript:builtin"] {
        for source in [
            "var marker={};\nvar object={get global(){\n throw marker;\n}};\nObject.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(object);",
            "var marker={};\nvar object={source:{toString:function(){\n throw marker;\n}},get flags(){throw 'late';}};\nRegExp.prototype.toString.call(object);",
        ] {
            let mut vm = runtime_at(url, source, JsLimits::default());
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
fn fatal_resources_and_cancellation_bypass_guest_cleanup() {
    for (operation, limits, message) in [
        (
            "Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call({get global(){entered=true;while(true){}}})",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
            "fuel",
        ),
        (
            "RegExp.prototype.toString.call({source:{toString:function(){entered=true;var s='abcdef';while(true){s=s+s;}}}})",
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
        match finish(&mut vm, &mut JsEmptyHost).unwrap_err() {
            JsError::Resource(actual) => assert!(actual.contains(message), "{actual}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;try{RegExp.prototype.toString.call({get source(){entered=true;while(true){}}});}catch(e){caught=true;}finally{finalized=true;}",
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
fn getters_do_not_claim_unimplemented_matcher_modes_work() {
    for (flag, property) in [("d", "hasIndices"), ("u", "unicode"), ("v", "unicodeSets")] {
        let source = format!(
            "var caught=false;try{{new RegExp('x','{flag}');}}catch(e){{caught=e.name==='UnsupportedError';}}var result=caught && /x/.{property}===false;"
        );
        let mut vm = runtime(&source, JsLimits::default());
        finish(&mut vm, &mut JsEmptyHost)
            .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
        assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
        assert!(vm.unsupported_operations() > 0);
        assert!(vm.first_unsupported_reason().is_some());
    }
}
