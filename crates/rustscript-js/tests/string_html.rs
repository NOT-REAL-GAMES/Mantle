use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:string-html.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) {
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => return,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    vm
}

#[test]
fn all_thirteen_methods_share_exact_html_semantics_and_metadata() {
    check(
        r#"
    var names=['anchor','big','blink','bold','fixed','fontcolor','fontsize','italics','link','small','strike','sub','sup'];
    var tags=['a','big','blink','b','tt','font','font','i','a','small','strike','sub','sup'];
    var attrs=['name','','','','','color','size','','href','','','',''];
    var result=true;
    for(var i=0;i<names.length;i++){
        var name=names[i],f=String.prototype[name],d=Object.getOwnPropertyDescriptor(String.prototype,name);
        var l=Object.getOwnPropertyDescriptor(f,'length'),n=Object.getOwnPropertyDescriptor(f,'name');
        var expected='<'+tags[i]+(attrs[i]?' '+attrs[i]+'="&quot;<>&"':'')+'><&"</'+tags[i]+'>';
        result=result && f.call('<&"','"<>&')===expected && d.value===f && d.writable && !d.enumerable && d.configurable &&
            l.value===(attrs[i]?1:0) && !l.writable && !l.enumerable && l.configurable &&
            n.value===name && !n.writable && !n.enumerable && n.configurable && !f.hasOwnProperty('prototype');
        var rejected=false;try{new f();}catch(e){rejected=e instanceof TypeError;}
        result=result && rejected;
    }
    "#,
    );
}

#[test]
fn receiver_and_attribute_conversion_are_ordered_intrinsic_and_yieldable() {
    let vm = check(
        r#"
    var log='',body={get toString(){log+='B';return function(){for(var i=0;i<3000;i++){}log+='b';return {};};},get valueOf(){log+='V';return function(){log+='v';return 'body';};}};
    var attr={get toString(){log+='A';return function(){for(var i=0;i<3000;i++){}log+='a';return '"';};},valueOf:function(){throw 'wrong hint';}};
    var saved=String.prototype.anchor;String=function(){throw 'global String';};
    var result=saved.call(body,attr)==='<a name="&quot;">body</a>' && log==='BbVvAa';
    "#,
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn invalid_receiver_precedes_conversion_and_unused_arguments_are_ignored() {
    check(
        r#"
    var n=0,bad={toString:function(){throw 'argument touched';}},anchor=String.prototype.anchor;
    try{anchor.call(null,bad);}catch(e){if(e instanceof TypeError)n++;}
    try{anchor.call(undefined,bad);}catch(e){if(e instanceof TypeError)n++;}
    var result=n===2 && 'x'.bold(bad)==='<b>x</b>' && 'x'.anchor(3,bad)==='<a name="3">x</a>' &&
        'x'.anchor()==='<a name="undefined">x</a>' && String.prototype.bold.call(false)==='<b>false</b>' &&
        String.prototype.big.call(new String('boxed'))==='<big>boxed</big>';
    "#,
    );
}

#[test]
fn abrupt_getters_and_conversions_preserve_identity_and_order() {
    check(
        r#"
    var marker={},n=0,touched=false;
    try{String.prototype.link.call({get toString(){throw marker;}},{toString:function(){touched=true;return '';}});}catch(e){if(e===marker && !touched)n++;}
    try{String.prototype.link.call({toString:function(){return {};},valueOf:function(){return {};}},{toString:function(){touched=true;return '';}});}catch(e){if(e instanceof TypeError && !touched)n++;}
    try{'x'.anchor({get toString(){throw marker;}});}catch(e){if(e===marker)n++;}
    try{'x'.fontsize({toString:function(){throw marker;}});}catch(e){if(e===marker)n++;}
    var result=n===4;
    "#,
    );
}

#[test]
fn utf16_units_and_only_attribute_quotes_are_preserved() {
    let mut vm = runtime(
        r#"var result='\uD800<&"\uDFFF'.anchor('\uD801"\uDFFE&\'<>');"#,
        JsLimits::default(),
    );
    finish(&mut vm);
    let mut expected: Vec<_> = "<a name=\"".encode_utf16().collect();
    expected.push(0xd801);
    expected.extend("&quot;".encode_utf16());
    expected.push(0xdffe);
    expected.extend("&'<>\">".encode_utf16());
    expected.push(0xd800);
    expected.extend("<&\"".encode_utf16());
    expected.push(0xdfff);
    expected.extend("</a>".encode_utf16());
    assert_eq!(vm.get_global("result"), JsValue::utf16(expected));
}

#[test]
fn nested_calls_keep_conversion_and_transform_state_independent() {
    check(
        r#"
    var result=String.prototype.anchor.call({toString:function(){return 'body'.bold();}},
        {toString:function(){return 'inner'.link('"');}})==='<a name="<a href=&quot;&quot;&quot;>inner</a>"><b>body</b></a>';
    "#,
    );
}

#[test]
fn large_transforms_yield_and_survive_collection_with_exact_output() {
    let vm = check(
        r#"
    var body='\uD800'.repeat(160000),attr='"'.repeat(80000);
    var result=body.link(attr)==='<a href="'+'&quot;'.repeat(80000)+'">'+body+'</a>';
    "#,
    );
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > 1);
}

#[test]
fn conversion_and_transform_fuel_exhaustion_bypass_guest_handlers() {
    for source in [
        "var caught=false;try{String.prototype.bold.call({toString:function(){while(true){}}});}catch(e){caught=true;}finally{caught=true;}",
        "var caught=false;var text='\"'.repeat(20000);try{'body'.anchor(text);}catch(e){caught=true;}finally{caught=true;}",
    ] {
        let mut vm = runtime(
            source,
            JsLimits {
                fuel: 50000,
                ..JsLimits::default()
            },
        );
        loop {
            match vm.run(&mut JsEmptyHost) {
                Err(JsError::Resource(_)) => break,
                Err(e) => panic!("{}", vm.describe_error(&e)),
                Ok(JsRunResult::Idle) => panic!("expected resource termination"),
                Ok(JsRunResult::Yielded) => {}
            }
        }
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    }
}
