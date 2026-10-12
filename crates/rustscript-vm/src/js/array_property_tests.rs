use super::*;
use JsInstruction as I;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected test object");
    };
    *id
}
fn get(vm: &mut JsRuntime, object: &JsValue, name: &str) -> JsValue {
    vm.get(object, &pkey(name), &mut JsEmptyHost).unwrap()
}
fn keys(vm: &JsRuntime, object: &JsValue) -> Vec<Key> {
    vm.get_object(oid(object))
        .unwrap()
        .properties
        .iter()
        .map(|p| p.key.clone())
        .collect()
}
fn array(vm: &mut JsRuntime, count: usize) -> JsValue {
    let object = vm
        .array(
            (0..count)
                .map(|i| Some(JsValue::Number(i as f64)))
                .collect(),
        )
        .unwrap();
    vm.retain(object.clone());
    object
}
fn property_operation(
    vm: &mut JsRuntime,
    object: JsValue,
    name: &str,
    value: Option<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let write = value.is_some();
    let helper_name = if write {
        "test:array-property-write"
    } else {
        "test:array-property-read"
    };
    let helper = if let Some(helper) = vm.cached_helper(helper_name) {
        helper
    } else {
        let mut code = vec![
            I::GetName {
                dst: 0,
                name: "object".into(),
            },
            I::GetName {
                dst: 1,
                name: "name".into(),
            },
            I::GetName {
                dst: 2,
                name: "value".into(),
            },
        ];
        if write {
            code.push(I::SetProperty {
                object: 0,
                key: 1,
                value: 2,
            });
        } else {
            code.push(I::GetProperty {
                dst: 2,
                object: 0,
                key: 1,
            });
        }
        code.push(I::Return { value: 2 });
        vm.save_helper(
            helper_name.into(),
            vec!["object".into(), "name".into(), "value".into()],
            code,
            3,
        )
        .unwrap()
    };
    vm.enqueue_call(
        helper,
        JsValue::Undefined,
        vec![
            object,
            JsValue::string(name),
            value.unwrap_or(JsValue::Undefined),
        ],
    )?;
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}

#[test]
fn dense_array_reads_and_replacements_preserve_descriptors_order_and_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array(&mut vm, 1024);
    let original = keys(&vm, &object);
    let capacity = vm.get_object(oid(&object)).unwrap().properties.capacity();
    for index in [0, 1, 17, 1023] {
        let name = index.to_string();
        assert_eq!(get(&mut vm, &object, &name), JsValue::Number(index as f64));
        vm.own_set(oid(&object), pkey(&name), JsValue::Number(42.0))
            .unwrap();
        let property = vm
            .own_descriptor(oid(&object), &pkey(&name))
            .unwrap()
            .unwrap();
        assert_eq!(property.value, JsValue::Number(42.0));
        assert!(
            property.writable && property.enumerable && property.configurable && !property.accessor
        );
    }
    assert_eq!(keys(&vm, &object), original);
    assert_eq!(get(&mut vm, &object, "length"), JsValue::Number(1024.0));
    vm.collect();
    assert_eq!(
        vm.get_object(oid(&object)).unwrap().properties.capacity(),
        capacity
    );
    assert_eq!(get(&mut vm, &object, "1023"), JsValue::Number(42.0));
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn deleted_reinserted_and_reordered_numeric_keys_never_select_a_neighbor() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array(&mut vm, 4);
    assert!(vm.delete(&object, &pkey("0"), &mut JsEmptyHost).unwrap());
    assert_eq!(get(&mut vm, &object, "0"), JsValue::Undefined);
    // Now slot 1 contains key 1, not key 0. Reinsertion must append key 0.
    vm.own_set(oid(&object), pkey("0"), JsValue::Number(100.0))
        .unwrap();
    assert_eq!(keys(&vm, &object), ["length", "1", "2", "3", "0"].map(pkey));
    assert_eq!(get(&mut vm, &object, "1"), JsValue::Number(1.0));
    vm.own_set(oid(&object), pkey("0"), JsValue::Number(101.0))
        .unwrap();
    assert_eq!(get(&mut vm, &object, "0"), JsValue::Number(101.0));
    // Internal property order is not a dense-layout contract, even for Arrays.
    vm.get_object_mut(oid(&object))
        .unwrap()
        .properties
        .reverse();
    let reordered = keys(&vm, &object);
    for (name, expected) in [("0", 101.0), ("1", 1.0), ("2", 2.0), ("3", 3.0)] {
        assert_eq!(get(&mut vm, &object, name), JsValue::Number(expected));
    }
    vm.own_set(oid(&object), pkey("2"), JsValue::Number(202.0))
        .unwrap();
    assert_eq!(get(&mut vm, &object, "2"), JsValue::Number(202.0));
    assert_eq!(get(&mut vm, &object, "3"), JsValue::Number(3.0));
    assert_eq!(keys(&vm, &object), reordered);
    assert_eq!(get(&mut vm, &object, "length"), JsValue::Number(4.0));
}

#[test]
fn sparse_high_indices_and_noncanonical_keys_keep_fallback_and_array_length_rules() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array(&mut vm, 0);
    for (name, value) in [
        ("4294967294", 1.0),
        ("4294967295", 2.0),
        ("-0", 3.0),
        ("00", 4.0),
        ("1e0", 5.0),
        ("1.0", 6.0),
    ] {
        vm.own_set(oid(&object), pkey(name), JsValue::Number(value))
            .unwrap();
    }
    let symbol = Key::Symbol(JsWellKnownSymbol::Iterator.symbol());
    vm.own_set(oid(&object), symbol.clone(), JsValue::Number(7.0))
        .unwrap();
    let lone = Key::String(vec![0xD800]);
    vm.own_set(oid(&object), lone.clone(), JsValue::Number(8.0))
        .unwrap();
    let original = keys(&vm, &object);
    for (name, value) in [
        ("4294967294", 1.0),
        ("4294967295", 2.0),
        ("-0", 3.0),
        ("00", 4.0),
        ("1e0", 5.0),
        ("1.0", 6.0),
    ] {
        assert_eq!(get(&mut vm, &object, name), JsValue::Number(value));
        vm.own_set(oid(&object), pkey(name), JsValue::Number(value + 10.0))
            .unwrap();
        assert_eq!(get(&mut vm, &object, name), JsValue::Number(value + 10.0));
    }
    assert_eq!(get(&mut vm, &object, "0"), JsValue::Undefined);
    assert_eq!(get(&mut vm, &object, "1"), JsValue::Undefined);
    assert_eq!(
        vm.own_descriptor(oid(&object), &symbol)
            .unwrap()
            .unwrap()
            .value,
        JsValue::Number(7.0)
    );
    assert_eq!(
        vm.own_descriptor(oid(&object), &lone)
            .unwrap()
            .unwrap()
            .value,
        JsValue::Number(8.0)
    );
    assert_eq!(
        get(&mut vm, &object, "length"),
        JsValue::Number(f64::from(u32::MAX))
    );
    assert_eq!(keys(&vm, &object), original);
    assert_eq!(vm.get_object(oid(&object)).unwrap().properties.len(), 9);
}

#[derive(Default)]
struct AccessorHost {
    calls: Vec<(String, JsValue, Vec<JsValue>)>,
}
impl JsHost for AccessorHost {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), this.clone(), args.to_vec()));
        Ok(JsValue::Number(42.0))
    }
}
#[test]
fn validated_slot_returns_current_accessor_and_readonly_descriptor() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array(&mut vm, 2);
    vm.define_accessor(
        oid(&object),
        pkey("0"),
        Some(JsValue::HostFunction("get".into())),
        Some(JsValue::HostFunction("set".into())),
    )
    .unwrap();
    let property = vm
        .get_object_mut(oid(&object))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == pkey("1"))
        .unwrap();
    property.writable = false;
    property.configurable = false;
    let mut host = AccessorHost::default();
    assert_eq!(
        property_operation(&mut vm, object.clone(), "0", None, &mut host).unwrap(),
        JsValue::Number(42.0)
    );
    property_operation(
        &mut vm,
        object.clone(),
        "0",
        Some(JsValue::Number(17.0)),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.calls,
        vec![
            ("get".into(), object.clone(), vec![]),
            ("set".into(), object.clone(), vec![JsValue::Number(17.0)])
        ]
    );
    let result = property_operation(
        &mut vm,
        object.clone(),
        "1",
        Some(JsValue::Number(9.0)),
        &mut host,
    );
    assert!(
        matches!(result, Err(JsError::Exception { .. })),
        "{result:?}"
    );
    assert_eq!(get(&mut vm, &object, "1"), JsValue::Number(1.0));
    assert!(!vm.delete(&object, &pkey("1"), &mut host).unwrap());
    assert_eq!(host.calls.len(), 2);
    let accessor = vm
        .own_descriptor(oid(&object), &pkey("0"))
        .unwrap()
        .unwrap();
    assert!(accessor.accessor && accessor.getter.is_some() && accessor.setter.is_some());
}

#[test]
fn missing_own_candidate_preserves_inherited_index_getter_and_setter() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array(&mut vm, 3);
    assert!(vm.delete(&object, &pkey("0"), &mut JsEmptyHost).unwrap());
    let prototype = vm.ordinary().unwrap();
    vm.define_accessor(
        oid(&prototype),
        pkey("0"),
        Some(JsValue::HostFunction("get".into())),
        Some(JsValue::HostFunction("set".into())),
    )
    .unwrap();
    vm.get_object_mut(oid(&object)).unwrap().prototype = Some(oid(&prototype));
    let mut host = AccessorHost::default();
    assert_eq!(
        property_operation(&mut vm, object.clone(), "0", None, &mut host).unwrap(),
        JsValue::Number(42.0)
    );
    property_operation(
        &mut vm,
        object.clone(),
        "0",
        Some(JsValue::Number(19.0)),
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.calls[1],
        ("set".into(), object.clone(), vec![JsValue::Number(19.0)])
    );
    assert!(
        vm.own_descriptor(oid(&object), &pkey("0"))
            .unwrap()
            .is_none()
    );
    assert_eq!(get(&mut vm, &object, "1"), JsValue::Number(1.0));
}

#[test]
fn string_virtual_indices_and_mapped_argument_cells_keep_their_exotic_behavior() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let string = vm.box_value(JsValue::utf16(vec![0xD800, 65])).unwrap();
    vm.retain(string.clone());
    vm.own_set(oid(&string), pkey("extra"), JsValue::Number(7.0))
        .unwrap();
    assert_eq!(
        property_operation(&mut vm, string.clone(), "0", None, &mut JsEmptyHost).unwrap(),
        JsValue::utf16(vec![0xD800])
    );
    let desc = vm
        .own_descriptor(oid(&string), &pkey("0"))
        .unwrap()
        .unwrap();
    assert!(!desc.writable && desc.enumerable && !desc.configurable);
    assert!(matches!(
        property_operation(
            &mut vm,
            string,
            "0",
            Some(JsValue::string("x")),
            &mut JsEmptyHost
        ),
        Err(JsError::Exception { .. })
    ));
    let environment = vm
        .allocate(HeapEntry::Environment {
            private_names: None,
            parent: Some(vm.global_env),
            bindings: BTreeMap::from([(
                "parameter".into(),
                Binding::variable(JsValue::Number(42.0), false),
            )]),
        })
        .unwrap();
    let arguments = vm
        .object(
            ObjectKind::Arguments {
                environment,
                mapped: BTreeMap::from([(0, "parameter".into())]),
            },
            Some(vm.object_prototype),
        )
        .unwrap();
    vm.retain(arguments.clone());
    vm.own_set(oid(&arguments), pkey("length"), JsValue::Number(1.0))
        .unwrap();
    vm.own_set(oid(&arguments), pkey("0"), JsValue::Number(1.0))
        .unwrap();
    assert_eq!(
        property_operation(&mut vm, arguments.clone(), "0", None, &mut JsEmptyHost).unwrap(),
        JsValue::Number(42.0)
    );
    property_operation(
        &mut vm,
        arguments.clone(),
        "0",
        Some(JsValue::Number(17.0)),
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(
        vm.name(environment, "parameter"),
        Some(JsValue::Number(17.0))
    );
    vm.set_name(environment, "parameter".into(), JsValue::Number(23.0))
        .unwrap();
    assert_eq!(
        property_operation(&mut vm, arguments, "0", None, &mut JsEmptyHost).unwrap(),
        JsValue::Number(23.0)
    );
}

#[test]
fn shrink_then_reinsert_rechecks_current_slots_and_preserves_nonindex_properties() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = array(&mut vm, 5);
    vm.own_set(oid(&object), pkey("tag"), JsValue::string("kept"))
        .unwrap();
    property_operation(
        &mut vm,
        object.clone(),
        "length",
        Some(JsValue::Number(1.0)),
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &object, "4"), JsValue::Undefined);
    property_operation(
        &mut vm,
        object.clone(),
        "3",
        Some(JsValue::Number(33.0)),
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &object, "1"), JsValue::Undefined);
    assert_eq!(get(&mut vm, &object, "3"), JsValue::Number(33.0));
    assert_eq!(get(&mut vm, &object, "tag"), JsValue::string("kept"));
    assert_eq!(get(&mut vm, &object, "length"), JsValue::Number(4.0));
    assert_eq!(keys(&vm, &object), ["length", "0", "tag", "3"].map(pkey));
}
