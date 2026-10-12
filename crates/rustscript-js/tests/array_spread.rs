use rustscript_js::{DiagnosticKind, SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:array-spread.js", source, limits)
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        match vm.run(&mut JsEmptyHost)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
fn result(source: &str, expected: JsValue) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), expected);
}

#[test]
fn mixed_spreads_keep_literal_holes_and_materialize_iterable_holes() {
    result(
        r#"var a=[,1,...[,3],,...'A\uD83D\uDE00\uD800',,4,...[],];
        var result=a.length===10 && Object.keys(a).join(',')==='1,2,3,5,6,7,9' &&
          a.hasOwnProperty(2) && a[2]===undefined && a[6].length===2 &&
          a[7].charCodeAt(0)===55296 && a[9]===4;"#,
        JsValue::Boolean(true),
    );
    result(
        "var a=[,1,,],b=[...[],],c=[...[],,],d=[,,];var result=a.length===3 && !a.hasOwnProperty(2) && b.length===0 && c.length===1 && !c.hasOwnProperty(0) && d.length===2;",
        JsValue::Boolean(true),
    );
}

#[test]
fn spread_exhausts_each_operand_before_evaluating_later_elements() {
    result(
        r#"var log='',n=0,i={get next(){log+='N';return function(){log+='S';
          return {get done(){log+='D';return n===2;},get value(){log+='V';return ++n;}};};}};
        var source={};Object.defineProperty(source,Symbol.iterator,{get:function(){log+='G';return function(){log+='I';return i;};}});
        function mark(x){log+=x;return x;}
        var a=[mark('A'),...(mark('B'),source),mark('C'),...'xy',mark('D')];
        var result=log+':'+a.join(',');"#,
        JsValue::string("ABGINSDVSDVSDCD:A,1,2,C,x,y,D"),
    );
}

#[test]
fn spread_uses_intrinsics_and_defines_own_data_despite_poisoned_prototypes() {
    result(
        r#"var original=Array.prototype,source=[2,3],writes=0;
        Object.defineProperty(original,'0',{set:function(){writes++;},configurable:true});
        Object.defineProperty(original,'1',{value:99,writable:false,configurable:true});
        original.push=function(){throw 'push';};Array=function(){throw 'Array';};Symbol=undefined;
        var a=[1,...source,4],d=Object.getOwnPropertyDescriptor(a,'1');
        delete original[0];delete original[1];
        var result=Object.getPrototypeOf(a)===original && a.join(',')==='1,2,3,4' && writes===0 &&
          d.value===2 && d.writable && d.enumerable && d.configurable;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn spread_observes_actual_iterator_and_caches_next_once() {
    result(
        r#"var reads=0,calls=0,good=true,source=[90,91],i={get next(){reads++;return function(){
          good=good && this===i && arguments.length===0;
          Object.defineProperty(i,'next',{value:function(){throw 'changed';},configurable:true});
          return {done:calls===2,value:++calls};};}};
        source[Symbol.iterator]=function(){good=good && this===source && arguments.length===0;return i;};
        var a=[...source];var result=good && reads===1 && calls===3 && a.join(',')==='1,2';"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn abrupt_spread_never_closes_and_never_evaluates_later_elements() {
    for next in [
        "function(){throw marker;}",
        "function(){return 1;}",
        "function(){return {get done(){throw marker;}};}",
        "function(){return {done:false,get value(){throw marker;}};}",
    ] {
        result(
            &format!(
                "var marker={{}},closed=0,later=false,caught=false;var i={{next:{next},get return(){{closed++;return function(){{closed++;return {{}};}};}}}};i[Symbol.iterator]=function(){{return this;}};try{{var a=[1,...i,(later=true)];}}catch(e){{caught=e===marker || e.name==='TypeError';}}var result=caught && !later && closed===0;"
            ),
            JsValue::Boolean(true),
        );
    }
    result(
        r#"var reads=0,i={next:function(){return {done:{},get value(){throw 'value';}};},get return(){reads++;throw 'return';}};
        i[Symbol.iterator]=function(){return this;};var a=[...i,42];var result=reads===0 && a.length===1 && a[0]===42;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn nested_spread_and_accumulator_values_survive_yields_and_collection() {
    let mut vm = runtime(
        r#"var n=0,i={next:function(){for(var j=0;j<1500;j++){var waste={a:j,b:j,c:j};}
          return {done:n===3,get value(){for(var k=0;k<1500;k++){var waste={a:k,b:k,c:k};}
            n++;var inner=[...'xy'];return {number:n,text:inner.join('')};}};}};
        i[Symbol.iterator]=function(){return this;};var a=[{number:20},...i,{number:22}];
        var result=a.length===5 && a[0].number+a[4].number===42 && a[1].number===1 && a[3].number===3 && a[2].text==='xy';"#,
        JsLimits::default(),
    );
    let collections_before = vm.stats().collections;
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > collections_before);
}

#[test]
fn spread_errors_keep_authored_locations_even_for_builtin_looking_urls() {
    for url in ["fixture:array-spread.js", "rustscript:builtin"] {
        for (source, line, marker) in [
            (
                "var marker={};\nvar i={next:function(){\n throw marker;\n}};i[Symbol.iterator]=function(){return this;};\nvar a=[...i];",
                3,
                true,
            ),
            (
                "var marker={};\nvar i={next:function(){return {done:false,get value(){\n throw marker;\n}};}};i[Symbol.iterator]=function(){return this;};\nvar a=[...i];",
                3,
                true,
            ),
            ("var marker={};\nvar a=[\n ...null\n];", 3, false),
        ] {
            let mut vm = runtime_at(url, source, JsLimits::default());
            match finish(&mut vm).unwrap_err() {
                JsError::Exception {
                    value,
                    source_url,
                    location,
                } => {
                    assert_eq!(source_url, url);
                    assert_eq!(location.line, line);
                    if marker {
                        assert_eq!(value, vm.get_global("marker"));
                    }
                }
                error => panic!("unexpected {error:?}"),
            }
        }
    }
}

#[test]
fn spread_fuel_and_cancellation_bypass_close_catch_and_finally() {
    let source = "var closed=false,finalized=false,caught=false;var i={next:function(){return {done:false,value:42};},return:function(){closed=true;return {};}};i[Symbol.iterator]=function(){return this;};try{var a=[...i];}catch(e){caught=true;}finally{finalized=true;}";
    let mut limited = runtime(
        source,
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut limited), Err(JsError::Resource(_))));
    for name in ["closed", "finalized", "caught"] {
        assert_eq!(limited.get_global(name), JsValue::Boolean(false));
    }
    let mut cancelled = runtime(source, JsLimits::default());
    assert_eq!(
        cancelled.run(&mut JsEmptyHost).unwrap(),
        JsRunResult::Yielded
    );
    cancelled.cancel();
    assert_eq!(cancelled.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    for name in ["closed", "finalized", "caught"] {
        assert_eq!(cancelled.get_global(name), JsValue::Boolean(false));
    }
}

#[test]
fn retained_spread_values_cannot_bypass_accounted_heap_limit() {
    let mut vm = runtime(
        "var caught=false;var i={next:function(){return {done:false,value:{a:'abcdefghij',b:'klmnopqrst'}};}};i[Symbol.iterator]=function(){return this;};try{var a=[...i];}catch(e){caught=true;}",
        JsLimits {
            heap_bytes: 1024 * 1024,
            ..JsLimits::default()
        },
    );
    let collections_before = vm.stats().collections;
    match finish(&mut vm).unwrap_err() {
        JsError::Resource(message) => assert!(message.contains("heap"), "{message}"),
        error => panic!("unexpected {error:?}"),
    }
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert!(vm.stats().collections > collections_before);
}

#[test]
fn async_spread_and_async_generators_run_while_optional_calls_stay_explicit() {
    result(
        "var result=false;async function f(){return [0,...await [1,2],3];}f().then(function(values){result=values.length===4&&values.join(',')==='0,1,2,3';});",
        JsValue::Boolean(true),
    );
    result(
        "var result=false;async function* f(){yield [0,...await [1,2],3];}f().next().then(function(step){result=!step.done&&step.value.join(',')==='0,1,2,3';});",
        JsValue::Boolean(true),
    );
    let diagnostic = compile(
        "fixture:other-spread.js",
        "function f(){}f?.(...[1]);",
        SourceTrust::TrustedFixture,
    )
    .unwrap_err();
    assert_eq!(
        diagnostic.kind,
        DiagnosticKind::Unsupported,
        "{diagnostic:?}"
    );
}
