use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-typed-array-algorithms.json");

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:typed-array-algorithms.js",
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
            if guards.is_empty() { "true" } else { &guards }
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
fn intrinsic_metadata_aliases_and_nonconstructibility() {
    check_group("metadata");
}

#[test]
fn all_ten_number_families_use_shared_algorithms() {
    check_group("families");
}

#[test]
fn iterators_use_internal_length_and_sticky_completion() {
    check_group("iterators");
}

#[test]
fn from_and_of_observe_constructor_mapper_and_iterator_order() {
    check_group("statics");
}

#[test]
fn callbacks_snapshot_length_and_resume_guest_calls() {
    check_group("callbacks");
}

#[test]
fn species_results_are_validated_at_the_specified_point() {
    check_group("species");
}

#[test]
fn search_uses_live_index_presence_where_required() {
    check_group("search");
}

#[test]
fn string_conversion_uses_internal_length_and_dynamic_element_methods() {
    check_group("strings");
}

#[test]
fn mutations_follow_conversion_and_revalidation_order() {
    check_group("mutation");
}

#[test]
fn set_distinguishes_arraylike_and_typed_sources() {
    check_group("set");
}

#[test]
fn copies_observe_species_aliasing_and_current_bounds() {
    check_group("copy");
}

#[test]
fn numeric_sort_is_stable_and_defers_writeback() {
    check_group("sorting");
}

#[test]
fn same_kind_copy_preserves_nan_encodings() {
    check_group("bits");
}

#[test]
fn method_callbacks_and_conversions_resume_through_yields() {
    check_group("yielding");
}

#[test]
fn integer_conversion_normalizes_zero_without_changing_numeric_values() {
    check_group("negative-fraction-to-integer");
}

#[test]
fn nullish_equality_and_iterator_close_preserve_abstract_operations() {
    check_group("nullish-equality");
}

#[test]
fn collected_values_callbacks_and_sort_state_survive_collection() {
    let source = r#"
var n=0, source={[Symbol.iterator]:function(){return {next:function(){for(var i=0;i<1400;i++){}return n++===3?{done:true}:{done:false,value:{valueOf:function(){for(var j=0;j<1400;j++){}return 4-n;}}};}};}};
var a=Uint8Array.from(source), b=a.map(function(x){for(var i=0;i<1400;i++){}return x+1;}), c=b.filter(function(x){for(var j=0;j<1400;j++){}return true;});
c.sort(function(x,y){for(var k=0;k<1400;k++){}return y-x;});
var result=a.join(',')==='0,0,0' && b.join(',')==='1,1,1' && c.join(',')==='1,1,1';
"#;
    let mut vm = runtime(source, JsLimits::default());
    let initial = vm.stats().collections;
    let mut yields = 0;
    loop {
        match vm
            .run(&mut JsEmptyHost)
            .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)))
        {
            JsRunResult::Idle => break,
            JsRunResult::Yielded => {
                yields += 1;
                let pressure = vm.create_object().unwrap();
                vm.define_property(&pressure, "temporary", JsValue::string("x".repeat(132_000)))
                    .unwrap();
            }
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
    assert!(yields > 0);
    assert!(vm.stats().collections > initial);
}

#[test]
fn method_fuel_exhaustion_remains_fatal_across_callbacks_and_yields() {
    for operation in [
        "a.map(poison)",
        "a.filter(poison)",
        "a.sort(poison)",
        "a.join({toString:poison})",
        "Uint8Array.from(a,poison)",
        "Uint8Array.of({valueOf:poison})",
    ] {
        let source = format!(
            "var a=new Uint8Array([3,1,2]),caught=false,finalized=false;function poison(){{while(true){{}}}}try{{{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 50_000,
                ..JsLimits::default()
            },
        );
        assert!(
            matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("fuel")),
            "{operation}"
        );
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    }
}

#[test]
fn cancellation_during_sort_prevents_writeback_and_recovery() {
    let mut vm = runtime(
        "var a=new Uint8Array([3,1,2]),entered=false,caught=false,finalized=false;try{a.sort(function(){entered=true;while(true){}});}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm.get_global("entered") == JsValue::Boolean(true) {
            break;
        }
    }
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    let instructions = vm.stats().instructions;
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.stats().instructions, instructions);
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    let array = vm.get_global("a");
    for (index, number) in [("0", 3.0), ("1", 1.0), ("2", 2.0)] {
        assert_eq!(
            vm.read_property(&array, index, &mut JsEmptyHost).unwrap(),
            JsValue::Number(number)
        );
    }
}

#[test]
fn from_private_list_and_join_string_respect_heap_budget() {
    for operation in [
        "Uint8Array.from({[Symbol.iterator]:function(){return {next:function(){return {done:false,value:'x'.repeat(10000)};}};}})",
        "new Uint8Array(1024).join('x'.repeat(4096))",
    ] {
        let source = format!(
            "var caught=false,finalized=false;try{{{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                heap_bytes: 2 * 1024 * 1024,
                ..JsLimits::default()
            },
        );
        assert!(
            matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("heap")),
            "{operation}"
        );
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
        assert!(vm.stats().owned_heap_bytes <= 2 * 1024 * 1024);
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    }
}
