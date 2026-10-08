use super::*;
use JsInstruction as I;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected an object")
    };
    *id
}

fn run(vm: &mut JsRuntime, callee: JsValue, args: Vec<JsValue>) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, JsValue::Undefined, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}

// Construct through the same verified instruction and intrinsic dispatch as
// authored code. No fabricated TypedView can satisfy these storage assertions.
fn construct(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> JsValue {
    let helper = if let Some(helper) = vm.cached_helper("test:typedExoticConstruct") {
        helper
    } else {
        vm.save_helper(
            "test:typedExoticConstruct".into(),
            vec!["ctor".into(), "a".into(), "b".into(), "c".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "ctor".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "a".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "b".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "c".into(),
                },
                I::Construct {
                    dst: 4,
                    callee: 0,
                    args: vec![1, 2, 3],
                },
                I::Return { value: 4 },
            ],
            5,
        )
        .unwrap()
    };
    let mut values = vec![vm.get_global(name)];
    values.extend(args);
    run(vm, helper, values).unwrap()
}

fn value(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> JsValue {
    let callee = vm.builtin(name).unwrap();
    run(vm, callee, args).unwrap()
}

#[test]
fn canonical_numeric_spellings_include_invalid_indices_without_string_aliases() {
    for (text, expected) in [
        ("0", 0.0),
        ("-0", -0.0),
        ("-1", -1.0),
        ("1.5", 1.5),
        ("NaN", f64::NAN),
        ("Infinity", f64::INFINITY),
        ("-Infinity", f64::NEG_INFINITY),
        ("1e+21", 1e21),
        ("1e-7", 1e-7),
        ("0.000001", 1e-6),
        ("9007199254740992", 9007199254740992.0),
    ] {
        let actual = canonical_index(&pkey(text)).unwrap();
        assert!(
            same_value(&JsValue::Number(actual), &JsValue::Number(expected)),
            "{text}"
        );
    }
    for text in [
        "",
        "01",
        "1.0",
        "+0",
        " 0",
        "1e0",
        "1e21",
        "1e-07",
        "0.0000001",
        "1000000000000000000000",
        "9007199254740993",
    ] {
        assert!(canonical_index(&pkey(text)).is_none(), "{text}");
    }
    assert!(canonical_index(&Key::String(vec![0xD800])).is_none());
    assert!(canonical_index(&Key::Symbol(JsWellKnownSymbol::Iterator.symbol())).is_none());
}

#[test]
fn invalid_numeric_get_has_and_accessor_lookup_stop_at_integer_indexed_prototype() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1.0)]);
    let id = oid(&typed);
    let poison = vm.ordinary().unwrap();
    for name in ["-0", "-1", "1", "1.5", "NaN", "Infinity", "1e+21"] {
        vm.define_accessor(
            oid(&poison),
            pkey(name),
            Some(JsValue::HostFunction("must not read".into())),
            None,
        )
        .unwrap();
    }
    vm.own_set(oid(&poison), pkey("01"), JsValue::Number(17.0))
        .unwrap();
    vm.get_object_mut(id).unwrap().prototype = Some(oid(&poison));
    let child = vm.object(ObjectKind::Ordinary, Some(id)).unwrap();
    for object in [&typed, &child] {
        for name in ["-0", "-1", "1", "1.5", "NaN", "Infinity", "1e+21"] {
            assert_eq!(
                vm.get(object, &pkey(name), &mut JsEmptyHost).unwrap(),
                JsValue::Undefined
            );
            assert!(!vm.has(object, &pkey(name), &mut JsEmptyHost).unwrap());
            assert!(vm.descriptor(oid(object), &pkey(name)).unwrap().is_none());
        }
        assert_eq!(
            vm.get(object, &pkey("01"), &mut JsEmptyHost).unwrap(),
            JsValue::Number(17.0)
        );
    }
}

#[test]
fn distinct_receiver_keeps_original_value_and_invalid_indices_do_not_create_properties() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1.0)]);
    let receiver = vm.object(ObjectKind::Ordinary, Some(oid(&typed))).unwrap();
    let original = vm.ordinary().unwrap();
    vm.own_set(
        oid(&original),
        pkey("valueOf"),
        JsValue::HostFunction("must not coerce".into()),
    )
    .unwrap();
    vm.set_with_throw(
        &receiver,
        pkey("0"),
        original.clone(),
        &mut JsEmptyHost,
        true,
    )
    .unwrap();
    let descriptor = vm
        .own_descriptor(oid(&receiver), &pkey("0"))
        .unwrap()
        .unwrap();
    assert_eq!(descriptor.value, original);
    assert!(descriptor.writable && descriptor.enumerable && descriptor.configurable);
    assert_eq!(
        vm.get(&typed, &pkey("0"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(0.0)
    );
    vm.get_object_mut(oid(&receiver)).unwrap().extensible = false;
    for name in ["1", "-0", "NaN"] {
        vm.set_with_throw(
            &receiver,
            pkey(name),
            original.clone(),
            &mut JsEmptyHost,
            true,
        )
        .unwrap();
        assert!(
            vm.own_descriptor(oid(&receiver), &pkey(name))
                .unwrap()
                .is_none()
        );
    }
    let super_receiver = vm.ordinary().unwrap();
    // SuperSet may suspend through the shared receiver-aware setter. Dispatch
    // the actual instruction in queued jobs and finish it before reading slots.
    let super_set = vm
        .save_helper(
            "test:typedExoticSuperSet".into(),
            vec![
                "base".into(),
                "receiver".into(),
                "key".into(),
                "value".into(),
            ],
            vec![
                I::GetName {
                    dst: 0,
                    name: "base".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "receiver".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "key".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "value".into(),
                },
                I::SuperSet {
                    base: 0,
                    receiver: 1,
                    key: 2,
                    value: 3,
                },
                I::Return { value: 3 },
            ],
            4,
        )
        .unwrap();
    for name in ["0", "1"] {
        run(
            &mut vm,
            super_set.clone(),
            vec![
                typed.clone(),
                super_receiver.clone(),
                JsValue::string(name),
                original.clone(),
            ],
        )
        .unwrap();
    }
    assert_eq!(
        vm.own_descriptor(oid(&super_receiver), &pkey("0"))
            .unwrap()
            .unwrap()
            .value,
        original
    );
    assert!(
        vm.own_descriptor(oid(&super_receiver), &pkey("1"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn normalized_descriptor_rejects_before_value_conversion_and_preserves_absent_flags() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1.0)]);
    let symbol = JsValue::Symbol(JsWellKnownSymbol::Iterator.symbol());
    for name in ["1", "-0"] {
        let descriptor = vm.ordinary().unwrap();
        vm.own_set(oid(&descriptor), pkey("value"), symbol.clone())
            .unwrap();
        assert!(
            matches!(vm.typed_define_descriptor(typed.clone(), &pkey(name), descriptor,
            None, &mut JsEmptyHost), Err(Fault::Native(error)) if error.name == "TypeError"
                && error.message.contains("invalid typed-array"))
        );
    }
    for field in ["configurable", "enumerable", "writable", "get", "set"] {
        let descriptor = vm.ordinary().unwrap();
        vm.own_set(oid(&descriptor), pkey("value"), symbol.clone())
            .unwrap();
        let flag = if field == "get" || field == "set" {
            JsValue::Undefined
        } else {
            JsValue::Boolean(false)
        };
        vm.own_set(oid(&descriptor), pkey(field), flag).unwrap();
        assert!(
            matches!(vm.typed_define_descriptor(typed.clone(), &pkey("0"), descriptor,
            None, &mut JsEmptyHost), Err(Fault::Native(error)) if error.name == "TypeError")
        );
    }
    let descriptor = vm.ordinary().unwrap();
    vm.own_set(oid(&descriptor), pkey("value"), JsValue::Number(258.0))
        .unwrap();
    assert!(matches!(
        vm.typed_define_descriptor(
            typed.clone(),
            &pkey("0"),
            descriptor,
            None,
            &mut JsEmptyHost
        )
        .unwrap(),
        Some(InvocationResult::Value(_))
    ));
    let actual = vm.own_descriptor(oid(&typed), &pkey("0")).unwrap().unwrap();
    assert_eq!(actual.value, JsValue::Number(2.0));
    assert!(actual.writable && actual.enumerable && actual.configurable && !actual.accessor);
}

#[test]
fn same_receiver_conversion_precedes_invalid_index_and_detached_checks() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1.0)]);
    let symbol = JsValue::Symbol(JsWellKnownSymbol::Iterator.symbol());
    for name in ["1", "-0", "NaN"] {
        assert!(
            matches!(vm.set_with_throw(&typed, pkey(name), symbol.clone(), &mut JsEmptyHost, true),
            Err(Fault::Native(error)) if error.name == "TypeError")
        );
        vm.set_with_throw(
            &typed,
            pkey(name),
            JsValue::Number(42.0),
            &mut JsEmptyHost,
            true,
        )
        .unwrap();
    }
    let buffer = vm.typed_view(oid(&typed)).unwrap().unwrap().buffer;
    let detacher = vm.create_array_buffer_detacher().unwrap();
    let root = vm.retain(typed.clone());
    run(&mut vm, detacher, vec![JsValue::Object(buffer)]).unwrap();
    assert!(
        matches!(vm.set_with_throw(&typed, pkey("0"), symbol, &mut JsEmptyHost, true),
        Err(Fault::Native(error)) if error.name == "TypeError")
    );
    vm.set_with_throw(
        &typed,
        pkey("0"),
        JsValue::Number(42.0),
        &mut JsEmptyHost,
        true,
    )
    .unwrap();
    assert!(
        vm.own_descriptor(oid(&typed), &pkey("0"))
            .unwrap()
            .is_none()
    );
    vm.release(root);
}

#[test]
fn virtual_descriptors_are_visible_to_object_utilities_and_sealing_fails_after_prevention() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(2.0)]);
    vm.define_global("typed", typed.clone());
    vm.typed_write_number(oid(&typed), 0.0, 42.0).unwrap();
    assert_eq!(
        value(
            &mut vm,
            "Object.hasOwn",
            vec![typed.clone(), JsValue::string("0")]
        ),
        JsValue::Boolean(true)
    );
    assert_eq!(
        value(
            &mut vm,
            "Object.hasOwn",
            vec![typed.clone(), JsValue::string("2")]
        ),
        JsValue::Boolean(false)
    );
    let descriptors = value(
        &mut vm,
        "Object.getOwnPropertyDescriptors",
        vec![typed.clone()],
    );
    let descriptor = vm.get(&descriptors, &pkey("0"), &mut JsEmptyHost).unwrap();
    assert_eq!(
        vm.get(&descriptor, &pkey("value"), &mut JsEmptyHost)
            .unwrap(),
        JsValue::Number(42.0)
    );
    for flag in ["writable", "enumerable", "configurable"] {
        assert_eq!(
            vm.get(&descriptor, &pkey(flag), &mut JsEmptyHost).unwrap(),
            JsValue::Boolean(true)
        );
    }
    let keys = vm.own_keys(oid(&typed)).unwrap();
    assert_eq!(keys, vec![(pkey("0"), true), (pkey("1"), true)]);
    assert!(!vm.delete(&typed, &pkey("0"), &mut JsEmptyHost).unwrap());
    assert!(vm.delete(&typed, &pkey("2"), &mut JsEmptyHost).unwrap());
    for operation in ["Object.seal", "Object.freeze"] {
        assert!(
            matches!(vm.call_builtin(operation, JsValue::Undefined, vec![typed.clone()], None,
            false, &mut JsEmptyHost), Err(Fault::Native(error)) if error.name == "TypeError")
        );
        assert!(!vm.get_object(oid(&typed)).unwrap().extensible);
        assert!(
            vm.own_descriptor(oid(&typed), &pkey("0"))
                .unwrap()
                .unwrap()
                .configurable
        );
    }
    assert_eq!(
        value(&mut vm, "Object.isSealed", vec![typed.clone()]),
        JsValue::Boolean(false)
    );
    assert_eq!(
        value(&mut vm, "Object.isFrozen", vec![typed]),
        JsValue::Boolean(false)
    );
}

#[test]
fn a_sole_typed_view_roots_shared_buffer_storage_and_releases_it_on_final_drop() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let warm = construct(&mut vm, "Uint8Array", vec![JsValue::Number(0.0)]);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(vm.get_object(oid(&warm)).is_err());
    let baseline = vm.stats.owned_heap_bytes;
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(8193.0)]);
    let id = oid(&typed);
    let view = vm.typed_view(id).unwrap().unwrap();
    vm.typed_write_number(id, 8192.0, 42.0).unwrap();
    let root = vm.retain(typed);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    let capacity = vm
        .buffer(view.buffer)
        .unwrap()
        .data
        .as_ref()
        .unwrap()
        .capacity();
    assert!(vm.stats.owned_heap_bytes >= baseline + capacity);
    assert_eq!(vm.typed_read(view, 8192).unwrap(), 42.0);
    assert_eq!(
        vm.get_object(id).unwrap().properties.len(),
        0,
        "indices must not allocate Property entries"
    );
    vm.release(root);
    vm.collect();
    assert!(vm.get_object(id).is_err());
    assert!(vm.get_object(view.buffer).is_err());
    assert_eq!(vm.stats.owned_heap_bytes, baseline);
}

#[test]
fn typed_expando_spare_capacity_survives_gc_recount() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(4.0)]);
    let id = oid(&typed);
    vm.define_global("typed", typed);
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    for index in 0..5 {
        vm.own_set(
            id,
            pkey(&format!("p{index}")),
            JsValue::Number(index as f64),
        )
        .unwrap();
    }
    let properties = &vm.get_object(id).unwrap().properties;
    assert!(properties.capacity() > properties.len());
    let buffer_bytes = properties.capacity() * std::mem::size_of::<Property>();
    vm.collect();
    assert!(
        vm.stats.owned_heap_bytes >= before + buffer_bytes,
        "spare Property vector capacity must remain owned after recount"
    );
    for index in 0..5 {
        assert_eq!(
            vm.own_descriptor(id, &pkey(&format!("p{index}")))
                .unwrap()
                .unwrap()
                .value,
            JsValue::Number(index as f64)
        );
    }
}

#[test]
fn virtual_own_key_materialization_is_admitted_before_large_output_allocation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(8192.0)]);
    vm.define_global("typed", typed.clone());
    vm.collect();
    let view = vm.typed_view(oid(&typed)).unwrap().unwrap();
    let capacity = vm
        .buffer(view.buffer)
        .unwrap()
        .data
        .as_ref()
        .unwrap()
        .capacity();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1024;
    assert!(matches!(
        vm.own_keys(oid(&typed)),
        Err(JsError::Resource(_))
    ));
    assert_eq!(
        vm.buffer(view.buffer)
            .unwrap()
            .data
            .as_ref()
            .unwrap()
            .capacity(),
        capacity
    );
    assert!(vm.get_object(oid(&typed)).unwrap().properties.is_empty());
}

struct RepeatingTypedSource {
    payload: JsValue,
    next_calls: usize,
    return_reads: usize,
    return_calls: usize,
}

impl JsHost for RepeatingTypedSource {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        assert!(args.is_empty());
        match name {
            "typed-test-iterator" => {
                assert_eq!(*this, JsValue::HostObject(1));
                Ok(JsValue::HostObject(2))
            }
            "typed-test-next" => {
                assert_eq!(*this, JsValue::HostObject(2));
                self.next_calls += 1;
                Ok(JsValue::HostObject(3))
            }
            "typed-test-return" => {
                self.return_calls += 1;
                Ok(JsValue::HostObject(3))
            }
            _ => panic!("unexpected host call {name}"),
        }
    }

    fn get(&mut self, object: u64, name: &[u16]) -> Result<JsValue, JsException> {
        match (object, String::from_utf16(name).unwrap().as_str()) {
            (2, "next") => Ok(JsValue::HostFunction("typed-test-next".into())),
            (2, "return") => {
                self.return_reads += 1;
                Ok(JsValue::HostFunction("typed-test-return".into()))
            }
            (3, "done") => Ok(JsValue::Boolean(false)),
            (3, "value") => Ok(self.payload.clone()),
            _ => Ok(JsValue::Undefined),
        }
    }

    fn get_key(&mut self, object: u64, property: &Key) -> Result<JsValue, JsException> {
        if object == 1 && *property == Key::Symbol(JsWellKnownSymbol::Iterator.symbol()) {
            return Ok(JsValue::HostFunction("typed-test-iterator".into()));
        }
        match property.as_string() {
            Some(name) => self.get(object, name),
            None => Ok(JsValue::Undefined),
        }
    }
}

fn accumulating_constructor() -> (JsRuntime, RepeatingTypedSource, u64) {
    let mut vm = JsRuntime::new(JsLimits::default());
    construct(&mut vm, "Uint8Array", vec![JsValue::Number(0.0)]);
    let helper = vm.cached_helper("test:typedExoticConstruct").unwrap();
    let constructor = vm.get_global("Uint8Array");
    vm.enqueue_call(
        helper,
        JsValue::Undefined,
        vec![constructor, JsValue::HostObject(1)],
    )
    .unwrap();
    let mut host = RepeatingTypedSource {
        payload: JsValue::utf16(vec![49; 512]),
        next_calls: 0,
        return_reads: 0,
        return_calls: 0,
    };
    for _ in 0..64 {
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
        if let Some(list) = vm.frames.iter().find_map(|frame| frame.typed_list) {
            let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
                panic!("constructor owner must point to a private argument List")
            };
            if state.heap_bytes() > std::mem::size_of::<arguments_list::ArgumentList>() {
                assert!(host.next_calls > 0);
                return (vm, host, list);
            }
        }
    }
    panic!("constructor did not retain an iterable payload within bounded VM slices")
}

fn assert_constructor_list_released(vm: &mut JsRuntime, list: u64) {
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("private List should still exist until collection")
    };
    // Inspect real retained storage before GC, rather than relying on a lower
    // accounting counter. Both element backing and cached payload must be gone.
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert!(vm.frames.is_empty());
    vm.collect();
    assert!(vm.get_object(list).is_err());
}

#[test]
fn cancelling_actual_iterable_construction_releases_private_list_backing_and_payload() {
    let (mut vm, mut host, list) = accumulating_constructor();
    let calls = host.next_calls;
    vm.cancel();
    assert_constructor_list_released(&mut vm, list);
    assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Idle);
    assert_eq!(host.next_calls, calls);
    assert_eq!(host.return_reads, 0);
    assert_eq!(host.return_calls, 0);
}

#[test]
fn fatal_heap_during_actual_iterable_construction_releases_private_list_storage() {
    let (mut vm, mut host, list) = accumulating_constructor();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1024;
    let mut failed = false;
    for _ in 0..64 {
        match vm.run(&mut host) {
            Err(JsError::Resource(reason)) => {
                assert!(reason.contains("heap"), "{reason}");
                failed = true;
                break;
            }
            Ok(JsRunResult::Yielded) => {}
            other => panic!("expected bounded heap failure, got {other:?}"),
        }
    }
    assert!(
        failed,
        "retained iterator input must exhaust the bounded heap"
    );
    assert_constructor_list_released(&mut vm, list);
    let calls = host.next_calls;
    assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Idle);
    assert_eq!(host.next_calls, calls);
    assert_eq!(host.return_reads, 0);
    assert_eq!(host.return_calls, 0);
}
