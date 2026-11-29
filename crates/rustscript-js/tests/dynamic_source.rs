//! `eval` source with unpaired surrogates: legal inside strings, templates,
//! regular expressions and comments, a SyntaxError anywhere else.
use rustscript_js::{DiagnosticKind, SourceTrust, compile, with_dynamic_source};
use rustscript_vm::js::{
    JsEvalContext, JsException, JsHost, JsLimits, JsProgram, JsRunResult, JsRuntime, JsValue,
};

#[derive(Default)]
struct Host;
impl JsHost for Host {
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
        self.compile_eval_context(
            source,
            url,
            &JsEvalContext {
                strict: inherited_strict,
                ..JsEvalContext::default()
            },
        )
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        let (result, profile) = with_dynamic_source(source, |source| {
            rustscript_js::compile_eval_context_profiled(
                url,
                source,
                SourceTrust::UntrustedDocument,
                context,
                rustscript_js::CompileLimits::default(),
            )
        })
        .ok_or_else(|| JsException::unsupported("ambiguous surrogate stand-in"))?;
        let phase = profile.phases.last().map(|entry| entry.phase);
        result.map_err(|error| match error.kind {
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
            DiagnosticKind::Resource | DiagnosticKind::Internal => {
                JsException::resource(error.to_string())
            }
            _ => JsException::unsupported(error.to_string()),
        })
    }
}

fn check(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:dynamic-source.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.install(program).unwrap();
    let mut host = Host;
    loop {
        match runtime.run(&mut host) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", runtime.describe_error(&error)),
        }
    }
    assert_eq!(
        runtime.get_global("result"),
        JsValue::Boolean(true),
        "{source}"
    );
    runtime
}

#[test]
fn unpaired_surrogates_in_literals_keep_their_code_units() {
    let vm = check(
        r#"
var lead='\uD801',trail='\uDCA4';
function units(value){var out=[];for(var i=0;i<value.length;i++)out.push(value.charCodeAt(i).toString(16));return out.join();}
var text=eval('"a'+lead+'b'+trail+'"');
var cooked=eval('`'+trail+'${1}'+lead+'`');
var raw=eval('String.raw`'+lead+'\\n`');
var key=eval('({"'+lead+'":7})');
var joined=eval('"'+lead+'\\uDC00"');
var pattern=eval('/^'+lead+'+$/');
var comment=eval('1 // '+lead+'\n+ /* '+trail+' */ 1');
var source=eval('(function(){return "'+trail+'";})');
var result=units(text)==='61,d801,62,dca4' && units(cooked)==='dca4,31,d801'
  && units(raw)==='d801,5c,6e' && key[lead]===7 && Object.keys(key)[0]===lead
  && joined.length===2 && joined.codePointAt(0)===0x10400
  && pattern.test(lead+lead) && !pattern.test(trail) && pattern.source==='^'+lead+'+$'
  && comment===2 && source()===trail
  && String(source)==='function(){return "'+trail+'";}'
  && eval('"😀"').length===2;
"#,
    );
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn unpaired_surrogates_outside_literals_are_syntax_errors() {
    let vm = check(
        r#"
var lead='\uD801',trail='\uDCA4',caught=[];
['var a'+lead+'=1','a'+trail,lead,'1 '+trail+' 2','/(?<a'+lead+'>.)/','/(?<a'+trail+'>.)/u','({a'+lead+':1})'].forEach(function(source){
  try{eval(source);caught.push('none');}catch(error){caught.push(error.constructor===SyntaxError);}
});
// A message that quotes the character shows the escape of its code unit.
var message='';
try{eval('var a'+lead);}catch(error){message=String(error.message);}
var plain=true;
for(var i=0;i<message.length;i++)plain=plain&&message.charCodeAt(i)<0xD800;
var result=caught.join()==='true,true,true,true,true,true,true'
  && plain && message.indexOf('\\uD801')>=0;
"#,
    );
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn a_stand_in_beside_an_unpaired_surrogate_stays_unsupported() {
    // The private-use code point that carries a surrogate, or an escape for
    // it, cannot be told from the surrogate afterwards. Alone it is ordinary.
    let vm = check(
        r#"
var standIn=String.fromCodePoint(0xFD801),rejected=0;
['"\uD801'+standIn+'"','"\uD801\\u{FD801}"'].forEach(function(source){
  try{eval(source);}catch(error){if(error.name==='UnsupportedError')rejected++;}
});
var result=rejected===2 && eval('"'+standIn+'"')===standIn && eval('"\\u{FD801}"')===standIn;
"#,
    );
    assert_eq!(vm.unsupported_operations(), 2);
}
