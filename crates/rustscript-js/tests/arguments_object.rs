//! A call builds an arguments object only when the function's source text
//! could name it: the word `arguments`, the word `eval`, or a Unicode escape.
//! Leaving it out is not observable.
use rustscript_js::{CompileLimits, DiagnosticKind, SourceTrust, compile};
use rustscript_vm::js::{
    JsDynamicFunction, JsEvalContext, JsException, JsHost, JsLimits, JsProgram, JsRunResult,
    JsRuntime, JsValue,
};

/// Compiles `eval` and `Function` source the way an embedding does.
struct Host;
fn exception(error: rustscript_js::Diagnostic) -> JsException {
    match error.kind {
        DiagnosticKind::Syntax => JsException::syntax_error(error.to_string()),
        DiagnosticKind::Unsupported => JsException::unsupported(error.to_string()),
        _ => JsException::resource(error.to_string()),
    }
}
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Err(JsException::type_error("unexpected host call"))
    }
    fn compile(&mut self, source: &[u16], url: &str) -> Result<JsProgram, JsException> {
        self.compile_eval_context(source, url, &JsEvalContext::default())
    }
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        strict: bool,
    ) -> Result<JsProgram, JsException> {
        let context = JsEvalContext {
            strict,
            ..JsEvalContext::default()
        };
        self.compile_eval_context(source, url, &context)
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        let source = String::from_utf16(source).unwrap();
        rustscript_js::compile_eval_context_profiled(
            url,
            &source,
            SourceTrust::UntrustedDocument,
            context,
            CompileLimits::default(),
        )
        .0
        .map_err(exception)
    }
    fn compile_function(
        &mut self,
        parameters: &[std::sync::Arc<[u16]>],
        body: &[u16],
        url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        rustscript_js::compile_function_profiled(
            url,
            parameters,
            body,
            SourceTrust::UntrustedDocument,
            CompileLimits::default(),
        )
        .0
        .map_err(exception)
    }
}

fn run(source: &str) -> JsRuntime {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(
        compile(
            "fixture:arguments-object.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    loop {
        match vm.run(&mut Host) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}\n{source}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    vm
}

#[test]
fn code_that_can_name_the_arguments_object_still_finds_it() {
    for case in [
        "function f(x){ return arguments.length===2 && arguments[1]===7; } var result=f(1,7);",
        "function f(x){ arguments[0]=5; return x===5; } var result=f(1);",
        "function f(x){ x=6; return arguments[0]===6; } var result=f(1);",
        "function f(x){ 'use strict'; x=6; return arguments[0]===1; } var result=f(1);",
        "function f(){ return (() => arguments[0])(); } var result=f(9)===9;",
        "function f(){ return (() => () => arguments.length)()(); } var result=f(1,2,3)===3;",
        "function f(x){ return eval('arguments[0]'); } var result=f(4)===4;",
        "function f(){ return (() => eval('arguments.length'))(); } var result=f(1,2)===2;",
        "function f(){ return argument\\u0073.length; } var result=f(1,2,3)===3;",
        "function f(){ return \\u{61}rguments.length; } var result=f(1,2)===2;",
        "function f(){ return typeof arguments; } var result=f()==='object';",
        "function f(){ var arguments; return typeof arguments; } var result=f()==='object';",
        "function f(){ arguments=3; return arguments; } var result=f()===3;",
        "function f(a=arguments.length){ return a; } var result=f(undefined,1)===2;",
        "function f(){ return arguments.callee===f; } var result=f();",
        "function f(){ 'use strict'; try{ arguments.callee; }catch(e){ return e instanceof TypeError; } } var result=f();",
        "function f(...rest){ return rest.length+arguments.length; } var result=f(1,2)===4;",
        "function f(){ return [...arguments].join(); } var result=f(1,2)==='1,2';",
        "function f(){ return Array.prototype.slice.call(arguments,1).join(); } var result=f(1,2,3)==='2,3';",
        "function f(){ return arguments.length; } var result=f.apply(null,[1,2,3])===3 && f.bind(null,1)(2)===2;",
        "function* f(){ yield arguments.length; } var result=f(1,2).next().value===2;",
        "var result=({ m(){ return arguments.length; } }).m(1)===1;",
        "class C{ constructor(){ this.n=arguments.length; } } var result=new C(1,2).n===2;",
        "var result=function(){ return arguments.length; }(1,2,3)===3;",
    ] {
        run(case);
    }
}

#[test]
fn a_function_that_cannot_name_it_behaves_the_same_without_one() {
    run(r#"
var indirect=eval, name='argu'+'ments';
function outer(){ return inner(1,2,3); function inner(){ return arguments.length; } }
function globalScope(){ return indirect('typeof '+name); }
function ownObject(){ return new Function('return '+name+'.length')(1,2); }
function plain(a,b){ return a+b; }
function repeated(a,a){ return a; }
function shadowed(a){ var a; return a; }
function assigned(a){ a=a+1; return a; }
function missing(a,b){ return b; }
function closure(a){ return function(){ return a; }; }
function* generator(a){ yield a; }
class Base{ field=1; constructor(a){ this.a=a; } get twice(){ return this.a*2; } static make(a){ return new this(a); } }
class Derived extends Base{}
var accessors={ get value(){ return 7; }, set value(v){ this.seen=v; } };
accessors.value=3;
var result=outer()===3 && globalScope(1)==='undefined' && ownObject()===2
  && plain(1,2)===3 && plain.call(null,3,4)===7 && plain.apply(null,[5,6])===11 && plain.bind(null,1)(2)===3
  && repeated(1,2)===2 && shadowed(4)===4 && assigned(1)===2 && missing(1)===undefined
  && closure(8)()===8 && generator(5).next().value===5
  && new Base(3).a===3 && new Base(3).field===1 && new Base(3).twice===6 && Base.make(4).a===4
  && new Derived(6).a===6 && accessors.value===7 && accessors.seen===3
  && [3,1,2].sort(function(a,b){ return a-b; }).join()==='1,2,3'
  && [1,2,3].map(function(x){ return x*2; }).join()==='2,4,6';
"#);
}

#[test]
fn only_a_function_that_can_name_it_pays_for_one() {
    // The two programs differ in one comment, which makes the text of `f`
    // hold the word.
    let calls = "var result=true; for(var i=0;i<200;i++) f(i,i);";
    let without = run(&format!("function f(a,b){{ return a; }} {calls}"));
    let with = run(&format!(
        "function f(a,b){{ /* arguments */ return a; }} {calls}"
    ));
    assert!(
        without.stats().charged_units + 200 < with.stats().charged_units,
        "{} {}",
        without.stats().charged_units,
        with.stats().charged_units
    );
    // A longer word, or the word outside the function, does not count.
    let longer = run(&format!(
        "/* arguments, eval */ function f(a,b){{ var evaluated, myarguments, arguments_; return a; }} {calls}"
    ));
    let plain = run(&format!(
        "/* neither word  */ function f(a,b){{ var evaluatee, thearguments, argumentss; return a; }} {calls}"
    ));
    assert_eq!(longer.stats().charged_units, plain.stats().charged_units);
    assert!(longer.stats().charged_units < with.stats().charged_units);
}
