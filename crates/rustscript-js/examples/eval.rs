//! Differential-test driver: bounded JavaScript source in, normalized result out.
use rustscript_js::{DiagnosticKind, SourceTrust, compile, compile_eval_context_profiled};
use rustscript_vm::js::{
    JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
};
use serde_json::{Value, json};
use std::io::Read;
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
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Ordinary)
    }
    fn compile_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Generator)
    }
    fn compile_async_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::Async)
    }
    fn compile_async_generator_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        self.compile_dynamic_function(parameters, body, url, DynamicFunctionKind::AsyncGenerator)
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<JsProgram, JsException> {
        self.compile_eval_context(
            source,
            url,
            &rustscript_vm::js::JsEvalContext {
                strict: inherited_strict,
                ..Default::default()
            },
        )
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &rustscript_vm::js::JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        let (program, profile) = rustscript_js::with_dynamic_source(source, |text| {
            compile_eval_context_profiled(
                url,
                text,
                SourceTrust::TrustedFixture,
                context,
                rustscript_js::CompileLimits::default(),
            )
        })
        .ok_or_else(|| {
            JsException::unsupported("source mixes unpaired surrogates with their stand-ins")
        })?;
        self.compiler_time += profile.worker_active_time;
        let phase = profile.phases.last().map(|p| p.phase);
        program.map_err(|e| match e.kind {
            DiagnosticKind::Resource | DiagnosticKind::Internal => {
                JsException::resource(e.to_string())
            }
            DiagnosticKind::Syntax
                if matches!(
                    phase,
                    Some(
                        rustscript_js::CompilePhase::Parser | rustscript_js::CompilePhase::Semantic
                    )
                ) =>
            {
                JsException::syntax_error(e.to_string())
            }
            _ => JsException::unsupported(e.to_string()),
        })
    }
}
fn normalized(value: &JsValue) -> Value {
    match value {
        JsValue::Undefined => json!({"type":"undefined"}),
        JsValue::Null => json!({"type":"null"}),
        JsValue::Symbol(_) => json!({"type":"symbol"}),
        JsValue::Boolean(value) => json!({"type":"boolean","value":value}),
        JsValue::String(units) => json!({"type":"string","units":units.as_ref()}),
        JsValue::Number(value) => {
            let special = if value.is_nan() {
                Some("NaN")
            } else if *value == f64::INFINITY {
                Some("Infinity")
            } else if *value == f64::NEG_INFINITY {
                Some("-Infinity")
            } else {
                None
            };
            if let Some(special) = special {
                json!({"type":"number","special":special})
            } else {
                json!({"type":"number","value":value,"negativeZero":*value==0.0&&value.is_sign_negative()})
            }
        }
        _ => json!({"type":"object"}),
    }
}
fn main() {
    let mut source = String::new();
    let input = std::env::args().nth(1).unwrap_or_else(|| "--stdin".into());
    let read = if input == "--stdin" {
        std::io::stdin().take(1_048_577).read_to_string(&mut source)
    } else {
        std::fs::File::open(&input)
            .and_then(|file| file.take(1_048_577).read_to_string(&mut source))
    };
    if let Err(error) = read {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let program = match compile(
        "fixture:differential.js",
        &source,
        SourceTrust::TrustedFixture,
    ) {
        Ok(program) => program,
        Err(error) => {
            println!("{}", json!({"error":"compile","message":error.to_string()}));
            std::process::exit(1);
        }
    };
    let mut runtime = JsRuntime::new(JsLimits::default());
    let mut host = Host::default();
    let run = (|| {
        runtime.install(program)?;
        while runtime.run(&mut host)? != JsRunResult::Idle {}
        if runtime.take_unhandled_rejections(0)?.0 != 0 {
            return Err(rustscript_vm::js::JsError::Internal(
                "differential fixture left an unhandled promise rejection".into(),
            ));
        }
        Ok::<_, rustscript_vm::js::JsError>(())
    })();
    if let Err(error) = run {
        println!(
            "{}",
            json!({"error":"runtime","message":runtime.describe_error(&error)})
        );
        std::process::exit(1);
    }
    println!("{}", normalized(&runtime.get_global("result")));
}

enum DynamicFunctionKind {
    Ordinary,
    Generator,
    Async,
    AsyncGenerator,
}

impl Host {
    fn compile_dynamic_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
        kind: DynamicFunctionKind,
    ) -> Result<rustscript_vm::js::JsDynamicFunction, JsException> {
        let compiler = match kind {
            DynamicFunctionKind::Ordinary => rustscript_js::compile_function_profiled,
            DynamicFunctionKind::Generator => rustscript_js::compile_generator_function_profiled,
            DynamicFunctionKind::Async => rustscript_js::compile_async_function_profiled,
            DynamicFunctionKind::AsyncGenerator => {
                rustscript_js::compile_async_generator_function_profiled
            }
        };
        let (result, profile) = compiler(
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
}
