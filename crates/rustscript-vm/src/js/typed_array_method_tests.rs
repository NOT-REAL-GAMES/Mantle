use super::*;
use JsInstruction as I;

fn owner_frame(vm: &mut JsRuntime) -> JsValue {
    let helper = vm
        .save_helper(
            "test:typedMethodOwner".into(),
            vec![],
            vec![
                I::Constant {
                    dst: 0,
                    value: JsConstant::Undefined,
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    assert!(matches!(
        vm.invoke(
            helper,
            JsValue::Undefined,
            vec![],
            None,
            false,
            &mut JsEmptyHost
        )
        .unwrap(),
        InvocationResult::Frame
    ));
    vm.method_scratch_new().unwrap()
}
fn assert_empty(vm: &JsRuntime, state: &JsValue) {
    let s = vm.method_scratch(state).unwrap();
    assert!(s.values.is_empty() && s.merge.is_empty() && s.bytes.is_empty() && s.output.is_empty());
    assert_eq!(s.heap_bytes(), std::mem::size_of::<TypedMethodScratch>());
}
fn scratch_with_sole_payloads(vm: &mut JsRuntime) -> (JsValue, u64) {
    let state = owner_frame(vm);
    let object = vm.ordinary().unwrap();
    let id = oid(&object).unwrap();
    vm.method_store(&state, false, 0, object).unwrap();
    vm.method_store(&state, true, 0, JsValue::utf16(vec![0xD800; 1000]))
        .unwrap();
    let text = JsValue::utf16(vec![0xDC00; 1000]);
    assert_eq!(vm.method_append_text(&state, &text, 0).unwrap(), 1000);
    (state, id)
}
#[test]
fn every_method_template_is_verified_and_cached_without_duplicate_programs() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for name in [
        "at",
        "copyWithin",
        "every",
        "fill",
        "filter",
        "find",
        "findIndex",
        "findLast",
        "findLastIndex",
        "forEach",
        "includes",
        "indexOf",
        "join",
        "lastIndexOf",
        "map",
        "reduce",
        "reduceRight",
        "reverse",
        "set",
        "slice",
        "some",
        "sort",
        "subarray",
        "toLocaleString",
        "toReversed",
        "toSorted",
        "with",
    ] {
        let a = vm.typed_method_helper(name).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.typed_method_helper(name).unwrap(), a);
        assert_eq!(vm.programs.len(), count);
    }
}
#[test]
fn frame_owned_method_scratch_traces_sole_values_and_spare_capacity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (state, id) = scratch_with_sole_payloads(&mut vm);
    let retained = vm.method_scratch(&state).unwrap().heap_bytes();
    vm.collect();
    assert!(vm.get_object(id).is_ok());
    assert_eq!(
        vm.method_read(&state, false, 0).unwrap(),
        JsValue::Object(id)
    );
    assert_eq!(vm.method_scratch(&state).unwrap().heap_bytes(), retained);
    assert!(vm.stats.owned_heap_bytes >= retained);
    vm.finish_return(JsValue::Undefined).unwrap();
    assert_empty(&vm, &state);
    vm.collect();
    assert!(vm.get_object(id).is_err());
    assert!(vm.get_object(oid(&state).unwrap()).is_err());
}
#[test]
fn cancel_and_throw_release_actual_scratch_vectors_without_guest_finally() {
    for cancel in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (state, _) = scratch_with_sole_payloads(&mut vm);
        if cancel {
            vm.cancel();
        } else {
            assert!(
                vm.resume_completion(Completion::Throw {
                    value: JsValue::Number(42.0),
                    source_url: "fixture:typed-method".into(),
                    location: JsLocation::default()
                })
                .is_err()
            );
        }
        assert!(vm.frames.is_empty());
        assert_empty(&vm, &state);
        assert!(vm.deferred_fault.is_none());
    }
}
#[test]
fn scratch_growth_fails_before_allocation_and_cancel_reclaims_existing_payload() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (state, _) = scratch_with_sole_payloads(&mut vm);
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    let capacity = vm.method_scratch(&state).unwrap().output.capacity();
    vm.limits.heap_bytes = before + 1024;
    assert!(
        matches!(vm.method_append_text(&state,&JsValue::utf16(vec![65;4096]),0),Err(JsError::Resource(message)) if message.contains("heap"))
    );
    assert_eq!(
        vm.method_scratch(&state).unwrap().output.capacity(),
        capacity
    );
    assert_eq!(vm.stats.owned_heap_bytes, before);
    vm.cancel();
    assert_empty(&vm, &state);
}
#[test]
fn fuel_failure_before_scratch_reallocation_does_not_leave_admission_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let state = owner_frame(&mut vm);
    for n in 0..4 {
        vm.method_store(&state, false, n, JsValue::Number(n as f64))
            .unwrap();
    }
    let capacity = vm.method_scratch(&state).unwrap().values.capacity();
    for n in 4..capacity {
        vm.method_store(&state, false, n, JsValue::Number(n as f64))
            .unwrap();
    }
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    let bytes = vm.method_scratch(&state).unwrap().heap_bytes();
    vm.job_fuel = vm.limits.fuel - 1;
    assert!(
        matches!(vm.method_store(&state,false,capacity,JsValue::Number(4.0)),Err(JsError::Resource(message)) if message.contains("fuel"))
    );
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.method_scratch(&state).unwrap().heap_bytes(), bytes);
    vm.cancel();
    assert_empty(&vm, &state);
}
#[test]
fn joined_output_preserves_utf16_and_admits_arc_overlap_before_conversion() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let state = owner_frame(&mut vm);
    let text = JsValue::utf16(vec![0xD800, 0, 0xDC00, 65]);
    vm.method_append_text(&state, &text, 0).unwrap();
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = before + 1;
    assert!(
        matches!(vm.method_finish_text(&state),Err(JsError::Resource(message)) if message.contains("heap"))
    );
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.method_scratch(&state).unwrap().output.len(), 4);
    vm.limits.heap_bytes = JsLimits::default().heap_bytes;
    assert_eq!(vm.method_finish_text(&state).unwrap(), text);
    assert!(vm.method_scratch(&state).unwrap().output.is_empty());
    vm.finish_return(JsValue::Undefined).unwrap();
    assert_empty(&vm, &state);
}
