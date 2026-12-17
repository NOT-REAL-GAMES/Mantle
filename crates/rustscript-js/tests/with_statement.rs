use rustscript_js::{DiagnosticKind, SourceTrust, compile, compile_eval_context_measured};
use rustscript_vm::js::{
    JsError, JsEvalContext, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime,
    JsValue,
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

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut Host)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) {
    let program = compile("fixture:with.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
}

#[test]
fn binding_object_shadows_outer_names_for_reads_writes_and_calls() {
    check(
        r#"
var o={x:1,f:function(){return this===o;}};
var x=10,y=5,seen=[];
with(o){ seen.push(x,y,f()); x=2; y=6; var z=x+y; x+=1; x++; }
var result=seen.join()==='1,5,true' && o.x===4 && x===10 && y===6 && z===8 && !('y' in o) &&
 !('z' in o);
function outer(){ return this; }
with({}){ result=result && outer()===this; }
with('text'){ result=result && length===4 && typeof charAt==='function'; }
"#,
    );
}

#[test]
fn resolution_runs_has_then_unscopables_then_has_and_get() {
    check(
        r#"
var log=[];
var p=new Proxy({a:1},{
  has:function(t,k){log.push('has:'+String(k));return k in t;},
  get:function(t,k){log.push('get:'+String(k));return t[k];},
  set:function(t,k,v){log.push('set:'+String(k));t[k]=v;return true;}
});
with(p){ a; }
var result=log.join()==='has:a,get:Symbol(Symbol.unscopables),has:a,get:a';
log=[];
with(p){ a=2; }
result=result && log.join()==='has:a,get:Symbol(Symbol.unscopables),has:a,set:a';
log=[];
var missing=3;
with(p){ missing; }
result=result && log.join()==='has:missing';
var o={x:1,y:2}; o[Symbol.unscopables]={x:true,y:0};
var x=7;
with(o){ result=result && x===7 && y===2 && typeof absent==='undefined' && delete y && !delete x; }
result=result && !('y' in o) && [].concat === Array.prototype.concat;
var keys=9;
with([]){ result=result && keys===9 && typeof join==='function'; }
"#,
    );
}

#[test]
fn references_are_resolved_before_the_right_operand_runs() {
    check(
        r#"
var o={x:1};
with(o){ var x=(delete o.x,2); }
var result=o.x===2 && x===undefined;
var scope={get v(){ delete this.v; return 2; }};
var v=0;
with(scope){ v*=3; }
result=result && scope.v===6 && v===0;
var late={};
var w=1;
with(late){ w=(late.w=5,7); }
result=result && w===7 && late.w===5;
var n=3;
var inner=(function(){ n*=(eval('var n=2;'),4); return n; })();
result=result && inner===2 && n===12;
"#,
    );
}

#[test]
fn closures_eval_and_destructuring_see_the_binding_object() {
    check(
        r#"
var o={a:1,b:2};
var a=10,b=20,f,g;
with(o){
  f=function(){ return a+b; };
  g=function(){ 'use strict'; return eval('a')+a; };
  [a,b]=[5,6];
  ({a:b}={a:9});
  for(a of [7]){}
  eval('var c=a; a=8;');
}
var result=f()===17 && g()===16 && o.a===8 && o.b===9 && a===10 && b===20 && c===7;
var strictMissing;
with(o){ strictMissing=function(){ 'use strict'; delete o.a; return a; }; }
result=result && strictMissing()===10;
var gone={t:1}, threw=false;
with(gone){ (function(){ 'use strict'; try{ t=(delete gone.t,2); }catch(e){ threw=e instanceof ReferenceError; } })(); }
result=result && threw && !('t' in gone);
"#,
    );
}

#[test]
fn control_flow_completion_values_and_conversion_errors() {
    check(
        r#"
var trace='';
outer: with({}){ trace+='a'; break outer; }
for(var i=0;i<3;i++){ with({i:9}){ if(i===9){ trace+='c'; continue; } } }
function early(){ with({v:4}){ return v; } }
function thrown(){ try{ with({v:5}){ throw v; } }catch(e){ return e + typeof v; } }
var result=trace==='accc' && i===3 && early()===4 && thrown()==='5undefined' &&
 eval('1; with({q:3}) q;')===3 && eval('2; with({}) {}')===undefined;
var errors=0;
try{ with(null){} }catch(e){ if(e instanceof TypeError) errors++; }
try{ with(undefined){} }catch(e){ if(e instanceof TypeError) errors++; }
result=result && errors===2;
function* gen(){ with({k:1}){ var got=yield k; yield got+k; } }
var it=gen(); result=result && it.next().value===1 && it.next(4).value===5;
"#,
    );
}

#[test]
fn strict_code_rejects_the_statement_as_a_syntax_error() {
    for source in [
        "'use strict'; with({}){}",
        "function f(){ 'use strict'; with({}){} }",
        "class C { m(){ with({}){} } }",
    ] {
        let error = compile("fixture:with.js", source, SourceTrust::TrustedFixture).unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Syntax, "{source}: {error:?}");
    }
}
