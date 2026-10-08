use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:uri.js", source, SourceTrust::TrustedFixture).unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}

fn succeeds(source: &str) {
    let mut vm = runtime(source, JsLimits::default());
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn percent_free_decoders_preserve_utf16_boundaries() {
    succeeds(
        r#"var result=true;
        var units=[0,1,31,32,36,38,127,128,255,256,2047,2048,55295,55296,56319,56320,57343,57344,65534,65535];
        for(var j=0;j<units.length;j++) {
            var s=String.fromCharCode(units[j]);
            result=result && decodeURI(s)===s && decodeURIComponent(s)===s;
        }
        var samples=['', 'a\0b', '\ud800\udc00', '\ud800x\udfff', ';/?:@&=+$,#'];
        for(var i=0;i<samples.length;i++) {
            result=result && decodeURI(samples[i])===samples[i] && decodeURIComponent(samples[i])===samples[i];
        }"#,
    );
}

#[test]
fn uri_escaped_paths_and_encoder_errors_are_unchanged() {
    succeeds(
        r#"var result=decodeURI('%2f%3F%23')==='%2f%3F%23'
            && decodeURIComponent('%2f%3F%23')==='/?#'
            && decodeURI('%F0%9F%98%80%00')==='\ud83d\ude00\0'
            && encodeURI('a%')==='a%25' && encodeURIComponent('/#')==='%2F%23';
        var bad=['%', '%A', '%GG', '%C0%AF', '%ED%A0%80', '%F4%90%80%80'];
        var errors=0;
        for(var i=0;i<bad.length;i++) {
            try { decodeURI(bad[i]); } catch(e) { if(e instanceof URIError)errors++; }
            try { decodeURIComponent(bad[i]); } catch(e) { if(e instanceof URIError)errors++; }
        }
        try { encodeURI('\ud800'); } catch(e) { if(e instanceof URIError)errors++; }
        try { encodeURIComponent('\udfff'); } catch(e) { if(e instanceof URIError)errors++; }
        result=result && errors===14;"#,
    );
}

#[test]
fn decoder_fast_path_retains_coercion_and_symbol_rejection() {
    succeeds(
        r#"var result=decodeURI(42)==='42' && decodeURIComponent(null)==='null'
            && decodeURI(undefined)==='undefined' && decodeURIComponent(true)==='true'
            && decodeURI(new String('abc'))==='abc';
        var errors=0;
        try { decodeURI(Symbol('s')); } catch(e) { if(e instanceof TypeError)errors++; }
        try { decodeURIComponent(Symbol('s')); } catch(e) { if(e instanceof TypeError)errors++; }
        result=result && errors===2;"#,
    );
}

#[test]
fn repeated_percent_free_decoding_still_consumes_proportional_fuel() {
    let mut vm = runtime(
        "var s='x'.repeat(20000),prepared=s.length,first=false,caught=false,finalized=false;try{decodeURI(s);first=true;decodeURIComponent(s);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 50_000,
            ..JsLimits::default()
        },
    );
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(error) => panic!("unexpected error: {error:?}"),
            Ok(JsRunResult::Idle) => panic!("expected proportional resource limit"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
    assert_eq!(vm.get_global("prepared"), JsValue::Number(20000.0));
    assert_eq!(vm.get_global("first"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}
