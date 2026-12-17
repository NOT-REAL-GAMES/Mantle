use rustscript_js::{
    CompileLimits, CompilePhase, DiagnosticKind, SourceTrust, compile, compile_eval_measured,
    compile_function_profiled,
};
use rustscript_vm::js::{
    JsDynamicFunction, JsError, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime,
    JsValue,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

#[derive(Default)]
struct Host {
    compiler_time: Duration,
    function_compiles: usize,
}
impl JsHost for Host {
    fn take_external_active_time(&mut self) -> Duration {
        std::mem::take(&mut self.compiler_time)
    }
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error("unexpected host callback"))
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
            .map_err(|_| JsException::unsupported("lone surrogate source"))?;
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
        self.function_compiles += 1;
        let (result, profile) = compile_function_profiled(
            url,
            parameters,
            body,
            SourceTrust::UntrustedDocument,
            CompileLimits::default(),
        );
        self.compiler_time += profile.worker_active_time;
        let phase = profile.phases.last().map(|entry| entry.phase);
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
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let mut vm = JsRuntime::new(limits);
    vm.install(
        compile(
            "fixture:dynamic-function.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    vm
}
fn finish(vm: &mut JsRuntime, host: &mut Host) -> Result<(), JsError> {
    loop {
        match vm.run(host)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
fn check(source: &str) -> (JsRuntime, Host) {
    let mut vm = runtime(source, JsLimits::default());
    let mut host = Host::default();
    if let Err(error) = finish(&mut vm, &mut host) {
        panic!("{}", vm.describe_error(&error));
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    (vm, host)
}

#[test]
fn arguments_convert_left_to_right_then_body_with_intrinsic_string_hint() {
    let (_, host) = check(
        r#"
    var log='',F=Function;
    function part(label,text){return {get toString(){log+=label;return function(){log+=label;return text;};},valueOf:function(){throw 'wrong hint';}};}
    String=function(){throw 'mutable global String';};
    var fn=F(part('a','x'),part('b','y'),part('c','return x+y;'));
    var result=fn(19,23)===42 && log==='aabbcc';
    "#,
    );
    assert_eq!(host.function_compiles, 1);
}

#[test]
fn all_conversions_precede_parsing_and_abrupt_completion_skips_later_arguments() {
    let (_, host) = check(
        r#"
    var marker={},log='',result=false;
    try{Function({toString:function(){log+='p';return ')';}},{toString:function(){log+='b';throw marker;}});}catch(e){result=e===marker&&log==='pb';}
    log='';
    try{Function({get toString(){log+='a';throw marker;}},{toString:function(){log+='b';return 'return 1;';}});}catch(e){result=result&&e===marker&&log==='a';}
    "#,
    );
    assert_eq!(host.function_compiles, 0);
}

#[test]
fn parameter_strings_are_combined_before_validation_and_line_comments_terminate() {
    check(
        r#"
    var a=Function('x/*','*/','return x;');
    var b=Function('x // comment','return x+1 // closing newline');
    var c=Function('<!--','');var d=Function('\n-->','');
    var result=a(42)===42&&a.length===1&&b(41)===42&&c()===undefined&&d()===undefined&&Function()()===undefined;
    "#,
    );
}

#[test]
fn separate_fragments_reject_breakouts_without_executing_wrapper_statements() {
    check(
        r#"
    var touched=0,count=0;
    try{Function('/*','*/ ) {');}catch(e){if(e instanceof SyntaxError)count++;}
    try{Function('}); touched=1; (function anonymous(){');}catch(e){if(e instanceof SyntaxError)count++;}
    try{Function('){}); touched=2; (function anonymous(', 'return 1;');}catch(e){if(e instanceof SyntaxError)count++;}
    var result=count===3&&touched===0;
    "#,
    );
}

#[test]
fn generated_functions_use_global_environment_without_an_anonymous_self_binding() {
    check(
        r#"
    var value=42,anonymous=7;
    var fn=(function(){var value=3,anonymous=9;return Function('return [value,anonymous];');})();
    var pair=fn();
    var result=pair[0]===42&&pair[1]===7&&fn.name==='anonymous';
    anonymous=11;result=result&&fn()[1]===11;
    "#,
    );
}

#[test]
fn caller_strictness_is_not_inherited_but_body_directives_enforce_early_errors() {
    check(
        r#"
    var sloppy=(function(){'use strict';return Function('a','a','return this;');})();
    var checks=0;
    try{Function('a','a','"use strict";return a;');}catch(e){if(e instanceof SyntaxError)checks++;}
    try{Function('eval','"use strict";');}catch(e){if(e instanceof SyntaxError)checks++;}
    try{Function('"use strict";with({}){}');}catch(e){if(e instanceof SyntaxError)checks++;}
    var strict=Function('"use strict";return this;');
    var result=sloppy()===globalThis&&strict()===undefined&&checks===3;
    "#,
    );
}

#[test]
fn dynamic_functions_keep_normal_metadata_constructibility_and_new_target() {
    check(
        r#"
    var F=Function,fn=F('a','b','return a+b;'),n=Object.getOwnPropertyDescriptor(fn,'name'),l=Object.getOwnPropertyDescriptor(fn,'length'),p=Object.getOwnPropertyDescriptor(fn,'prototype');
    var C=F('value','this.value=value;'),object=new C(42),T=F('return new.target;');
    var result=fn.name==='anonymous'&&fn.length===2&&fn(20,22)===42&&Object.getPrototypeOf(fn)===F.prototype&&
        n.value==='anonymous'&&!n.writable&&!n.enumerable&&n.configurable&&l.value===2&&!l.writable&&!l.enumerable&&l.configurable&&
        p.writable&&!p.enumerable&&!p.configurable&&p.value.constructor===fn&&object.value===42&&object instanceof C&&T()===undefined&&new T()===T;
    "#,
    );
}

#[test]
fn dynamic_functions_report_the_synthesized_source_text() {
    check(
        r#"
        var plain = Function("a", "b", "return a + b"), empty = new Function();
        var result = plain.toString() === "function anonymous(a,b\n) {\nreturn a + b\n}"
            && empty.toString() === "function anonymous(\n) {\n\n}";
    "#,
    );
}

#[test]
fn derived_function_constructor_uses_derived_prototype_after_compilation() {
    check(
        r#"
    class Derived extends Function {}
    var fn=new Derived('a','return a+1;');
    class Explicit extends Function {
        constructor(parameter,body){super(parameter,body);this.marker='after super';}
    }
    var explicit=new Explicit('a','return a+1;'),Bound=Function.bind(null,'a'),bound=new Bound('return a+1;');
    var result=fn(41)===42&&fn instanceof Derived&&Object.getPrototypeOf(fn)===Derived.prototype&&fn.name==='anonymous'&&
        explicit(41)===42&&explicit instanceof Explicit&&Object.getPrototypeOf(explicit)===Explicit.prototype&&explicit.marker==='after super'&&
        bound(41)===42&&Object.getPrototypeOf(bound)===Function.prototype;
    "#,
    );
}

#[test]
fn yielded_reentrant_argument_conversions_survive_collection_and_share_no_state() {
    let (vm, host) = check(
        r#"
    var log='',F=Function;
    var fn=F({toString:function(){log+='p';for(var i=0;i<2000;i++){var garbage={text:'p'.repeat(128)};}return 'x';}},
        {toString:function(){log+='b';var nested=F('return "return x+1;";');for(var i=0;i<2000;i++){var garbage={text:'b'.repeat(128)};}return nested();}});
    var result=fn(41)===42&&log==='pb';
    "#,
    );
    assert_eq!(host.function_compiles, 2);
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > 1);
    assert!(vm.stats().external_active_micros > 0);
}

#[test]
fn escaped_utf16_and_conversion_throw_source_provenance_are_preserved() {
    check(
        r#"var f=Function('return "\\uD800\\uDFFF";');var s=f();var result=s.length===2&&s.charCodeAt(0)===55296&&s.charCodeAt(1)===57343;"#,
    );
    let mut vm = runtime(
        "Function({get toString(){\n  throw 'marker';\n}}, 'return 1;');",
        JsLimits::default(),
    );
    let error = finish(&mut vm, &mut Host::default()).unwrap_err();
    let JsError::Exception {
        source_url,
        location,
        value,
        ..
    } = error
    else {
        panic!("expected exception")
    };
    assert_eq!(source_url, "fixture:dynamic-function.js");
    assert_eq!(location.line, 2);
    assert_eq!(value, JsValue::string("marker"));
    let mut vm = runtime("Function('throw 7;')();", JsLimits::default());
    let error = finish(&mut vm, &mut Host::default()).unwrap_err();
    let JsError::Exception {
        source_url, value, ..
    } = error
    else {
        panic!("expected exception")
    };
    assert_eq!(source_url, "<Function>");
    assert_eq!(value, JsValue::Number(7.0));
}

fn modern(source: &str, negative: Option<Value>) -> Value {
    let mut input = json!({"url":"test262:dynamic-function.js","source":source,"variant":"raw","harness":[],"metadata":{"flags":["raw"]}});
    if let Some(negative) = negative {
        input["metadata"]["negative"] = negative;
    }
    let mut runner =
        rustscript_js::test262_modern::ModernTest262Runner::start(input.to_string().as_bytes())
            .unwrap();
    for _ in 0..10000 {
        if let Some(report) = runner.step() {
            return report;
        }
    }
    panic!("modern Function regression did not finish")
}

#[test]
fn dynamic_syntax_is_catchable_but_missing_translation_cannot_pass_negative_tests() {
    let genuine = modern(
        "Function(')');",
        Some(json!({"phase":"runtime","type":"SyntaxError"})),
    );
    assert_eq!(genuine["verdict"]["category"], "pass", "{genuine}");
    let caught = modern(
        "try{Function(')');}catch(e){if(!(e instanceof SyntaxError))throw e;}",
        None,
    );
    assert_eq!(caught["verdict"]["category"], "pass", "{caught}");
    let source = "Function('return \"'+String.fromCharCode(55296)+'\";');";
    for negative in [None, Some(json!({"phase":"runtime","type":"SyntaxError"}))] {
        let report = modern(source, negative);
        assert_eq!(report["verdict"]["category"], "unsupported", "{report}");
        assert_eq!(report["dynamicCompilation"], true);
    }
    // Unicode-mode literals are implemented, so dynamic code may use them.
    let unicode = modern(
        "if(!Function('return /^.$/u;')().test('\\uD83D\\uDE00'))throw new Error('unicode');",
        None,
    );
    assert_eq!(unicode["verdict"]["category"], "pass", "{unicode}");
}

#[test]
fn legacy_runner_uses_the_same_bounded_dynamic_compiler() {
    let input = json!({"url":"test262:function-legacy.js","source":"if(Function('a','return a+1;')(41)!==42)throw new Error('result');","strict":false,"harnessSource":""});
    let mut runner =
        rustscript_js::test262::Test262Runner::start(input.to_string().as_bytes()).unwrap();
    for _ in 0..10000 {
        if let Some(report) = runner.step() {
            assert_eq!(report["status"], "ok", "{report}");
            return;
        }
    }
    panic!("legacy Function regression did not finish")
}

#[test]
fn conversion_and_compilation_resource_limits_are_uncatchable() {
    for (source, limits) in [
        (
            "var caught=false,finalized=false;try{Function({toString:function(){while(true){}}});}catch(e){caught=true;}finally{finalized=true;}",
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
        ),
        (
            "var caught=false,finalized=false;try{Function({toString:function(){return 'x'.repeat(1000000);}});}catch(e){caught=true;}finally{finalized=true;}",
            JsLimits {
                heap_bytes: 512 * 1024,
                ..JsLimits::default()
            },
        ),
        (
            "var caught=false,finalized=false;try{Function(' '.repeat(1048577));}catch(e){caught=true;}finally{finalized=true;}",
            JsLimits::default(),
        ),
    ] {
        let mut vm = runtime(source, limits);
        let error = finish(&mut vm, &mut Host::default()).unwrap_err();
        assert!(matches!(error, JsError::Resource(_)), "{error:?}");
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}
