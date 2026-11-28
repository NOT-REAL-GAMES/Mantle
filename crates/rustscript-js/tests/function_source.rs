use rustscript_js::{SourceTrust, compile, compile_eval_context_measured};
use rustscript_vm::js::{
    JsEvalContext, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
    verify_js,
};

/// Compiles direct eval with the caller's lexical context, as real hosts do.
struct Host;
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error("unexpected host call"))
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
        "fixture:function-source.js",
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
fn functions_and_arrows_report_their_exact_source_text() {
    check(
        r#"
        function /* a */ declared ( x , y ) { return x + y; /* tail */ }
        var expression = function named() {}, anonymous = function(){ return 1 };
        var generator = function * gen() { yield 1 }, later = async function () {};
        var arrow = (a) => a + 1, block = async a => { return a }, snowman = () => "☃😀";
        var result = String(declared) === "function /* a */ declared ( x , y ) { return x + y; /* tail */ }"
            && String(expression) === "function named() {}"
            && 1 + anonymous === "1function(){ return 1 }"
            && generator.toString() === "function * gen() { yield 1 }"
            && later.toString() === "async function () {}"
            && arrow.toString() === "(a) => a + 1"
            && block.toString() === "async a => { return a }"
            && snowman.toString() === "() => \"☃😀\"";
    "#,
    );
}

#[test]
fn methods_report_their_definition_and_classes_report_the_whole_class() {
    check(
        r##"
        var key = "computed";
        var object = { method ( x ) { return x }, get value() { return 1 }, set value(v) {},
            async * [ key ] () {}, plain: function () {} };
        class Base { constructor(x) { this.x = x } method() {} static  /* s */ fixed() {}
            get value() { return 1 } static async *[Symbol.iterator]() {} #hidden() {}
            static reveal(o) { return o.#hidden } }
        class Derived extends Base {}
        var Anonymous = class { };
        var accessor = Object.getOwnPropertyDescriptor(object, "value");
        var result = object.method.toString() === "method ( x ) { return x }"
            && accessor.get.toString() === "get value() { return 1 }"
            && accessor.set.toString() === "set value(v) {}"
            && object.computed.toString() === "async * [ key ] () {}"
            && object.plain.toString() === "function () {}"
            && Base.toString().indexOf("class Base { constructor(x)") === 0
            && Base.toString().slice(-32) === "reveal(o) { return o.#hidden } }"
            && Base.prototype.method.toString() === "method() {}"
            && Base.fixed.toString() === "fixed() {}"
            && Object.getOwnPropertyDescriptor(Base.prototype, "value").get.toString()
                === "get value() { return 1 }"
            && Base[Symbol.iterator].toString() === "async *[Symbol.iterator]() {}"
            && Base.reveal(new Base(1)).toString() === "#hidden() {}"
            && Derived.toString() === "class Derived extends Base {}"
            && Anonymous.toString() === "class { }";
    "##,
    );
}

#[test]
fn eval_code_keeps_its_own_text_and_built_ins_use_the_native_form() {
    check(
        r#"
        var inner = eval("(function inner ( ) { return 1 })");
        var bound = inner.bind(null), native = "function () { [native code] }";
        var threw = false;
        try { Function.prototype.toString.call({}); } catch (error) { threw = error instanceof TypeError; }
        var result = inner.toString() === "function inner ( ) { return 1 }"
            && bound.toString() === native
            && Math.max.toString() === native
            && Function.prototype.toString.call(class {}) === "class {}"
            && threw;
    "#,
    );
}

#[test]
fn source_ranges_are_verified_against_the_retained_text() {
    let mut program = compile(
        "fixture:function-source.js",
        "var é = function () {};",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    verify_js(&program).unwrap();
    let source = program.source.as_mut().unwrap();
    let last = source.spans.len() - 1;
    // Inside the two-byte letter.
    source.spans[last] = Some((5, 7));
    assert!(verify_js(&program).is_err());
    let source = program.source.as_mut().unwrap();
    source.spans[last] = Some((0, 4096));
    assert!(verify_js(&program).is_err());
    program.source.as_mut().unwrap().spans.pop();
    assert!(verify_js(&program).is_err());
    program.source = None;
    verify_js(&program).unwrap();
}
