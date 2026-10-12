use super::*;
fn id(value: &JsValue) -> u64 {
    object_id(value).unwrap()
}
fn fresh(vm: &mut JsRuntime, map: bool) -> JsValue {
    vm.new_collection(map, Some(vm.collection_intrinsics[if map { 1 } else { 4 }]))
        .unwrap()
}
fn call(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    let function = vm.builtin(name)?;
    vm.enqueue_call(function, this, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn result(vm: &mut JsRuntime, value: &JsValue, name: &str) -> JsValue {
    vm.get(value, &pkey(name), &mut JsEmptyHost).unwrap()
}

#[test]
fn indexed_lookup_is_logarithmic_and_deleted_arena_slots_are_reused() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    vm.retain(map.clone());
    let id = id(&map);
    for n in 0..1024 {
        vm.collection_insert(
            id,
            JsValue::Number(n as f64),
            JsValue::Number((n + 1) as f64),
        )
        .unwrap();
    }
    let retained = vm.collection(id).unwrap().heap_bytes();
    let before = vm.job_fuel;
    for n in 0..1024 {
        assert!(vm.collection_has(id, &JsValue::Number(n as f64)).unwrap());
    }
    assert!(vm.job_fuel - before < 16 * 1024);
    // Remove nodes with two children as well as leaves, then reuse every slot.
    for n in (0..1024).step_by(2) {
        assert!(
            vm.collection_delete(id, &JsValue::Number(n as f64))
                .unwrap()
        );
    }
    for n in (1..1024).step_by(2) {
        assert_eq!(
            vm.collection_get(id, &JsValue::Number(n as f64)).unwrap(),
            JsValue::Number((n + 1) as f64)
        );
    }
    for n in (0..1024).step_by(2) {
        vm.collection_insert(id, JsValue::Number(n as f64), JsValue::Number(-1.0))
            .unwrap();
    }
    assert_eq!(vm.collection(id).unwrap().heap_bytes(), retained);
    let mut after = 0;
    let mut ordered = Vec::new();
    while let Some((slot, sequence)) = vm.collection_after(id, after).unwrap() {
        ordered.push(vm.collection_value(id, slot, true).unwrap());
        after = sequence;
    }
    let expected = (1..1024)
        .step_by(2)
        .chain((0..1024).step_by(2))
        .map(|n| JsValue::Number(n as f64))
        .collect::<Vec<_>>();
    assert_eq!(ordered, expected);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}
#[test]
fn same_value_zero_preserves_primitive_and_object_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    let id = id(&map);
    for key in [
        JsValue::Number(-0.0),
        JsValue::Number(0.0),
        JsValue::Number(f64::NAN),
        JsValue::Number(f64::from_bits(0x7ff8000000001234)),
    ] {
        vm.collection_insert(id, key, JsValue::Number(1.0)).unwrap();
    }
    let a = vm.ordinary().unwrap();
    let b = vm.ordinary().unwrap();
    for key in [
        JsValue::Undefined,
        JsValue::Null,
        JsValue::Boolean(false),
        JsValue::string("0"),
        a.clone(),
        b.clone(),
    ] {
        vm.collection_insert(id, key, JsValue::Number(2.0)).unwrap();
    }
    assert_eq!(vm.collection(id).unwrap().length, 8);
    assert!(vm.collection_has(id, &a).unwrap());
    assert!(vm.collection_has(id, &b).unwrap());
    let cursor = vm.collection_cursor(id, Kind::Keys).unwrap();
    let step = vm.collection_next(cursor, true).unwrap();
    let key = result(&mut vm, &step, "value");
    let JsValue::Number(zero) = key else { panic!() };
    assert_eq!(zero.to_bits(), 0);
}
#[test]
fn live_cursors_observe_reinsertion_and_clear_but_completion_is_sticky() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let set = fresh(&mut vm, false);
    vm.retain(set.clone());
    let sid = id(&set);
    for n in 1..=3 {
        vm.collection_insert(sid, JsValue::Number(n as f64), JsValue::Undefined)
            .unwrap();
    }
    let cursor = vm.collection_cursor(sid, Kind::Values).unwrap();
    vm.retain(cursor.clone());
    let first = vm.collection_next(cursor.clone(), false).unwrap();
    assert_eq!(result(&mut vm, &first, "value"), JsValue::Number(1.0));
    vm.collection_delete(sid, &JsValue::Number(2.0)).unwrap();
    vm.collection_insert(sid, JsValue::Number(1.0), JsValue::Undefined)
        .unwrap();
    let next = vm.collection_next(cursor.clone(), false).unwrap();
    assert_eq!(result(&mut vm, &next, "value"), JsValue::Number(3.0));
    call(&mut vm, "Set.prototype.clear", set.clone(), vec![]).unwrap();
    vm.collection_insert(sid, JsValue::Number(4.0), JsValue::Undefined)
        .unwrap();
    let next = vm.collection_next(cursor.clone(), false).unwrap();
    assert_eq!(result(&mut vm, &next, "value"), JsValue::Number(4.0));
    let done = vm.collection_next(cursor.clone(), false).unwrap();
    assert_eq!(result(&mut vm, &done, "done"), JsValue::Boolean(true));
    vm.collection_insert(sid, JsValue::Number(5.0), JsValue::Undefined)
        .unwrap();
    let done = vm.collection_next(cursor, false).unwrap();
    assert_eq!(result(&mut vm, &done, "done"), JsValue::Boolean(true));
}
#[test]
fn sole_iterator_roots_collection_and_deleted_payload_is_released_before_gc() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    let mid = id(&map);
    let text: Arc<[u16]> = vec![0xd800; 1024].into();
    let weak = Arc::downgrade(&text);
    vm.collection_insert(mid, JsValue::Number(1.0), JsValue::String(text))
        .unwrap();
    let cursor = vm.collection_cursor(mid, Kind::Entries).unwrap();
    let token = vm.retain(cursor);
    vm.collect();
    assert!(vm.heap.get(&mid).is_some());
    assert!(weak.upgrade().is_some());
    vm.collection_delete(mid, &JsValue::Number(1.0)).unwrap();
    assert!(weak.upgrade().is_none());
    vm.release(token);
    vm.collect();
    assert!(vm.heap.get(&mid).is_none());
}
#[test]
fn long_prefix_comparison_and_storage_growth_admit_before_mutation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let set = fresh(&mut vm, false);
    vm.retain(set.clone());
    let sid = id(&set);
    let a = JsValue::utf16(vec![0xd800; 4096]);
    let mut b = vec![0xd800; 4096];
    b[4095] = 0xd801;
    let b = JsValue::utf16(b);
    vm.collection_insert(sid, a.clone(), JsValue::Undefined)
        .unwrap();
    let bytes = vm.collection(sid).unwrap().heap_bytes();
    let owned = vm.stats.owned_heap_bytes;
    vm.limits.fuel = vm.job_fuel + 100;
    assert!(matches!(
        vm.collection_insert(sid, b.clone(), JsValue::Undefined),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.collection(sid).unwrap().length, 1);
    assert_eq!(vm.collection(sid).unwrap().heap_bytes(), bytes);
    assert_eq!(vm.stats.owned_heap_bytes, owned);
    vm.limits.fuel = JsLimits::default().fuel;
    vm.collect();
    let start = vm.job_fuel;
    assert!(!vm.collection_has(sid, &b).unwrap());
    assert!(vm.job_fuel - start >= 4096);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1;
    assert!(matches!(
        vm.collection_insert(sid, b, JsValue::Undefined),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.collection(sid).unwrap().length, 1);
    assert!(vm.collection_has(sid, &a).unwrap());
}
#[test]
fn public_construction_and_union_use_real_iterators_and_intrinsic_results() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let array = vm
        .array(vec![Some(JsValue::Number(1.0)), Some(JsValue::Number(2.0))])
        .unwrap();
    let constructor = JsValue::Object(vm.collection_intrinsics[3]);
    let helper = vm
        .save_helper(
            "test collection construct".into(),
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
    vm.enqueue_call(helper, JsValue::Undefined, vec![constructor, array])
        .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    let left = vm.last_result().clone();
    vm.retain(left.clone());
    let right = fresh(&mut vm, false);
    vm.collection_insert(id(&right), JsValue::Number(3.0), JsValue::Undefined)
        .unwrap();
    let union = call(&mut vm, "Set.prototype.union", left.clone(), vec![right]).unwrap();
    assert_eq!(vm.collection(id(&union)).unwrap().length, 3);
    assert_eq!(vm.collection(id(&left)).unwrap().length, 2);
    assert_eq!(
        vm.get_object(id(&union)).unwrap().prototype,
        Some(vm.collection_intrinsics[4])
    );
}
#[test]
fn mixed_index_mutations_match_an_independent_ordered_model() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let map = fresh(&mut vm, true);
    vm.retain(map.clone());
    let mid = id(&map);
    let mut model: BTreeMap<u32, (u32, u64)> = BTreeMap::new();
    let mut sequence = 0;
    let mut random = 0x47ab19u64;
    for step in 0..2048u32 {
        random = random
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let key = ((random >> 32) % 257) as u32;
        if random & 3 == 0 {
            assert_eq!(
                vm.collection_delete(mid, &JsValue::Number(key as f64))
                    .unwrap(),
                model.remove(&key).is_some()
            );
        } else {
            let order = if let Some((_, order)) = model.get(&key) {
                *order
            } else {
                sequence += 1;
                sequence
            };
            model.insert(key, (step, order));
            vm.collection_insert(
                mid,
                JsValue::Number(key as f64),
                JsValue::Number(step as f64),
            )
            .unwrap();
        }
        if step % 31 == 0 {
            vm.collection(mid).unwrap().assert_invariants();
            assert_eq!(vm.collection(mid).unwrap().length, model.len());
            for (key, (value, _)) in &model {
                assert_eq!(
                    vm.collection_get(mid, &JsValue::Number(*key as f64))
                        .unwrap(),
                    JsValue::Number(*value as f64)
                );
            }
            let mut expected = model
                .iter()
                .map(|(key, (_, order))| (*order, *key))
                .collect::<Vec<_>>();
            expected.sort_unstable();
            let mut after = 0;
            let mut actual = Vec::new();
            while let Some((slot, order)) = vm.collection_after(mid, after).unwrap() {
                actual.push(vm.collection_value(mid, slot, true).unwrap());
                after = order;
            }
            assert_eq!(
                actual,
                expected
                    .into_iter()
                    .map(|(_, key)| JsValue::Number(key as f64))
                    .collect::<Vec<_>>()
            );
        }
    }
    vm.collection(mid).unwrap().assert_invariants();
}
