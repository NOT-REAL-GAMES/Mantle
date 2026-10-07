use rustscript_js::{
    CompileLimits, DiagnosticKind, SourceTrust, compile, compile_eval_measured,
    compile_eval_profiled,
};
use rustscript_vm::js::{
    JsError, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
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
            .map_err(|_| JsException::syntax_error("invalid UTF-16 source"))?;
        let (result, active) = compile_eval_measured(
            url,
            &source,
            SourceTrust::UntrustedDocument,
            inherited_strict,
        );
        self.compiler_time += active;
        result.map_err(|error| match error.kind {
            DiagnosticKind::Syntax => JsException::syntax_error(error.to_string()),
            _ => JsException::resource(error.to_string()),
        })
    }
}

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:eval-strict.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(limits);
    runtime.install(program).unwrap();
    runtime
}
fn result(source: &str) -> JsValue {
    let mut runtime = runtime(source, JsLimits::default());
    let mut host = Host::default();
    loop {
        match runtime.run(&mut host) {
            Ok(JsRunResult::Idle) => return runtime.get_global("result"),
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", runtime.describe_error(&error)),
        }
    }
}

#[test]
fn classic_scripts_reject_commonjs_only_grammar() {
    for source in ["return 1;", "new.target;"] {
        let error =
            compile("fixture:script.js", source, SourceTrust::UntrustedDocument).unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Syntax, "{source}: {error}");
    }
}

#[test]
fn direct_strict_eval_reads_outer_bindings_but_keeps_its_declarations_local() {
    assert_eq!(
        result(
            r#"
            var result = (function (argument) {
                'use strict';
                var outer = 3;
                var saved = eval('var privateValue = outer + arguments[0]; function saved(){return privateValue;} saved;');
                eval('var outer = 90;');
                return saved() === 7 && outer === 3 &&
                    typeof privateValue === 'undefined' && eval('this') === null;
            }).call(null, 4);
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn explicit_strict_eval_and_indirect_eval_use_their_own_scope_rules() {
    assert_eq!(
        result(
            r#"
            var world = 10;
            var indirect = eval;
            var result = (function () {
                var world = 20;
                var a = eval('"use strict"; var world = 30; world;');
                var b = indirect('"use strict"; var hidden = 40; world;');
                var c = eval('var shared = 50; shared;');
                let shadow = 1;
                var d = eval('"use strict"; var shadow = 2; shadow;');
                return a === 30 && b === 10 && c === 50 && shared === 50 &&
                    d === 2 && shadow === 1 && world === 20 && typeof hidden === 'undefined';
            })();
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn inherited_strictness_is_checked_before_lowering_and_reaches_nested_functions() {
    assert_eq!(
        result(
            r#"
            var result = (function () {
                'use strict';
                var sources = ['with ({}) {}', 'var eval;', 'function duplicate(a,a){}',
                    '010;', 'delete missing;'];
                var rejected = 0;
                for (var i = 0; i < sources.length; i++) {
                    try { eval(sources[i]); }
                    catch (error) { if (error instanceof SyntaxError) rejected++; }
                }
                var nested = eval('(function () { return this; })');
                var identity = {};
                return rejected === sources.length && nested() === undefined &&
                    eval(identity) === identity && eval() === undefined;
            })();
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn function_constructor_and_indirect_eval_do_not_inherit_strict_callers() {
    assert_eq!(
        result(
            r#"
            var global = this;
            var result = (function () {
                'use strict';
                var alias = eval;
                var generated = Function('a', 'a', 'return this;');
                return generated() === global && alias('(function(){return this;})')() === global;
            })();
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn eval_directives_contribute_completion_but_synthetic_strictness_does_not() {
    assert_eq!(
        result(
            r#"
            var result = eval('"literal"; var x;') === 'literal' &&
                eval('"use strict";') === 'use strict' &&
                (function(){'use strict'; return eval('') === undefined &&
                    eval('var privateValue;') === undefined && eval('"last";') === 'last';})();
            "#,
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn strict_eval_preserves_source_spans_and_frontend_limits() {
    let source = "var first = 1;\nwith ({}) {}";
    let (result, _) = compile_eval_measured(
        "fixture:original-eval.js",
        source,
        SourceTrust::UntrustedDocument,
        true,
    );
    let error = result.unwrap_err();
    assert_eq!(error.kind, DiagnosticKind::Syntax);
    assert_eq!(error.source_url, "fixture:original-eval.js");
    assert!(source[error.start as usize..].starts_with("with"));
    assert!(error.end as usize <= source.len());

    let (result, profile) = compile_eval_profiled(
        "fixture:bounded-eval.js",
        "1 + 2",
        SourceTrust::UntrustedDocument,
        true,
        CompileLimits {
            ast_nodes: 1,
            ..CompileLimits::default()
        },
    );
    assert_eq!(result.unwrap_err().kind, DiagnosticKind::Resource);
    assert!(!profile.completed);
    assert_eq!(profile.source_bytes, 5);
}

#[test]
fn strict_eval_fuel_termination_remains_uncatchable() {
    let mut runtime = runtime(
        "'use strict'; var caught = false; try { eval('while (true) {}'); } catch (e) { caught = true; }",
        JsLimits {
            fuel: 200,
            ..JsLimits::default()
        },
    );
    let mut host = Host::default();
    loop {
        match runtime.run(&mut host) {
            Err(JsError::Resource(_)) => break,
            Err(error) => panic!("unexpected error: {}", runtime.describe_error(&error)),
            Ok(JsRunResult::Idle) => panic!("expected resource termination"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
    assert_eq!(runtime.get_global("caught"), JsValue::Boolean(false));
}
