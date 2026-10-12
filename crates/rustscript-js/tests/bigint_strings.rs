use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn group(name: &str) {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/js-bigint-strings.json"
    ))
    .unwrap();
    let mut count = 0;
    for case in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| case["group"] == name)
    {
        count += 1;
        let guards = case["guards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| format!("typeof ({})==='function'", g.as_str().unwrap()))
            .collect::<Vec<_>>()
            .join(" && ");
        let source = format!(
            "{}\nresult=result===true && ({});",
            case["source"].as_str().unwrap(),
            guards
        );
        let program = compile(
            "fixture:bigint-strings.js",
            &source,
            SourceTrust::TrustedFixture,
        )
        .unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        let mut vm = JsRuntime::new(JsLimits::default());
        vm.install(program).unwrap();
        while vm
            .run(&mut JsEmptyHost)
            .unwrap_or_else(|e| panic!("{}: {}", case["name"], vm.describe_error(&e)))
            == JsRunResult::Yielded
        {}
        assert_eq!(
            vm.get_global("result"),
            JsValue::Boolean(true),
            "{}",
            case["name"]
        );
        assert_eq!(vm.unsupported_operations(), 0, "{}", case["name"]);
    }
    assert!(count > 0);
}
#[test]
fn receivers() {
    group("receiver");
}
#[test]
fn search_order() {
    group("search");
}
#[test]
fn concat_order() {
    group("concat");
}
#[test]
fn regexp_exec_protocol() {
    group("regexp");
}
#[test]
fn string_inputs() {
    group("input");
}
