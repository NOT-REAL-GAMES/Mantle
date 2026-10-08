use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-reflect-completion.json");

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:reflect-completion.js",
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
fn all_reflect_methods_have_standard_function_metadata() {
    check_group("metadata");
}

#[test]
fn target_validation_precedes_observable_conversion() {
    check_group("validation");
}

#[test]
fn apply_preserves_call_and_argument_list_semantics() {
    check_group("apply");
}

#[test]
fn define_property_distinguishes_denial_from_abrupt_completion() {
    check_group("defineProperty");
}

#[test]
fn delete_property_uses_actual_internal_descriptors() {
    check_group("deleteProperty");
}

#[test]
fn descriptors_preserve_actual_values_and_attribute_kinds() {
    check_group("getOwnPropertyDescriptor");
}

#[test]
fn has_checks_presence_without_getting_values() {
    check_group("has");
}

#[test]
fn get_prototype_reads_internal_state() {
    check_group("getPrototypeOf");
}

#[test]
fn set_prototype_handles_identity_cycles_and_immutability() {
    check_group("setPrototypeOf");
}

#[test]
fn extensibility_reports_internal_state() {
    check_group("isExtensible");
}

#[test]
fn prevention_respects_exotic_object_rules() {
    check_group("preventExtensions");
}

#[test]
fn own_keys_preserves_order_and_virtual_properties() {
    check_group("ownKeys");
}

#[test]
fn apply_list_growth_yields_and_fatal_resource_cannot_be_caught() {
    let source = "var caught=false,called=false;try{Reflect.apply(function(){called=true;},null,{length:1000000});}catch(e){caught=true;}";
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

#[test]
fn descriptor_getter_resource_termination_is_not_boolean_denial() {
    let source = "var caught=false,entered=false,finished=false;try{Reflect.defineProperty({},'x',{get value(){entered=true;while(true){}}});finished=true;}catch(e){caught=true;}";
    let mut vm = runtime(
        source,
        JsLimits {
            fuel: 5000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("finished"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
}
