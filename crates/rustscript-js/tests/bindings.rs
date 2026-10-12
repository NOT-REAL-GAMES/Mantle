use rustscript_js::{DiagnosticKind, SourceTrust, compile, compile_eval_measured};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
};

#[derive(Default)]
struct Host {
    compiler_time: std::time::Duration,
}
impl JsHost for Host {
    fn take_external_active_time(&mut self) -> std::time::Duration {
        std::mem::take(&mut self.compiler_time)
    }
    fn call(
        &mut self,
        name: &str,
        _this: &JsValue,
        _args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        Err(JsException::type_error(format!(
            "unknown test host: {name}"
        )))
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        self.compile_eval(source, url, false)
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        let (result, profile) = rustscript_js::compile_function_profiled(
            url,
            parameters,
            body,
            SourceTrust::UntrustedDocument,
            rustscript_js::CompileLimits::default(),
        );
        self.compiler_time = self
            .compiler_time
            .saturating_add(profile.worker_active_time);
        let stage = profile.phases.last().map(|entry| entry.phase);
        result.map_err(|error| match error.kind {
            DiagnosticKind::Resource | DiagnosticKind::Internal => {
                JsException::resource(error.to_string())
            }
            DiagnosticKind::Syntax
                if matches!(
                    stage,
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
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<JsProgram, JsException> {
        let text = String::from_utf16(source)
            .map_err(|_| JsException::syntax_error("source contains a lone surrogate"))?;
        let (program, active) =
            compile_eval_measured(url, &text, SourceTrust::TrustedFixture, inherited_strict);
        self.compiler_time += active;
        program.map_err(|e| {
            if matches!(e.kind, DiagnosticKind::Resource | DiagnosticKind::Internal) {
                JsException::resource(e.to_string())
            } else {
                JsException::syntax_error(e.to_string())
            }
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

const CASES: &str = include_str!("../../../tests/fixtures/js-bindings.json");
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:bindings.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    let mut host = Host::default();
    loop {
        if vm.run(&mut host)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check_group(group: &str) {
    let fixture: serde_json::Value = serde_json::from_str(CASES).unwrap();
    let mut count = 0;
    for case in fixture["cases"].as_array().unwrap() {
        if case["group"] != group {
            continue;
        }
        count += 1;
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
        assert_eq!(vm.unsupported_operations(), 0);
    }
    assert!(count > 0);
}
#[test]
fn parameter_environments_arguments_and_rest() {
    check_group("parameters");
}
#[test]
fn recursive_binding_patterns_and_iterator_cleanup() {
    check_group("patterns");
}
#[test]
fn object_rest_keys_descriptors_and_symbols() {
    check_group("rest");
}
#[test]
fn assignment_reference_order_and_completion() {
    check_group("assignment");
}
#[test]
fn bindings_in_catch_and_loop_scopes() {
    check_group("contexts");
}

#[test]
fn defaults_and_nested_patterns_survive_yields_and_collection() {
    let mut vm = runtime(
        r#"
      var calls=0;
      function allocate(){for(var k=0;k<1200;k++){var waste={a:k,b:k,c:k};}return {value:7};}
      function f({a=allocate(),b=()=>a}={},...[{x=allocate()}={}]){return a.value+x.value+b().value;}
      var result=f()===21;
      var i={next:function(){calls++;return {done:calls>2,get value(){return allocate();}};}};
      i[Symbol.iterator]=function(){return this;};
      var [first,...[{value:second}]]=i;
      result=result&&first.value===7&&second===7&&calls===3;
    "#,
        JsLimits::default(),
    );
    let collections = vm.stats().collections;
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > collections);
}

#[test]
fn fuel_termination_during_rest_is_uncatchable_and_runs_no_iterator_cleanup() {
    let mut vm = runtime(
        r#"
      var caught=false,closed=0,finalized=false;
      var i={next:function(){return {done:false,value:1};},return:function(){closed++;return {};}};
      i[Symbol.iterator]=function(){return this;};
      try{var [...values]=i;}catch(e){caught=true;}finally{finalized=true;}
    "#,
        JsLimits {
            fuel: 60_000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("closed"), JsValue::Number(0.0));
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}

#[test]
fn cancellation_during_parameter_binding_never_enters_body_or_guest_finally() {
    let mut vm = runtime(
        r#"
      var entered=false,closed=0,finalized=false,steps=0;
      var i={next:function(){steps++;return {done:false,value:steps};},return:function(){closed++;return {};}};
      i[Symbol.iterator]=function(){return this;};
      function f([...rest]){entered=true;}
      try{f(i);}finally{finalized=true;}
    "#,
        JsLimits::default(),
    );
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if matches!(vm.get_global("steps"), JsValue::Number(n) if n>2.0) {
            break;
        }
    }
    assert!(matches!(vm.get_global("steps"), JsValue::Number(n) if n>2.0));
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("closed"), JsValue::Number(0.0));
}

#[test]
fn invalid_nonsimple_parameter_syntax_is_still_rejected() {
    for source in [
        "function f(a=1){'use strict';}",
        "function f(a,a=1){}",
        "function f(...a,b){}",
        "function f(...a=[]){}",
        "var {a,...[b]}={};",
        "var [a,...b,c]=[];",
    ] {
        assert!(
            compile(
                "fixture:bindings-early-error.js",
                source,
                SourceTrust::TrustedFixture
            )
            .is_err(),
            "{source}"
        );
    }
}
