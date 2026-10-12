use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-collections-iterators.json");

fn check_group(group: &str) {
    let fixture: serde_json::Value = serde_json::from_str(CASES).unwrap();
    let mut count = 0;
    for case in fixture["cases"].as_array().unwrap() {
        if case["group"] != group {
            continue;
        }
        count += 1;
        // Presence checks prevent absent methods from satisfying TypeError cases.
        let guards = case["guards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| format!("typeof ({})==='function'", v.as_str().unwrap()))
            .collect::<Vec<_>>()
            .join(" && ");
        let source = format!(
            "{}\nresult=result===true && ({});",
            case["source"].as_str().unwrap(),
            guards
        );
        let program = compile(
            "fixture:collections-iterators.js",
            &source,
            SourceTrust::TrustedFixture,
        )
        .unwrap_or_else(|e| panic!("{}: {e}\n{source}", case["name"]));
        let mut vm = JsRuntime::new(JsLimits::default());
        vm.install(program).unwrap();
        loop {
            let state = vm.run(&mut JsEmptyHost).unwrap_or_else(|e| {
                panic!("{}: {}\n{source}", case["name"], vm.describe_error(&e))
            });
            if state == JsRunResult::Idle {
                break;
            }
        }
        assert_eq!(
            vm.get_global("result"),
            JsValue::Boolean(true),
            "{}\n{source}",
            case["name"]
        );
        assert_eq!(vm.unsupported_operations(), 0, "{}", case["name"]);
    }
    assert!(count > 0, "unknown case group {group}");
}

#[test]
fn map_identity_order_mutation_and_constructors() {
    check_group("map");
}
#[test]
fn map_grouping_and_iterator_cleanup() {
    check_group("group");
}
#[test]
fn set_identity_order_and_live_iteration() {
    check_group("set");
}
#[test]
fn set_like_protocols_and_algebra() {
    check_group("algebra");
}
#[test]
fn iterator_constructor_and_wrappers() {
    check_group("iterator");
}
#[test]
fn lazy_helpers_and_completion_precedence() {
    check_group("lazy");
}
#[test]
fn flattening_and_nested_iterator_cleanup() {
    check_group("flatmap");
}
#[test]
fn consumers_and_early_completion() {
    check_group("consumers");
}
#[test]
fn intrinsic_metadata_aliases_and_brands() {
    check_group("metadata");
}

#[test]
fn endless_collection_and_iterator_work_yields_and_cannot_catch_termination() {
    for source in [
        "var entered=false,caught=false;try{new Map({[Symbol.iterator]:function(){return {next:function(){entered=true;return {value:[1,2],done:false};}};}});}catch(e){caught=true;}",
        "var entered=false,caught=false,s=new Set([0]);try{s.forEach(function(v){entered=true;s.add(v+1);});}catch(e){caught=true;}",
        "var entered=false,caught=false;try{Iterator.from({next:function(){entered=true;return {value:1,done:false};}}).filter(function(){return false;}).next();}catch(e){caught=true;}",
    ] {
        let program = compile(
            "fixture:collection-resource.js",
            source,
            SourceTrust::TrustedFixture,
        )
        .unwrap();
        let mut vm = JsRuntime::new(JsLimits {
            fuel: 100_000,
            ..JsLimits::default()
        });
        vm.install(program).unwrap();
        let mut yielded = false;
        loop {
            match vm.run(&mut JsEmptyHost) {
                Ok(JsRunResult::Yielded) => yielded = true,
                Err(JsError::Resource(_)) => break,
                other => panic!("expected bounded termination, got {other:?}: {source}"),
            }
        }
        assert!(yielded, "{source}");
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true), "{source}");
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false), "{source}");
    }
}
