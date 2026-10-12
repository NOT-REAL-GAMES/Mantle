use super::*;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("test object")
    };
    *id
}
fn array(vm: &mut JsRuntime, length: u32) -> JsValue {
    let result = vm
        .object(ObjectKind::Array(length), Some(vm.array_prototype))
        .unwrap();
    vm.retain(result.clone());
    result
}
fn property(vm: &JsRuntime, value: &JsValue, name: &str) -> Option<Property> {
    vm.own_descriptor(oid(value), &pkey(name)).unwrap()
}
fn fill(vm: &mut JsRuntime, value: &JsValue, start: f64, end: f64) -> f64 {
    vm.array_fill_chunk(value, start, end, &JsValue::Number(7.0))
        .unwrap()
}

#[test]
fn bounded_fill_creates_indices_without_allocating_logical_length_and_keeps_order() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, u32::MAX);
    vm.own_set(oid(&value), pkey("tail"), JsValue::Number(1.0))
        .unwrap();
    assert_eq!(
        fill(&mut vm, &value, 0.0, f64::from(u32::MAX)),
        CHUNK as f64
    );
    let object = vm.get_object(oid(&value)).unwrap();
    assert_eq!(object.properties.len(), CHUNK + 2);
    assert_eq!(object.properties[0].key, pkey("length"));
    assert_eq!(object.properties[1].key, pkey("tail"));
    assert_eq!(object.properties[2].key, pkey("0"));
    assert_eq!(
        property(&vm, &value, "1023").unwrap().value,
        JsValue::Number(7.0)
    );
    assert!(property(&vm, &value, "1024").is_none());
    assert_eq!(
        property(&vm, &value, "length").unwrap().value,
        JsValue::Number(u32::MAX as f64)
    );
    assert_eq!(
        fill(&mut vm, &value, 4294967294.0, 4294967295.0),
        4294967295.0
    );
    assert_eq!(
        property(&vm, &value, "4294967294").unwrap().value,
        JsValue::Number(7.0)
    );
    assert!(property(&vm, &value, "4294967295").is_none());
}

#[test]
fn existing_slots_keep_order_flags_and_mask_exotic_prototypes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, 3);
    for name in ["2", "0", "1"] {
        vm.own_set(oid(&value), pkey(name), JsValue::Number(1.0))
            .unwrap();
    }
    let original = vm
        .get_object(oid(&value))
        .unwrap()
        .properties
        .iter()
        .map(|p| p.key.clone())
        .collect::<Vec<_>>();
    let exotic = vm
        .object(ObjectKind::Boxed(JsValue::string("abc")), None)
        .unwrap();
    let object = vm.get_object_mut(oid(&value)).unwrap();
    object.extensible = false;
    object.prototype = Some(oid(&exotic));
    object.properties[1].enumerable = false;
    object.properties[1].configurable = false;
    object.properties[0].writable = false;
    assert_eq!(fill(&mut vm, &value, 0.0, 3.0), 3.0);
    let object = vm.get_object(oid(&value)).unwrap();
    assert_eq!(
        object
            .properties
            .iter()
            .map(|p| p.key.clone())
            .collect::<Vec<_>>(),
        original
    );
    assert!(!object.properties[1].enumerable && !object.properties[1].configurable);
    assert!(!object.properties[0].writable);
    assert!(
        object.properties[1..]
            .iter()
            .all(|p| p.value == JsValue::Number(7.0))
    );
}

#[test]
fn holes_require_extensibility_and_known_ordinary_prototype_resolution() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, 3);
    vm.get_object_mut(oid(&value)).unwrap().extensible = false;
    assert_eq!(fill(&mut vm, &value, 0.0, 3.0), 0.0);
    vm.get_object_mut(oid(&value)).unwrap().extensible = true;
    let nearer = vm.ordinary().unwrap();
    let farther = vm.ordinary().unwrap();
    vm.own_set(oid(&nearer), pkey("1"), JsValue::Number(10.0))
        .unwrap();
    vm.define_accessor(
        oid(&farther),
        pkey("1"),
        None,
        Some(JsValue::HostFunction("setter".into())),
    )
    .unwrap();
    vm.get_object_mut(oid(&nearer)).unwrap().prototype = Some(oid(&farther));
    vm.get_object_mut(oid(&value)).unwrap().prototype = Some(oid(&nearer));
    // The nearer writable data property masks the farther setter.
    assert_eq!(fill(&mut vm, &value, 0.0, 3.0), 3.0);
    assert_eq!(
        property(&vm, &nearer, "1").unwrap().value,
        JsValue::Number(10.0)
    );
    let other = array(&mut vm, 3);
    vm.get_object_mut(oid(&other)).unwrap().prototype = Some(oid(&farther));
    assert_eq!(fill(&mut vm, &other, 0.0, 3.0), 0.0);
    assert!(property(&vm, &other, "0").is_none());
    let exotic = vm
        .object(ObjectKind::Boxed(JsValue::string("")), None)
        .unwrap();
    vm.get_object_mut(oid(&other)).unwrap().prototype = Some(oid(&exotic));
    assert_eq!(fill(&mut vm, &other, 0.0, 3.0), 0.0);
}

#[test]
fn unsafe_chunk_is_unmodified_and_current_length_is_rechecked() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, 3000);
    vm.own_set(oid(&value), pkey("999"), JsValue::Number(9.0))
        .unwrap();
    vm.get_object_mut(oid(&value)).unwrap().properties[1].writable = false;
    assert_eq!(fill(&mut vm, &value, 0.0, 1024.0), 0.0);
    assert!(property(&vm, &value, "0").is_none());
    assert_eq!(fill(&mut vm, &value, 1024.0, 3000.0), 2048.0);
    // Model a legal length shrink between resumptions through the shared Set.
    vm.set_with_throw(
        &value,
        pkey("length"),
        JsValue::Number(2048.0),
        &mut JsEmptyHost,
        true,
    )
    .unwrap();
    assert_eq!(fill(&mut vm, &value, 2048.0, 3000.0), 2048.0);
    assert!(property(&vm, &value, "2048").is_none());
}

#[test]
fn proof_fuel_and_payload_storage_are_admitted_before_any_chunk_write() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, CHUNK as u32);
    vm.limits.fuel = vm.job_fuel + 1;
    let error = vm
        .array_fill_chunk(&value, 0.0, CHUNK as f64, &JsValue::Number(1.0))
        .unwrap_err();
    assert!(matches!(error, JsError::Resource(_)));
    assert!(property(&vm, &value, "0").is_none());
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, CHUNK as u32);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 128;
    let error = vm
        .array_fill_chunk(&value, 0.0, CHUNK as f64, &JsValue::string("payload"))
        .unwrap_err();
    assert!(matches!(error, JsError::Resource(_)));
    assert_eq!(vm.get_object(oid(&value)).unwrap().properties.len(), 1);
}

#[test]
fn fill_revalidates_after_yield_and_cancellation_releases_retained_values() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, 1_000_000);
    let text: Arc<[u16]> = Arc::from(vec![65; 64]);
    let function = vm.builtin("Array.prototype.fill").unwrap();
    vm.enqueue_call(function, value.clone(), vec![JsValue::String(text.clone())])
        .unwrap();
    // Use the production quantum. It may complete several chunks before a
    // yield, so mutate the first unwritten index observed at that boundary.
    let boundary = loop {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        let next = vm
            .get_object(oid(&value))
            .unwrap()
            .properties
            .iter()
            .filter_map(|p| property_index(&p.key))
            .max()
            .map(|n| n + 1);
        if let Some(next) = next {
            break next;
        }
    };
    assert!(boundary < 1_000_000);
    let key = pkey(&boundary.to_string());
    vm.own_set(oid(&value), key.clone(), JsValue::Number(1.0))
        .unwrap();
    vm.get_object_mut(oid(&value))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == key)
        .unwrap()
        .writable = false;
    let mut rejected = false;
    for _ in 0..512 {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            Err(JsError::Exception { .. }) => {
                rejected = true;
                break;
            }
            other => panic!("expected readonly failure: {other:?}"),
        }
    }
    assert!(rejected);
    assert_eq!(
        property(&vm, &value, &boundary.to_string()).unwrap().value,
        JsValue::Number(1.0)
    );
    assert!(property(&vm, &value, &(boundary + 1).to_string()).is_none());
    // This separate suspended call has no external array root, so cancellation
    // and collection must release the actual payload, not just its counter.
    let mut vm = JsRuntime::new(JsLimits::default());
    let function = vm.builtin("Array.prototype.fill").unwrap();
    let value = vm
        .object(ObjectKind::Array(1_000_000), Some(vm.array_prototype))
        .unwrap();
    let text: Arc<[u16]> = Arc::from(vec![65; 64]);
    vm.enqueue_call(function, value, vec![JsValue::String(text.clone())])
        .unwrap();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert!(Arc::strong_count(&text) > 1);
    vm.cancel();
    vm.collect();
    assert_eq!(Arc::strong_count(&text), 1);
}

#[test]
fn own_proof_admission_tracks_bounded_key_width_without_charging_symbol_descriptions() {
    let cases = [
        ("short", pkey("4"), true),
        ("four digits", pkey("4444"), true),
        ("ten digits", pkey("4294967294"), false),
        ("eleven digits", pkey("42949672950"), true),
        ("long", Key::String(vec![49; 4096]), true),
        (
            "symbol",
            Key::Symbol(JsSymbol::new(Some(Arc::from(vec![49; 4096])))),
            true,
        ),
    ];
    for (label, key, fits_small_budget) in cases {
        for (budget, succeeds) in [(32, fits_small_budget), (40, true)] {
            let mut vm = JsRuntime::new(JsLimits::default());
            let value = array(&mut vm, u32::MAX);
            vm.own_set(oid(&value), pkey("0"), JsValue::Number(1.0))
                .unwrap();
            vm.own_set(oid(&value), key.clone(), JsValue::Number(9.0))
                .unwrap();
            let before_heap = vm.stats.owned_heap_bytes;
            vm.limits.fuel = vm.job_fuel + budget;
            let result = vm.array_fill_chunk(&value, 0.0, 1.0, &JsValue::Number(7.0));
            if succeeds {
                assert_eq!(result.unwrap(), 1.0, "{label}, budget {budget}");
            } else {
                assert!(
                    matches!(result, Err(JsError::Resource(ref message)) if message.contains("fuel")),
                    "{label}, budget {budget}: {result:?}"
                );
                assert_eq!(vm.stats.owned_heap_bytes, before_heap);
            }
            assert_eq!(
                property(&vm, &value, "0").unwrap().value,
                JsValue::Number(if succeeds { 7.0 } else { 1.0 }),
                "{label}, budget {budget}"
            );
            assert_eq!(
                vm.own_descriptor(oid(&value), &key).unwrap().unwrap().value,
                JsValue::Number(9.0)
            );
            assert_eq!(vm.get_object(oid(&value)).unwrap().properties.len(), 3);
        }
    }
}

#[test]
fn ancestor_proofs_use_the_same_width_bound_and_ignore_unrelated_accessors() {
    let cases = [
        (pkey("4"), true),
        (pkey("4444"), true),
        (pkey("4294967294"), false),
        (pkey("42949672950"), true),
        (Key::String(vec![49; 4096]), true),
        (Key::Symbol(JsWellKnownSymbol::Iterator.symbol()), true),
    ];
    for (key, fits_small_budget) in cases {
        for (budget, succeeds) in [(30, fits_small_budget), (40, true)] {
            let mut vm = JsRuntime::new(JsLimits::default());
            let value = array(&mut vm, u32::MAX);
            let ancestor = vm.ordinary().unwrap();
            vm.define_accessor(
                oid(&ancestor),
                key.clone(),
                None,
                Some(JsValue::HostFunction("must-not-call".into())),
            )
            .unwrap();
            vm.get_object_mut(oid(&ancestor)).unwrap().prototype = None;
            vm.get_object_mut(oid(&value)).unwrap().prototype = Some(oid(&ancestor));
            let before_heap = vm.stats.owned_heap_bytes;
            vm.limits.fuel = vm.job_fuel + budget;
            let result = vm.array_fill_chunk(&value, 0.0, 1.0, &JsValue::Number(7.0));
            if succeeds {
                assert_eq!(result.unwrap(), 1.0, "{key:?}, budget {budget}");
                assert_eq!(
                    property(&vm, &value, "0").unwrap().value,
                    JsValue::Number(7.0)
                );
            } else {
                assert!(
                    matches!(result, Err(JsError::Resource(ref message)) if message.contains("fuel")),
                    "{key:?}, budget {budget}: {result:?}"
                );
                assert!(property(&vm, &value, "0").is_none());
                assert_eq!(vm.stats.owned_heap_bytes, before_heap);
            }
            assert!(
                vm.own_descriptor(oid(&ancestor), &key)
                    .unwrap()
                    .unwrap()
                    .accessor
            );
        }
    }
}

#[test]
fn own_metadata_parse_and_write_admissions_fail_before_mutation_or_allocation() {
    // Three actual properties: length, 0 and 4444. Place the fuel boundary
    // before each successive pass; no admission may be refunded on failure.
    for (budget, charged) in [(3, 4), (4, 18), (18, 31)] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let value = array(&mut vm, 5000);
        for name in ["0", "4444"] {
            vm.own_set(oid(&value), pkey(name), JsValue::Number(1.0))
                .unwrap();
        }
        let before_fuel = vm.job_fuel;
        let before_heap = vm.stats.owned_heap_bytes;
        let before_capacity = vm.get_object(oid(&value)).unwrap().properties.capacity();
        vm.limits.fuel = before_fuel + budget;
        let error = vm
            .array_fill_chunk(&value, 0.0, 1.0, &JsValue::Number(7.0))
            .unwrap_err();
        assert!(matches!(error, JsError::Resource(ref message) if message.contains("fuel")));
        assert_eq!(vm.job_fuel - before_fuel, charged, "budget {budget}");
        assert_eq!(vm.stats.owned_heap_bytes, before_heap);
        assert_eq!(
            vm.get_object(oid(&value)).unwrap().properties.capacity(),
            before_capacity
        );
        for name in ["0", "4444"] {
            assert_eq!(
                property(&vm, &value, name).unwrap().value,
                JsValue::Number(1.0)
            );
        }
    }
}

#[test]
fn ancestor_metadata_parse_and_write_admissions_fail_before_creating_a_hole_property() {
    // The own length proof completes first. Each remaining boundary occurs
    // before the ancestor metadata pass, its parse pass, or the actual write.
    for (budget, charged) in [(9, 11), (11, 13), (13, 26)] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let value = array(&mut vm, 1);
        let ancestor = vm.ordinary().unwrap();
        vm.own_set(oid(&ancestor), pkey("0"), JsValue::Number(1.0))
            .unwrap();
        vm.get_object_mut(oid(&value)).unwrap().prototype = Some(oid(&ancestor));
        let before_fuel = vm.job_fuel;
        let before_heap = vm.stats.owned_heap_bytes;
        let before_capacity = vm.get_object(oid(&value)).unwrap().properties.capacity();
        vm.limits.fuel = before_fuel + budget;
        let error = vm
            .array_fill_chunk(&value, 0.0, 1.0, &JsValue::Number(7.0))
            .unwrap_err();
        assert!(matches!(error, JsError::Resource(ref message) if message.contains("fuel")));
        assert_eq!(vm.job_fuel - before_fuel, charged, "budget {budget}");
        assert_eq!(vm.stats.owned_heap_bytes, before_heap);
        assert_eq!(
            vm.get_object(oid(&value)).unwrap().properties.capacity(),
            before_capacity
        );
        assert!(property(&vm, &value, "0").is_none());
        assert_eq!(
            property(&vm, &ancestor, "0").unwrap().value,
            JsValue::Number(1.0)
        );
    }
}

#[test]
fn full_parse_admission_precedes_an_unsafe_descriptor_early_exit() {
    for inherited in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let value = array(&mut vm, 1);
        let owner = if inherited {
            let ancestor = vm.ordinary().unwrap();
            vm.get_object_mut(oid(&value)).unwrap().prototype = Some(oid(&ancestor));
            ancestor
        } else {
            value.clone()
        };
        vm.define_accessor(
            oid(&owner),
            pkey("0"),
            None,
            Some(JsValue::HostFunction("setter".into())),
        )
        .unwrap();
        // Enough for metadata only. Even though parsing will discover the
        // accessor immediately, the complete parse walk must be admitted first.
        vm.limits.fuel = vm.job_fuel + if inherited { 11 } else { 3 };
        let error = vm
            .array_fill_chunk(&value, 0.0, 1.0, &JsValue::Number(7.0))
            .unwrap_err();
        assert!(matches!(error, JsError::Resource(ref message) if message.contains("fuel")));
        assert!(property(&vm, &owner, "0").unwrap().accessor);
        // With sufficient fuel the exact same descriptor makes the proof
        // decline without invoking it or creating an own data property.
        vm.limits.fuel = vm.job_fuel + 64;
        assert_eq!(fill(&mut vm, &value, 0.0, 1.0), 0.0);
        assert!(property(&vm, &owner, "0").unwrap().accessor);
        if inherited {
            assert!(property(&vm, &value, "0").is_none());
        }
    }
}

#[test]
fn fresh_multichunk_fill_fits_a_reduced_budget_with_all_proof_work_metered() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = array(&mut vm, 10_000);
    vm.get_object_mut(oid(&value)).unwrap().prototype = None;
    vm.limits.fuel = vm.job_fuel + 450_000;
    let mut next = 0.0;
    while next < 10_000.0 {
        let finish = fill(&mut vm, &value, next, 10_000.0);
        assert!(finish > next && finish - next <= CHUNK as f64);
        next = finish;
    }
    let object = vm.get_object(oid(&value)).unwrap();
    assert_eq!(object.properties.len(), 10_001);
    for (index, property) in object.properties[1..].iter().enumerate() {
        assert_eq!(property.key, pkey(&index.to_string()));
        assert_eq!(property.value, JsValue::Number(7.0));
        assert!(property.writable && property.enumerable && property.configurable);
    }
    assert_eq!(
        property(&vm, &value, "length").unwrap().value,
        JsValue::Number(10_000.0)
    );
}
