use rustscript_js::{
    CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile, compile_eval_measured,
    compile_function_profiled, compile_generator_function_profiled,
};
use rustscript_vm::js::{
    JsDynamicFunction, JsEmptyHost, JsError, JsException, JsHost, JsInstruction, JsLimits,
    JsProgram, JsRunResult, JsRuntime, JsValue, verify_js,
};
use std::sync::Arc;
use std::time::Duration;

#[derive(Default)]
struct Host {
    compiler_time: Duration,
}
impl Host {
    fn dynamic(
        &mut self,
        parameters: &[Arc<[u16]>],
        body: &[u16],
        url: &str,
        generator: bool,
    ) -> Result<JsDynamicFunction, JsException> {
        let compiler = if generator {
            compile_generator_function_profiled
        } else {
            compile_function_profiled
        };
        let (result, profile) = compiler(
            url,
            parameters,
            body,
            SourceTrust::UntrustedDocument,
            CompileLimits::default(),
        );
        self.compiler_time += profile.worker_active_time;
        let phase = profile.phases.last().map(|p| p.phase);
        result.map_err(|error| match error.kind {
            DiagnosticKind::Resource | DiagnosticKind::Internal => {
                JsException::resource(error.to_string())
            }
            DiagnosticKind::Syntax
                if matches!(phase, Some(CompilePhase::Parser | CompilePhase::Semantic)) =>
            {
                JsException::syntax_error(error.to_string())
            }
            _ => JsException::unsupported(error.to_string()),
        })
    }
}
impl JsHost for Host {
    fn take_external_active_time(&mut self) -> Duration {
        std::mem::take(&mut self.compiler_time)
    }
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error(
            "unexpected generator test host callback",
        ))
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        self.compile_eval(source, url, false)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        strict: bool,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16(source)
            .map_err(|_| JsException::unsupported("lone surrogate dynamic source"))?;
        let (result, active) =
            compile_eval_measured(url, &source, SourceTrust::UntrustedDocument, strict);
        self.compiler_time += active;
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

    fn compile_function(
        &mut self,
        parameters: &[Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.dynamic(parameters, body, url, false)
    }
    fn compile_generator_function(
        &mut self,
        parameters: &[Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        self.dynamic(parameters, body, url, true)
    }
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:generators.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    let mut host = Host::default();
    while vm.run(&mut host)? != JsRunResult::Idle {}
    Ok(())
}
fn positive(source: &str) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn shared_generator_semantic_fixtures() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/js-generators.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let source = case["source"].as_str().unwrap();
        let mut vm = runtime(source, JsLimits::default());
        finish(&mut vm).unwrap_or_else(|error| {
            panic!("{}: {}\n{source}", case["name"], vm.describe_error(&error))
        });
        assert_eq!(
            vm.get_global("result"),
            JsValue::Boolean(true),
            "{}\n{source}",
            case["name"]
        );
        assert_eq!(vm.unsupported_operations(), 0, "{}", case["name"]);
    }
}

#[test]
fn generator_start_follows_parameter_and_body_declaration_initialization() {
    let program = compile(
        "fixture:generator-order.js",
        "function* g(x=defaultValue(),...rest){function nested(){};var local;yield x;return rest;}",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    verify_js(&program).unwrap();
    let function = program.functions.iter().find(|f| f.name == "g").unwrap();
    assert!(function.generator);
    let start = function
        .code
        .iter()
        .position(|i| matches!(i, JsInstruction::GeneratorStart))
        .unwrap();
    assert!(
        function.code[..start]
            .iter()
            .any(|i| matches!(i, JsInstruction::EnterFunctionBody))
    );
    assert!(
        function.code[..start]
            .iter()
            .any(|i| matches!(i, JsInstruction::DeclareFunction { name, .. } if name == "nested"))
    );
    assert!(
        function.code[start + 1..]
            .iter()
            .any(|i| matches!(i, JsInstruction::Yield { .. }))
    );
    positive(
        "var log='',marker={},caught=false;function fail(){log+='P';throw marker;}function* g(a=fail()){log+='B';yield 1;}try{g();}catch(e){caught=e===marker;}function* h(a=(log+='D',1)){log+='H';yield a;}var i=h();var before=log;var first=i.next(99);var result=caught&&before==='PD'&&log==='PDH'&&!first.done&&first.value===1;",
    );
}

#[test]
fn generator_block_declarations_are_lexical_without_annex_b_var_bridges() {
    positive(
        "function* g(x,x){yield x;arguments[1]=7;return x;}var i=g(1,2);var result=i.next().value===2&&i.next().value===7;",
    );
    positive(
        "var before=typeof g,inside;{inside=g().next().value;function* g(){yield 42;}}var result=before==='undefined'&&inside===42&&typeof g==='undefined'&&!Object.hasOwn(globalThis,'g');",
    );
}

#[test]
fn yields_inside_class_definition_expressions_resume_the_generator() {
    positive(
        "var Base=class{},i=(function*(){return class extends (yield 'base'){[yield 'key'](){return 7;}};})();var a=i.next(),b=i.next(Base),c=i.next('read');var result=a.value==='base'&&!a.done&&b.value==='key'&&!b.done&&c.done&&new c.value().read()===7;",
    );
    positive(
        "var log='',i=(function*(){try{class C extends (yield 1){}}finally{log+='F';}})();i.next();var r=i.return(9);var result=r.done&&r.value===9&&log==='F';",
    );
    positive(
        "var marker={},caught=false,i=(function*(){try{class C{[yield 1](){}}}catch(e){caught=e===marker;yield 2;}})();i.next();var r=i.throw(marker);var result=caught&&!r.done&&r.value===2&&i.next().done;",
    );
}

#[test]
fn suspended_patterns_keep_references_iterator_cleanup_and_finally_completions() {
    positive(
        "function* entries(){yield ['x',1];yield ['y',2];}function sum(x,y){return x+y;}function* numbers(){yield 20;yield 22;}var result=Object.fromEntries(entries()).y===2&&sum(...numbers())===42;",
    );
    positive(
        "var closed=0,target={},source={next:function(){return {done:false,value:undefined};},return:function(){closed++;return {};}};source[Symbol.iterator]=function(){return this;};function* g(){[target.x=yield 7]=source;return target.x;}var i=g(),a=i.next(),b=i.next(42);var result=!a.done&&a.value===7&&b.done&&b.value===42&&target.x===42&&closed===1;",
    );
    positive(
        "var closed=0,log='',source={next:function(){return {done:false,value:undefined};},return:function(){closed++;return {};}};source[Symbol.iterator]=function(){return this;};function* g(){try{var [x=yield 7]=source;}finally{log+='F';yield 8;}}var i=g();i.next();var a=i.return(42),b=i.next();var result=!a.done&&a.value===8&&b.done&&b.value===42&&closed===1&&log==='F';",
    );
}

#[test]
fn suspended_generator_cells_and_arguments_survive_independent_jobs_and_collection() {
    let mut vm = runtime(
        "function* g({box},...rest){let saved=box;yield 1;yield ()=>saved.value+rest[0].value;return saved;}var iterator=g({box:{value:17}},{value:25});iterator.next();",
        JsLimits::default(),
    );
    finish(&mut vm).unwrap();
    let before = vm.stats().collections;
    vm.install(compile("fixture:generator-gc.js", "for(var k=0;k<5000;k++){var garbage={a:k,b:k,c:k,d:k};}var closure=iterator.next().value;var final=iterator.next();var result=closure()===42&&final.done&&final.value.value===17;", SourceTrust::TrustedFixture).unwrap()).unwrap();
    finish(&mut vm).unwrap();
    assert!(vm.stats().collections > before);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn resource_termination_during_generator_execution_bypasses_guest_cleanup() {
    let mut vm = runtime(
        "var caught=false,finalized=false;function* g(){try{yield 1;while(true){}}finally{finalized=true;}}var iterator=g();iterator.next();try{iterator.next();}catch(e){caught=true;}",
        JsLimits {
            fuel: 40_000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}

#[test]
fn cancellation_during_generator_work_executes_no_guest_finally() {
    let mut vm = runtime(
        "var steps=0,finalized=false;function* g(){try{yield 1;while(true){steps++;}}finally{finalized=true;}}var iterator=g();iterator.next();iterator.next();",
        JsLimits::default(),
    );
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if matches!(vm.get_global("steps"), JsValue::Number(n) if n > 100.0) {
            break;
        }
    }
    assert!(matches!(vm.get_global("steps"), JsValue::Number(n) if n > 100.0));
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn generator_errors_retain_original_body_and_delegate_locations() {
    for source in [
        "function* g(){yield 1;\nthrow new Error('body');\n}var i=g();i.next();i.next();",
        "var source={next:function(){\nthrow new Error('delegate');\n}};source[Symbol.iterator]=function(){return this;};function* g(){yield* source;}g().next();",
    ] {
        let mut vm = runtime(source, JsLimits::default());
        match finish(&mut vm).unwrap_err() {
            JsError::Exception {
                source_url,
                location,
                ..
            } => {
                assert_eq!(source_url, "fixture:generators.js");
                assert_eq!(location.line, 2);
            }
            error => panic!("unexpected {error:?}"),
        }
    }
}

#[test]
fn invalid_yield_contexts_remain_distinct_from_async_generator_execution() {
    positive(
        "var result=false;function* g(){yield async function(x){return await x+1;};}var f=g().next().value;var a=async x=>await f(x);a(41).then(function(value){result=value===42;});",
    );
    for source in [
        "function* g(a=yield 1){}",
        "function* g(){var arrow=()=>yield 1;}",
        "function* g(a,a=1){}",
        "function* g(){class C{constructor(){yield 1;}}}",
    ] {
        let error = compile(
            "fixture:invalid-generator.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Syntax, "{source}: {error:?}");
    }
    for source in [
        "var result=false;async function* g(){yield 1;}var i=g();i.next().then(function(step){result=step.value===1&&step.done===false;});",
        "var result=false;async function f(){var sum=0;for await(var value of [Promise.resolve(1),2]){sum+=value;}return sum;}f().then(function(sum){result=sum===3;});",
        "var result=false;var f=async function*(){yield 1;return 2;};var i=f();i.next().then(function(first){return i.next().then(function(last){result=first.value===1&&!first.done&&last.value===2&&last.done;});});",
    ] {
        positive(source);
    }
}

#[test]
fn repeated_generator_resumes_share_the_current_job_budget() {
    let mut vm = runtime(
        "var caught=false,steps=0;function* g(){while(true){yield 1;}}var i=g();try{while(true){steps+=i.next().value;}}catch(e){caught=true;}",
        JsLimits {
            fuel: 50_000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert!(matches!(vm.get_global("steps"), JsValue::Number(n) if n > 1.0));
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}

#[test]
fn retained_suspended_generators_obey_the_realm_heap_limit() {
    let program = compile(
        "fixture:generators.js",
        "var caught=false,finalized=false,retained=0,kept=[];function* g(n){var held={value:n};yield held;return held;}try{for(var k=0;k<10000;k++){var i=g(k);i.next();kept.push(i);retained++;}}catch(e){caught=true;}finally{finalized=true;}",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    // Intrinsic installation grows independently of suspended generator storage.
    // Give this workload fixed headroom above the measured installed realm.
    let installed_bytes = {
        let mut baseline = JsRuntime::new(JsLimits::default());
        baseline.install(program.clone()).unwrap();
        baseline.stats().owned_heap_bytes
    };
    let heap_limit = installed_bytes.checked_add(256 * 1024).unwrap();
    assert!(heap_limit < JsLimits::default().heap_bytes);
    let mut vm = JsRuntime::new(JsLimits {
        heap_bytes: heap_limit,
        ..JsLimits::default()
    });
    assert_eq!(vm.limits().heap_bytes, heap_limit);
    vm.install(program).unwrap();
    match finish(&mut vm) {
        Err(JsError::Resource(reason)) => assert!(reason.contains("heap"), "{reason}"),
        other => panic!("expected bounded suspended heap, got {other:?}"),
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert!(matches!(vm.get_global("retained"), JsValue::Number(n) if n > 0.0 && n < 10000.0));
    assert_eq!(vm.unsupported_operations(), 0);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}
