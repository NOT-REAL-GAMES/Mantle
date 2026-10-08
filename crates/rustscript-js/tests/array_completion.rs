use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-array-completion.json");

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:array-completion.js",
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
fn at_observable_semantics() {
    check_group("at");
}

#[test]
fn copy_within_observable_semantics() {
    check_group("copyWithin");
}

#[test]
fn fill_observable_semantics() {
    check_group("fill");
}

#[test]
fn find_observable_semantics() {
    check_group("find");
}

#[test]
fn find_index_observable_semantics() {
    check_group("findIndex");
}

#[test]
fn find_last_observable_semantics() {
    check_group("findLast");
}

#[test]
fn find_last_index_observable_semantics() {
    check_group("findLastIndex");
}

#[test]
fn flat_observable_semantics() {
    check_group("flat");
}

#[test]
fn flat_map_observable_semantics() {
    check_group("flatMap");
}

#[test]
fn metadata_observable_semantics() {
    check_group("metadata");
}

#[test]
fn object_locale_observable_semantics() {
    check_group("objectLocale");
}

#[test]
fn of_observable_semantics() {
    check_group("of");
}

#[test]
fn to_locale_string_observable_semantics() {
    check_group("toLocaleString");
}

#[test]
fn to_reversed_observable_semantics() {
    check_group("toReversed");
}

#[test]
fn to_sorted_observable_semantics() {
    check_group("toSorted");
}

#[test]
fn to_spliced_observable_semantics() {
    check_group("toSpliced");
}

#[test]
fn unscopables_observable_semantics() {
    check_group("unscopables");
}

#[test]
fn with_observable_semantics() {
    check_group("with");
}

#[test]
fn cyclic_flattening_is_a_fatal_bounded_resource_error() {
    let mut vm = runtime(
        "var result=false; var a=[]; a[0]=a; try { a.flat(Infinity); } catch(e) { result=true; }",
        JsLimits {
            fuel: 50_000,
            ..JsLimits::default()
        },
    );
    let error = finish(&mut vm).expect_err("recursive flattening must terminate");
    assert!(matches!(error, JsError::Resource(_)), "{error:?}");
    assert_eq!(vm.get_global("result"), JsValue::Boolean(false));
}

#[test]
fn huge_logical_fill_cannot_escape_instruction_budget() {
    let mut vm = runtime(
        "var result=false; try { Array.prototype.fill.call({length:9007199254740991}, 1); } catch(e) { result=true; }",
        JsLimits {
            fuel: 40_000,
            ..JsLimits::default()
        },
    );
    let error = finish(&mut vm).expect_err("large logical length must remain bounded");
    assert!(matches!(error, JsError::Resource(_)), "{error:?}");
    assert_eq!(vm.get_global("result"), JsValue::Boolean(false));
}

#[test]
fn dense_copy_admission_remains_bounded_and_uncatchable() {
    let mut vm = runtime(
        "var result=false; try { new Array(100000).toSorted(); } catch(e) { result=true; }",
        JsLimits {
            heap_bytes: 2 * 1024 * 1024,
            ..JsLimits::default()
        },
    );
    let error = finish(&mut vm).expect_err("dense copy must respect the heap limit");
    assert!(matches!(error, JsError::Resource(_)), "{error:?}");
    assert_eq!(vm.get_global("result"), JsValue::Boolean(false));
}

#[test]
fn deeply_nested_flattening_uses_bounded_vm_state() {
    let mut vm = runtime(
        "var a=[7]; for(var i=0;i<1200;i++){a=[a];} var b=a.flat(Infinity); var result=b.length===1 && b[0]===7;",
        JsLimits::default(),
    );
    finish(&mut vm).unwrap();
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
