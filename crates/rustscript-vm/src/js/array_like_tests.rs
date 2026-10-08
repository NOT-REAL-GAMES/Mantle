use super::*;

fn object_id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("test object expected")
    };
    *id
}
fn invoke(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    let function = vm.builtin(name).unwrap();
    vm.enqueue_call(function, this, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn array_like(vm: &mut JsRuntime, length: f64) -> JsValue {
    let object = vm.ordinary().unwrap();
    vm.own_set(object_id(&object), key("length"), JsValue::Number(length))
        .unwrap();
    vm.retain(object.clone());
    object
}
#[test]
fn modern_length_normalization_keeps_full_safe_integer_range() {
    for (number, expected) in [
        (f64::NAN, 0),
        (-1.5, 0),
        (-0.0, 0),
        (f64::NEG_INFINITY, 0),
        (0.9, 0),
        (1.9, 1),
        (4_294_967_297.0, 4_294_967_297),
        (MAX_LENGTH as f64, MAX_LENGTH),
        (f64::INFINITY, MAX_LENGTH),
        (f64::MAX, MAX_LENGTH),
    ] {
        assert_eq!(to_length(number), expected, "{number:?}");
    }
}
#[test]
fn sparse_key_parser_recognizes_only_canonical_safe_integer_names() {
    for (text, expected) in [
        ("0", Some(0)),
        ("4294967295", Some(4_294_967_295)),
        ("9007199254740991", Some(MAX_LENGTH)),
        ("9007199254740992", None),
        ("01", None),
        ("-0", None),
        ("1e3", None),
        ("1.0", None),
        ("", None),
        ("99999999999999999", None),
    ] {
        assert_eq!(safe_index(&key(text)), expected, "{text}");
    }
    assert_eq!(safe_index(&[0xd800]), None);
}
#[test]
fn all_new_array_helpers_are_verified_and_reused() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for name in [
        "push", "pop", "shift", "unshift", "join", "toString", "slice", "splice", "concat",
        "includes", "reverse",
    ] {
        let method = format!("Array.prototype.{name}");
        let first = vm.array_like_helper(&method).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.array_like_helper(&method).unwrap(), first);
        assert_eq!(vm.programs.len(), count);
    }
    vm.array_like_helper("Function.prototype.apply").unwrap();
}
#[test]
fn generic_push_and_pop_retain_indices_above_u32() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array_like(&mut vm, MAX_LENGTH as f64 - 1.0);
    assert_eq!(
        invoke(
            &mut vm,
            "Array.prototype.push",
            object.clone(),
            vec![JsValue::string("last")]
        )
        .unwrap(),
        JsValue::Number(MAX_LENGTH as f64)
    );
    assert_eq!(
        vm.get(&object, &pkey("9007199254740990"), &mut JsEmptyHost)
            .unwrap(),
        JsValue::string("last")
    );
    assert_eq!(
        invoke(&mut vm, "Array.prototype.pop", object.clone(), vec![]).unwrap(),
        JsValue::string("last")
    );
    assert!(
        !vm.has(&object, &pkey("9007199254740990"), &mut JsEmptyHost)
            .unwrap()
    );
    assert_eq!(
        vm.get(&object, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(MAX_LENGTH as f64 - 1.0)
    );
}
#[test]
fn generic_growth_rejects_before_own_index_changes() {
    for method in ["push", "unshift"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let object = array_like(&mut vm, MAX_LENGTH as f64);
        let result = invoke(
            &mut vm,
            &format!("Array.prototype.{method}"),
            object.clone(),
            vec![JsValue::Number(1.0)],
        );
        assert!(
            matches!(result, Err(JsError::Exception { .. })),
            "{method}: {result:?}"
        );
        assert_eq!(
            vm.get_object(object_id(&object)).unwrap().properties.len(),
            1
        );
    }
}
#[test]
fn no_argument_mutations_do_not_iterate_a_logical_length() {
    for method in ["push", "unshift"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let object = array_like(&mut vm, f64::INFINITY);
        assert_eq!(
            invoke(
                &mut vm,
                &format!("Array.prototype.{method}"),
                object.clone(),
                vec![]
            )
            .unwrap(),
            JsValue::Number(MAX_LENGTH as f64)
        );
        assert_eq!(
            vm.get(&object, &pkey("length"), &mut JsEmptyHost).unwrap(),
            JsValue::Number(MAX_LENGTH as f64)
        );
        assert!(vm.stats.instructions < 1000);
    }
}
#[test]
fn sparse_tail_slice_has_small_real_allocation_and_exact_properties() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array_like(&mut vm, MAX_LENGTH as f64);
    vm.own_set(
        object_id(&object),
        key("9007199254740990"),
        JsValue::string("end"),
    )
    .unwrap();
    let result = invoke(
        &mut vm,
        "Array.prototype.slice",
        object,
        vec![JsValue::Number(-2.0)],
    )
    .unwrap();
    assert_eq!(
        vm.get(&result, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(2.0)
    );
    assert!(!vm.has(&result, &pkey("0"), &mut JsEmptyHost).unwrap());
    assert_eq!(
        vm.get(&result, &pkey("1"), &mut JsEmptyHost).unwrap(),
        JsValue::string("end")
    );
    assert!(vm.stats.peak_heap_bytes < 1024 * 1024);
}
#[test]
fn real_iteration_still_terminates_by_fuel_without_length_allocation() {
    let mut vm = JsRuntime::new(JsLimits {
        fuel: 2000,
        ..JsLimits::default()
    });
    let object = array_like(&mut vm, MAX_LENGTH as f64);
    let result = invoke(&mut vm, "Array.prototype.shift", object, Vec::new());
    assert!(
        matches!(&result,Err(JsError::Resource(message)) if message.contains("fuel")),
        "{result:?}"
    );
    assert!(vm.stats.instructions > 0);
    assert!(vm.stats.peak_heap_bytes < 1024 * 1024);
}
#[test]
fn cached_operation_is_a_live_accounted_root() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array_like(&mut vm, 0.0);
    invoke(&mut vm, "Array.prototype.push", object.clone(), Vec::new()).unwrap();
    let id = vm.array_like_intrinsic;
    assert_ne!(id, 0);
    vm.collect();
    assert!(matches!(
        vm.get_object(id).unwrap().kind,
        ObjectKind::Builtin(_)
    ));
    invoke(
        &mut vm,
        "Array.prototype.push",
        object,
        vec![JsValue::Number(42.0)],
    )
    .unwrap();
    assert_eq!(vm.array_like_intrinsic, id);
}

#[test]
fn omitted_arguments_never_read_poisoned_array_prototype_indices() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let poison = vm.builtin("ThrowTypeError").unwrap();
    for index in ["0", "1"] {
        vm.define_accessor(vm.array_prototype, key(index), Some(poison.clone()), None)
            .unwrap();
    }
    let object = array_like(&mut vm, 2.0);
    vm.own_set(object_id(&object), key("0"), JsValue::string("a"))
        .unwrap();
    vm.own_set(object_id(&object), key("1"), JsValue::string("b"))
        .unwrap();
    assert_eq!(
        invoke(&mut vm, "Array.prototype.join", object.clone(), vec![]).unwrap(),
        JsValue::string("a,b")
    );
    let copy = invoke(&mut vm, "Array.prototype.slice", object.clone(), vec![]).unwrap();
    assert_eq!(
        vm.get(&copy, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(2.0)
    );
    assert_eq!(
        vm.get(&copy, &pkey("1"), &mut JsEmptyHost).unwrap(),
        JsValue::string("b")
    );
    let removed = invoke(&mut vm, "Array.prototype.splice", object.clone(), vec![]).unwrap();
    assert_eq!(
        vm.get(&removed, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(0.0)
    );
    assert_eq!(
        invoke(&mut vm, "Array.prototype.includes", object, vec![]).unwrap(),
        JsValue::Boolean(false)
    );
    for args in [vec![], vec![JsValue::Null]] {
        let number = vm.get_global("Number");
        assert_eq!(
            invoke(&mut vm, "Function.prototype.apply", number, args).unwrap(),
            JsValue::Number(0.0)
        );
    }
}

#[test]
fn joining_respects_peak_output_storage_and_preserves_utf16() {
    fn pieces(vm: &mut JsRuntime) -> JsValue {
        let list = vm.arguments_new().unwrap();
        vm.arguments_append(&list, JsValue::utf16(vec![0xd800; 1024]))
            .unwrap();
        vm.arguments_append(&list, JsValue::utf16(vec![65; 1024]))
            .unwrap();
        list
    }
    let mut vm = JsRuntime::new(JsLimits::default());
    let list = pieces(&mut vm);
    // Six KiB can hold the final text, but cannot safely construct it while
    // the temporary UTF-16 buffer and already-admitted pieces remain live.
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 6 * 1024;
    let result = vm.call_array_like_intrinsic(
        vec![JsValue::string("joinFinish"), list],
        None,
        &mut JsEmptyHost,
    );
    assert!(
        matches!(result, Err(Fault::Fatal(JsError::Resource(message))) if message.contains("heap"))
    );

    let mut vm = JsRuntime::new(JsLimits::default());
    let list = pieces(&mut vm);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 16 * 1024;
    let result = vm
        .call_array_like_intrinsic(
            vec![JsValue::string("joinFinish"), list.clone()],
            None,
            &mut JsEmptyHost,
        )
        .unwrap();
    let InvocationResult::Value(JsValue::String(text)) = result else {
        panic!("joined text expected")
    };
    assert_eq!(text.len(), 2048);
    assert!(text[..1024].iter().all(|unit| *unit == 0xd800));
    assert!(text[1024..].iter().all(|unit| *unit == 65));
    assert!(matches!(
        vm.arguments_take(&list),
        Err(JsError::Verification(_))
    ));
}
