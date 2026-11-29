use rustscript_js::{SourceTrust, compile, compile_module};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile("fixture:iterators.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}"));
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
fn result(source: &str, expected: JsValue) {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), expected);
}

#[test]
fn for_of_uses_custom_iterator_and_caches_next_once() {
    result(
        r#"var log='', count=0, iterator={
          get next(){log+='N';return function(){log+='C';this.next=function(){throw 'changed';};
            return {get done(){log+='D';return count===2;},get value(){log+='V';return ++count;}};};},
          set next(v){}, return:function(){log+='R';return {};}};
        var iterable={};iterable[Symbol.iterator]=function(){log+='I';return iterator;};
        var sum=0;for(var x of iterable){sum+=x;}var result=sum+':'+log;"#,
        JsValue::string("3:INCDVCDVCD"),
    );
}

#[test]
fn for_of_scopes_labels_and_hoisting_preserve_bindings() {
    result(
        r#"function f(){var probe=typeof hoisted;var closures=[];
        outer: for(let x of [1,2,3]){var hoisted=x;closures.push(function(){return x;});
          try{for(const y of [1,2]){if(y===1)continue;if(x===2)continue outer;}}
          finally{hoisted+=10;}}
        return probe+':'+hoisted+':'+closures[0]()+closures[1]()+closures[2]();}
        var result=f();"#,
        JsValue::string("undefined:13:123"),
    );
}

#[test]
fn head_tdz_and_assignment_failures_do_not_share_close_boundary() {
    result(
        r#"var closed=0, x=[1], tdz=false, target=false;
        try{for(let x of x){}}catch(e){tdz=e.name==='ReferenceError';}
        var iterator={next:function(){return {value:42,done:false};},return:function(){closed++;return {};}};
        iterator[Symbol.iterator]=function(){return this;};
        var receiver={set value(v){throw 'setter';}};
        try{for(receiver.value of iterator){throw 'body';}}catch(e){target=e==='setter';}
        var result=tdz && target && closed===1;"#,
        JsValue::Boolean(true),
    );
}

#[test]
fn stepping_exceptions_do_not_close() {
    for next in [
        "function(){throw marker;}",
        "function(){return 1;}",
        "function(){return {get done(){throw marker;}};}",
        "function(){return {done:false,get value(){throw marker;}};}",
    ] {
        result(
            &format!(
                "var marker={{}},closed=0,entered=false,caught=false,iterator={{next:{next},return:function(){{closed++;return {{}};}}}};iterator[Symbol.iterator]=function(){{return this;}};try{{for(var x of iterator){{entered=true;break;}}}}catch(e){{caught=e===marker || e.name==='TypeError';}}var result=caught && !entered && closed===0;"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn original_throw_survives_every_close_failure() {
    for descriptor in [
        "{get:function(){closes++;throw closeMarker;}}",
        "{get:function(){closes++;return 1;}}",
        "{value:function(){closes++;throw closeMarker;}}",
        "{value:function(){closes++;return 1;}}",
    ] {
        result(
            &format!(
                "var bodyMarker={{}},closeMarker={{}},closes=0,result=false;var iterator={{next:function(){{return {{done:false,value:1}};}}}};iterator[Symbol.iterator]=function(){{return this;}};Object.defineProperty(iterator,'return',{descriptor});try{{for(var x of iterator){{throw bodyMarker;}}}}catch(e){{result=e===bodyMarker && closes===1;}}"
            ),
            JsValue::Boolean(true),
        );
    }
}

#[test]
fn pending_return_and_iterator_record_survive_yields_and_collection() {
    let mut vm = runtime(
        r#"function f(){var iterator={next:function(){for(var i=0;i<1500;i++){}return {done:false,value:1};},
          get return(){for(var i=0;i<1500;i++){var waste={a:i,b:i,c:i};}
            return function(){for(var j=0;j<2500;j++){var waste={a:j,b:j,c:j};}return {};};}};
          iterator[Symbol.iterator]=function(){return this;};
          for(const n of iterator){return {answer:42};}}
        var result=f().answer;"#,
        JsLimits::default(),
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > 0);
}

#[test]
fn body_throw_location_is_preserved_when_close_throws() {
    let mut vm = runtime(
        "var marker={};\nvar i={next:function(){return {value:1,done:false};},return:function(){throw 2;}};\ni[Symbol.iterator]=function(){return this;};\nfor(var value of i){\n throw marker;\n}",
        JsLimits::default(),
    );
    let error = loop {
        match vm.run(&mut JsEmptyHost) {
            Err(error) => break error,
            Ok(JsRunResult::Yielded) => {}
            Ok(JsRunResult::Idle) => panic!("throw completed normally"),
        }
    };
    match error {
        JsError::Exception {
            value,
            source_url,
            location,
        } => {
            assert_eq!(value, vm.get_global("marker"));
            assert_eq!(source_url, "fixture:iterators.js");
            assert_eq!(location.line, 5);
        }
        error => panic!("unexpected {error:?}"),
    }
}

#[test]
fn iterator_helper_cleanup_preserves_winning_guest_error_origin() {
    for (label, source, expected_line) in [
        (
            "next",
            "var marker={};\nvar i={next:function(){\n throw marker;\n}};i[Symbol.iterator]=function(){return this;};\nfor(var value of i){}",
            3,
        ),
        (
            "value getter",
            "var marker={};\nvar i={next:function(){return {done:false,get value(){\n throw marker;\n}};}};i[Symbol.iterator]=function(){return this;};\nfor(var value of i){}",
            3,
        ),
        (
            "native array length getter",
            "var marker={};\nvar object={get length(){\n throw marker;\n}};var i=Array.prototype.values.call(object);\ni.next();",
            3,
        ),
        (
            "return getter wins over break",
            "var marker={};\nvar i={next:function(){return {done:false,value:1};},get return(){\n throw marker;\n}};i[Symbol.iterator]=function(){return this;};\nfor(var value of i){break;}",
            3,
        ),
        (
            "return call wins over break",
            "var marker={};\nvar i={next:function(){return {done:false,value:1};},return:function(){\n throw marker;\n}};i[Symbol.iterator]=function(){return this;};\nfor(var value of i){break;}",
            3,
        ),
    ] {
        let mut vm = runtime(source, JsLimits::default());
        let error = loop {
            match vm.run(&mut JsEmptyHost) {
                Err(error) => break error,
                Ok(JsRunResult::Yielded) => {}
                Ok(JsRunResult::Idle) => panic!("{label}: throw completed normally"),
            }
        };
        match error {
            JsError::Exception {
                value,
                source_url,
                location,
            } => {
                assert_eq!(value, vm.get_global("marker"), "{label}");
                assert_eq!(source_url, "fixture:iterators.js", "{label}");
                assert_eq!(location.line, expected_line, "{label}");
            }
            error => panic!("{label}: unexpected {error:?}"),
        }
    }
}

#[test]
fn fatal_and_cancelled_loops_do_not_run_close_or_finally() {
    let source = "var closed=false,finalized=false,caught=false;var i={next:function(){return {done:false,value:1};},return:function(){closed=true;return {};}};i[Symbol.iterator]=function(){return this;};try{for(var x of i){while(true){}}}catch(e){caught=true;}finally{finalized=true;}";
    let mut limited = runtime(
        source,
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    loop {
        match limited.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Err(error) => panic!("unexpected {error:?}"),
            Ok(JsRunResult::Idle) => panic!("infinite loop completed"),
            Ok(JsRunResult::Yielded) => {}
        }
    }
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
    assert_eq!(cancelled.get_global("closed"), JsValue::Boolean(false));
    assert_eq!(cancelled.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn for_of_completion_values_include_empty_and_abrupt_bodies() {
    for (source, expected) in [
        ("1;for(var x of []){2;}", JsValue::Undefined),
        ("for(var x of [1,2,3]){x;}", JsValue::Number(3.0)),
        ("for(var x of [1,2,3]){x;break;}", JsValue::Number(1.0)),
        ("for(var x of [1,2,3]){x;continue;}", JsValue::Number(3.0)),
        (
            "for(var x of [1,2,3]){try{x;break;}finally{99;}}",
            JsValue::Number(1.0),
        ),
    ] {
        let mut vm = runtime(source, JsLimits::default());
        finish(&mut vm);
        assert_eq!(vm.last_result(), &expected, "{source}");
    }
}

#[test]
fn for_of_patterns_and_function_and_module_for_await_execute() {
    for source in [
        "var result=0;for(var [x] of [[1]]){result+=x;}",
        "var result=0;for(let {x} of [{x:1}]){result+=x;}",
        "var x,result=0;for([x] of [[1]]){result+=x;}",
    ] {
        let mut vm = runtime(source, JsLimits::default());
        finish(&mut vm);
        assert_eq!(vm.get_global("result"), JsValue::Number(1.0));
    }
    result(
        "var result=0;async function f(){var sum=0;for await(var x of [1,Promise.resolve(2)]){sum+=x;}return sum;}f().then(function(sum){result=sum;});",
        JsValue::Number(3.0),
    );
    let program = compile_module(
        "fixture:async-iterator",
        "var result=0;for await(var x of [1,Promise.resolve(2)]){result+=x;}globalThis.result=result;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    assert!(program.module.as_ref().unwrap().top_level_await);
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install_module(program).unwrap();
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Number(3.0));
}
