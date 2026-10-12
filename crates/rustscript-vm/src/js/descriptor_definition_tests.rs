use super::*;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object")
    };
    *id
}
fn finish(vm: &mut JsRuntime, host: &mut impl JsHost) -> Result<JsValue, JsError> {
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn call(
    vm: &mut JsRuntime,
    name: &str,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let callee = vm.builtin(name).unwrap();
    vm.enqueue_call(callee, JsValue::Undefined, args)?;
    finish(vm, host)
}
fn descriptor(vm: &mut JsRuntime, fields: &[(&str, JsValue)]) -> JsValue {
    let value = vm.object(ObjectKind::Ordinary, None).unwrap();
    for (name, field) in fields {
        vm.own_set(oid(&value), pkey(name), field.clone()).unwrap();
    }
    value
}
fn define(vm: &mut JsRuntime, target: JsValue, name: JsValue, desc: JsValue) -> JsValue {
    call(
        vm,
        "Reflect.defineProperty",
        vec![target, name, desc],
        &mut JsEmptyHost,
    )
    .unwrap()
}
#[derive(Default)]
struct Host {
    calls: Vec<(String, JsValue)>,
    numbers: Vec<f64>,
    reads: usize,
}
impl JsHost for Host {
    fn call(&mut self, name: &str, this: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), this.clone()));
        match name {
            "key" => Ok(JsValue::string("x")),
            "value" => Ok(JsValue::Number(19.0)),
            "enumerable" | "configurable" | "writable" => Ok(JsValue::Boolean(true)),
            "get" | "set" => Ok(JsValue::Undefined),
            "number" => Ok(JsValue::Number(self.numbers.remove(0))),
            "throw" => Err(JsException::type_error("descriptor guest marker")),
            _ => panic!("unexpected callback {name}"),
        }
    }
    fn get_key(&mut self, _: u64, _: &Key) -> Result<JsValue, JsException> {
        self.reads += 1;
        Ok(JsValue::Undefined)
    }
}
fn numeric_object(vm: &mut JsRuntime) -> JsValue {
    let value = vm.ordinary().unwrap();
    vm.own_set(
        oid(&value),
        pkey("valueOf"),
        JsValue::HostFunction("number".into()),
    )
    .unwrap();
    value
}

#[test]
fn normalization_order_and_original_receiver_precede_boolean_rejection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key_object = vm.ordinary().unwrap();
    vm.own_set(
        oid(&key_object),
        pkey("toString"),
        JsValue::HostFunction("key".into()),
    )
    .unwrap();
    let proto = vm.ordinary().unwrap();
    for field in ["enumerable", "configurable", "value", "writable"] {
        vm.define_accessor(
            oid(&proto),
            pkey(field),
            Some(JsValue::HostFunction(field.into())),
            None,
        )
        .unwrap();
    }
    let desc = vm.object(ObjectKind::Ordinary, Some(oid(&proto))).unwrap();
    let target = vm.ordinary().unwrap();
    vm.get_object_mut(oid(&target)).unwrap().extensible = false;
    let mut host = Host::default();
    assert!(matches!(
        call(
            &mut vm,
            "Reflect.defineProperty",
            vec![JsValue::Null, key_object.clone(), desc.clone()],
            &mut host
        ),
        Err(JsError::Exception { .. })
    ));
    assert!(host.calls.is_empty());
    assert_eq!(
        call(
            &mut vm,
            "Reflect.defineProperty",
            vec![target, key_object.clone(), desc.clone()],
            &mut host
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        host.calls.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        ["key", "enumerable", "configurable", "value", "writable"]
    );
    assert_eq!(host.calls[0].1, key_object);
    assert!(host.calls[1..].iter().all(|x| x.1 == desc));
}

#[test]
fn mixed_descriptor_is_typeerror_even_for_denied_target_and_set_getter_runs() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    vm.get_object_mut(oid(&target)).unwrap().extensible = false;
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(1.0))]);
    for field in ["get", "set"] {
        vm.define_accessor(
            oid(&desc),
            pkey(field),
            Some(JsValue::HostFunction(field.into())),
            None,
        )
        .unwrap();
    }
    let mut host = Host::default();
    let error = call(
        &mut vm,
        "Reflect.defineProperty",
        vec![target, JsValue::string("x"), desc],
        &mut host,
    )
    .unwrap_err();
    assert!(
        vm.describe_error(&error)
            .contains("mixed accessor and data descriptor")
    );
    assert_eq!(
        host.calls.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        ["get", "set"]
    );
}

#[test]
fn object_and_reflect_share_rejection_without_swallowing_guest_typeerror() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(1.0))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("x"), desc),
        JsValue::Boolean(true)
    );
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(2.0))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("x"), desc.clone()),
        JsValue::Boolean(false)
    );
    assert!(matches!(
        call(
            &mut vm,
            "Object.defineProperty",
            vec![target.clone(), JsValue::string("x"), desc],
            &mut JsEmptyHost
        ),
        Err(JsError::Exception { .. })
    ));
    let desc = vm.ordinary().unwrap();
    vm.define_accessor(
        oid(&desc),
        pkey("value"),
        Some(JsValue::HostFunction("throw".into())),
        None,
    )
    .unwrap();
    let error = call(
        &mut vm,
        "Reflect.defineProperty",
        vec![target.clone(), JsValue::string("x"), desc],
        &mut Host::default(),
    )
    .unwrap_err();
    assert!(
        vm.describe_error(&error)
            .contains("descriptor guest marker")
    );
    assert_eq!(
        vm.own_descriptor(oid(&target), &pkey("x"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::Number(1.0)
    );
}

#[test]
fn absent_fields_kind_changes_and_same_value_keep_actual_attributes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(f64::NAN))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("x"), desc.clone()),
        JsValue::Boolean(true)
    );
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("x"), desc),
        JsValue::Boolean(true)
    );
    let desc = descriptor(
        &mut vm,
        &[
            ("value", JsValue::Number(-0.0)),
            ("configurable", JsValue::Boolean(true)),
            ("enumerable", JsValue::Boolean(true)),
        ],
    );
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("y"), desc),
        JsValue::Boolean(true)
    );
    let desc = descriptor(&mut vm, &[("get", JsValue::Undefined)]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("y"), desc),
        JsValue::Boolean(true)
    );
    let actual = vm
        .own_descriptor(oid(&target), &pkey("y"))
        .unwrap()
        .unwrap();
    assert!(actual.accessor && actual.enumerable && actual.configurable);
    assert!(actual.getter.is_none() && actual.setter.is_none());
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(7.0))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("y"), desc),
        JsValue::Boolean(true)
    );
    let actual = vm
        .own_descriptor(oid(&target), &pkey("y"))
        .unwrap()
        .unwrap();
    assert!(!actual.accessor && !actual.writable && actual.enumerable && actual.configurable);
}

#[test]
fn array_length_two_conversions_and_partial_shrink_keep_pending_readonly() {
    for name in ["Reflect.defineProperty", "Object.defineProperty"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let target = vm
            .array((0..5).map(|n| Some(JsValue::Number(n as f64))).collect())
            .unwrap();
        vm.get_object_mut(oid(&target))
            .unwrap()
            .properties
            .iter_mut()
            .find(|p| p.key == key("2"))
            .unwrap()
            .configurable = false;
        let value = numeric_object(&mut vm);
        let desc = descriptor(
            &mut vm,
            &[("value", value), ("writable", JsValue::Boolean(false))],
        );
        let mut host = Host {
            numbers: vec![1.0, 1.0],
            ..Host::default()
        };
        let result = call(
            &mut vm,
            name,
            vec![target.clone(), JsValue::string("length"), desc],
            &mut host,
        );
        if name == "Reflect.defineProperty" {
            assert_eq!(result.unwrap(), JsValue::Boolean(false));
        } else {
            assert!(matches!(result, Err(JsError::Exception { .. })));
        }
        assert_eq!(host.calls.len(), 2);
        let length = vm
            .own_descriptor(oid(&target), &pkey("length"))
            .unwrap()
            .unwrap();
        assert_eq!(length.value, JsValue::Number(3.0));
        assert!(!length.writable);
        assert!(
            vm.own_descriptor(oid(&target), &pkey("4"))
                .unwrap()
                .is_none()
        );
        assert!(
            vm.own_descriptor(oid(&target), &pkey("3"))
                .unwrap()
                .is_none()
        );
        assert!(
            vm.own_descriptor(oid(&target), &pkey("2"))
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn array_length_rangeerror_precedes_readonly_denial_and_sparse_growth_is_bounded() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.array(vec![]).unwrap();
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(u32::MAX as f64))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("length"), desc),
        JsValue::Boolean(true)
    );
    assert_eq!(vm.get_object(oid(&target)).unwrap().properties.len(), 1);
    let desc = descriptor(&mut vm, &[("writable", JsValue::Boolean(false))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("length"), desc),
        JsValue::Boolean(true)
    );
    let value = numeric_object(&mut vm);
    let desc = descriptor(&mut vm, &[("value", value)]);
    let mut host = Host {
        numbers: vec![1.0, 2.0],
        ..Host::default()
    };
    let error = call(
        &mut vm,
        "Reflect.defineProperty",
        vec![target, JsValue::string("length"), desc],
        &mut host,
    )
    .unwrap_err();
    assert!(vm.describe_error(&error).contains("RangeError"));
    assert_eq!(host.calls.len(), 2);
}

#[test]
fn string_virtual_utf16_indices_and_symbol_keys_keep_their_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.box_value(JsValue::utf16(vec![0xD800, 0])).unwrap();
    let desc = descriptor(&mut vm, &[("value", JsValue::utf16(vec![0xD800]))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("0"), desc),
        JsValue::Boolean(true)
    );
    let desc = descriptor(&mut vm, &[("value", JsValue::utf16(vec![0xD801]))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("0"), desc),
        JsValue::Boolean(false)
    );
    let symbol = JsValue::Symbol(JsWellKnownSymbol::Species.symbol());
    let desc = descriptor(&mut vm, &[("value", JsValue::Number(9.0))]);
    assert_eq!(
        define(&mut vm, target.clone(), symbol, desc),
        JsValue::Boolean(true)
    );
    assert_eq!(
        vm.own_descriptor(
            oid(&target),
            &Key::Symbol(JsWellKnownSymbol::Species.symbol())
        )
        .unwrap()
        .unwrap()
        .value,
        JsValue::Number(9.0)
    );
    assert_eq!(vm.get_object(oid(&target)).unwrap().properties.len(), 2);
}

#[test]
fn mapped_arguments_readonly_definition_captures_live_binding_then_unmaps() {
    let mut vm = JsRuntime::new(JsLimits::default());
    // save_helper uses strict functions, so create the mapped object from a real
    // writable environment cell instead of pretending strict arguments are mapped.
    let environment = vm
        .allocate(HeapEntry::Environment {
            private_names: None,
            parent: Some(vm.global_env),
            bindings: BTreeMap::from([(
                "testMappedDescriptor".into(),
                Binding::variable(JsValue::Number(9.0), false),
            )]),
        })
        .unwrap();
    let target = vm
        .object(
            ObjectKind::Arguments {
                environment,
                mapped: BTreeMap::from([(0, "testMappedDescriptor".into())]),
            },
            Some(vm.object_prototype),
        )
        .unwrap();
    vm.own_set(oid(&target), pkey("0"), JsValue::Number(1.0))
        .unwrap();
    let desc = descriptor(&mut vm, &[("writable", JsValue::Boolean(false))]);
    assert_eq!(
        define(&mut vm, target.clone(), JsValue::string("0"), desc),
        JsValue::Boolean(true)
    );
    vm.set_name(
        environment,
        "testMappedDescriptor".into(),
        JsValue::Number(17.0),
    )
    .unwrap();
    let actual = vm
        .own_descriptor(oid(&target), &pkey("0"))
        .unwrap()
        .unwrap();
    assert_eq!(actual.value, JsValue::Number(9.0));
    assert!(!actual.writable);
    let ObjectKind::Arguments { mapped, .. } = &vm.get_object(oid(&target)).unwrap().kind else {
        panic!("arguments")
    };
    assert!(mapped.is_empty());
}

#[test]
fn typed_numeric_rejection_precedes_value_conversion_and_valid_conversion_can_detach() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let of = vm.builtin("TypedArray.of").unwrap();
    let constructor = vm.get_global("Uint8Array");
    vm.enqueue_call(of, constructor, vec![JsValue::Number(3.0)])
        .unwrap();
    let typed = finish(&mut vm, &mut JsEmptyHost).unwrap();
    let value = numeric_object(&mut vm);
    let desc = descriptor(&mut vm, &[("value", value)]);
    let mut host = Host::default();
    assert_eq!(
        call(
            &mut vm,
            "Reflect.defineProperty",
            vec![typed.clone(), JsValue::string("-0"), desc],
            &mut host
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert!(host.calls.is_empty());
    let view = vm.typed_view(oid(&typed)).unwrap().unwrap();
    let detacher = vm.create_array_buffer_detacher().unwrap();
    let value = vm.ordinary().unwrap();
    vm.own_set(oid(&value), pkey("buffer"), JsValue::Object(view.buffer))
        .unwrap();
    vm.own_set(oid(&value), pkey("detach"), detacher).unwrap();
    let helper = vm
        .save_helper(
            "test:descriptorDetach".into(),
            vec![],
            vec![
                I::This { dst: 0 },
                I::Constant {
                    dst: 1,
                    value: C::String(key("buffer").into()),
                },
                I::GetProperty {
                    dst: 2,
                    object: 0,
                    key: 1,
                },
                I::Constant {
                    dst: 1,
                    value: C::String(key("detach").into()),
                },
                I::GetProperty {
                    dst: 3,
                    object: 0,
                    key: 1,
                },
                I::Call {
                    dst: 4,
                    callee: 3,
                    this: 0,
                    args: vec![2],
                },
                I::Constant {
                    dst: 4,
                    value: C::Number(9.0),
                },
                I::Return { value: 4 },
            ],
            5,
        )
        .unwrap();
    vm.own_set(oid(&value), pkey("valueOf"), helper).unwrap();
    let desc = descriptor(&mut vm, &[("value", value)]);
    assert_eq!(
        define(&mut vm, typed.clone(), JsValue::string("0"), desc),
        JsValue::Boolean(true)
    );
    assert!(
        vm.own_descriptor(oid(&typed), &pkey("0"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn native_targets_convert_before_explicit_capability_boundary() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let property = vm.ordinary().unwrap();
    vm.own_set(
        oid(&property),
        pkey("toString"),
        JsValue::HostFunction("key".into()),
    )
    .unwrap();
    let desc = vm.ordinary().unwrap();
    vm.define_accessor(
        oid(&desc),
        pkey("value"),
        Some(JsValue::HostFunction("value".into())),
        None,
    )
    .unwrap();
    let mut host = Host::default();
    let error = call(
        &mut vm,
        "Reflect.defineProperty",
        vec![JsValue::HostObject(42), property, desc],
        &mut host,
    )
    .unwrap_err();
    assert!(
        vm.describe_error(&error)
            .contains("DefineOwnProperty capability")
    );
    assert_eq!(
        host.calls.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        ["key", "value"]
    );
    assert_eq!(host.reads, 0);
    assert_eq!(vm.unsupported_operations(), 1);
}

fn begin_suspended(vm: &mut JsRuntime) -> (u64, std::sync::Weak<[u16]>) {
    let target = vm.ordinary().unwrap();
    let target_id = oid(&target);
    let desc = vm.ordinary().unwrap();
    let text: Arc<[u16]> = Arc::from(vec![0xD800; 8192]);
    let weak = Arc::downgrade(&text);
    vm.own_set(oid(&desc), pkey("payload"), JsValue::String(text))
        .unwrap();
    let getter = vm
        .save_helper(
            "test:descriptorSuspend".into(),
            vec![],
            vec![I::Jump { target: 0 }],
            1,
        )
        .unwrap();
    vm.define_accessor(oid(&desc), pkey("value"), Some(getter), None)
        .unwrap();
    let callee = vm.builtin("Reflect.defineProperty").unwrap();
    vm.enqueue_call(
        callee,
        JsValue::Undefined,
        vec![target, JsValue::string("x"), desc],
    )
    .unwrap();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert!(weak.upgrade().is_some());
    (target_id, weak)
}

#[test]
fn suspended_descriptor_getter_roots_target_and_payload_until_cancel() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (target, weak) = begin_suspended(&mut vm);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert!(weak.upgrade().is_some());
    assert!(vm.get_object(target).is_ok());
    assert!(vm.own_descriptor(target, &pkey("x")).unwrap().is_none());
    vm.cancel();
    vm.collect();
    assert!(weak.upgrade().is_none());
    assert!(vm.frames.is_empty() && vm.argument_scratch.is_empty());
}

#[test]
fn descriptor_fatal_fuel_clears_frames_without_committing_definition() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (target, weak) = begin_suspended(&mut vm);
    vm.limits.fuel = vm.job_fuel + 8;
    assert!(matches!(
        vm.run(&mut JsEmptyHost),
        Err(JsError::Resource(_))
    ));
    assert!(vm.own_descriptor(target, &pkey("x")).unwrap().is_none());
    vm.collect();
    assert!(weak.upgrade().is_none());
    assert!(vm.frames.is_empty() && vm.argument_scratch.is_empty());
}
