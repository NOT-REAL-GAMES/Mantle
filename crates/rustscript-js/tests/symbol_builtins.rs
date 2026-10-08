use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:symbol-builtins.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) {
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => return,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    vm
}

#[test]
fn symbol_identity_description_and_registry_use_exact_utf16() {
    check(
        r#"
        var a=Symbol('same'), b=Symbol('same'), u=Symbol(), e=Symbol('');
        var high=Symbol('\uD800'), other=Symbol('\uD801');
        var r=Symbol.for('\uD800'), s=Symbol.for('\uD801');
        var result=typeof a==='symbol' && a!==b && u.description===undefined &&
            Symbol(undefined).description===undefined && e.description==='' &&
            a.description==='same' && high.description==='\uD800' &&
            other.description==='\uD801' && high.toString()==='Symbol(\uD800)' &&
            u.toString()==='Symbol()' && e.toString()==='Symbol()' &&
            r!==s && r===Symbol.for('\uD800') && Symbol.keyFor(r)==='\uD800' &&
            Symbol.keyFor(s)==='\uD801' && Symbol.keyFor(a)===undefined &&
            Symbol.keyFor(Symbol.iterator)===undefined;
    "#,
    );
}

#[test]
fn standard_symbol_descriptors_names_arities_and_constructor_status() {
    check(
        r#"
        var pd=Object.getOwnPropertyDescriptor(Symbol,'prototype');
        var dd=Object.getOwnPropertyDescriptor(Symbol.prototype,'description');
        var td=Object.getOwnPropertyDescriptor(Symbol.prototype,Symbol.toPrimitive);
        var tag=Object.getOwnPropertyDescriptor(Symbol.prototype,Symbol.toStringTag);
        var names=['for','keyFor'], result=Symbol.length===0 && Symbol.name==='Symbol' &&
            !pd.writable && !pd.enumerable && !pd.configurable &&
            dd.get.name==='get description' && dd.get.length===0 &&
            dd.set===undefined && !dd.enumerable && dd.configurable &&
            !td.writable && !td.enumerable && td.configurable &&
            td.value.name==='[Symbol.toPrimitive]' && td.value.length===1 &&
            tag.value==='Symbol' && !tag.writable && !tag.enumerable && tag.configurable;
        for(var i=0;i<names.length;i++){
            var f=Symbol[names[i]], d=Object.getOwnPropertyDescriptor(Symbol,names[i]);
            var l=Object.getOwnPropertyDescriptor(f,'length'), n=Object.getOwnPropertyDescriptor(f,'name');
            result=result && f.name===names[i] && f.length===1 &&
                d.writable && !d.enumerable && d.configurable &&
                !l.writable && !l.enumerable && l.configurable &&
                !n.writable && !n.enumerable && n.configurable && !f.hasOwnProperty('prototype');
        }
        var called=false;
        try{new Symbol({toString:function(){called=true;return 'wrong';}});}catch(e){result=result && e instanceof TypeError;}
        result=result && !called;
        class Derived extends Symbol {}
        result=result && Object.getPrototypeOf(Derived)===Symbol;
        try{new Derived();result=false;}catch(e){result=result && e instanceof TypeError;}
        var methods=[Symbol.for,Symbol.keyFor,Symbol.prototype.toString,Symbol.prototype.valueOf,dd.get,td.value];
        for(var j=0;j<methods.length;j++){try{new methods[j]();result=false;}catch(e){result=result && e instanceof TypeError;}}
    "#,
    );
}

#[test]
fn all_thirteen_well_known_symbols_are_canonical_immutable_values() {
    check(
        r#"
        var names=['asyncIterator','hasInstance','isConcatSpreadable','iterator','match','matchAll','replace','search','species','split','toPrimitive','toStringTag','unscopables'];
        var result=true;
        for(var i=0;i<names.length;i++){
            var name=names[i], s=Symbol[name], d=Object.getOwnPropertyDescriptor(Symbol,name);
            result=result && typeof s==='symbol' && s.description==='Symbol.'+name &&
                Symbol.keyFor(s)===undefined && !d.writable && !d.enumerable && !d.configurable;
            for(var j=0;j<i;j++)result=result && s!==Symbol[names[j]];
        }
    "#,
    );
}

#[test]
fn symbol_methods_brand_check_primitives_and_real_wrappers() {
    check(
        r#"
        var s=Symbol('boxed'), box=Object(s), prototype=Symbol.prototype;
        var desc=Object.getOwnPropertyDescriptor(prototype,'description').get;
        var bad=[null,undefined,0,'s',{},prototype,Object.create(prototype)], result=true;
        var methods=[prototype.toString,prototype.valueOf,desc,prototype[Symbol.toPrimitive]];
        for(var i=0;i<bad.length;i++)for(var j=0;j<methods.length;j++){
            try{methods[j].call(bad[i]);result=false;}catch(e){result=result && e instanceof TypeError;}
        }
        result=result && Object.getPrototypeOf(box)===prototype && Object(box)===box &&
            prototype.valueOf.call(s)===s && prototype.valueOf.call(box)===s &&
            prototype.toString.call(box)==='Symbol(boxed)' && desc.call(box)==='boxed' &&
            prototype[Symbol.toPrimitive].call(box,{toString:function(){throw 'hint coerced';}})===s &&
            Object.prototype.toString.call(box)==='[object Symbol]';
        try{Symbol.keyFor(box);result=false;}catch(e){result=result && e instanceof TypeError;}
    "#,
    );
}

#[test]
fn description_coercion_uses_string_hint_and_yields_without_global_string() {
    let vm = check(
        r#"
        var log='', input={get toString(){log+='g';return function(){for(var i=0;i<3000;i++){}log+='t';return {};};},get valueOf(){log+='v';return function(){log+='c';return 'converted';};}};
        String=function(){throw 'global String consulted';};
        var a=Symbol(input), b=Symbol.for(input);
        var result=log==='gtvcgtvc' && a.description==='converted' &&
            Symbol.keyFor(b)==='converted' && Symbol.for('converted')===b;
    "#,
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn abrupt_conversion_and_symbol_conversion_rejections_preserve_identity() {
    check(
        r#"
        var marker={}, n=0, calls=0, bad={get toString(){calls++;throw marker;}};
        try{Symbol(bad);}catch(e){if(e===marker)n++;}
        try{Symbol.for(bad);}catch(e){if(e===marker)n++;}
        var s=Symbol('s');
        try{Symbol(s);}catch(e){if(e instanceof TypeError)n++;}
        try{Symbol.for(s);}catch(e){if(e instanceof TypeError)n++;}
        try{Symbol({toString:function(){return {};},valueOf:function(){return {};}});}catch(e){if(e instanceof TypeError)n++;}
        var result=n===5 && calls===2;
    "#,
    );
}

#[test]
fn symbol_registry_and_well_known_lifetimes_are_distinct() {
    let mut first = runtime(
        "var result=Symbol.for('shared-name'), canonical=Symbol.iterator;",
        JsLimits::default(),
    );
    finish(&mut first);
    let mut second = runtime(
        "var result=Symbol.for('shared-name'), canonical=Symbol.iterator;",
        JsLimits::default(),
    );
    finish(&mut second);
    assert_ne!(first.get_global("result"), second.get_global("result"));
    assert_eq!(
        first.get_global("canonical"),
        second.get_global("canonical")
    );
}

#[test]
fn retained_registry_entries_and_symbol_keys_survive_collection() {
    let vm = check(
        r#"
        var expected=Symbol.for('retained'), holder={}, key=Symbol('key');
        holder[key]=expected;
        for(var i=0;i<2500;i++){var transient={text:'x'.repeat(1000)};}
        var found=Object.getOwnPropertySymbols(holder)[0];
        var result=found===key && holder[found]===expected && Symbol.for('retained')===expected &&
            Symbol.keyFor(expected)==='retained';
    "#,
    );
    assert!(vm.stats().collections > 1);
}

#[test]
fn symbol_coercion_and_registry_exhaustion_are_fatal_and_bounded() {
    for source in [
        "var caught=false;try{Symbol({toString:function(){while(true){}}});}catch(e){caught=true;}finally{caught=true;}",
        "var caught=false;try{for(var i=0;i<100000;i++)Symbol.for('entry'+i);}catch(e){caught=true;}finally{caught=true;}",
    ] {
        let mut vm = runtime(
            source,
            JsLimits {
                fuel: 50000,
                ..JsLimits::default()
            },
        );
        loop {
            match vm.run(&mut JsEmptyHost) {
                Err(JsError::Resource(_)) => break,
                Ok(JsRunResult::Yielded) => {}
                other => panic!("expected resource exhaustion, got {other:?}"),
            }
        }
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    }
}

#[test]
fn registry_retention_cannot_evade_the_heap_limit_after_collection() {
    let source = "var caught=false;try{var text='x'.repeat(2000);for(var i=0;i<10000;i++)Symbol.for(text+i);}catch(e){caught=true;}finally{caught=true;}";
    let mut vm = runtime(
        source,
        JsLimits {
            heap_bytes: 1024 * 1024,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Ok(JsRunResult::Yielded) => {}
            other => panic!("expected resource exhaustion, got {other:?}"),
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
