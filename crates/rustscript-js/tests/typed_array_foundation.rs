use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

const CASES: &str = include_str!("../../../tests/fixtures/js-typed-array-foundation.json");

fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(
        "fixture:typed-array-foundation.js",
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
        let prelude = if case["modern"].as_bool().unwrap() {
            "preludeModern"
        } else {
            "preludeFixed"
        };
        // Keep the case's directive prologue first. The appended brand/index
        // control prevents an absent API's incidental TypeError from passing.
        let source = format!(
            "{}\n{}",
            case["source"].as_str().unwrap(),
            data[prelude].as_str().unwrap()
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
fn all_ten_number_families_share_storage_and_metadata_contracts() {
    check_group("families");
}
#[test]
fn constructor_overloads_follow_observable_specification_order() {
    check_group("constructors");
}
#[test]
fn numeric_storage_conversions_and_same_type_bit_copy() {
    check_group("numeric");
}
#[test]
fn integer_indexed_properties_reflection_and_receiver_semantics() {
    check_group("properties");
}
#[test]
fn integrity_levels_use_virtual_elements_and_buffer_resizability() {
    check_group("integrity");
}
#[test]
fn shared_accessors_and_tags_check_actual_internal_slots() {
    check_group("accessors");
}
#[test]
fn resize_detach_and_coercion_reentrancy_follow_live_bounds() {
    check_group("resizable");
}
#[test]
fn constructor_values_resume_through_native_yields() {
    check_group("yielding");
}

#[test]
fn view_only_buffer_roots_and_constructor_lists_survive_collection() {
    let source = r#"
var t=(function(){return new Uint16Array(3);})();t[0]=42;
var n=0, source={[Symbol.iterator]:function(){return {next:function(){for(var i=0;i<1400;i++){}return n++===2?{done:true}:{done:false,value:{valueOf:function(){for(var j=0;j<1400;j++){}return t[0];}}};}};}}, out=new Uint8Array(source);
for(var k=0;k<2000;k++){}var result=t[0]===42 && out[0]===42 && out[1]===42 && out.buffer.byteLength===2;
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
                let temporary = vm.create_object().unwrap();
                vm.define_property(&temporary, "pressure", JsValue::string("x".repeat(132_000)))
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
fn storage_and_temporary_iterator_list_exhaustion_are_fatal() {
    for operation in [
        "new Float64Array(1024*1024)",
        "new Uint8Array({[Symbol.iterator]:function(){return {next:function(){return {done:false,value:'x'.repeat(10000)};}};}})",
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
            matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("heap"))
        );
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
        assert!(
            vm.stats().owned_heap_bytes <= 2 * 1024 * 1024,
            "{operation}: {:?}",
            vm.stats()
        );
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    }
}

#[test]
fn fatal_work_does_not_run_guest_recovery_or_reset_on_yields() {
    for operation in [
        "new Uint8Array({length:1,0:poison})",
        "new Uint8Array({[Symbol.iterator]:function(){return {next:function(){return {done:false,value:1};}};}})",
        "t[0]=poison",
        "Object.defineProperty(t,'0',{value:poison})",
    ] {
        let source = format!(
            "var t=new Uint8Array(1),caught=false,finalized=false,poison={{valueOf:function(){{while(true){{}}}}}};try{{{operation};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 50_000,
                ..JsLimits::default()
            },
        );
        assert!(
            matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("fuel"))
        );
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    }
}

#[test]
fn cancellation_during_coercion_does_not_commit_a_write() {
    let mut vm = runtime(
        "var t=new Uint8Array([42]),entered=false,caught=false,finalized=false;try{t[0]={valueOf:function(){entered=true;while(true){}}};}catch(e){caught=true;}finally{finalized=true;}",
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
    let array = vm.get_global("t");
    assert_eq!(
        vm.read_property(&array, "0", &mut JsEmptyHost).unwrap(),
        JsValue::Number(42.0)
    );
}

#[test]
fn large_same_and_cross_type_copies_are_bounded_and_keep_tail_values() {
    let mut vm = runtime(
        "var a=new Uint8Array(65536);a[0]=7;a[65535]=255;var b=new Uint8Array(a),c=new Uint16Array(a);var result=b[0]===7 && b[65535]===255 && c[65535]===255 && c.byteLength===131072 && b.buffer!==a.buffer;",
        JsLimits::default(),
    );
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.stats().yields > 0);
    assert_eq!(vm.unsupported_operations(), 0);
}
