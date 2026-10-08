use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsException, JsHost, JsLimits, JsRunResult, JsRuntime, JsValue,
};

fn runtime(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:sparse-array-methods.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime, host: &mut impl JsHost) {
    loop {
        match vm.run(host) {
            Ok(JsRunResult::Idle) => return,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
}
fn result(source: &str, expected: JsValue) {
    let mut vm = runtime(source);
    finish(&mut vm, &mut JsEmptyHost);
    assert_eq!(vm.get_global("result"), expected, "{source}");
}

#[test]
fn million_length_sparse_map_runs_only_retained_entries_under_existing_limits() {
    let mut vm = runtime(
        "var calls=0,good=true,a=[0,1,true,null,{},'five'];a[999999]=-6.6;var b=a.map(function(v,k,o){calls++;good=good && o===a && o[k]===v;return k;});var result=good && calls===7 && b.length===1000000 && b[999999]===999999 && !(500000 in b);",
    );
    finish(&mut vm, &mut JsEmptyHost);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    // This checks the algorithmic path, not a platform-dependent timing budget.
    assert!(vm.stats().instructions < 10_000);
}

#[test]
fn all_callback_methods_reconsider_live_own_and_inherited_properties() {
    for method in ["forEach", "map", "filter", "every", "some"] {
        result(
            &format!(
                "var log='',p={{90:9}},a=Object.create(p);a.length=100;a[10]=1;Array.prototype.{method}.call(a,function(v,k){{log+=k+':'+v+';';if(k===10){{a[5]=5;delete p[90];Object.defineProperty(a,'50',{{get:function(){{log+='G;';Object.setPrototypeOf(a,{{70:7}});a[60]=6;return 5;}}}});}}return {answer};}});var result=log;",
                answer = if method == "some" { "false" } else { "true" }
            ),
            JsValue::string("10:1;G;50:5;60:6;70:7;"),
        );
    }
}

#[test]
fn getters_callbacks_and_length_truncation_do_not_leave_stale_candidates() {
    result(
        "var log='',a=[];a.length=100;a[10]=1;a[20]=2;a[90]=9;Object.defineProperty(a,'30',{get:function(){log+='G;';delete a[30];a[35]=35;return 3;},configurable:true});a.forEach(function(v,k){log+=k+':'+v+';';if(k===10)delete a[20];if(k===35){a.length=40;a[60]=6;}});var result=log;",
        JsValue::string("10:1;G;30:3;35:35;60:6;"),
    );
}

#[test]
fn virtual_string_indices_and_nonenumerable_numeric_keys_are_present() {
    result(
        "var log='',a=Object.create(new String('abc'));Object.defineProperty(a,'length',{value:100});Object.defineProperty(a,'50',{value:'x',enumerable:false});a['01']='bad';a['1.0']='bad';a['-0']='bad';a[Symbol('20')]='bad';Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v+';';});var result=log;",
        JsValue::string("0:a;1:b;2:c;50:x;"),
    );
}

#[test]
fn early_return_methods_never_read_later_getters() {
    result(
        "var calls=0,a=[];a.length=1000000;a[25]=42;Object.defineProperty(a,'900000',{get:function(){throw 'late';}});var x=a.some(function(v,k){calls++;return k===25;});var y=a.every(function(v,k){calls++;return false;});var result=x && !y && calls===2;",
        JsValue::Boolean(true),
    );
}

#[test]
fn property_scan_cap_falls_back_without_skipping_unknown_candidates() {
    result(
        "var log='',a={length:4};for(var n=0;n<4100;n++)a['named'+n]=n;a[2]=42;Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v;});var result=log;",
        JsValue::string("2:42"),
    );
}

#[test]
fn sparse_callback_getters_can_yield_and_collect_before_rescanning() {
    let mut vm = runtime(
        "var log='',a=[];a.length=10000;a[100]=1;Object.defineProperty(a,'500',{get:function(){for(var j=0;j<2000;j++){var garbage={n:j};}a[750]=3;return 2;}});a.forEach(function(v,k){for(var j=0;j<2000;j++){var garbage={n:j};}log+=k+':'+v+';';});var result=log;",
    );
    let collections = vm.stats().collections;
    finish(&mut vm, &mut JsEmptyHost);
    assert_eq!(
        vm.get_global("result"),
        JsValue::string("100:1;500:2;750:3;")
    );
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > collections);
}

#[test]
fn host_presence_checks_remain_per_index_and_observable() {
    #[derive(Default)]
    struct Host {
        visited: String,
        discovered: bool,
    }
    impl JsHost for Host {
        fn call(
            &mut self,
            _name: &str,
            _this: &JsValue,
            _args: &[JsValue],
        ) -> Result<JsValue, JsException> {
            Err(JsException::type_error("unexpected host call"))
        }
        fn get(&mut self, _object: u64, key: &[u16]) -> Result<JsValue, JsException> {
            let key = String::from_utf16(key).unwrap();
            match key.as_str() {
                "length" => Ok(JsValue::Number(4.0)),
                "1" => {
                    self.visited.push('1');
                    self.discovered = true;
                    Ok(JsValue::Undefined)
                }
                "2" if self.discovered => {
                    self.visited.push('2');
                    Ok(JsValue::Number(42.0))
                }
                _ => {
                    self.visited.push_str(&key);
                    Ok(JsValue::Undefined)
                }
            }
        }
    }
    let mut vm = runtime(
        "var result='';Array.prototype.forEach.call(native,function(v,k){result+=k+':'+v;});",
    );
    vm.define_global("native", JsValue::HostObject(1));
    let mut host = Host::default();
    finish(&mut vm, &mut host);
    assert_eq!(vm.get_global("result"), JsValue::string("2:42"));
    assert_eq!(host.visited, "01223");
}
