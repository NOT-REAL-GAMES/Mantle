use super::*;

#[test]
fn detached_key_snapshot_retains_symbols_until_its_keys_are_released() {
    let symbol = JsSymbol::new(None);
    let identity = symbol.identity();
    let mut snapshot = SpreadState {
        source: None,
        target: None,
        keys: vec![SnapshotKey {
            key: Key::Symbol(symbol),
            order: 0,
        }],
        cursor: 0,
        admission: 0,
        collection: 0,
        released: false,
    };
    let mut pending = GcTrace::with_symbols([identity].into_iter(), 1, 0).unwrap();
    snapshot.trace(&mut pending);
    assert!(pending.symbol_is_marked(identity));
    // No source object or value slot retains the Symbol: the key snapshot is
    // the sole strong owner. Dropping that storage removes the trace edge.
    snapshot.keys.clear();
    let mut pending = GcTrace::with_symbols([identity].into_iter(), 1, 0).unwrap();
    snapshot.trace(&mut pending);
    assert!(!pending.symbol_is_marked(identity));
    assert!(pending.pop().is_none());
}

#[derive(Default)]
struct Host;
impl JsHost for Host {
    fn call(&mut self, name: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        match name {
            "throw" => Err(JsException::new("Error", "getter failed")),
            _ => Ok(JsValue::Undefined),
        }
    }
}
fn id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object expected")
    };
    id
}
fn program(code: Vec<I>, registers: u16) -> JsProgram {
    JsProgram {
        module: None,
        source: None,
        source_url: "fixture:spread-storage.js".into(),
        entry: 0,
        functions: vec![JsFunction {
            name: "<script>".into(),
            params: Vec::new(),
            parameter_plan: None,
            locals: Vec::new(),
            lexicals: Vec::new(),
            arrow: false,
            generator: false,
            async_function: false,
            strict: false,
            code,
            register_count: registers,
            locations: Vec::new(),
        }],
    }
}
fn state(vm: &mut JsRuntime, target: u64, source: u64) -> u64 {
    id(vm
        .object(
            ObjectKind::ObjectSpread(Box::new(SpreadState {
                source: Some(source),
                target: Some(target),
                keys: Vec::new(),
                cursor: 0,
                admission: 0,
                collection: vm.stats.collections,
                released: false,
            })),
            None,
        )
        .unwrap())
}
fn next(vm: &mut JsRuntime, state: u64) -> JsValue {
    let InvocationResult::Value(value) = vm
        .call_object_spread_builtin("[[objectSpread.next]]", vec![JsValue::Object(state)])
        .unwrap()
    else {
        panic!("native value expected")
    };
    value
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    while vm.run(&mut Host)? != JsRunResult::Idle {}
    Ok(())
}

#[test]
fn copy_operands_are_verified_and_arbitrary_target_brands_are_checked() {
    for instruction in [
        I::CopyDataProperties {
            target: 1,
            source: 0,
        },
        I::CopyDataProperties {
            target: 0,
            source: 1,
        },
    ] {
        assert!(matches!(
            verify_js(&program(vec![instruction], 1)),
            Err(JsError::Verification(_))
        ));
    }
    let mut vm = JsRuntime::new(JsLimits::default());
    let array = vm.array(Vec::new()).unwrap();
    for target in [JsValue::Null, JsValue::Number(1.0), array] {
        assert!(matches!(
            vm.copy_data_properties(target, JsValue::Null, &mut Host),
            Err(Fault::Fatal(JsError::Verification(_)))
        ));
    }
    let target = vm.ordinary().unwrap();
    assert!(
        vm.copy_data_properties(target.clone(), JsValue::Null, &mut Host)
            .is_ok()
    );
    let private = vm.arguments_new().unwrap();
    assert!(matches!(
        vm.copy_data_properties(target.clone(), private, &mut Host),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    for source in [
        JsValue::HostObject(1),
        JsValue::HostFunction("native".into()),
    ] {
        assert!(matches!(
            vm.copy_data_properties(target.clone(), source, &mut Host),
            Err(Fault::Fatal(JsError::Unsupported(_)))
        ));
    }
}

#[test]
fn private_snapshot_orders_indices_then_strings_then_symbols_and_keeps_utf16() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    let symbol = JsWellKnownSymbol::Iterator.symbol();
    for name in [
        Key::Symbol(symbol.clone()),
        pkey("8"),
        pkey("b"),
        pkey("2"),
        pkey("01"),
        Key::String(vec![0xd800]),
    ] {
        vm.own_set(source, name, JsValue::Null).unwrap();
    }
    let snapshot = state(&mut vm, target, source);
    vm.spread_snapshot(snapshot).unwrap();
    assert_eq!(
        (0..6).map(|_| next(&mut vm, snapshot)).collect::<Vec<_>>(),
        vec![
            JsValue::string("2"),
            JsValue::string("8"),
            JsValue::string("b"),
            JsValue::string("01"),
            JsValue::utf16(vec![0xd800]),
            JsValue::Symbol(symbol),
        ]
    );
    assert_eq!(next(&mut vm, snapshot), JsValue::Undefined);
    vm.release_object_spread(snapshot);
    for name in [
        "[[objectSpread.next]]",
        "[[objectSpread.enumerable]]",
        "[[objectSpread.define]]",
    ] {
        assert!(matches!(
            vm.call_object_spread_builtin(name, vec![JsValue::Object(snapshot), JsValue::Null]),
            Err(Fault::Fatal(JsError::Verification(_)))
        ));
        assert!(matches!(
            vm.call_object_spread_builtin(name, vec![JsValue::Object(target)]),
            Err(Fault::Fatal(JsError::Verification(_)))
        ));
    }
}

#[test]
fn current_descriptor_is_read_after_snapshot_without_getter_invocation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    vm.define_accessor(
        source,
        key("getter"),
        Some(JsValue::HostFunction("throw".into())),
        None,
    )
    .unwrap();
    vm.own_set(source, key("later"), JsValue::Number(2.0))
        .unwrap();
    let snapshot = state(&mut vm, target, source);
    vm.spread_snapshot(snapshot).unwrap();
    assert_eq!(next(&mut vm, snapshot), JsValue::string("getter"));
    assert!(matches!(
        vm.call_object_spread_builtin(
            "[[objectSpread.enumerable]]",
            vec![JsValue::Object(snapshot)]
        )
        .unwrap(),
        InvocationResult::Value(JsValue::Boolean(true))
    ));
    vm.get_object_mut(source).unwrap().properties[1].enumerable = false;
    vm.own_set(source, key("added"), JsValue::Number(3.0))
        .unwrap();
    assert_eq!(next(&mut vm, snapshot), JsValue::string("later"));
    assert!(matches!(
        vm.call_object_spread_builtin(
            "[[objectSpread.enumerable]]",
            vec![JsValue::Object(snapshot)]
        )
        .unwrap(),
        InvocationResult::Value(JsValue::Boolean(false))
    ));
    assert_eq!(next(&mut vm, snapshot), JsValue::Undefined);
}

#[test]
fn snapshot_gc_roots_source_target_and_deleted_symbol_keys_until_release() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    let child = id(vm.ordinary().unwrap());
    let symbol = JsSymbol::new(Some(Arc::from(key("snapshot-only"))));
    vm.own_set(source, Key::Symbol(symbol.clone()), JsValue::Object(child))
        .unwrap();
    let snapshot = state(&mut vm, target, source);
    let root = vm.retain(JsValue::Object(snapshot));
    vm.spread_snapshot(snapshot).unwrap();
    let admission = vm.spread_state(snapshot).unwrap().admission;
    vm.collect();
    for object in [target, source, child] {
        assert!(vm.get_object(object).is_ok());
    }
    vm.get_object_mut(source).unwrap().properties.clear();
    vm.collect();
    assert_eq!(next(&mut vm, snapshot), JsValue::Symbol(symbol));
    assert!(vm.get_object(child).is_err());
    let before = vm.stats.owned_heap_bytes;
    vm.release_object_spread(snapshot);
    assert_eq!(vm.stats.owned_heap_bytes, before - admission);
    assert!(vm.deferred_fault.is_none());
    vm.collect();
    assert!(vm.get_object(target).is_err());
    assert!(vm.get_object(source).is_err());
    vm.release(root);
}

#[test]
fn partial_snapshot_admission_and_reserve_failures_release_owned_bytes_and_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    vm.own_set(
        source,
        key("a source key large enough to fail payload admission"),
        JsValue::Null,
    )
    .unwrap();
    let snapshot = state(&mut vm, target, source);
    let before = vm.stats.owned_heap_bytes;
    let debt = vm.bytes_since_collection;
    vm.limits.heap_bytes = before + std::mem::size_of::<SnapshotKey>();
    assert!(matches!(
        vm.spread_snapshot(snapshot),
        Err(JsError::Resource(_))
    ));
    assert_eq!(vm.spread_state(snapshot).unwrap().keys.len(), 0);
    vm.release_object_spread(snapshot);
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bytes_since_collection, debt);
    assert!(vm.deferred_fault.is_none());
    vm.limits.heap_bytes = before;
    assert!(matches!(
        vm.reserve_spread_property(target),
        Err(JsError::Resource(_))
    ));
    assert_eq!(vm.get_object(target).unwrap().properties.capacity(), 0);
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bytes_since_collection, debt);
}

#[test]
fn ordinary_spare_property_capacity_survives_collection_recount() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let root = vm.retain(JsValue::Object(target));
    vm.collect();
    let baseline = vm.stats.owned_heap_bytes;
    vm.reserve_spread_property(target).unwrap();
    let bytes =
        vm.get_object(target).unwrap().properties.capacity() * std::mem::size_of::<Property>();
    assert!(bytes > 0);
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, baseline + bytes);
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, baseline + bytes);
    vm.release(root);
}

#[test]
fn failed_definition_admission_keeps_target_and_temporary_debt_unchanged() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    vm.own_set(source, key("x"), JsValue::Null).unwrap();
    let snapshot = state(&mut vm, target, source);
    vm.spread_snapshot(snapshot).unwrap();
    next(&mut vm, snapshot);
    let before = vm.stats.owned_heap_bytes;
    let debt = vm.bytes_since_collection;
    let payload = 2 + value_bytes(&JsValue::Null) + 96;
    // The key/value copy can be admitted, but the first property-buffer reserve
    // cannot. Both local admissions must unwind without altering the target.
    vm.limits.heap_bytes = before + payload;
    assert!(matches!(
        vm.object_spread_define(snapshot, JsValue::Null),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bytes_since_collection, debt);
    assert!(vm.get_object(target).unwrap().properties.is_empty());
    assert_eq!(vm.get_object(target).unwrap().properties.capacity(), 0);
}

#[test]
fn long_common_prefix_key_scans_exhaust_fuel_before_get_or_definition() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    let mut long = vec![u16::from(b'a'); 4096];
    for index in 0..8 {
        long[4095] = u16::from(b'0') + index;
        vm.own_set(source, Key::String(long.clone()), JsValue::Null)
            .unwrap();
        vm.own_set(target, Key::String(long.clone()), JsValue::Null)
            .unwrap();
    }
    let snapshot = state(&mut vm, target, source);
    vm.spread_snapshot(snapshot).unwrap();
    next(&mut vm, snapshot);
    vm.limits.fuel = vm.job_fuel + 1000;
    assert!(
        matches!(vm.call_object_spread_builtin("[[objectSpread.enumerable]]", vec![JsValue::Object(snapshot)]), Err(Fault::Fatal(JsError::Resource(message))) if message.contains("fuel"))
    );
    vm.limits.fuel = vm.job_fuel + 1000;
    assert!(
        matches!(vm.object_spread_define(snapshot, JsValue::Number(42.0)), Err(Fault::Fatal(JsError::Resource(message))) if message.contains("fuel"))
    );
    assert!(
        vm.get_object(target)
            .unwrap()
            .properties
            .iter()
            .all(|property| property.value == JsValue::Null)
    );
}

#[test]
fn arbitrary_ordinary_target_descriptor_checks_precede_definition() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = id(vm.ordinary().unwrap());
    let source = id(vm.ordinary().unwrap());
    vm.own_set(source, key("x"), JsValue::Number(2.0)).unwrap();
    vm.own_set(target, key("x"), JsValue::Number(1.0)).unwrap();
    let snapshot = state(&mut vm, target, source);
    vm.spread_snapshot(snapshot).unwrap();
    next(&mut vm, snapshot);
    vm.get_object_mut(target).unwrap().properties[0].configurable = false;
    assert!(matches!(
        vm.object_spread_define(snapshot, JsValue::Number(2.0)),
        Err(Fault::Native(_))
    ));
    assert_eq!(
        vm.get_object(target).unwrap().properties[0].value,
        JsValue::Number(1.0)
    );
    vm.get_object_mut(target).unwrap().properties[0].configurable = true;
    vm.get_object_mut(target).unwrap().properties[0].writable = false;
    vm.get_object_mut(target).unwrap().extensible = false;
    vm.object_spread_define(snapshot, JsValue::Number(2.0))
        .unwrap();
    let property = &vm.get_object(target).unwrap().properties[0];
    assert_eq!(property.value, JsValue::Number(2.0));
    assert!(property.writable && property.enumerable && property.configurable);
    vm.get_object_mut(target).unwrap().properties.clear();
    assert!(matches!(
        vm.object_spread_define(snapshot, JsValue::Number(3.0)),
        Err(Fault::Native(_))
    ));
    assert!(vm.get_object(target).unwrap().properties.is_empty());
}

#[test]
fn caught_getter_failure_releases_snapshot_before_authored_frame_continues() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = id(vm.ordinary().unwrap());
    vm.define_accessor(
        source,
        key("fail"),
        Some(JsValue::HostFunction("throw".into())),
        None,
    )
    .unwrap();
    for index in 0..64 {
        vm.own_set(source, key(&format!("key-{index}")), JsValue::Null)
            .unwrap();
    }
    let target = vm.ordinary().unwrap();
    vm.define_global("source", JsValue::Object(source));
    vm.define_global("target", target);
    vm.install(program(
        vec![
            I::GetName {
                dst: 0,
                name: "target".into(),
            },
            I::GetName {
                dst: 1,
                name: "source".into(),
            },
            I::PushCatch {
                target: 6,
                register: 2,
            },
            I::CopyDataProperties {
                target: 0,
                source: 1,
            },
            I::PopCatch,
            I::Jump { target: 7 },
            I::SetName {
                name: "caught".into(),
                src: 2,
            },
            I::Constant {
                dst: 2,
                value: C::Undefined,
            },
            I::Return { value: 2 },
        ],
        3,
    ))
    .unwrap();
    finish(&mut vm).unwrap();
    assert!(matches!(vm.get_global("caught"), JsValue::Object(_)));
    let snapshots: Vec<_> = vm
        .heap
        .keys()
        .copied()
        .filter(|id| {
            matches!(
                vm.get_object(*id).map(|object| &object.kind),
                Ok(ObjectKind::ObjectSpread(_))
            )
        })
        .collect();
    assert_eq!(snapshots.len(), 1);
    for id in snapshots {
        let ObjectKind::ObjectSpread(state) = &vm.get_object(id).unwrap().kind else {
            unreachable!()
        };
        assert!(
            state.released
                && state.keys.capacity() == 0
                && state.source.is_none()
                && state.target.is_none()
        );
        assert_eq!(state.admission, 0);
    }
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn frame_cancellation_releases_live_snapshot_without_guest_cleanup() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = id(vm.ordinary().unwrap());
    vm.own_set(source, key("x"), JsValue::Null).unwrap();
    let target = vm.ordinary().unwrap();
    vm.copy_data_properties(target, JsValue::Object(source), &mut Host)
        .unwrap();
    let snapshot = vm.frames.last().unwrap().spread_state.unwrap();
    let bytes = vm.spread_state(snapshot).unwrap().admission;
    let before = vm.stats.owned_heap_bytes;
    vm.cancel();
    assert!(vm.frames.is_empty());
    assert_eq!(vm.stats.owned_heap_bytes, before - bytes);
    let ObjectKind::ObjectSpread(state) = &vm.get_object(snapshot).unwrap().kind else {
        unreachable!()
    };
    assert!(state.released && state.keys.capacity() == 0);
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn strict_arguments_callee_has_real_restricted_attributes_and_still_throws() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut source = program(
        vec![
            I::Closure {
                dst: 0,
                function: 1,
            },
            I::Constant {
                dst: 2,
                value: C::Undefined,
            },
            I::Call {
                dst: 1,
                callee: 0,
                this: 2,
                args: Vec::new(),
            },
            I::SetName {
                name: "capturedArguments".into(),
                src: 1,
            },
            I::Constant {
                dst: 3,
                value: C::String(key("callee").into()),
            },
            I::PushCatch {
                target: 9,
                register: 4,
            },
            I::GetProperty {
                dst: 5,
                object: 1,
                key: 3,
            },
            I::PopCatch,
            I::Jump { target: 10 },
            I::SetName {
                name: "readError".into(),
                src: 4,
            },
            I::PushCatch {
                target: 14,
                register: 4,
            },
            I::SetProperty {
                object: 1,
                key: 3,
                value: 2,
            },
            I::PopCatch,
            I::Jump { target: 15 },
            I::SetName {
                name: "writeError".into(),
                src: 4,
            },
            I::Return { value: 2 },
        ],
        6,
    );
    source.functions.push(JsFunction {
        name: "strictArguments".into(),
        params: Vec::new(),
        parameter_plan: None,
        locals: Vec::new(),
        lexicals: Vec::new(),
        arrow: false,
        generator: false,
        async_function: false,
        strict: true,
        register_count: 1,
        locations: Vec::new(),
        code: vec![
            I::GetName {
                dst: 0,
                name: "arguments".into(),
            },
            I::Return { value: 0 },
        ],
    });
    vm.install(source).unwrap();
    finish(&mut vm).unwrap();
    let arguments = id(vm.get_global("capturedArguments"));
    let property = vm
        .own_descriptor(arguments, &pkey("callee"))
        .unwrap()
        .unwrap();
    assert!(property.accessor);
    assert!(!property.enumerable && !property.configurable);
    assert_eq!(property.getter, vm.restricted_thrower.map(JsValue::Object));
    assert_eq!(property.setter, property.getter);
    for name in ["readError", "writeError"] {
        let error = vm.get_global(name);
        assert!(matches!(error, JsValue::Object(_)));
        assert_eq!(
            vm.get(&error, &pkey("name"), &mut Host).unwrap(),
            JsValue::string("TypeError")
        );
    }
}

#[test]
fn rest_exclusions_use_prepared_keys_and_keep_snapshot_order() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = id(vm.ordinary().unwrap());
    let target = id(vm.ordinary().unwrap());
    let symbol = JsSymbol::new(Some(Arc::from(vec![65u16])));
    let other = JsSymbol::new(Some(Arc::from(vec![65u16])));
    for name in [
        pkey("a"),
        pkey("keep"),
        pkey("0"),
        Key::String(vec![0xd800]),
        Key::Symbol(symbol.clone()),
        Key::Symbol(other.clone()),
    ] {
        vm.own_set(source, name, JsValue::Number(7.0)).unwrap();
    }
    // A real continuation supplies rooted registers without running a guest.
    vm.copy_data_properties(JsValue::Object(target), JsValue::Object(source), &mut Host)
        .unwrap();
    let owner = vm.frames.last_mut().unwrap();
    owner.registers[0] = JsValue::string("a");
    owner.registers[1] = JsValue::Symbol(symbol);
    owner.registers[2] = JsValue::utf16(vec![0xd800]);
    let snapshot = owner.spread_state.unwrap();
    let admission = vm.spread_state(snapshot).unwrap().admission;
    vm.spread_exclude_keys(snapshot, &[0, 1, 2, 0]).unwrap();
    let remaining: Vec<_> = vm
        .spread_state(snapshot)
        .unwrap()
        .keys
        .iter()
        .map(|entry| entry.key.clone())
        .collect();
    assert_eq!(remaining, vec![pkey("0"), pkey("keep"), Key::Symbol(other)]);
    assert_eq!(vm.spread_state(snapshot).unwrap().admission, admission);
    vm.cancel();
    assert!(vm.frames.is_empty());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn rest_comparison_admission_precedes_snapshot_mutation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = id(vm.ordinary().unwrap());
    let target = id(vm.ordinary().unwrap());
    vm.own_set(source, pkey("a"), JsValue::Null).unwrap();
    vm.own_set(source, pkey("b"), JsValue::Null).unwrap();
    vm.copy_data_properties(JsValue::Object(target), JsValue::Object(source), &mut Host)
        .unwrap();
    let owner = vm.frames.last_mut().unwrap();
    owner.registers[0] = JsValue::string("a");
    let snapshot = owner.spread_state.unwrap();
    let before: Vec<_> = vm
        .spread_state(snapshot)
        .unwrap()
        .keys
        .iter()
        .map(|entry| entry.key.clone())
        .collect();
    vm.limits.fuel = vm.job_fuel + 2;
    assert!(matches!(
        vm.spread_exclude_keys(snapshot, &[0]),
        Err(JsError::Resource(_))
    ));
    let after: Vec<_> = vm
        .spread_state(snapshot)
        .unwrap()
        .keys
        .iter()
        .map(|entry| entry.key.clone())
        .collect();
    assert_eq!(before, after);
    vm.cancel();
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn rest_exclusions_reject_unprepared_values_without_coercion() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = id(vm.ordinary().unwrap());
    let target = id(vm.ordinary().unwrap());
    vm.own_set(source, pkey("a"), JsValue::Null).unwrap();
    vm.copy_data_properties(JsValue::Object(target), JsValue::Object(source), &mut Host)
        .unwrap();
    let owner = vm.frames.last_mut().unwrap();
    owner.registers[0] = JsValue::Object(source);
    let snapshot = owner.spread_state.unwrap();
    assert!(matches!(
        vm.spread_exclude_keys(snapshot, &[0]),
        Err(JsError::Verification(_))
    ));
    assert_eq!(vm.spread_state(snapshot).unwrap().keys.len(), 1);
    vm.cancel();
    assert!(vm.deferred_fault.is_none());
}
