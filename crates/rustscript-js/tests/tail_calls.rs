//! Proper tail calls: in strict code a call whose value the function returns
//! replaces the running frame, so recursion through it is not bounded by the
//! frame limit. Every other call keeps its frame.
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn run(source: &str) -> (JsRuntime, Result<(), JsError>) {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(
        compile(
            "fixture:tail-calls.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    let result = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break Ok(()),
            Ok(JsRunResult::Yielded) => {}
            Err(error) => break Err(error),
        }
    };
    (vm, result)
}
fn check(source: &str) {
    let (vm, result) = run(source);
    if let Err(error) = result {
        panic!("{}\n{source}", vm.describe_error(&error));
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
}
/// The depth every case recurses to, far beyond the limit of 128 frames.
const DEPTH: &str = "1000";

#[test]
fn a_returned_call_in_strict_code_does_not_deepen_the_stack() {
    // Each body is the tail of `function f(n) { if (n === 0) return 'done'; BODY }`.
    for body in [
        "return f(n - 1);",
        "return (f(n - 1));",
        "return self.f(n - 1);",
        "return self['f'](n - 1);",
        "return n % 2 ? f(n - 1) : f(n - 1);",
        "return n && f(n - 1);",
        "return (n === 0) || f(n - 1);",
        "return null ?? f(n - 1);",
        "return undefined ?? (0, f(n - 1));",
        "return n, f(n - 1);",
        "return n > 0 ? (n && (null ?? f(n - 1))) : 'never';",
        "return f(...[n - 1]);",
        "return tag`${n - 1}`;",
        "return self.tag`${n - 1}`;",
        "return (() => f(n - 1))();",
        "return (() => n ? f(n - 1) : 'never')();",
        "{ return f(n - 1); }",
        "if (n) return f(n - 1); else return 'never';",
        "if (!n) return 'never'; else { return f(n - 1); }",
        "for (;;) { return f(n - 1); }",
        "for (let x = 0; ;) { return f(n - 1); }",
        "for (var k in { a: 1 }) { return f(n - 1); }",
        "while (true) { return f(n - 1); }",
        "do { return f(n - 1); } while (false);",
        "out: { return f(n - 1); }",
        "switch (n) { case 0: return 'never'; default: return f(n - 1); }",
        "try { throw null; } catch (error) { return f(n - 1); }",
        "try { } finally { return f(n - 1); }",
        "try { throw 1; } catch (error) { } finally { return f(n - 1); }",
        "try { try { } finally { throw 1; } } catch (error) { return f(n - 1); }",
        "return g(n - 1);",
    ] {
        check(&format!(
            r#"
'use strict';
var self=this===undefined?globalThis:this;
function tag(strings,n){{return f(n);}}
function g(n){{return f(n);}}
function f(n){{ if(n===0)return 'done'; {body} }}
self.f=f;self.tag=tag;
var result=f({DEPTH})==='done';
"#
        ));
    }
}

#[test]
fn a_name_that_only_spells_eval_is_an_ordinary_tail_call() {
    check(&format!(
        r#"
var calls=0;
var result=(function(){{
  var eval=f;
  function f(n){{'use strict'; if(n===0){{calls++;return 'done';}} return eval(n-1);}}
  return f({DEPTH});
}})()==='done' && calls===1;
"#
    ));
}

#[test]
fn a_call_that_is_not_in_tail_position_keeps_its_frame() {
    for (prologue, body) in [
        // Sloppy code has no proper tail calls.
        ("", "return f(n - 1);"),
        ("'use strict';", "return 1 + f(n - 1);"),
        ("'use strict';", "var value = f(n - 1); return value;"),
        ("'use strict';", "return f(n - 1), 1;"),
        ("'use strict';", "return f(n - 1) || 0;"),
        ("'use strict';", "return f(n - 1) ? 1 : 2;"),
        // A catch or a pending finally still has to see the completion.
        (
            "'use strict';",
            "try { return f(n - 1); } catch (error) { throw error; }",
        ),
        ("'use strict';", "try { return f(n - 1); } finally { }"),
        (
            "'use strict';",
            "try { throw 1; } catch (error) { return f(n - 1); } finally { }",
        ),
        // The iterator is closed after the call returns.
        ("'use strict';", "for (var x of [1]) { return f(n - 1); }"),
        ("'use strict';", "return new f(n - 1);"),
    ] {
        let source = format!(
            "{prologue}\nfunction f(n){{ if(n===0)return 0; {body} }}\nvar result=f({DEPTH})===0;"
        );
        let (_, result) = run(&source);
        assert!(
            matches!(&result, Err(JsError::Resource(message)) if message.contains("call frame limit")),
            "{source}\n{result:?}"
        );
    }
}

#[test]
fn a_frame_whose_return_does_more_than_pass_a_value_finishes_normally() {
    check(
        r#"
'use strict';
var log=[];
function id(value){log.push('id');return value;}
function fail(){throw new RangeError('fail');}
function Plain(){this.own=1;return id(5);}
function Returns(){return id({other:2});}
class Base{constructor(){return id(this);}}
class Derived extends Base{constructor(){return id(super());}}
class Wrong extends Base{constructor(){super();return id(1);}}
var wrong;try{new Wrong();}catch(error){wrong=error instanceof TypeError;}
var accessors={get value(){return id('text');},set value(v){return id(v*2);}};
function* generator(){return id(3);}
var step=generator().next();
function caught(){try{return fail();}catch(error){return 'caught';}}
function ordered(){try{return id(1);}finally{log.push('finally');}}
function overrides(){try{throw 1;}finally{return id(2);}}
function rethrown(){try{try{}finally{return fail();}}catch(error){return 'outer';}}
function outer(){try{return 1+inner();}catch(error){return error.message;}}
function inner(){return fail();}
log=[];
var sequence=ordered()===1 && log.join()==='id,finally';
var receiver={v:6,read(){return this.v;},viaMethod(){return this.read();},viaArrow(){return (()=>this.v)();}};
function kept(a){let doubled=a*2;var all=arguments;return (function(){return doubled+all[0]+all.length;})();}
var result=typeof new Plain()==='object' && new Plain().own===1 && new Returns().other===2
  && new Base() instanceof Base && new Derived() instanceof Derived && wrong
  && accessors.value==='text' && typeof accessors.value==='string' && (accessors.value=4)===4
  && step.value===3 && step.done===true
  && caught()==='caught' && sequence && overrides()===2 && rethrown()==='outer' && outer()==='fail'
  && [1,2,3].map(function(x){return id(x*2);}).join()==='2,4,6'
  && [3,1,2].sort(function(a,b){return id(a-b);}).join()==='1,2,3'
  && +{valueOf:function(){return id(42);}}===42
  && (1 instanceof {[Symbol.hasInstance]:function(v){return id(v);}})===true
  && [...{[Symbol.iterator](){var n=0;return {next(){return id({done:n++>=2,value:n});}};}}].join()==='1,2'
  && new Proxy(function(){},{apply:function(t,self,args){return id(args[0]);}})(11)===11
  && id.bind(null,3)()===3 && (function(){return Math.max(1,2);})()===2
  && (function(){return id.call(null,4);})()===4
  && receiver.viaMethod()===6 && receiver.viaArrow()===6 && kept(5,0,0)===18;
"#,
    );
}

#[test]
fn promise_reactions_and_async_functions_keep_their_results() {
    check(
        r#"
'use strict';
function id(value){return value;}
async function direct(){return id(5);}
var seen=[],result=false;
Promise.resolve(1).then(function(v){return id(v+1);}).then(function(v){seen.push(v);throw new Error('r');})
  .catch(function(error){return id(error.message);}).then(function(v){seen.push(v);return direct();})
  .then(function(v){seen.push(v);result=seen.join()==='2,r,5';});
"#,
    );
}

#[test]
fn tail_calls_between_two_functions_run_long_past_the_frame_limit() {
    check(
        r#"
'use strict';
function even(n){return n===0?true:odd(n-1);}
function odd(n){return n===0?false:even(n-1);}
function sum(n,total){return n===0?total:sum(n-1,total+n);}
var result=even(20000)===true && odd(7)===true && sum(20000,0)===200010000;
"#,
    );
}
