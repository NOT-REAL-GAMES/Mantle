use rustscript_js::{DiagnosticKind, SourceTrust, compile, compile_eval_measured};
use rustscript_vm::js::{
    JsError, JsException, JsHost, JsInstruction as I, JsLimits, JsProgram, JsRunResult, JsRuntime,
    JsValue,
};

#[derive(Default)]
struct Host {
    compiler_time: std::time::Duration,
}
impl JsHost for Host {
    fn take_external_active_time(&mut self) -> std::time::Duration {
        std::mem::take(&mut self.compiler_time)
    }
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error("unexpected host call"))
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        self.compile_eval(source, url, false)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16(source)
            .map_err(|_| JsException::unsupported("raw unpaired UTF-16 eval source"))?;
        let (result, active) = compile_eval_measured(
            url,
            &source,
            SourceTrust::UntrustedDocument,
            inherited_strict,
        );
        self.compiler_time = self.compiler_time.saturating_add(active);
        result.map_err(|error| match error.kind {
            DiagnosticKind::Syntax => JsException::syntax_error(error.to_string()),
            DiagnosticKind::Unsupported => JsException::unsupported(error.to_string()),
            _ => JsException::resource(error.to_string()),
        })
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &rustscript_vm::js::JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16(source)
            .map_err(|_| JsException::unsupported("lone surrogate eval source"))?;
        let (result, profile) = rustscript_js::compile_eval_context_profiled(
            url,
            &source,
            SourceTrust::UntrustedDocument,
            context,
            rustscript_js::CompileLimits::default(),
        );
        self.compiler_time += profile.worker_active_time;
        let phase = profile.phases.last().map(|p| p.phase);
        result.map_err(|error| match error.kind {
            DiagnosticKind::Resource | DiagnosticKind::Internal => {
                JsException::resource(error.to_string())
            }
            DiagnosticKind::Syntax
                if matches!(
                    phase,
                    Some(
                        rustscript_js::CompilePhase::Parser | rustscript_js::CompilePhase::Semantic
                    )
                ) =>
            {
                JsException::syntax_error(error.to_string())
            }
            _ => JsException::unsupported(error.to_string()),
        })
    }
}

fn program(url: &str, source: &str) -> JsProgram {
    compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"))
}
fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let mut vm = JsRuntime::new(limits);
    vm.install(program(url, source)).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:call-spread.js", source, limits)
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    let mut host = Host::default();
    loop {
        if vm.run(&mut host)? == JsRunResult::Idle {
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
fn fixed_arguments_stay_compact_and_dynamic_cleanup_never_closes_iterators() {
    let fixed = program(
        "fixture:fixed-calls.js",
        "function f(){}f(1);new f(2);eval('3');class A{}class B extends A{constructor(){super(4);}}",
    );
    assert!(
        !fixed
            .functions
            .iter()
            .flat_map(|f| &f.code)
            .any(|i| matches!(i, I::ArgumentsNew { .. }))
    );
    let dynamic = program(
        "fixture:dynamic-calls.js",
        "function f(){}f(...[1]);new f(...[2]);eval(...['3']);class A{}class B extends A{constructor(){super(...[4]);}}",
    );
    let code: Vec<_> = dynamic.functions.iter().flat_map(|f| &f.code).collect();
    assert_eq!(
        code.iter()
            .filter(|i| matches!(i, I::ArgumentsNew { .. }))
            .count(),
        4
    );
    assert_eq!(
        code.iter()
            .filter(|i| matches!(i, I::ArgumentsDrop { .. }))
            .count(),
        4
    );
    assert!(!code.iter().any(|i| matches!(i, I::IteratorClose { .. })));
    assert!(code.iter().any(|i| matches!(i, I::CallArguments { .. })));
    assert!(
        code.iter()
            .any(|i| matches!(i, I::ConstructArguments { .. }))
    );
    assert!(
        code.iter()
            .any(|i| matches!(i, I::DirectEvalArguments { .. }))
    );
    assert!(
        code.iter()
            .any(|i| matches!(i, I::SuperCallArguments { .. }))
    );
    for f in &dynamic.functions {
        for instruction in &f.code {
            if let I::PushFinally { target } = instruction {
                assert!(matches!(f.code[*target], I::ArgumentsDrop { .. }));
                assert!(matches!(f.code[*target + 1], I::EndFinally));
            }
        }
    }
}

#[test]
fn mixed_arguments_preserve_identity_holes_and_string_code_points() {
    result(
        r#"var object={},symbol=Symbol('argument');function take(){return arguments;}
        var a=take(object,...[,2],symbol,...'A\uD83D\uDE00\uD800',...[],8);
        var d=Object.getOwnPropertyDescriptor(a,'1');
        var result=a.length===8 && a[0]===object && a[1]===undefined && a[2]===2 && a[3]===symbol &&
          a[4]==='A' && a[5].length===2 && a[6].charCodeAt(0)===55296 && a[7]===8 &&
          d.value===undefined && d.writable && d.enumerable && d.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn callee_getter_receiver_and_iterator_are_captured_in_source_order() {
    result(
        r#"var log='',n=0,object={},source={},iterator={get next(){log+='N';return function(){log+='S';
          Object.defineProperty(iterator,'next',{value:function(){throw 'changed';},configurable:true});
          return {get done(){log+='D';return n===2;},get value(){log+='V';return ++n;}};};}};
        Object.defineProperty(object,'method',{configurable:true,get:function(){log+='G';return function(a,b,c,d){log+='C';return this===object && a==='A' && b===1 && c===2 && d==='Z';};}});
        source[Symbol.iterator]=function(){log+='I';return iterator;};
        function mark(v){log+=v;Object.defineProperty(object,'method',{value:function(){throw 'replaced';},configurable:true});return v;}
        var ok=(object.method)(mark('A'),...source,mark('Z'));var result=ok+':'+log;"#,
        JsValue::string("true:GAINSDVSDVSDZC"),
    );
}

#[test]
fn callability_and_constructibility_are_checked_after_argument_effects() {
    for target in ["null", "{}", "class C{}"] {
        result(
            &format!(
                "var effects=0,caught=false;var i={{next:function(){{effects++;return {{done:effects===2,value:42}};}}}};i[Symbol.iterator]=function(){{return this;}};try{{({target})(...i,(effects+=10));}}catch(e){{caught=e.name==='TypeError';}}var result=caught && effects===12;"
            ),
            JsValue::Boolean(true),
        );
    }
    result(
        "var effects=0,early=false,late=false;function mark(){effects++;return 1;}try{null.method(...[mark()]);}catch(e){early=e.name==='TypeError' && effects===0;}try{new ({ })(...[mark()],mark());}catch(e){late=e.name==='TypeError' && effects===2;}var result=early && late;",
        JsValue::Boolean(true),
    );
}

#[test]
fn spread_failures_skip_later_arguments_and_never_get_iterator_return() {
    for next in [
        "function(){throw marker;}",
        "function(){return 1;}",
        "function(){return {get done(){throw marker;}};}",
        "function(){return {done:false,get value(){throw marker;}};}",
    ] {
        for invocation in [
            "target(...source,(later=true))",
            "new target(...source,(later=true))",
            "new Derived()",
        ] {
            result(
                &format!(
                    "var marker={{}},closed=0,later=false,called=false,caught=false;function target(){{called=true;}}var source={{next:{next},get return(){{closed++;throw 'close';}}}};source[Symbol.iterator]=function(){{return this;}};class Derived extends target{{constructor(){{super(...source,(later=true));}}}}try{{{invocation};}}catch(e){{caught=e===marker || e.name==='TypeError';}}var result=caught && !called && !later && closed===0;"
                ),
                JsValue::Boolean(true),
            );
        }
    }
}

#[test]
fn invocation_bypasses_mutable_call_apply_array_and_inherited_argument_indices() {
    result(
        "var writes=0,source=[17,25],proto=Array.prototype;function take(a,b){'use strict';return a+b+':'+arguments[0]+':'+arguments[1];}Object.defineProperty(Object.prototype,'0',{set:function(){writes++;throw 'setter';},configurable:true});Function.prototype.call=function(){throw 'call';};Function.prototype.apply=function(){throw 'apply';};proto.push=function(){throw 'push';};Array=function(){throw 'Array';};var value=take(...source);delete Object.prototype[0];var result=value==='42:17:25' && writes===0;",
        JsValue::Boolean(true),
    );
}

#[test]
fn direct_eval_spread_retains_caller_bindings_this_and_strictness() {
    result(
        r#"var globalValue=1;var receiver={answer:42};function f(){var local=17;let lexical=25;
          var a=(eval)(...['local+lexical']);eval(...['var created=9;']);
          return a===42 && created===9 && eval(...['this'])===receiver;}
        function strict(){'use strict';var local=42;eval(...['var made=1;']);
          return eval(...['local'])===42 && typeof made==='undefined' && eval(...['this'])===undefined;}
        var result=f.call(receiver) && strict();"#,
        JsValue::Boolean(true),
    );
    result(
        r#"var order='',marker={};function first(){order+='A';return marker;}function later(){order+='B';return 'ignored';}
        var returned=eval(first(),...[later()]);var empty=eval(...[]);
        function f(){var local=1;return eval(...['local'],(order+='C',local=42));}
        var result=returned===marker && empty===undefined && f()===42 && order==='ABC';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn shadowed_eval_is_ordinary_and_property_or_comma_eval_remain_indirect() {
    result(
        r#"var value=42;function f(){var value=1;var holder={eval:eval};
          return (0,eval)(...['value'])===42 && holder.eval(...['value'])===42;}
        function custom(){'use strict';return this===undefined && arguments.length===2 && arguments[0]===17 && arguments[1]===25;}
        function shadow(eval){return eval(...[17,25]);}
        var result=f() && shadow(custom);"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn constructors_bound_arguments_and_new_target_preserve_identity() {
    result(
        "var original,seen;function C(a,b,c){this.sum=a+b+c;seen=new.target;}original=C;var Bound=C.bind({ignored:true},10).bind(null,12);var x=new Bound(...[20]);class Box{constructor(a,b){this.sum=a+b;this.target=new.target;}}var box=new Box(...[17,25]);function replace(){C=function(){throw 'changed';};return [17,25,0];}var other=new C(...replace());var result=x.sum===42 && x instanceof original && seen===original && box.sum===42 && box.target===Box && other.sum===42 && other instanceof original;",
        JsValue::Boolean(true),
    );
    result(
        "var marker={},closed=0;function C(){throw marker;}var source=[42];source.return=function(){closed++;};var caught=false;try{new C(...source);}catch(e){caught=e===marker;}function R(){return marker;}var result=caught && closed===0 && new R(...[])===marker;",
        JsValue::Boolean(true),
    );
}

#[test]
fn super_captures_base_before_arguments_and_uses_derived_new_target() {
    result(
        "var calls=0;class Base{constructor(a,b){calls++;this.sum=a+b;this.target=new.target;}}class Other{constructor(){throw 'replacement';}}class Derived extends Base{constructor(){function change(){Object.setPrototypeOf(Derived,Other);return [17,25];}super(...change());}}var instance=new Derived();var result=calls===1 && instance.sum===42 && instance.target===Derived && instance instanceof Derived;",
        JsValue::Boolean(true),
    );
    result(
        "var calls=0;class Base{constructor(){calls++;}}class Derived extends Base{constructor(){super(...[]);try{super(...[]);}catch(e){this.caught=e.name==='ReferenceError';}}}var d=new Derived();var result=calls===2 && d.caught;",
        JsValue::Boolean(true),
    );
}

#[test]
fn nested_arrow_super_and_super_method_spread_keep_lexical_receiver() {
    result(
        "class Base{constructor(a,b){this.sum=a+b;}method(a,b){return this.sum+a+b;}}class Derived extends Base{constructor(){var initialize=()=>super(...[10,12]);initialize();}method(){var call=()=>super.method(...[7,13]);return call();}}var d=new Derived();var result=d.method()===42;",
        JsValue::Boolean(true),
    );
}

#[test]
fn implicit_derived_forwarding_does_not_acquire_arguments_iterator() {
    result(
        "var reads=0;var source=[17,25];Array.prototype[Symbol.iterator]=function(){reads++;throw 'iterator';};class Base{constructor(a,b){this.sum=a+b;this.count=arguments.length;}}class Implicit extends Base{}var plain=new Implicit(17,25);class Explicit extends Base{constructor(a,b){arguments[Symbol.iterator]=function(){reads++;throw 'explicit';};super(...arguments);}}var caught=false;try{new Explicit(17,25);}catch(e){caught=e==='explicit';}var result=plain.sum===42 && plain.count===2 && reads===1 && caught;",
        JsValue::Boolean(true),
    );
}

#[test]
fn accumulated_argument_objects_survive_nested_spread_yields_and_collection() {
    let mut vm = runtime(
        "var n=0;function identity(a){return a;}var source={next:function(){for(var k=0;k<1500;k++){var waste={a:k,b:k,c:k};}return {done:n===3,get value(){n++;return identity(...[{number:n,text:'kept'}]);}};}};source[Symbol.iterator]=function(){return this;};function take(a,b,c,d,e){return a.number===20 && b.number===1 && c.number===2 && d.number===3 && e.number===22 && c.text==='kept';}var result=take({number:20},...source,{number:22});",
        JsLimits::default(),
    );
    let before = vm.stats().collections;
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > before);
}

#[test]
fn dynamic_argument_count_is_independent_of_register_count_and_mapping_stays_correct() {
    let mut vm = runtime(
        "var first={},last={},n=0,source={next:function(){var index=n++;return {done:index===6000,value:index===0?first:index===5999?last:index};}};source[Symbol.iterator]=function(){return this;};function take(a,b){var same=a===first;a=42;var d=Object.getOwnPropertyDescriptor(arguments,'5000');return same && arguments.length===6000 && arguments[0]===42 && arguments[1]===1 && arguments[5999]===last && d.value===5000 && d.writable && d.enumerable && d.configurable && Object.keys(arguments).length===6000;}var result=take(...source);",
        JsLimits::default(),
    );
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
}

#[test]
fn caught_spread_failures_preserve_enclosing_finally_and_return_completions() {
    result(
        "var marker={},closed=0,log='';function target(){throw 'called';}var source={next:function(){throw marker;},return:function(){closed++;return {};}};source[Symbol.iterator]=function(){return this;};function f(){try{return 42;}finally{try{target(...source);}catch(e){if(e!==marker)throw e;log+='C';}finally{log+='F';}}}var result=f()===42 && log==='CF' && closed===0;",
        JsValue::Boolean(true),
    );
    result(
        "var marker={},closed=0,source={next:function(){throw marker;},return:function(){closed++;return {};}};source[Symbol.iterator]=function(){return this;};function target(){throw 'called';}var good=0;for(var i=0;i<3;i++){try{target(1,...source);}catch(e){if(e===marker)good++;continue;}finally{good++;}}var result=good===6 && closed===0;",
        JsValue::Boolean(true),
    );
}

#[test]
fn spread_errors_keep_original_getter_and_operand_locations() {
    for url in ["fixture:call-spread.js", "rustscript:builtin"] {
        for (source, line, marker) in [
            (
                "var marker={};var o={get method(){\n throw marker;\n}};o.method(...[]);",
                2,
                true,
            ),
            (
                "var marker={};var i={next:function(){\n throw marker;\n}};i[Symbol.iterator]=function(){return this;};function f(){}f(...i);",
                2,
                true,
            ),
            (
                "var marker={};var i={next:function(){return {get done(){\n throw marker;\n}};}};i[Symbol.iterator]=function(){return this;};function f(){}new f(...i);",
                2,
                true,
            ),
            (
                "var marker={};var i={next:function(){return {done:false,get value(){\n throw marker;\n}};}};i[Symbol.iterator]=function(){return this;};class A{}class B extends A{constructor(){super(...i);}}new B();",
                2,
                true,
            ),
            ("function f(){}\nf(\n ...null\n);", 3, false),
        ] {
            let mut vm = runtime_at(url, source, JsLimits::default());
            match finish(&mut vm).unwrap_err() {
                JsError::Exception {
                    value,
                    source_url,
                    location,
                } => {
                    assert_eq!(source_url, url);
                    assert_eq!(location.line, line);
                    if marker {
                        assert_eq!(value, vm.get_global("marker"));
                    }
                }
                error => panic!("unexpected {error:?}"),
            }
        }
    }
}

#[test]
fn infinite_argument_spread_fuel_heap_and_cancellation_bypass_guest_cleanup() {
    let source = "var closed=false,caught=false,finalized=false,called=false;var i={next:function(){return {done:false,value:{a:'abcdefghij',b:'klmnopqrst'}};},return:function(){closed=true;return {};}};i[Symbol.iterator]=function(){return this;};function f(){called=true;}try{f(...i);}catch(e){caught=true;}finally{finalized=true;}";
    for limits in [
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
        JsLimits {
            heap_bytes: 1024 * 1024,
            ..JsLimits::default()
        },
    ] {
        let heap_limited = limits.heap_bytes == 1024 * 1024;
        let mut vm = runtime(source, limits);
        match finish(&mut vm).unwrap_err() {
            JsError::Resource(message) => {
                if heap_limited {
                    assert!(message.contains("heap"), "{message}");
                } else {
                    assert!(message.contains("fuel"), "{message}");
                }
            }
            error => panic!("unexpected {error:?}"),
        }
        for name in ["closed", "caught", "finalized", "called"] {
            assert_eq!(vm.get_global(name), JsValue::Boolean(false));
        }
    }
    let mut vm = runtime(source, JsLimits::default());
    assert_eq!(vm.run(&mut Host::default()).unwrap(), JsRunResult::Yielded);
    vm.cancel();
    assert_eq!(vm.run(&mut Host::default()).unwrap(), JsRunResult::Idle);
    for name in ["closed", "caught", "finalized", "called"] {
        assert_eq!(vm.get_global(name), JsValue::Boolean(false));
    }
}

#[test]
fn async_generator_spread_requires_sync_iteration_and_optional_calls_remain_unsupported() {
    result(
        r#"var created=0,body=0,called=0,caught=false,result=false;
        async function* g(a=(created++,42)){body++;yield a;}
        function f(){called++;}var iterator=g();
        try{f(...iterator);}catch(e){caught=e instanceof TypeError;}
        var before=caught && created===1 && body===0 && called===0 &&
          typeof iterator.next==='function' && typeof iterator[Symbol.asyncIterator]==='function' &&
          iterator[Symbol.iterator]===undefined;
        iterator.next().then(function(step){var valid=step.value===42 && step.done===false;
          result=before && valid && body===1 && called===0;});"#,
        JsValue::Boolean(true),
    );
    let error = compile(
        "fixture:remaining-spread.js",
        "function f(){}f?.(...[1]);",
        SourceTrust::TrustedFixture,
    )
    .unwrap_err();
    assert_eq!(error.kind, DiagnosticKind::Unsupported, "{error:?}");
}
