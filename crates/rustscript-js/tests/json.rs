use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:json", source, SourceTrust::UntrustedDocument).unwrap();
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    vm
}

#[test]
fn parser_preserves_utf16_negative_zero_duplicate_keys_and_proto_data() {
    check(
        r#"
        var o=JSON.parse('{"x":1,"x":2,"__proto__":{"safe":true},"s":"\\ud800A\\udfff","n":-0}');
        var result=o.x===2 && Object.getPrototypeOf(o)===Object.prototype && o.hasOwnProperty('__proto__') &&
            o.__proto__.safe && o.s.length===3 && o.s.charCodeAt(0)===55296 && o.s.charCodeAt(2)===57343 && 1/o.n===-Infinity;
    "#,
    );
}

#[test]
fn parser_uses_json_grammar_and_exact_whitespace() {
    check(
        r#"
        var bad=['','undefined','NaN','Infinity','01','-01','.5','1.','1e','+1','[1,]','{"x":1,}','{x:1}','[/*x*/1]','"\\x41"','"\n"','true false','\ufeffnull','\u0085null'];
        var count=0;for(var i=0;i<bad.length;i++){try{JSON.parse(bad[i]);}catch(e){if(e instanceof SyntaxError)count++;}}
        var result=count===bad.length && JSON.parse(' \t\n\r-1.25e+2')===-125 && JSON.parse('1e400')===Infinity;
    "#,
    );
}

#[test]
fn parse_coercion_and_reviver_live_postorder_reads() {
    check(
        r#"
        var log='',source={toString:function(){log+='s';return '{"a":1,"b":2}';}};
        var o=JSON.parse(source,function(k,v){log+=k;if(k==='a'){delete this.b;return 7;}if(k==='b')return v===undefined?8:99;return v;});
        var result=log==='sab' && o.a===7 && o.b===8;
    "#,
    );
}

#[test]
fn reviver_nonthrowing_property_updates_do_not_invoke_setters() {
    check(
        r#"
        var hits=0;
        var o=JSON.parse('{"a":1,"b":2,"c":3}',function(k,v){
            if(k==='a'){
                Object.defineProperty(this,'b',{value:5,writable:false,configurable:false});
                Object.defineProperty(this,'c',{set:function(){hits++;},configurable:true});
            }
            if(k==='b')return 9;if(k==='c')return 10;return v;
        });
        var a=JSON.parse('[1,2]',function(k,v){if(k==='0')return undefined;return v;});
        var result=o.b===5 && o.c===10 && hits===0 && a.length===2 && !a.hasOwnProperty('0') && a[1]===2;
    "#,
    );
}

#[test]
fn stringify_callback_order_and_wrapper_conversion_are_observable() {
    check(
        r#"
        var log='',value={get toJSON(){log+='g';return function(k){log+='j'+k;return 5;};}};
        var n=new Number(1);n.valueOf=function(){log+='n';return 9;};
        var text=JSON.stringify(value,function(k,v){log+='r'+k+v;return n;});
        var result=text==='9' && log==='gjr5n';
    "#,
    );
}

#[test]
fn stringify_replacer_list_gap_cycles_and_omissions() {
    check(
        r#"
        var shared={n:1};var a={a:undefined,b:function(){},c:NaN,d:[undefined,function(){},Infinity],x:shared,y:shared};
        var list=['y','x','c','d','n','x',new String('c'),false];
        var text=JSON.stringify(a,list,2);
        var cyclic={};cyclic.self=cyclic;var caught=false;
        try{JSON.stringify(cyclic);}catch(e){caught=e instanceof TypeError;}
        var result=JSON.parse(text).d.length===3 && text.indexOf('"a"')<0 && text.indexOf('\n  "y"')>0 &&
            text.indexOf('"y"')<text.indexOf('"x"') && JSON.stringify(undefined)===undefined &&
            JSON.stringify(-0)==='0' && caught;
    "#,
    );
}

#[test]
fn json_calls_can_nest_and_survive_collection() {
    let vm = check(
        r#"
        var outer={items:[{v:1},{v:2}]};
        var text=JSON.stringify(outer,function(k,v){
            if(k==='v'){for(var i=0;i<500;i++){var garbage={value:'temporary'+i};}return JSON.parse(JSON.stringify(v+10));}
            return v;
        });
        var value=JSON.parse(text,function(k,v){if(k==='v')return JSON.parse('1')+v;return v;});
        var result=value.items[0].v===12 && value.items[1].v===13;
    "#,
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn long_json_tokens_yield_and_lone_surrogates_roundtrip() {
    let vm = check(
        r#"
        var value='x'.repeat(10000)+'\ud800';
        var text=JSON.stringify(value);
        var result=JSON.parse(text)===value && text.slice(-7)==='\\ud800"';
    "#,
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn date_to_json_is_generic_and_uses_live_iso_method() {
    check(
        r#"
        var log='',o={valueOf:function(){log+='v';return 1;},get toISOString(){log+='g';return function(){log+='c';return 'date';};}};
        var result=Date.prototype.toJSON.call(o)==='date' && log==='vgc' &&
            Date.prototype.toJSON.call({valueOf:function(){return NaN;},get toISOString(){throw 'must not read';}})===null &&
            JSON.stringify(new Date(0))==='"1970-01-01T00:00:00.000Z"';
    "#,
    );
}

#[test]
fn intrinsic_json_metadata_and_brands_are_stable() {
    check(
        r#"
        var oldMath=Math,oldJSON=JSON;Math={};JSON={};var count=0;
        try{new oldJSON.parse('{}');}catch(e){if(e instanceof TypeError)count++;}
        try{new oldJSON.stringify({});}catch(e){if(e instanceof TypeError)count++;}
        var tag=Object.prototype.toString;
        var result=count===2 && oldJSON.parse.length===2 && oldJSON.stringify.length===3 &&
            !oldJSON.propertyIsEnumerable('parse') && !oldJSON.hasOwnProperty('prototype') &&
            tag.call(oldMath)==='[object Math]' && tag.call(oldJSON)==='[object JSON]' &&
            tag.call(new String('a'))==='[object String]' && tag.call(/x/)==='[object RegExp]' && tag.call(new Error())==='[object Error]';
    "#,
    );
}

#[test]
fn json_resource_termination_bypasses_guest_handlers() {
    for source in [
        "var caught=false;try{JSON.stringify({x:1},function(){while(true){}});}catch(e){caught=true;}finally{caught=true;}",
        "var caught=false;try{JSON.parse('[1]',function(){while(true){}});}catch(e){caught=true;}finally{caught=true;}",
        "var caught=false;try{JSON.parse('['.repeat(200)+'0'+']'.repeat(200));}catch(e){caught=true;}finally{caught=true;}",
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
                Err(error) => panic!("{}", vm.describe_error(&error)),
                Ok(JsRunResult::Idle) => panic!("expected resource termination"),
                Ok(JsRunResult::Yielded) => {}
            }
        }
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    }
}
