use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-reflect-core.json");

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:reflect-core.js",
        source,
        SourceTrust::TrustedFixture,
    )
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
    let data: serde_json::Value = serde_json::from_str(CASES).unwrap();
    let mut count = 0;
    for case in data["cases"].as_array().unwrap() {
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
    assert!(count > 0, "unknown case group {group}");
}

#[test]
fn metadata_and_valid_argument_nonconstructibility() {
    check_group("metadata");
}
#[test]
fn get_preserves_receivers_keys_and_exotic_properties() {
    check_group("get");
}
#[test]
fn set_distinguishes_denials_from_abrupt_completion() {
    check_group("set");
}
#[test]
fn construct_observes_validation_lists_bounds_and_newtarget() {
    check_group("construct");
}
#[test]
fn builtins_retain_their_internal_slots_with_custom_prototypes() {
    check_group("builtins");
}
#[test]
fn constructor_coercion_and_prototype_reads_follow_specified_order() {
    check_group("ordering");
}

#[test]
fn guest_setter_resource_exhaustion_is_not_catchable() {
    let source = "var caught=false,entered=false;try{Reflect.set({set x(v){entered=true;while(true){}}},'x',1);}catch(e){caught=true;}";
    let mut vm = runtime(
        source,
        JsLimits {
            fuel: 5000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}

#[test]
fn argument_list_work_yields_and_resource_exhaustion_is_not_catchable() {
    let source = "var caught=false,called=false;function C(){called=true;}try{Reflect.construct(C,{length:1000000});}catch(e){caught=true;}";
    let mut vm = runtime(
        source,
        JsLimits {
            fuel: 10000,
            ..JsLimits::default()
        },
    );
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("called"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
