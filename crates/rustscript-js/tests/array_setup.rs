use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-array-setup.json");
const URL: &str = "fixture:array-setup.js";

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(URL, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check_group(group: &str) {
    let fixture: serde_json::Value = serde_json::from_str(CASES).unwrap();
    let mut count = 0;
    for case in fixture["cases"].as_array().unwrap() {
        if case["group"] != group {
            continue;
        }
        count += 1;
        let name = case["name"].as_str().unwrap();
        let guards = case["guards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| format!("typeof ({})==='function'", value.as_str().unwrap()))
            .collect::<Vec<_>>()
            .join(" && ");
        let source = format!(
            "{}\nresult=result===true && ({});",
            case["source"].as_str().unwrap(),
            guards
        );
        let mut vm = runtime(&source, JsLimits::default());
        finish(&mut vm)
            .unwrap_or_else(|error| panic!("{name}: {}\n{source}", vm.describe_error(&error)));
        assert_eq!(
            vm.get_global("result"),
            JsValue::Boolean(true),
            "{name}\n{source}"
        );
        assert_eq!(vm.unsupported_operations(), 0, "{name}");
    }
    assert!(count > 0, "unknown fixture group {group}");
}
#[test]
fn shared_lookup_semantics() {
    check_group("lookup");
}
#[test]
fn chunk_fill_observable_semantics() {
    check_group("fill");
}
#[test]
fn native_iterator_and_fallback_semantics() {
    check_group("iterator");
}

fn assert_no_cleanup(vm: &JsRuntime) {
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}
#[test]
fn large_array_fill_still_exhausts_fuel_without_guest_cleanup() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;var a=new Array(1000000);try{entered=true;a.fill(7);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 40_000,
            ..JsLimits::default()
        },
    );
    let error = finish(&mut vm).expect_err("fill must remain metered");
    assert!(
        matches!(error, JsError::Resource(ref message) if message.contains("fuel")),
        "{error:?}"
    );
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_no_cleanup(&vm);
    let instructions = vm.stats().instructions;
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.stats().instructions, instructions);
}
#[test]
fn dense_fill_storage_admission_is_fatal_and_does_not_run_cleanup() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false;var a=new Array(100000);try{entered=true;a.fill(7);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            heap_bytes: 2 * 1024 * 1024,
            ..JsLimits::default()
        },
    );
    let error = finish(&mut vm).expect_err("populating properties must respect heap admission");
    assert!(
        matches!(error, JsError::Resource(ref message) if message.contains("heap")),
        "{error:?}"
    );
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_no_cleanup(&vm);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}
#[test]
fn cancellation_during_boundary_setter_preserves_completed_prefix_and_skips_cleanup() {
    let mut vm = runtime(
        "var entered=false,prefix=false,caught=false,finalized=false;var a=new Array(2050);Object.defineProperty(a,'1024',{set:function(v){prefix=a[0]===7&&a[1023]===7&&!Object.prototype.hasOwnProperty.call(a,'1025');entered=true;while(true){}},configurable:true});try{a.fill(7);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    for _ in 0..128 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm.get_global("entered") == JsValue::Boolean(true) {
            break;
        }
    }
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("prefix"), JsValue::Boolean(true));
    vm.cancel();
    let instructions = vm.stats().instructions;
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.stats().instructions, instructions);
    assert_no_cleanup(&vm);
}
#[test]
fn yielded_boundary_setter_keeps_array_and_value_rooted_through_collection() {
    let source = r#"
var result=(function(){
  var a=new Array(2050),v={marker:42},hits=0;
  Object.defineProperty(a,'1024',{set:function(x){
    for(var i=0;i<3000;i++){var garbage={i:i};}
    hits++;if(x!==v)throw 'identity';
    Object.defineProperty(a,'1025',{value:9,writable:true,configurable:true});
  },configurable:true});
  a.fill(v);
  return hits===1&&a[0]===v&&a[1023]===v&&a[1025]===v&&a[2049]===v&&v.marker===42;
})();
"#;
    let mut vm = runtime(source, JsLimits::default());
    let collections = vm.stats().collections;
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert!(vm.stats().collections > collections);
    assert_eq!(vm.unsupported_operations(), 0);
}
#[test]
fn fallback_setter_error_retains_original_guest_location_after_fast_prefix() {
    let source = "var marker={},a=new Array(2050);\nObject.defineProperty(a,'1024',{set:function(v){\nthrow marker;\n},configurable:true});\na.fill(7);";
    let mut vm = runtime(source, JsLimits::default());
    match finish(&mut vm).expect_err("boundary setter must throw") {
        JsError::Exception {
            value,
            source_url,
            location,
            ..
        } => {
            assert_eq!(value, vm.get_global("marker"));
            assert_eq!(source_url, URL);
            assert_eq!(location.line, 3);
        }
        error => panic!("unexpected {error:?}"),
    }
}
#[test]
fn live_native_iterator_growth_is_fuel_bounded_without_return_or_finally() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false,closed=false,a=[1],i=a.values();i.return=function(){closed=true;return {};};try{for(var x of i){entered=true;a.push(x);}}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 40_000,
            ..JsLimits::default()
        },
    );
    let error = finish(&mut vm).expect_err("live growth must remain metered");
    assert!(
        matches!(error, JsError::Resource(ref message) if message.contains("fuel")),
        "{error:?}"
    );
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("closed"), JsValue::Boolean(false));
    assert_no_cleanup(&vm);
}
#[test]
fn cancellation_of_live_native_iteration_never_calls_return() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false,closed=false,a=[1],i=a.values();i.return=function(){closed=true;return {};};try{for(var x of i){entered=true;a.push(x);}}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    for _ in 0..128 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm.get_global("entered") == JsValue::Boolean(true) {
            break;
        }
    }
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    vm.cancel();
    let instructions = vm.stats().instructions;
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.stats().instructions, instructions);
    assert_eq!(vm.get_global("closed"), JsValue::Boolean(false));
    assert_no_cleanup(&vm);
}
