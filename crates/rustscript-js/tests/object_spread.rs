use rustscript_js::{DiagnosticKind, SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsInstruction as I, JsLimits, JsRunResult, JsRuntime, JsValue,
};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:object-spread.js", source, limits)
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn result(source: &str, expected: JsValue) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), expected, "{source}");
}

#[test]
fn lowering_uses_copy_instructions_at_each_spread_without_iterators() {
    let source = "var source={x:1};\nvar result={a:0,\n ...source,\n b:2,\n ...null\n};";
    let program = compile(
        "fixture:object-spread-locations.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut locations = Vec::new();
    for function in &program.functions {
        for (instruction, location) in function.code.iter().zip(&function.locations) {
            if matches!(instruction, I::CopyDataProperties { .. }) {
                locations.push(location.line);
            }
            assert!(!matches!(
                instruction,
                I::GetIterator { .. } | I::IteratorClose { .. }
            ));
        }
    }
    assert_eq!(locations, [3, 5]);
    let fixed = compile(
        "fixture:fixed-object.js",
        "var result={a:1,b:2};",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    assert!(
        !fixed
            .functions
            .iter()
            .flat_map(|f| &f.code)
            .any(|i| matches!(i, I::CopyDataProperties { .. }))
    );
}

#[test]
fn each_source_is_evaluated_once_and_copied_before_the_next_property() {
    result(
        r#"var log='',calls=0,first={get x(){log+='G';return 20;}},second={get x(){log+='H';return 22;}};
        function mark(x){log+=x;return x;}
        function source(x){calls++;log+=x;return x==='S'?first:second;}
        var o={[mark('K')]:mark('V'),...source('S'),[mark('M')]:mark('N'),...source('T'),z:mark('Z')};
        var result=log+':'+calls+':'+o.x+':'+Object.keys(o).join(',');"#,
        JsValue::string("KVSGMNTHZ:2:22:K,x,M,z"),
    );
}

#[test]
fn nullish_and_nonstring_primitives_are_empty_but_strings_copy_utf16_units() {
    result(
        r#"var o={a:1,...null,...undefined,...0,...false,...Symbol('empty'),b:2};
        var s={...'A\uD83D\uDE00\uD800'},d=Object.getOwnPropertyDescriptor(s,'2');
        var result=Object.keys(o).join(',')==='a,b' && Object.getOwnPropertySymbols(o).length===0 &&
          Object.keys(s).join(',')==='0,1,2,3' && s[0]==='A' && s[1].length===1 &&
          s[1].charCodeAt(0)===55357 && s[2].charCodeAt(0)===56832 && s[3].charCodeAt(0)===55296 &&
          !s.hasOwnProperty('length') && d.value===s[2] && d.writable && d.enumerable && d.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn own_key_order_keeps_indices_strings_and_distinct_symbols() {
    result(
        r#"var log='',s=Symbol('same'),t=Symbol('same'),source={};
        function add(key,label){Object.defineProperty(source,key,{enumerable:true,get:function(){log+=label;return label;}});}
        add('b','b');add('2','2');add(s,'S');add('a','a');add('1','1');add(t,'T');
        Object.defineProperty(source,'hidden',{get:function(){throw 'hidden';}});
        var o={...source},symbols=Object.getOwnPropertySymbols(o);
        var result=log==='12baST' && Object.keys(o).join(',')==='1,2,b,a' &&
          symbols.length===2 && symbols[0]===s && symbols[1]===t && o[s]==='S' && o[t]==='T';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn snapshot_keys_use_current_own_descriptors_and_values_after_getter_effects() {
    result(
        r#"var inherited={b:99},source=Object.create(inherited),symbol=Symbol('removed'),reads=0;
        Object.defineProperty(source,'trigger',{enumerable:true,get:function(){
          delete source.b;delete source[symbol];source.newKey=100;
          Object.defineProperty(source,'c',{value:3,enumerable:true,configurable:true});
          Object.defineProperty(source,'d',{get:function(){reads++;if(this!==source)throw 'receiver';return 4;},enumerable:true,configurable:true});
          Object.defineProperty(source,'e',{value:5,enumerable:false,configurable:true});return 1;}});
        source.b=2;
        Object.defineProperty(source,'c',{value:0,enumerable:false,configurable:true});
        source.d=0;source.e=0;source[symbol]=9;
        var o={...source};var result=Object.keys(o).join(',')==='trigger,c,d' && o.trigger===1 &&
          o.c===3 && o.d===4 && reads===1 && !o.hasOwnProperty('b') && !o.hasOwnProperty('newKey') &&
          Object.getOwnPropertySymbols(o).length===0;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn copied_values_replace_accessors_with_writable_enumerable_configurable_data() {
    result(
        r#"var gets=0,writes=0,source={get x(){gets++;return 20;},y:22};Object.freeze(source);
        var o={get x(){throw 'old getter';},set y(value){writes++;},...source};
        var x=Object.getOwnPropertyDescriptor(o,'x'),y=Object.getOwnPropertyDescriptor(o,'y');
        var result=o.x+o.y===42 && gets===1 && writes===0 && !x.hasOwnProperty('get') &&
          x.value===20 && x.writable && x.enumerable && x.configurable &&
          y.value===22 && y.writable && y.enumerable && y.configurable;
        o.x=7;result=result && o.x===7 && source.x===20;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn mapped_arguments_values_are_read_from_live_parameter_cells() {
    result(
        r#"function f(a,b){var args=arguments;Object.defineProperty(args,'0',{enumerable:true,get:function(){b=42;return 'first';}});
          var copy={...args};return copy[0]==='first' && copy[1]===42 && !copy.hasOwnProperty('callee') && !copy.hasOwnProperty('length');}
        function g(a){a=42;return ({...arguments})[0];}
        var result=f(1,2) && g(0)===42;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn copy_bypasses_inherited_setters_and_mutable_global_helpers() {
    result(
        r#"var O=Object,proto=O.prototype,writes=0,source={0:7,x:20,y:22};
        O.defineProperty(proto,'0',{set:function(){writes++;throw 'index setter';},configurable:true});
        O.defineProperty(proto,'x',{set:function(){writes++;throw 'setter';},configurable:true});
        O.defineProperty(proto,'y',{value:99,writable:false,configurable:true});
        O.defineProperty(source,Symbol.iterator,{get:function(){throw 'iterator';}});
        O.assign=function(){throw 'assign';};O.keys=function(){throw 'keys';};
        Array.prototype.push=function(){throw 'push';};Array.prototype[Symbol.iterator]=function(){throw 'array iterator';};
        Object=function(){throw 'Object';};Array=function(){throw 'Array';};
        var o={...source};delete proto[0];delete proto.x;delete proto.y;
        var d=O.getOwnPropertyDescriptor(o,'y');var result=O.getPrototypeOf(o)===proto &&
          o[0]===7 && o.x+o.y===42 && writes===0 && d.value===22 && d.writable && d.enumerable && d.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn proto_named_copy_is_own_data_and_does_not_replace_the_prototype() {
    result(
        r#"var value={secret:42},source={['__proto__']:value},__proto__=value;
        var o={...source},p={...{__proto__}},q={...source,['__proto__']:22};
        var d=Object.getOwnPropertyDescriptor(o,'__proto__');var result=Object.getPrototypeOf(o)===Object.prototype &&
          Object.getPrototypeOf(p)===Object.prototype && o.__proto__===value && p.__proto__===value &&
          d.value===value && d.writable && d.enumerable && d.configurable && q.__proto__===22 &&
          !o.hasOwnProperty('secret');"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn getter_exceptions_skip_later_properties_and_preserve_existing_binding() {
    result(
        r#"var marker={},old={},target=old,log='',caught=false,source={get a(){log+='A';return 1;},get b(){log+='B';throw marker;},get c(){log+='C';return 3;}};
        Object.defineProperty(source,'return',{get:function(){throw 'close';}});
        try{target={before:0,...source,after:(log+='D')};}catch(e){caught=e===marker;}finally{log+='F';}
        var good={...{answer:42}};var result=caught && target===old && log==='ABF' && good.answer===42;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn nested_copies_and_key_only_symbols_survive_yields_and_collection() {
    let mut vm = runtime(
        r#"function waste(){for(var j=0;j<1500;j++){var temporary={a:j,b:j,c:j};}}
        function make(){return {get first(){delete this[Object.getOwnPropertySymbols(this)[0]];waste();return {value:20};},
          get second(){waste();return {...{get value(){waste();return 22;}}};},[Symbol('key-only')]:99};}
        var o={before:{keep:true},...make(),after:1};var result=o.before.keep && o.first.value+o.second.value===42 &&
          o.after===1 && Object.getOwnPropertySymbols(o).length===0;"#,
        JsLimits::default(),
    );
    let collections = vm.stats().collections;
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > collections);
}

#[test]
fn getter_throw_provenance_is_authored_even_with_a_builtin_looking_url() {
    let source =
        "var marker={};\nvar source={get value(){\n throw marker;\n}};\nvar o={\n ...source\n};";
    for url in ["fixture:object-spread.js", "rustscript:builtin"] {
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

#[test]
fn native_source_contract_is_explicitly_unsupported_at_the_spread_site() {
    let mut vm = runtime_at(
        "fixture:native-object-spread.js",
        "var o={\n ...native\n};",
        JsLimits::default(),
    );
    vm.define_global("native", JsValue::HostObject(1));
    let error = finish(&mut vm).unwrap_err();
    assert!(
        vm.describe_error(&error)
            .contains("fixture:native-object-spread.js:2:")
    );
    assert!(matches!(error, JsError::Unsupported(_)), "{error:?}");
}

#[test]
fn fatal_resources_and_cancellation_bypass_guest_catch_and_finally() {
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
            "var entered=false,caught=false,finalized=false;var source={{get value(){{entered=true;{body}}}}};try{{var o={{...source}};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(&source, limits);
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(actual) => assert!(actual.contains(message), "{actual}"),
            error => panic!("unexpected {error:?}"),
        }
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        for name in ["caught", "finalized"] {
            assert_eq!(vm.get_global(name), JsValue::Boolean(false), "{name}");
        }
    }
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;try{var o={...{get value(){entered=true;while(true){}}}};}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    while vm.get_global("entered") != JsValue::Boolean(true) {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    }
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    for name in ["caught", "finalized"] {
        assert_eq!(vm.get_global(name), JsValue::Boolean(false), "{name}");
    }
}

#[test]
fn object_rest_and_prototype_initializer_syntax_remain_explicitly_unsupported() {
    for source in [
        "var {...rest}={a:1};",
        "var rest;({...rest}={a:1});",
        "var o={...{},__proto__:null};",
        "var o={'__proto__':null,...{}};",
    ] {
        let error = compile(
            "fixture:remaining-object-syntax.js",
            source,
            SourceTrust::TrustedFixture,
        )
        .unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Unsupported, "{error:?}");
    }
}
