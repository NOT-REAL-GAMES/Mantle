use rustscript_js::{DiagnosticKind, SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:templates.js", source, SourceTrust::TrustedFixture).unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) {
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
}
fn text(source: &str, expected: &[u16]) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::utf16(expected.to_vec()));
}

#[test]
fn template_cooking_preserves_escapes_utf16_and_newline_normalization() {
    text(
        r"var result=`\uD800${'😀'}\uDFFF\uFFFD\n\t\x41\u{42}`;",
        &[0xd800, 0xd83d, 0xde00, 0xdfff, 0xfffd, 10, 9, 65, 66],
    );
    text("var result=`a\r\nb\rc\nd`;", &[97, 10, 98, 10, 99, 10, 100]);
    text("var result=`a\\\r\nb`;", &[97, 98]);
    text(
        r"var result=`\`\${literal}\\` + ``;",
        &"`${literal}\\".encode_utf16().collect::<Vec<_>>(),
    );
}

#[test]
fn each_substitution_is_stringified_before_evaluating_the_next() {
    text(
        r"var log='',next=1;var value={toString:function(){log+='convert';next=42;return 'x';},valueOf:function(){throw 'wrong hint';}};var result=`a${(log+='first',value)}b${(log+='second',next)}c`+':'+log;",
        &"axb42c:firstconvertsecond"
            .encode_utf16()
            .collect::<Vec<_>>(),
    );
}

#[test]
fn conversion_is_intrinsic_despite_mutated_or_lexically_shadowed_string() {
    text(
        r"var String=function(){throw 'global String used';};function f(String){return `${{toString:function(){return 'right';}}}:${42}:${null}:${undefined}:${true}`;}var result=f(function(){throw 'local String used';});",
        &"right:42:null:undefined:true"
            .encode_utf16()
            .collect::<Vec<_>>(),
    );
}

#[test]
fn conversion_getters_fallback_and_nested_templates_can_yield() {
    let mut vm = runtime(
        r"var log='';var value={get toString(){for(var i=0;i<3000;i++){}log+='get';return function(){log+='string';return {};};},valueOf:function(){for(var i=0;i<3000;i++){}log+='value';return 42;}};var result=`outer:${`inner:${value}`}`+':'+log;",
        JsLimits::default(),
    );
    finish(&mut vm);
    assert_eq!(
        vm.get_global("result"),
        JsValue::string("outer:inner:42:getstringvalue")
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn conversion_throw_preserves_identity_and_skips_later_expressions() {
    let mut vm = runtime(
        r"var marker={},next=false,result=false;try{`${{get toString(){throw marker;}}}${(next=true)}`;}catch(e){result=e===marker && !next;}",
        JsLimits::default(),
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    let mut vm = runtime(
        r"var next=false,result=false;try{`${{toString:function(){return {};},valueOf:function(){return {};}}}${(next=true)}`;}catch(e){result=e instanceof TypeError && !next;}",
        JsLimits::default(),
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn fatal_conversion_exhaustion_still_bypasses_catch_and_finally() {
    let mut vm = runtime(
        r"var caught=false,finalized=false;try{`${{toString:function(){while(true){}}}}`;}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(error) => panic!("unexpected {error:?}"),
            Ok(JsRunResult::Idle) => panic!("expected resource termination"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn tagged_templates_pass_one_frozen_site_object_and_keep_the_receiver() {
    let check = |source: &str| {
        let mut vm = runtime(source, JsLimits::default());
        finish(&mut vm);
        assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    };
    check(
        "function tag(s,a,b){return s.length===3&&s[0]==='x'&&s[1]==='y'&&s[2]===''&&a===1&&b===2\
         &&s.raw.join('|')==='x|y|'&&arguments.length===3;}var result=tag`x${1}y${2}`;",
    );
    // One site yields one object; distinct sites with equal text do not share.
    check(
        "function id(s){return s;}function site(){return id`a${0}b`;}\
         var first=site(),second=site(),other=id`a${0}b`;\
         var result=first===second&&first!==other&&Object.isFrozen(first)&&Object.isFrozen(first.raw)\
         &&Array.isArray(first)&&Array.isArray(first.raw);",
    );
    check(
        "function id(s){return s;}var s=id`\\u{g}${0}\\n`;var d=Object.getOwnPropertyDescriptor(s,'raw');\
         var result=s[0]===undefined&&s.raw[0]==='\\\\u{g}'&&s[1]==='\\n'&&s.raw[1]==='\\\\n'\
         &&d.enumerable===false&&d.writable===false&&d.configurable===false;",
    );
    check(
        "var o={v:42,tag(s,x){return this.v+x;}};var order='';function f(){order+='f';return o;}\
         function g(){order+='g';return 1;}var result=f().tag`${g()}`===43&&order==='fg';",
    );
    check("var raw=(function(s){return s.raw[0];})`a\r\nb\rc`;var result=raw==='a\\nb\\nc';");
}
#[test]
fn string_raw_reads_raw_and_interleaves_present_substitutions() {
    text(
        r"var result=String.raw`a\n${1}b${'c'}`;",
        &"a\\n1bc".encode_utf16().collect::<Vec<_>>(),
    );
    text(
        "var result=String.raw({raw:{length:3,0:'x',1:'y',2:'z'}},1)+String.raw({raw:[]},1)+String.raw.length;",
        &"x1yz1".encode_utf16().collect::<Vec<_>>(),
    );
    text(
        "var result='';try{String.raw();}catch(e){result+=e.name;}try{String.raw({});}catch(e){result+=e.name;}",
        &"TypeErrorTypeError".encode_utf16().collect::<Vec<_>>(),
    );
}
#[test]
fn invalid_untagged_escapes_are_syntax_errors() {
    for source in [
        r"var result=`\xZ`",
        r"var result=`\u{ZZ}`",
        r"var result=`\1`",
    ] {
        let error = compile(
            "fixture:invalid-template.js",
            source,
            SourceTrust::TrustedFixture,
        )
        .unwrap_err();
        assert_eq!(error.kind, DiagnosticKind::Syntax, "{source}: {error}");
    }
}
