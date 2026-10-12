use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-bigint.json");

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
        let program = compile("fixture:bigint.js", &source, SourceTrust::TrustedFixture)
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
fn bigint_parse() {
    check_group("parse");
}
#[test]
fn bigint_arithmetic() {
    check_group("arithmetic");
}
#[test]
fn bigint_compare() {
    check_group("compare");
}
#[test]
fn bigint_conversion() {
    check_group("conversion");
}
#[test]
fn bigint_truncate() {
    check_group("truncate");
}
#[test]
fn bigint_binary() {
    check_group("binary");
}
#[test]
fn bigint_integration() {
    check_group("integration");
}
#[test]
fn bigint_metadata() {
    check_group("metadata");
}
