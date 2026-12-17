use rustscript_js::{SourceTrust, compile, compile_eval_context_measured, compile_eval_measured};
use rustscript_vm::js::{
    JsEvalContext, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
};

/// Compiles direct eval with the caller's lexical context, as real hosts do.
struct Host;
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error("unexpected host call"))
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        strict: bool,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16_lossy(source);
        compile_eval_measured(url, &source, SourceTrust::TrustedFixture, strict)
            .0
            .map_err(|error| JsException::syntax_error(error.to_string()))
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16_lossy(source);
        compile_eval_context_measured(url, &source, SourceTrust::TrustedFixture, context)
            .0
            .map_err(|error| JsException::syntax_error(error.to_string()))
    }
}

fn check(source: &str) {
    let program = compile(
        "fixture:declarations.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    loop {
        match vm.run(&mut Host) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}\n{source}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
}

#[test]
fn global_function_declarations_redefine_configurable_properties_only() {
    check(
        r#"
        Object.defineProperty(this, "f", { enumerable: false, writable: false, configurable: true });
        var initial = null, rejected = null, before = false;
        eval("initial = f; function f() { return 345; }");
        var replaced = Object.getOwnPropertyDescriptor(this, "f");
        try { eval("function early() {} function NaN() {} function late() {}"); }
        catch (error) { rejected = error; }
        try { (0, eval)("function alsoEarly() {} function Infinity() {}"); }
        catch (error) { before = error instanceof TypeError; }
        function script() {}
        var own = Object.getOwnPropertyDescriptor(this, "script");
        var result = initial() === 345 && replaced.writable && replaced.enumerable
            && replaced.configurable && rejected instanceof TypeError && before
            && !("early" in this) && !("late" in this) && !("alsoEarly" in this)
            && own.writable && own.enumerable && !own.configurable;
    "#,
    );
}

#[test]
fn a_non_extensible_global_object_rejects_new_var_names_with_a_type_error() {
    check(
        r#"
        var direct = null, indirect = null;
        Object.preventExtensions(this);
        try { eval("var unlikelyVariableName"); } catch (error) { direct = error; }
        try { (0, eval)("var anotherUnlikelyName"); } catch (error) { indirect = error; }
        eval("var direct");
        var result = direct instanceof TypeError && indirect instanceof TypeError;
    "#,
    );
}

#[test]
fn eval_declarations_may_reuse_a_simple_catch_parameter_name() {
    check(
        r#"
        var seen = [], lexical = false, pattern = false;
        try { throw 1; } catch (err) {
            eval("function err() { return 7; }");
            seen.push(err);
            eval("var err = 5; for (var err of []) {}");
            seen.push(err);
            { let inner; try { eval("var inner"); } catch (error) { lexical = error instanceof SyntaxError; } }
        }
        try { throw [1]; } catch ([item]) {
            try { eval("var item"); } catch (error) { pattern = error instanceof SyntaxError; }
        }
        var result = seen.join() === "1,5" && typeof err === "function" && err() === 7
            && lexical && pattern;
    "#,
    );
}

#[test]
fn for_in_skips_keys_deleted_before_they_are_visited() {
    check(
        r#"
        var object = { a: 1, b: 2, c: 3 }, parent = { x: 1, y: 2 }, child = Object.create(parent);
        var seen = [];
        for (var key in object) { delete object.b; seen.push(key); }
        for (key in child) { delete parent.y; seen.push(key); }
        for (key in "ab") seen.push(key);
        for (key in new Proxy({ q: 1 }, {})) seen.push(key);
        var result = seen.join() === "a,c,x,0,1,q";
    "#,
    );
}

#[test]
fn sloppy_super_assignment_ignores_rejection_and_strict_code_throws() {
    check(
        r#"
        var sloppy = { method() { super.x = 8; Object.freeze(sloppy); super.y = 9; } };
        sloppy.method();
        var strict = { method() { "use strict"; Object.freeze(strict);
            try { super.z = 1; return false; } catch (error) { return error instanceof TypeError; } } };
        class Frozen { method() { Object.freeze(this);
            try { super.z = 1; return false; } catch (error) { return error instanceof TypeError; } } }
        var result = Object.hasOwn(sloppy, "x") && !Object.hasOwn(sloppy, "y")
            && strict.method() && new Frozen().method();
    "#,
    );
}

#[test]
fn intrinsic_shapes_match_the_specification() {
    check(
        r#"
        var errors = [EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError, AggregateError];
        var inherit = errors.every(function (constructor) {
            return Object.getPrototypeOf(constructor) === Error;
        }) && Object.getPrototypeOf(Error) === Function.prototype;
        var throws = 0, valueOf = Object.prototype.valueOf, isPrototypeOf = Object.prototype.isPrototypeOf;
        [function () { valueOf.call(null); }, function () { valueOf.call(undefined); },
         function () { valueOf(); }, function () { isPrototypeOf.call(null, {}); },
         function () { isPrototypeOf.call(undefined, {}); }].forEach(function (attempt) {
            try { attempt(); } catch (error) { if (error instanceof TypeError) throws++; }
        });
        class Static { static method() {} static name() {} }
        function plain(a, b) {}
        var keys = function (value) { return Object.getOwnPropertyNames(value).join(); };
        var skipped = (function () { { function arguments() {} } return typeof arguments; })();
        var result = inherit && throws === 5 && isPrototypeOf.call(null, 1) === false
            && keys(Static) === "length,name,prototype,method"
            && keys(plain).indexOf("length,name,prototype") === 0
            && keys(() => 1) === "length,name" && skipped === "object";
    "#,
    );
}
