use super::*;

fn as_id(value: JsValue) -> u64 {
    utility_object_id(&value).expect("test fixture object")
}

struct Host;
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        panic!("own-descriptor operations must not call getters")
    }
}
fn value(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> Result<JsValue, Fault> {
    match vm.call_object_utility(name, args, None, &mut Host)? {
        InvocationResult::Value(value) => Ok(value),
        InvocationResult::Frame => panic!("synchronous intrinsic expected"),
    }
}
fn next(vm: &mut JsRuntime, state: u64) -> JsValue {
    match vm
        .call_object_spread_builtin("[[objectSpread.next]]", vec![JsValue::Object(state)])
        .unwrap()
    {
        InvocationResult::Value(value) => value,
        InvocationResult::Frame => panic!("snapshot next must be synchronous"),
    }
}
fn property(vm: &JsRuntime, object: JsValue, name: &str) -> JsValue {
    vm.own_descriptor(as_id(object), &pkey(name))
        .unwrap()
        .unwrap()
        .value
}

#[test]
fn object_is_meters_utf16_comparison_without_conversions() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let first = JsValue::utf16(vec![0xd800; 4096]);
    let equal = JsValue::utf16(vec![0xd800; 4096]);
    let before = vm.job_fuel;
    assert_eq!(
        value(&mut vm, "Object.is", vec![first.clone(), equal]).unwrap(),
        JsValue::Boolean(true)
    );
    assert!(vm.job_fuel - before >= 4096);
    let before = vm.job_fuel;
    assert_eq!(
        value(&mut vm, "Object.is", vec![first.clone(), first]).unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(vm.job_fuel, before);
    for (left, right, expected) in [
        (f64::NAN, f64::NAN, true),
        (0.0, -0.0, false),
        (-0.0, -0.0, true),
    ] {
        assert_eq!(
            value(
                &mut vm,
                "Object.is",
                vec![JsValue::Number(left), JsValue::Number(right)]
            )
            .unwrap(),
            JsValue::Boolean(expected)
        );
    }
    vm.limits.fuel = vm.job_fuel + 10;
    assert!(matches!(
        value(
            &mut vm,
            "Object.is",
            vec![
                JsValue::utf16(vec![65; 1024]),
                JsValue::utf16(vec![65; 1024])
            ]
        ),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
}

#[test]
fn normalized_has_own_never_gets_values_and_meters_long_key_comparisons() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = vm.ordinary().unwrap();
    let id = as_id(object.clone());
    let long = vec![65; 2048];
    vm.define_accessor(
        id,
        Key::String(long.clone()),
        Some(JsValue::HostFunction("must not run".into())),
        None,
    )
    .unwrap();
    let before = vm.job_fuel;
    assert_eq!(
        value(
            &mut vm,
            "[[objectUtility.hasOwn]]",
            vec![object.clone(), JsValue::utf16(long)]
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert!(vm.job_fuel - before >= 2048);
    assert!(matches!(
        value(
            &mut vm,
            "[[objectUtility.hasOwn]]",
            vec![object, JsValue::Number(1.0)]
        ),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    for target in [
        JsValue::HostObject(1),
        JsValue::HostFunction("native".into()),
    ] {
        assert!(matches!(
            value(
                &mut vm,
                "[[objectUtility.hasOwn]]",
                vec![target, JsValue::string("length")]
            ),
            Err(Fault::Fatal(JsError::Unsupported(_)))
        ));
    }
}

#[test]
fn descriptors_snapshot_rechecks_presence_and_attributes_without_getters() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = as_id(vm.ordinary().unwrap());
    let target = as_id(vm.ordinary().unwrap());
    vm.define_accessor(
        source,
        pkey("a"),
        Some(JsValue::HostFunction("getter".into())),
        None,
    )
    .unwrap();
    vm.own_set(source, key("b"), JsValue::Number(1.0)).unwrap();
    let state = vm.descriptor_snapshot(source, target).unwrap();
    assert_eq!(next(&mut vm, state), JsValue::string("a"));
    vm.get_object_mut(source).unwrap().properties[0].enumerable = false;
    let descriptor = vm.snapshot_descriptor(state).unwrap();
    assert_eq!(
        property(&vm, descriptor.clone(), "get"),
        JsValue::HostFunction("getter".into())
    );
    assert_eq!(
        property(&vm, descriptor, "enumerable"),
        JsValue::Boolean(false)
    );
    vm.get_object_mut(source).unwrap().properties.remove(1);
    vm.own_set(source, key("new"), JsValue::Null).unwrap();
    assert_eq!(next(&mut vm, state), JsValue::string("b"));
    assert_eq!(vm.snapshot_descriptor(state).unwrap(), JsValue::Undefined);
    assert_eq!(next(&mut vm, state), JsValue::Undefined);
    vm.release_object_spread(state);
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn descriptors_read_live_argument_cells_and_virtual_utf16_units() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let env = vm
        .allocate(HeapEntry::Environment {
            private_names: None,
            parent: Some(vm.global_env),
            bindings: BTreeMap::from([(
                "parameter".into(),
                Binding::variable(JsValue::Number(42.0), false),
            )]),
        })
        .unwrap();
    let arguments = as_id(
        vm.object(
            ObjectKind::Arguments {
                environment: env,
                mapped: BTreeMap::from([(0, "parameter".into())]),
            },
            Some(vm.object_prototype),
        )
        .unwrap(),
    );
    vm.own_set(arguments, key("0"), JsValue::Number(1.0))
        .unwrap();
    let descriptor = vm
        .own_descriptor_object(arguments, DataKey::Primitive(JsValue::string("0")))
        .unwrap();
    assert_eq!(property(&vm, descriptor, "value"), JsValue::Number(42.0));
    let string = as_id(vm.box_value(JsValue::utf16(vec![0xd800, 0xdc00])).unwrap());
    let descriptor = vm
        .own_descriptor_object(string, DataKey::Primitive(JsValue::string("1")))
        .unwrap();
    assert_eq!(
        property(&vm, descriptor.clone(), "value"),
        JsValue::utf16(vec![0xdc00])
    );
    assert_eq!(
        property(&vm, descriptor.clone(), "writable"),
        JsValue::Boolean(false)
    );
    assert_eq!(
        property(&vm, descriptor.clone(), "enumerable"),
        JsValue::Boolean(true)
    );
    assert_eq!(
        property(&vm, descriptor, "configurable"),
        JsValue::Boolean(false)
    );
}

#[test]
fn checked_data_definition_bypasses_inherited_setters_and_preserves_key_order() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.define_accessor(
        vm.object_prototype,
        pkey("__proto__"),
        Some(JsValue::HostFunction("getter".into())),
        Some(JsValue::HostFunction("setter".into())),
    )
    .unwrap();
    let target = as_id(vm.ordinary().unwrap());
    for (key, n) in [("x", 1.0), ("__proto__", 2.0), ("x", 3.0)] {
        vm.define_ordinary_data(
            target,
            DataKey::Primitive(JsValue::string(key)),
            JsValue::Number(n),
        )
        .unwrap();
    }
    let object = vm.get_object(target).unwrap();
    assert_eq!(object.prototype, Some(vm.object_prototype));
    assert_eq!(
        object
            .properties
            .iter()
            .map(|p| p.key.clone())
            .collect::<Vec<_>>(),
        vec![pkey("x"), pkey("__proto__")]
    );
    assert!(
        object
            .properties
            .iter()
            .all(|p| p.writable && p.enumerable && p.configurable && !p.accessor)
    );
    assert_eq!(object.properties[0].value, JsValue::Number(3.0));
    vm.get_object_mut(target).unwrap().properties[0].configurable = false;
    assert!(matches!(
        vm.define_ordinary_data(
            target,
            DataKey::Primitive(JsValue::string("x")),
            JsValue::Null
        ),
        Err(Fault::Native(_))
    ));
    let array = as_id(vm.array(Vec::new()).unwrap());
    assert!(matches!(
        vm.define_ordinary_data(
            array,
            DataKey::Primitive(JsValue::string("x")),
            JsValue::Null
        ),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
}

#[test]
fn definition_admission_failure_leaves_no_property_or_phantom_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = as_id(vm.ordinary().unwrap());
    let before = vm.stats.owned_heap_bytes;
    let debt = vm.bytes_since_collection;
    vm.limits.heap_bytes = before + 32;
    assert!(matches!(
        vm.define_ordinary_data(
            target,
            DataKey::Primitive(JsValue::string("long enough to exceed admission")),
            JsValue::Null
        ),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert!(vm.get_object(target).unwrap().properties.is_empty());
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bytes_since_collection, debt);
}

#[test]
fn descriptor_snapshot_is_frame_owned_traced_and_released_on_cancel() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = as_id(vm.ordinary().unwrap());
    let child = as_id(vm.ordinary().unwrap());
    let symbol = JsSymbol::new(Some(Arc::from(key("snapshot symbol"))));
    vm.own_set(source, Key::Symbol(symbol), JsValue::Object(child))
        .unwrap();
    assert!(matches!(
        vm.call_object_utility(
            "Object.getOwnPropertyDescriptors",
            vec![JsValue::Object(source)],
            None,
            &mut Host
        )
        .unwrap(),
        InvocationResult::Frame
    ));
    let state = vm.frames.last().unwrap().spread_state.unwrap();
    vm.collect();
    assert!(vm.get_object(source).is_ok());
    assert!(vm.get_object(child).is_ok());
    let ObjectKind::ObjectSpread(snapshot) = &vm.get_object(state).unwrap().kind else {
        panic!("snapshot expected");
    };
    assert!(snapshot.heap_bytes() > std::mem::size_of::<object_spread::SpreadState>());
    vm.cancel();
    let ObjectKind::ObjectSpread(snapshot) = &vm.get_object(state).unwrap().kind else {
        panic!("snapshot expected");
    };
    assert_eq!(
        snapshot.heap_bytes(),
        std::mem::size_of::<object_spread::SpreadState>()
    );
    let mut roots = GcTrace::default();
    snapshot.trace(&mut roots);
    assert!(roots.pop().is_none());
    assert!(vm.deferred_fault.is_none());
    vm.collect();
    assert!(vm.get_object(source).is_err());
    assert!(vm.get_object(child).is_err());
}

#[test]
fn intrinsic_cache_survives_gc_without_guest_references() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let functions: Vec<_> = (0..4)
        .map(|index| vm.object_utility_intrinsic(index).unwrap())
        .collect();
    vm.collect();
    for (index, function) in functions.into_iter().enumerate() {
        assert_eq!(vm.object_utility_intrinsic(index).unwrap(), function);
        assert!(vm.get_object(as_id(function)).is_ok());
    }
}

#[test]
fn from_entries_helper_places_only_entry_processing_inside_close_region() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let helper = vm.get_from_entries_helper().unwrap();
    let ObjectKind::Function {
        program, function, ..
    } = vm.get_object(as_id(helper)).unwrap().kind
    else {
        panic!("function expected");
    };
    let code = &vm.programs[program as usize].functions[function as usize].code;
    let step = code
        .iter()
        .position(|i| matches!(i, I::IteratorStep { .. }))
        .unwrap();
    let push = code
        .iter()
        .position(|i| matches!(i, I::PushFinally { .. }))
        .unwrap();
    let get: Vec<_> = code
        .iter()
        .enumerate()
        .filter_map(|(n, i)| matches!(i, I::GetProperty { .. }).then_some(n))
        .collect();
    let convert = code
        .iter()
        .position(|i| matches!(i, I::ToPropertyKey { .. }))
        .unwrap();
    let pop = code
        .iter()
        .position(|i| matches!(i, I::PopFinally))
        .unwrap();
    let close = code
        .iter()
        .position(|i| matches!(i, I::IteratorClose { .. }))
        .unwrap();
    assert!(
        step < push
            && push < get[0]
            && get[0] < get[1]
            && get[1] < convert
            && convert < pop
            && pop < close
    );
    assert!(matches!(code[push], I::PushFinally { target } if target == close));
    assert!(matches!(code[close + 1], I::EndFinally));
}
