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
    let function = vm.builtin(name).unwrap();
    vm.enqueue_call(function, JsValue::Undefined, args)?;
    finish(vm, host)
}
#[derive(Default)]
struct Host {
    calls: Vec<(String, JsValue, Vec<JsValue>)>,
    keys: usize,
    numbers: Vec<f64>,
}
impl JsHost for Host {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), this.clone(), args.to_vec()));
        match name {
            "receiver" => Ok(this.clone()),
            "setter" => Ok(JsValue::Number(17.0)),
            "throw" => Err(JsException::type_error("authored setter failure")),
            "key" => Ok(JsValue::string("x")),
            "number" => Ok(JsValue::Number(self.numbers.remove(0))),
            _ => Err(JsException::type_error("unexpected call")),
        }
    }
    fn get_key(&mut self, _: u64, _: &Key) -> Result<JsValue, JsException> {
        self.keys += 1;
        Ok(JsValue::Undefined)
    }
    fn set_key(&mut self, _: u64, _: &Key, _: JsValue) -> Result<(), JsException> {
        self.keys += 1;
        Ok(())
    }
}
fn get(vm: &mut JsRuntime, target: JsValue, key: &str) -> JsValue {
    call(
        vm,
        "Reflect.get",
        vec![target, JsValue::string(key)],
        &mut Host::default(),
    )
    .unwrap()
}
fn set(
    vm: &mut JsRuntime,
    target: JsValue,
    key: &str,
    value: JsValue,
    receiver: JsValue,
) -> JsValue {
    call(
        vm,
        "Reflect.set",
        vec![target, JsValue::string(key), value, receiver],
        &mut Host::default(),
    )
    .unwrap()
}

#[test]
fn receiver_helpers_verify_cache_and_preserve_rooted_intrinsic() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for set in [false, true] {
        let f = vm.reflect_key_helper(set).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.reflect_key_helper(set).unwrap(), f);
        assert_eq!(vm.programs.len(), count);
    }
    vm.receiver_setter_helper().unwrap();
    vm.receiver_typed_helper().unwrap();
    vm.receiver_length_helper().unwrap();
    let intrinsic = vm.reflect_property_function().unwrap();
    let id = oid(&intrinsic);
    vm.collect();
    assert!(vm.get_object(id).is_ok());
    assert!(vm.deferred_fault.is_none());
    for (name, length) in [("Reflect.get", 2.0), ("Reflect.set", 3.0)] {
        let method = vm.builtin(name).unwrap();
        assert_eq!(
            vm.read_property(&method, "length", &mut JsEmptyHost)
                .unwrap(),
            JsValue::Number(length)
        );
    }
}

#[test]
fn get_and_set_accessors_receive_exact_explicit_receiver_and_ignore_return_value() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    vm.define_accessor(
        oid(&target),
        pkey("x"),
        Some(JsValue::HostFunction("receiver".into())),
        Some(JsValue::HostFunction("setter".into())),
    )
    .unwrap();
    let mut host = Host::default();
    let value = call(
        &mut vm,
        "Reflect.get",
        vec![target.clone(), JsValue::string("x"), JsValue::Undefined],
        &mut host,
    )
    .unwrap();
    assert_eq!(value, JsValue::Undefined);
    assert_eq!(host.calls[0].1, JsValue::Undefined);
    let value = call(
        &mut vm,
        "Reflect.get",
        vec![target.clone(), JsValue::string("x")],
        &mut host,
    )
    .unwrap();
    assert_eq!(value, target);
    let native = JsValue::HostObject(42);
    let value = call(
        &mut vm,
        "Reflect.set",
        vec![
            target,
            JsValue::string("x"),
            JsValue::Number(9.0),
            native.clone(),
        ],
        &mut host,
    )
    .unwrap();
    assert_eq!(value, JsValue::Boolean(true));
    assert_eq!(host.calls[2].1, native);
    assert_eq!(host.calls[2].2, vec![JsValue::Number(9.0)]);
    assert_eq!(host.keys, 0);
}

#[test]
fn set_denials_are_boolean_and_guest_setter_typeerror_is_not_caught() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let receiver = vm.ordinary().unwrap();
    vm.own_set(oid(&target), pkey("x"), JsValue::Number(1.0))
        .unwrap();
    vm.get_object_mut(oid(&receiver)).unwrap().extensible = false;
    assert_eq!(
        set(
            &mut vm,
            target.clone(),
            "x",
            JsValue::Number(2.0),
            receiver.clone()
        ),
        JsValue::Boolean(false)
    );
    assert_eq!(
        set(
            &mut vm,
            target.clone(),
            "x",
            JsValue::Number(2.0),
            JsValue::Null
        ),
        JsValue::Boolean(false)
    );
    vm.define_accessor(
        oid(&receiver),
        pkey("x"),
        None,
        Some(JsValue::HostFunction("throw".into())),
    )
    .unwrap();
    assert_eq!(
        set(&mut vm, target.clone(), "x", JsValue::Number(2.0), receiver),
        JsValue::Boolean(false)
    );
    vm.define_accessor(
        oid(&target),
        pkey("x"),
        None,
        Some(JsValue::HostFunction("throw".into())),
    )
    .unwrap();
    let mut host = Host::default();
    let result = call(
        &mut vm,
        "Reflect.set",
        vec![target, JsValue::string("x"), JsValue::Number(2.0)],
        &mut host,
    );
    assert!(matches!(result, Err(JsError::Exception { .. })));
    assert_eq!(host.calls.len(), 1);
}

#[test]
fn target_validation_precedes_key_conversion_and_native_descriptor_rejection_follows_it() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key_object = vm.ordinary().unwrap();
    vm.own_set(
        oid(&key_object),
        Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
        JsValue::HostFunction("key".into()),
    )
    .unwrap();
    let mut host = Host::default();
    assert!(matches!(
        call(
            &mut vm,
            "Reflect.get",
            vec![JsValue::Null, key_object.clone()],
            &mut host
        ),
        Err(JsError::Exception { .. })
    ));
    assert!(host.calls.is_empty());
    assert!(matches!(
        call(
            &mut vm,
            "Reflect.get",
            vec![JsValue::HostObject(1), key_object],
            &mut host
        ),
        Err(JsError::Exception { .. })
    ));
    assert_eq!(host.calls.len(), 1);
    assert_eq!(host.calls[0].2, vec![JsValue::string("string")]);
    assert_eq!(host.keys, 0);
    assert_eq!(vm.unsupported_operations(), 1);
}

#[test]
fn inherited_data_writes_ignore_receiver_prototype_and_preserve_attributes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let base = vm.ordinary().unwrap();
    let poison = vm.ordinary().unwrap();
    vm.define_accessor(
        oid(&poison),
        pkey("x"),
        None,
        Some(JsValue::HostFunction("throw".into())),
    )
    .unwrap();
    let receiver = vm.object(ObjectKind::Ordinary, Some(oid(&poison))).unwrap();
    assert_eq!(
        set(
            &mut vm,
            base.clone(),
            "x",
            JsValue::Number(7.0),
            receiver.clone()
        ),
        JsValue::Boolean(true)
    );
    assert_eq!(get(&mut vm, receiver.clone(), "x"), JsValue::Number(7.0));
    let property = vm
        .get_object_mut(oid(&receiver))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == key("x"))
        .unwrap();
    property.enumerable = false;
    property.configurable = false;
    assert_eq!(
        set(&mut vm, base, "x", JsValue::Number(8.0), receiver.clone()),
        JsValue::Boolean(true)
    );
    let property = vm
        .own_descriptor(oid(&receiver), &pkey("x"))
        .unwrap()
        .unwrap();
    assert!(!property.enumerable && !property.configurable && property.writable);
}

#[test]
fn array_length_uses_two_conversions_and_failed_shrink_returns_false_after_rollback() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let array = vm
        .array((0..4).map(|n| Some(JsValue::Number(n as f64))).collect())
        .unwrap();
    vm.get_object_mut(oid(&array))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == key("2"))
        .unwrap()
        .configurable = false;
    let value = vm.ordinary().unwrap();
    vm.own_set(
        oid(&value),
        pkey("valueOf"),
        JsValue::HostFunction("number".into()),
    )
    .unwrap();
    let mut host = Host {
        numbers: vec![1.0, 1.0],
        ..Host::default()
    };
    assert_eq!(
        call(
            &mut vm,
            "Reflect.set",
            vec![array.clone(), JsValue::string("length"), value.clone()],
            &mut host
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(host.calls.len(), 2);
    assert_eq!(get(&mut vm, array.clone(), "length"), JsValue::Number(3.0));
    assert_eq!(get(&mut vm, array.clone(), "3"), JsValue::Undefined);
    let mut host = Host {
        numbers: vec![1.0, 2.0],
        ..Host::default()
    };
    assert!(matches!(
        call(
            &mut vm,
            "Reflect.set",
            vec![array.clone(), JsValue::string("length"), value],
            &mut host
        ),
        Err(JsError::Exception { .. })
    ));
    assert_eq!(host.calls.len(), 2);
    assert_eq!(get(&mut vm, array, "length"), JsValue::Number(3.0));
}

#[test]
fn receiver_string_indices_and_readonly_array_growth_return_false() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let base = vm.ordinary().unwrap();
    let string = vm.box_value(JsValue::utf16(vec![0xD800])).unwrap();
    assert_eq!(
        set(
            &mut vm,
            base.clone(),
            "0",
            JsValue::Number(1.0),
            string.clone()
        ),
        JsValue::Boolean(false)
    );
    assert_eq!(get(&mut vm, string, "0"), JsValue::utf16(vec![0xD800]));
    let array = vm.array(vec![]).unwrap();
    vm.get_object_mut(oid(&array))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == key("length"))
        .unwrap()
        .writable = false;
    assert_eq!(
        set(&mut vm, base, "0", JsValue::Number(1.0), array.clone()),
        JsValue::Boolean(false)
    );
    assert_eq!(get(&mut vm, array, "length"), JsValue::Number(0.0));
}

#[test]
fn typed_indices_distinguish_same_receiver_conversion_from_different_receiver_barrier() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let of = vm.builtin("TypedArray.of").unwrap();
    let constructor = vm.get_global("Uint8Array");
    vm.enqueue_call(of, constructor, vec![JsValue::Number(3.0)])
        .unwrap();
    let typed = finish(&mut vm, &mut Host::default()).unwrap();
    let receiver = vm.ordinary().unwrap();
    let value = vm.ordinary().unwrap();
    vm.own_set(
        oid(&value),
        pkey("valueOf"),
        JsValue::HostFunction("throw".into()),
    )
    .unwrap();
    assert_eq!(
        set(
            &mut vm,
            typed.clone(),
            "-0",
            value.clone(),
            receiver.clone()
        ),
        JsValue::Boolean(true)
    );
    assert!(
        vm.own_descriptor(oid(&receiver), &pkey("-0"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        set(&mut vm, typed.clone(), "0", value.clone(), receiver.clone()),
        JsValue::Boolean(true)
    );
    assert_eq!(get(&mut vm, receiver, "0"), value);
    let mut host = Host::default();
    assert!(matches!(
        call(
            &mut vm,
            "Reflect.set",
            vec![typed.clone(), JsValue::string("-0"), value],
            &mut host
        ),
        Err(JsError::Exception { .. })
    ));
    assert_eq!(host.calls.len(), 1);
    let base = vm.ordinary().unwrap();
    assert_eq!(
        set(&mut vm, base, "-0", JsValue::Number(9.0), typed),
        JsValue::Boolean(false)
    );
}

#[test]
fn accessor_callback_remains_rooted_across_yield_gc_and_cancellation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let getter = vm
        .save_helper(
            "test:reflectInfiniteGetter".into(),
            vec![],
            vec![I::Jump { target: 0 }],
            1,
        )
        .unwrap();
    let target = vm.ordinary().unwrap();
    let receiver = vm.ordinary().unwrap();
    let target_id = oid(&target);
    let receiver_id = oid(&receiver);
    vm.define_accessor(target_id, pkey("x"), Some(getter), None)
        .unwrap();
    let function = vm.builtin("Reflect.get").unwrap();
    vm.enqueue_call(
        function,
        JsValue::Undefined,
        vec![target, JsValue::string("x"), receiver],
    )
    .unwrap();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    vm.collect();
    assert!(vm.get_object(target_id).is_ok());
    assert!(vm.get_object(receiver_id).is_ok());
    assert!(vm.deferred_fault.is_none());
    vm.cancel();
    vm.collect();
    assert!(vm.get_object(target_id).is_err());
    assert!(vm.get_object(receiver_id).is_err());
}

#[test]
fn failing_getter_fuel_is_fatal_and_releases_helper_roots() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let getter = vm
        .save_helper(
            "test:reflectFatalGetter".into(),
            vec![],
            vec![I::Jump { target: 0 }],
            1,
        )
        .unwrap();
    let target = vm.ordinary().unwrap();
    let id = oid(&target);
    vm.define_accessor(id, pkey("x"), Some(getter), None)
        .unwrap();
    let function = vm.builtin("Reflect.get").unwrap();
    vm.enqueue_call(
        function,
        JsValue::Undefined,
        vec![target, JsValue::string("x")],
    )
    .unwrap();
    vm.limits.fuel = 4096;
    assert!(matches!(
        finish(&mut vm, &mut JsEmptyHost),
        Err(JsError::Resource(_))
    ));
    assert!(vm.frames.is_empty());
    assert!(vm.argument_scratch.is_empty());
    vm.collect();
    assert!(vm.get_object(id).is_err());
    assert!(vm.deferred_fault.is_none());
}
