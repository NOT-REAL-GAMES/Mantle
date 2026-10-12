use rustscript_js::{DiagnosticKind, SourceTrust, compile};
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
    runtime_at("fixture:object-builtins.js", source, limits)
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
fn four_statics_have_standard_metadata_and_are_not_constructors() {
    result(
        r#"var names=['is','hasOwn','fromEntries','getOwnPropertyDescriptors'],lengths=[2,2,1,1],ok=true;
        for(var i=0;i<names.length;i++){var n=names[i],f=Object[n],d=Object.getOwnPropertyDescriptor(Object,n),
          l=Object.getOwnPropertyDescriptor(f,'length'),m=Object.getOwnPropertyDescriptor(f,'name'),caught=false;
          try{if(i===0)new f(1,1);else if(i===1)new f({},'x');else if(i===2)new f([]);else new f({});}
          catch(e){caught=e instanceof TypeError;}
          ok=ok && typeof f==='function' && f.length===lengths[i] && f.name===n && d.value===f &&
            d.writable && !d.enumerable && d.configurable && !l.writable && !l.enumerable && l.configurable &&
            !m.writable && !m.enumerable && m.configurable && caught && !Object.hasOwn(f,'prototype');}
        var result=ok;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn same_value_preserves_signed_zero_nan_symbols_and_never_coerces_objects() {
    result(
        r#"var calls=0,o={valueOf:function(){calls++;throw 'valueOf';},toString:function(){calls++;throw 'toString';}};
        o[Symbol.toPrimitive]=function(){calls++;throw 'primitive';};var s=Symbol('same'),t=Symbol('same');
        var result=Object.is(NaN,0/0) && !Object.is(+0,-0) && Object.is(-0,-0) &&
          Object.is(o,o) && !Object.is(o,{}) && !Object.is(o,1) && Object.is(s,s) && !Object.is(s,t) &&
          !Object.is(1,'1') && !Object.is(true,1) && !Object.is(null,undefined) &&
          Object.is('\uD800','\uD800') && Object.is() && Object.is(undefined) && !Object.is(1) &&
          Object.is(42,42,o) && !Object.is(new Number(1),1) && calls===0;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn has_own_boxes_before_key_conversion_and_never_reads_a_property_value() {
    result(
        r#"var calls=0,key={};key[Symbol.toPrimitive]=function(hint){calls++;if(hint!=='string')throw 'hint';return 'x';};
        var nullish=0;try{Object.hasOwn(null,key);}catch(e){if(e instanceof TypeError)nullish++;}
        try{Object.hasOwn(undefined,key);}catch(e){if(e instanceof TypeError)nullish++;}
        var untouched=calls===0,source=Object.create({inherited:1});
        Object.defineProperty(source,'x',{get:function(){throw 'getter';},enumerable:false});
        var result=nullish===2 && untouched && Object.hasOwn(source,key) && calls===1 &&
          !Object.hasOwn(source,'inherited') && !Object.hasOwn(source,'absent') &&
          Object.hasOwn({undefined:42}) && !Object.hasOwn(7,'toString');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn has_own_observes_key_mutations_symbols_and_string_exotic_indices() {
    result(
        r#"var source={x:1},s=Symbol('x'),t=Symbol('x'),key={};source[s]=42;
        key[Symbol.toPrimitive]=function(hint){delete source.x;return 'x';};
        var removed=!Object.hasOwn(source,key);key[Symbol.toPrimitive]=function(){return s;};
        var result=removed && Object.hasOwn(source,key) && !Object.hasOwn(source,t) &&
          Object.hasOwn('A\uD83D\uDE00','2') && Object.hasOwn('A','length') &&
          !Object.hasOwn('A','01') && !Object.hasOwn('A','-0') && !Object.hasOwn('A','1') &&
          Object.hasOwn(Object(Symbol('wrapper')),'missing')===false;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn from_entries_reads_entry_slots_before_key_conversion_in_source_order() {
    result(
        r#"var log='',count=0,key={};key[Symbol.toPrimitive]=function(hint){log+='K'+hint;return 'answer';};
        var entry={get 0(){log+='A';Object.defineProperty(entry,'1',{get:function(){log+='B';return 42;},configurable:true});return key;},
          get 1(){throw 'old value';},get length(){throw 'entry length';},get [Symbol.iterator](){throw 'entry iterator';}};
        var iterator={get next(){log+='N';return function(){log+='C';return {get done(){log+='D';return count++>0;},get value(){log+='V';return entry;}};};}};
        var source={get [Symbol.iterator](){log+='G';return function(){log+='I';return iterator;};}};
        var output=Object.fromEntries(source);var result=log+':'+output.answer;"#,
        JsValue::string("GINCDVABKstringCD:42"),
    );
}

#[test]
fn from_entries_defines_own_data_with_symbols_duplicates_and_proto_keys() {
    result(
        r#"var s=Symbol('same'),t=Symbol('same'),value={secret:42},writes=0,proto=Object.prototype;
        Object.defineProperty(proto,'answer',{set:function(){writes++;throw 'setter';},configurable:true});
        var o=Object.fromEntries([['b',0],['2',2],[s,20],['answer',1],['1',1],[t,22],['answer',42],['__proto__',value]]);
        delete proto.answer;var d=Object.getOwnPropertyDescriptor(o,'answer'),p=Object.getOwnPropertyDescriptor(o,'__proto__');
        var symbols=Object.getOwnPropertySymbols(o);var result=Object.getPrototypeOf(o)===proto && writes===0 &&
          Object.keys(o).join(',')==='1,2,b,answer,__proto__' && symbols[0]===s && symbols[1]===t &&
          o[s]+o[t]===42 && d.value===42 && d.writable && d.enumerable && d.configurable &&
          p.value===value && p.writable && p.enumerable && p.configurable && !Object.hasOwn(o,'secret');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn from_entries_uses_intrinsics_ignores_this_and_accepts_indexed_entry_objects() {
    result(
        r#"var O=Object,from=O.fromEntries,proto=O.prototype,entry=new String('ab');
        var source=[entry,{0:'missing'},{1:42}];source[Symbol.iterator]=Array.prototype.values;
        O.defineProperty=function(){throw 'define';};O.assign=function(){throw 'assign';};O.keys=function(){throw 'keys';};
        Array.prototype.push=function(){throw 'push';};Object=function(){throw 'Object';};Array=function(){throw 'Array';};
        var o=from.call(function(){throw 'constructor';},source);var result=O.getPrototypeOf(o)===proto &&
          o.a==='b' && O.hasOwn(o,'missing') && o.missing===undefined && o.undefined===42;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn iterator_acquisition_and_step_failures_never_read_return() {
    for (next, expected) in [
        ("get next(){throw marker;}", "e===marker"),
        ("next:undefined", "e instanceof TypeError"),
        ("next:function(){throw marker;}", "e===marker"),
        ("next:function(){return 1;}", "e instanceof TypeError"),
        (
            "next:function(){return {get done(){throw marker;}};}",
            "e===marker",
        ),
        (
            "next:function(){return {done:false,get value(){throw marker;}};}",
            "e===marker",
        ),
    ] {
        result(
            &format!(
                "var marker={{}},closed=0,caught=false;var iterator={{{next},get return(){{closed++;throw 'close';}}}};var source={{}};source[Symbol.iterator]=function(){{return iterator;}};try{{Object.fromEntries(source);}}catch(e){{caught={expected};}}var result=caught && closed===0;"
            ),
            JsValue::Boolean(true),
        );
    }
    result(
        "var marker={},closed=0,caught=false;var source={get return(){closed++;throw 'return';},get [Symbol.iterator](){throw marker;}};try{Object.fromEntries(source);}catch(e){caught=e===marker;}var result=caught && closed===0;",
        JsValue::Boolean(true),
    );
    result(
        "var closed=0,iterator={next:function(){return {done:true,get value(){throw 'value';}};},get return(){closed++;throw 'return';}};iterator[Symbol.iterator]=function(){return this;};var o=Object.fromEntries(iterator);var result=Object.keys(o).length===0 && closed===0;",
        JsValue::Boolean(true),
    );
}

#[test]
fn entry_and_key_failures_close_once_and_original_throw_wins() {
    for (entry, expected) in [
        ("null", "e instanceof TypeError"),
        ("'ab'", "e instanceof TypeError"),
        (
            "{get 0(){throw marker;},get 1(){throw 'too late';}}",
            "e===marker",
        ),
        ("{0:'key',get 1(){throw marker;}}", "e===marker"),
        (
            "{0:{toString:function(){throw marker;}},1:42}",
            "e===marker",
        ),
        (
            "{0:{[Symbol.toPrimitive]:function(){return {};}},1:42}",
            "e instanceof TypeError",
        ),
    ] {
        for close in [
            "get return(){closed++;throw 'return getter';}",
            "get return(){closed++;return function(){closed++;throw 'return call';};}",
            "get return(){closed++;return function(){closed++;return 1;};}",
        ] {
            let count = if close.contains("return function") {
                2
            } else {
                1
            };
            result(
                &format!(
                    "var marker={{}},closed=0,caught=false;var iterator={{next:function(){{return {{done:false,value:{entry}}};}},{close}}};iterator[Symbol.iterator]=function(){{return this;}};try{{Object.fromEntries(iterator);}}catch(e){{caught={expected};}}var result=caught && closed==={count};"
                ),
                JsValue::Boolean(true),
            );
        }
    }
}

#[test]
fn descriptors_include_all_own_keys_without_running_accessors() {
    result(
        r#"var s=Symbol('symbol'),source=Object.create({inherited:42}),getter=function(){throw 'get';},setter=function(v){throw 'set';};
        Object.defineProperty(source,'hidden',{value:20,writable:false,enumerable:false,configurable:false});
        Object.defineProperty(source,'accessor',{get:getter,set:setter,enumerable:true,configurable:true});
        source[s]=22;source['2']=2;source['1']=1;
        var all=Object.getOwnPropertyDescriptors(source),d=all.hidden,a=all.accessor,outer=Object.getOwnPropertyDescriptor(all,'hidden');
        var result=Object.getPrototypeOf(all)===Object.prototype && Object.keys(all).join(',')==='1,2,hidden,accessor' &&
          !Object.hasOwn(all,'inherited') && all[s].value===22 && d.value===20 && !d.writable && !d.enumerable && !d.configurable &&
          a.get===getter && a.set===setter && !Object.hasOwn(a,'value') && a.enumerable && a.configurable &&
          outer.value===d && outer.writable && outer.enumerable && outer.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn descriptors_preserve_mapped_arguments_restricted_callee_and_utf16_exotics() {
    result(
        r#"function mapped(a){a=42;return Object.getOwnPropertyDescriptors(arguments);}
        function strict(a){'use strict';a=99;return Object.getOwnPropertyDescriptors(arguments);}
        var m=mapped(1),u=strict(20),s=Object.getOwnPropertyDescriptors('A\uD83D\uDE00\uD800');
        var result=m[0].value===42 && u[0].value===20 && u.callee.get===u.callee.set &&
          !u.callee.enumerable && !u.callee.configurable && typeof u.callee.get==='function' &&
          s[1].value.charCodeAt(0)===55357 && s[2].value.charCodeAt(0)===56832 && s[3].value.charCodeAt(0)===55296 &&
          !s[0].writable && s[0].enumerable && !s[0].configurable && s.length.value===4 &&
          !s.length.writable && !s.length.enumerable && !s.length.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn descriptor_result_creation_bypasses_public_helpers_and_prototype_poisoning() {
    result(
        r#"var O=Object,all=O.getOwnPropertyDescriptors,source={['__proto__']:42,x:20},proto=O.prototype,writes=0;
        O.defineProperty(proto,'x',{set:function(){writes++;throw 'x';},configurable:true});
        O.defineProperty(proto,'value',{set:function(){writes++;throw 'value';},configurable:true});
        O.getOwnPropertyDescriptor=function(){throw 'descriptor';};O.keys=function(){throw 'keys';};Object=function(){throw 'Object';};
        var d=all(source);delete proto.x;delete proto.value;
        var result=O.getPrototypeOf(d)===proto && O.hasOwn(d,'__proto__') && d.__proto__.value===42 &&
          d.x.value===20 && writes===0;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn callbacks_can_yield_collect_and_reenter_the_new_statics() {
    let mut vm = runtime(
        r#"function waste(){for(var j=0;j<1500;j++){var temporary={a:j,b:j,c:j};}}
        var count=0,s=Symbol('last'),iterator={next:function(){waste();if(count++===2)return {done:true};
          return {done:false,value:{get 0(){waste();var k={};k[Symbol.toPrimitive]=function(){waste();return count===1?'first':s;};return k;},
            get 1(){waste();return Object.fromEntries([['value',count+19]]);}}};}};
        iterator[Symbol.iterator]=function(){return this;};var o=Object.fromEntries(iterator),key={};
        key[Symbol.toPrimitive]=function(){waste();return s;};var d=Object.getOwnPropertyDescriptors(o);
        var result=Object.hasOwn(o,key) && o.first.value===20 && o[s].value===21 && d[s].value===o[s];"#,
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
fn descriptor_snapshot_and_partial_result_remain_rooted_during_host_yields() {
    let mut vm = runtime(
        "var source={};for(var i=0;i<160;i++){source['p'+i]={value:i};}var descriptors=Object.getOwnPropertyDescriptors(source);var result=Object.keys(descriptors).length===160 && descriptors.p0.value.value===0 && descriptors.p159.value.value===159;",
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
                // Pressure through the public embedding API requests collection
                // at the next safe instruction boundary without exposing GC.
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
fn authored_key_errors_keep_identity_and_origin_through_failing_close() {
    for url in ["fixture:object-builtins.js", "rustscript:builtin"] {
        for source in [
            "var marker={};\nvar key={toString:function(){\n throw marker;\n}};\nObject.hasOwn({},key);",
            "var marker={};\nvar key={toString:function(){\n throw marker;\n}};\nvar iterator={next:function(){return {done:false,value:[key,42]};},get return(){throw 'close';}};iterator[Symbol.iterator]=function(){return this;};Object.fromEntries(iterator);",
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
fn descriptor_dependent_native_operations_remain_explicitly_unsupported() {
    for source in [
        "var converted=false,key={toString:function(){converted=true;return 'x';}};\nObject.hasOwn(native,key);",
        "var converted=false;\nObject.getOwnPropertyDescriptors(native);",
    ] {
        let mut vm = runtime_at(
            "fixture:native-object-builtins.js",
            source,
            JsLimits::default(),
        );
        vm.define_global("native", JsValue::HostObject(1));
        let error = finish(&mut vm, &mut JsEmptyHost).unwrap_err();
        assert!(matches!(error, JsError::Unsupported(_)), "{error:?}");
        assert!(
            vm.describe_error(&error)
                .contains("fixture:native-object-builtins.js:2:")
        );
        assert_eq!(
            vm.get_global("converted"),
            JsValue::Boolean(source.contains("Object.hasOwn"))
        );
    }
}

#[test]
fn native_entry_getters_work_without_an_own_descriptor_contract() {
    #[derive(Default)]
    struct Host {
        reads: Vec<String>,
    }
    impl JsHost for Host {
        fn get(&mut self, id: u64, key: &[u16]) -> Result<JsValue, JsException> {
            assert_eq!(id, 1);
            let key = String::from_utf16(key).unwrap();
            self.reads.push(key.clone());
            match key.as_str() {
                "0" => Ok(JsValue::string("answer")),
                "1" => Ok(JsValue::Number(42.0)),
                _ => Err(JsException::type_error("unexpected native read")),
            }
        }
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            Err(JsException::type_error("unexpected native call"))
        }
    }
    let mut vm = runtime(
        "var o=Object.fromEntries([native]);var result=o.answer;",
        JsLimits::default(),
    );
    vm.define_global("native", JsValue::HostObject(1));
    let mut host = Host::default();
    finish(&mut vm, &mut host).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    assert_eq!(host.reads, ["0", "1"]);
}

#[test]
fn ordinary_failure_can_be_caught_and_repeated_without_losing_later_work() {
    result(
        r#"var marker={},closed=0,caught=0,finalized=0,keep={answer:42};
        for(var i=0;i<12;i++){var count=0,iterator={next:function(){if(count++===0)return {done:false,value:['keep',keep]};return {done:false,value:{get 0(){throw marker;}}};},return:function(){closed++;return {};}};
          iterator[Symbol.iterator]=function(){return this;};try{Object.fromEntries(iterator);}catch(e){if(e===marker)caught++;}finally{finalized++;}}
        var success=Object.fromEntries([['answer',keep]]);var result=caught===12 && closed===12 && finalized===12 && success.answer===keep && Object.hasOwn(success,'answer');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn fatal_resources_and_cancellation_do_not_run_iterator_or_guest_cleanup() {
    for (body, limits, message) in [
        (
            "while(true){}",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
            "fuel",
        ),
        (
            "var text='abcdefghij';while(true){text=text+text;}",
            JsLimits {
                heap_bytes: 1024 * 1024,
                ..JsLimits::default()
            },
            "heap",
        ),
    ] {
        let source = format!(
            "var entered=false,closed=false,caught=false,finalized=false;var key={{toString:function(){{entered=true;{body}}}}};var iterator={{next:function(){{return {{done:false,value:[key,42]}};}},return:function(){{closed=true;return {{}};}}}};iterator[Symbol.iterator]=function(){{return this;}};try{{Object.fromEntries(iterator);}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(&source, limits);
        match finish(&mut vm, &mut JsEmptyHost).unwrap_err() {
            JsError::Resource(actual) => assert!(actual.contains(message), "{actual}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        for name in ["closed", "caught", "finalized"] {
            assert_eq!(vm.get_global(name), JsValue::Boolean(false), "{name}");
        }
    }
    let mut vm = runtime(
        "var entered=false,closed=false,caught=false,finalized=false;var key={toString:function(){entered=true;while(true){}}};var iterator={next:function(){return {done:false,value:[key,1]};},return:function(){closed=true;return {};}};iterator[Symbol.iterator]=function(){return this;};try{Object.fromEntries(iterator);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    while vm.get_global("entered") != JsValue::Boolean(true) {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    }
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    for name in ["closed", "caught", "finalized"] {
        assert_eq!(vm.get_global(name), JsValue::Boolean(false), "{name}");
    }
}

#[test]
fn from_entries_requires_sync_iteration_while_literal_proto_remains_unsupported() {
    result(
        r#"var created=0,body=0,keys=0,caught=false,result=false;
        var key={toString:function(){keys++;return 'x';}},entry=[key,1];
        async function* entries(a=(created++,entry)){body++;yield a;}
        var iterator=entries();
        try{Object.fromEntries(iterator);}catch(e){caught=e instanceof TypeError;}
        var before=caught && created===1 && body===0 && keys===0 &&
          typeof iterator.next==='function' && typeof iterator[Symbol.asyncIterator]==='function' &&
          iterator[Symbol.iterator]===undefined;
        iterator.next().then(function(step){result=before && body===1 && keys===0 &&
          step.value===entry && step.done===false && Object.fromEntries([['ok',42]]).ok===42;});"#,
        JsValue::Boolean(true),
    );
    let error = compile(
        "fixture:unsupported-object-context.js",
        "Object.hasOwn({__proto__:null},'x');",
        SourceTrust::TrustedFixture,
    )
    .unwrap_err();
    assert_eq!(error.kind, DiagnosticKind::Unsupported, "{error:?}");
}
