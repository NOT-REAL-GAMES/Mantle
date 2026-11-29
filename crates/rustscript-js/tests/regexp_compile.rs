use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:regexp-compile.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) {
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
}
fn boolean(source: &str) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn compile_has_real_annex_b_descriptor_and_reuses_receiver_identity() {
    boolean(
        "var d=Object.getOwnPropertyDescriptor(RegExp.prototype,'compile'),r=/old/;r.extra=42;r.lastIndex=7;var result=d.value===r.compile && d.writable && !d.enumerable && d.configurable && r.compile.length===2 && r.compile.name==='compile' && r.compile('new','gi')===r && r.extra===42 && r.source==='new' && r.global && r.ignoreCase && r.lastIndex===0 && r.test('NEW');",
    );
}

#[test]
fn compile_coercions_yield_in_pattern_then_flags_order() {
    let mut vm = runtime(
        "var log='',r=/a/;r.compile({get toString(){log+='p';return function(){for(var i=0;i<3000;i++){}log+='P';return 'b';};}},{toString:function(){for(var i=0;i<3000;i++){}log+='F';return 'g';}});var result=log==='pPF' && r.source==='b' && r.global;",
        JsLimits::default(),
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
}

#[test]
fn compile_brand_and_regexp_flags_reject_before_guest_conversion() {
    boolean(
        "var calls=0,a={toString:function(){calls++;throw 'converted';}},n=0;try{RegExp.prototype.compile.call({},a,a);}catch(e){if(e.name==='TypeError')n++;}try{/a/.compile(/b/,a);}catch(e){if(e.name==='TypeError')n++;}var result=n===2 && calls===0;",
    );
}

#[test]
fn compile_preserves_state_on_invalid_pattern_or_flags_and_thrown_conversion() {
    boolean(
        "var r=/old/g;r.lastIndex=4;var n=0,marker={};try{r.compile('[');}catch(e){if(e.name==='SyntaxError')n++;}try{r.compile('new','gg');}catch(e){if(e.name==='SyntaxError')n++;}try{r.compile({toString:function(){throw marker;}});}catch(e){if(e===marker)n++;}var result=n===3 && r.source==='old' && r.global && r.lastIndex===4;",
    );
}

#[test]
fn readonly_last_index_throws_after_changing_matcher_even_when_already_zero() {
    boolean(
        "var r=/old/,n=0;Object.defineProperty(r,'lastIndex',{writable:false});try{r.compile('new','i');}catch(e){if(e.name==='TypeError')n++;}var d=Object.getOwnPropertyDescriptor(r,'lastIndex');var result=n===1 && r.source==='new' && r.ignoreCase && r.test('NEW') && r.lastIndex===0 && !d.configurable && !d.writable;",
    );
}

#[test]
fn regex_copy_uses_internal_pattern_and_flags_then_resets_only_receiver() {
    boolean(
        "var a=/b/gi,b=/a/;a.lastIndex=8;a.toString=function(){throw 'not called';};var returned=b.compile(a);var result=returned===b && b.source==='b' && b.global && b.ignoreCase && b.lastIndex===0 && a.lastIndex===8; b.lastIndex=7;result=result && b.compile(b)===b && b.lastIndex===0;",
    );
}

#[test]
fn nested_recompile_during_coercion_leaves_outer_result_and_lone_surrogates_intact() {
    boolean(
        "var r=/a/;r.compile({toString:function(){r.compile('inner','g');return String.fromCharCode(55296);}},'i');var result=r.source.charCodeAt(0)===55296 && !r.global && r.ignoreCase && r.test(String.fromCharCode(55296));",
    );
}

#[test]
fn compile_source_bound_and_infinite_conversion_remain_uncatchable() {
    for source in [
        "var caught=false,finalized=false,r=/old/;try{r.compile('x'.repeat(16385));}catch(e){caught=true;}finally{finalized=true;}",
        "var caught=false,finalized=false,r=/old/;try{r.compile({toString:function(){while(true){}}});}catch(e){caught=true;}finally{finalized=true;}",
    ] {
        let mut vm = runtime(
            source,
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
}

#[test]
fn generated_identifier_class_patterns_fit_the_source_bound() {
    // 700 escaped ranges, about 9,100 code units: the size of the Unicode
    // identifier classes that tools and the Test262 harness spell out.
    let ranges: String = (0..700)
        .map(|i| format!("\\u{:04X}-\\u{:04X}", 0x100 + i * 16, 0x107 + i * 16))
        .collect();
    let escaped = ranges.replace('\\', "\\\\");
    boolean(&format!(
        "var literal=/^[{ranges}]+$/, built=new RegExp('^[{escaped}]+$'), compiled=/x/; compiled.compile('^[{escaped}]+$'); var result=literal.source.length>9000 && literal.test('\\u0100\\u2CB7') && !literal.test('\\u0108') && built.test('\\u0100') && !built.test('\\u0108') && compiled.test('\\u2CB0') && !compiled.test('\\u2CB8');"
    ));
    // One unit past the bound is still a resource failure, in every route.
    for source in [
        format!("var r=/{}/;", "x".repeat(16_385)),
        "new RegExp('x'.repeat(16385));".to_owned(),
    ] {
        let failed = match compile(
            "fixture:regexp-bound.js",
            &source,
            SourceTrust::TrustedFixture,
        ) {
            Err(_) => true,
            Ok(program) => {
                let mut vm = JsRuntime::new(JsLimits::default());
                vm.install(program).unwrap();
                loop {
                    match vm.run(&mut JsEmptyHost) {
                        Err(JsError::Resource(_)) => break true,
                        Err(error) => panic!("unexpected {error:?}"),
                        Ok(JsRunResult::Idle) => break false,
                        Ok(JsRunResult::Yielded) => {}
                    }
                }
            }
        };
        assert!(failed, "{}", &source[..40]);
    }
    // Exactly at the bound; the term, group and nesting bounds are unchanged.
    boolean(
        "var source='^['+'a-z'.repeat(5460)+']$', r=new RegExp(source); var result=source.length===16384 && r.source.length===16384 && r.test('q') && !r.test('Q');",
    );
}
