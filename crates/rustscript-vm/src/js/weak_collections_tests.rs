use super::*;

fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("test object")
    };
    *id
}
fn fresh(vm: &mut JsRuntime, map: bool) -> JsValue {
    vm.new_weak_collection(map, vm.weak_collection_intrinsics[if map { 1 } else { 3 }])
        .unwrap()
}
fn call(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, Fault> {
    match vm.call_weak_collection_builtin(name, this, args, None, &mut JsEmptyHost)? {
        InvocationResult::Value(value) => Ok(value),
        _ => panic!("synchronous weak collection method"),
    }
}

#[test]
fn identity_index_balances_mixed_mutations_reuses_slots_and_prunes_without_payload_tombstones() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    let mid = id(&map);
    let mut model = BTreeMap::new();
    let mut random = 0x47ab19u64;
    for step in 0..2048u32 {
        random = random
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let n = (random >> 32) % 257;
        let key = if n & 1 == 0 {
            WeakKey::Object(n)
        } else {
            WeakKey::Symbol(n)
        };
        if random & 3 == 0 {
            assert_eq!(
                vm.weak_delete(mid, key).unwrap(),
                model.remove(&key).is_some()
            );
        } else {
            vm.weak_insert(mid, key, JsValue::Number(step as f64))
                .unwrap();
            model.insert(key, step);
        }
        if step % 31 == 0 {
            let state = vm.weak_collection(mid).unwrap();
            state.assert_valid();
            assert_eq!(state.len(), model.len());
            for (key, value) in &model {
                assert_eq!(state.get(*key), Some(&JsValue::Number(*value as f64)));
            }
        }
    }
    let retained = vm.weak_collection(mid).unwrap().heap_bytes();
    let keys = model.keys().copied().collect::<Vec<_>>();
    let before = vm.job_fuel;
    for key in &keys {
        assert!(vm.weak_search(mid, *key).unwrap().0.is_some());
    }
    assert!(vm.job_fuel - before < 12 * keys.len() as u64);
    for key in &keys {
        assert!(vm.weak_delete(mid, *key).unwrap());
    }
    vm.weak_collection(mid).unwrap().assert_valid();
    for key in &keys {
        vm.weak_insert(mid, *key, JsValue::Number(1.0)).unwrap();
    }
    assert_eq!(vm.weak_collection(mid).unwrap().heap_bytes(), retained);
    let ObjectKind::WeakCollection(state) = &mut vm.get_object_mut(mid).unwrap().kind else {
        panic!()
    };
    state.retain(|key| matches!(key, WeakKey::Symbol(_)));
    state.assert_valid();
    assert!(
        state
            .iter()
            .all(|(key, _)| matches!(key, WeakKey::Symbol(_)))
    );
}

#[test]
fn symbols_and_objects_are_identity_keys_without_conversion_or_strong_symbol_metadata() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    let text: Arc<[u16]> = vec![0xd800; 256].into();
    let weak_description = Arc::downgrade(&text);
    let symbol = JsSymbol::new(Some(text));
    let same_description = JsSymbol::new(Some(Arc::from(vec![0xd800; 256])));
    assert!(!symbol.is_registered());
    call(
        &mut vm,
        "WeakMap.prototype.set",
        map.clone(),
        vec![JsValue::Symbol(symbol.clone()), JsValue::Number(7.0)],
    )
    .unwrap();
    assert_eq!(
        call(
            &mut vm,
            "WeakMap.prototype.get",
            map.clone(),
            vec![JsValue::Symbol(symbol.clone())]
        )
        .unwrap(),
        JsValue::Number(7.0)
    );
    assert_eq!(
        call(
            &mut vm,
            "WeakMap.prototype.has",
            map.clone(),
            vec![JsValue::Symbol(same_description)]
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    drop(symbol);
    assert!(
        weak_description.upgrade().is_none(),
        "weak key retained Symbol metadata"
    );
    let key = vm.create_is_html_dda().unwrap();
    assert!(!key.is_truthy());
    assert_eq!(
        call(
            &mut vm,
            "WeakMap.prototype.set",
            map.clone(),
            vec![key.clone(), JsValue::Number(9.0)]
        )
        .unwrap(),
        map
    );
    assert_eq!(
        call(&mut vm, "WeakMap.prototype.get", map.clone(), vec![key]).unwrap(),
        JsValue::Number(9.0)
    );
    let well_known = JsWellKnownSymbol::Iterator.symbol();
    assert!(!well_known.is_registered());
    call(
        &mut vm,
        "WeakMap.prototype.set",
        map.clone(),
        vec![JsValue::Symbol(well_known.clone()), JsValue::Null],
    )
    .unwrap();
    assert_eq!(
        call(
            &mut vm,
            "WeakMap.prototype.get",
            map,
            vec![JsValue::Symbol(well_known)]
        )
        .unwrap(),
        JsValue::Null
    );
}

#[test]
fn registered_symbols_and_primitive_keys_use_exact_query_and_insertion_results() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let register = vm.builtin("Symbol.for").unwrap();
    vm.enqueue_call(
        register,
        JsValue::Undefined,
        vec![JsValue::string("weak-test")],
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    let registered = vm.last_result().clone();
    let JsValue::Symbol(symbol) = &registered else {
        panic!()
    };
    assert!(symbol.is_registered());
    for map_kind in [false, true] {
        let collection = fresh(&mut vm, map_kind);
        let prefix = if map_kind { "WeakMap" } else { "WeakSet" };
        for key in [
            registered.clone(),
            JsValue::Null,
            JsValue::Undefined,
            JsValue::Number(1.0),
            JsValue::string("x"),
            JsValue::BigInt(JsBigInt::from_u64(1)),
        ] {
            for method in ["has", "delete"] {
                assert_eq!(
                    call(
                        &mut vm,
                        &format!("{prefix}.prototype.{method}"),
                        collection.clone(),
                        vec![key.clone()]
                    )
                    .unwrap(),
                    JsValue::Boolean(false)
                );
            }
            if map_kind {
                assert_eq!(
                    call(
                        &mut vm,
                        "WeakMap.prototype.get",
                        collection.clone(),
                        vec![key.clone()]
                    )
                    .unwrap(),
                    JsValue::Undefined
                );
            }
            assert!(matches!(
                call(
                    &mut vm,
                    &format!(
                        "{prefix}.prototype.{}",
                        if map_kind { "set" } else { "add" }
                    ),
                    collection.clone(),
                    vec![key]
                ),
                Err(Fault::Native(_))
            ));
        }
        assert_eq!(vm.weak_collection(id(&collection)).unwrap().len(), 0);
    }
}

#[test]
fn receiver_brand_precedes_explicit_native_key_boundary() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    let set = fresh(&mut vm, false);
    for key in [
        JsValue::HostObject(17),
        JsValue::HostFunction("native".into()),
    ] {
        let error = call(
            &mut vm,
            "WeakMap.prototype.set",
            set.clone(),
            vec![key.clone()],
        );
        assert!(
            matches!(error, Err(Fault::Native(JsException { name, .. })) if name == "TypeError")
        );
        let error = call(&mut vm, "WeakMap.prototype.set", map.clone(), vec![key]);
        assert!(
            matches!(error, Err(Fault::Native(JsException { name, .. })) if name == "UnsupportedError")
        );
    }
    assert_eq!(vm.weak_collection(id(&map)).unwrap().len(), 0);
}

#[test]
fn failed_admission_preserves_old_value_and_delete_releases_actual_payload_before_gc() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    let mid = id(&map);
    let key = WeakKey::Object(id(&vm.ordinary().unwrap()));
    let payload: Arc<[u16]> = vec![0xd800; 4096].into();
    let weak = Arc::downgrade(&payload);
    vm.weak_insert(mid, key, JsValue::String(payload)).unwrap();
    let bytes = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = bytes;
    assert!(matches!(
        vm.weak_insert(mid, key, JsValue::string("replacement")),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.stats.owned_heap_bytes, bytes);
    assert!(weak.upgrade().is_some());
    assert!(vm.weak_delete(mid, key).unwrap());
    assert!(weak.upgrade().is_none());
    assert!(vm.stats.owned_heap_bytes < bytes);
    let entries = vm.weak_collection(mid).unwrap().len();
    vm.limits.fuel = vm.job_fuel;
    assert!(matches!(
        vm.weak_insert(mid, key, JsValue::Undefined),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.weak_collection(mid).unwrap().len(), entries);
}

#[test]
fn constructor_uses_public_iterator_protocol_and_unbranded_intrinsic_prototype() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key = vm.ordinary().unwrap();
    let entry = vm
        .array(vec![Some(key.clone()), Some(JsValue::Number(42.0))])
        .unwrap();
    let iterable = vm.array(vec![Some(entry)]).unwrap();
    let construct = vm
        .save_helper(
            "test weak constructor".into(),
            vec!["constructor".into(), "items".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "constructor".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "items".into(),
                },
                I::Construct {
                    dst: 2,
                    callee: 0,
                    args: vec![1],
                },
                I::Return { value: 2 },
            ],
            3,
        )
        .unwrap();
    let constructor = JsValue::Object(vm.weak_collection_intrinsics[0]);
    vm.enqueue_call(construct, JsValue::Undefined, vec![constructor, iterable])
        .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    let map = vm.last_result().clone();
    assert_eq!(
        call(&mut vm, "WeakMap.prototype.get", map, vec![key]).unwrap(),
        JsValue::Number(42.0)
    );
    let prototype = JsValue::Object(vm.weak_collection_intrinsics[1]);
    assert!(matches!(
        call(
            &mut vm,
            "WeakMap.prototype.has",
            prototype,
            vec![JsValue::Null]
        ),
        Err(Fault::Native(_))
    ));
}
