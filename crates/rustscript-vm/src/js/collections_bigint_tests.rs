use super::*;

fn setup(vm: &mut JsRuntime, map: bool) -> u64 {
    let value = vm
        .new_collection(map, Some(vm.collection_intrinsics[if map { 1 } else { 4 }]))
        .unwrap();
    vm.retain(value.clone());
    object_id(&value).unwrap()
}
fn large(negative: bool, last: u32) -> JsValue {
    let mut limbs = vec![u32::MAX; 2048];
    limbs[0] = last;
    JsValue::BigInt(JsBigInt::from_normalized_parts(negative, limbs))
}

#[test]
fn maps_and_sets_distinguish_numeric_types_but_compare_bigints_by_exact_value() {
    for map in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let id = setup(&mut vm, map);
        let values = [
            JsValue::Number(0.0),
            JsValue::BigInt(JsBigInt::from_i64(0)),
            JsValue::BigInt(JsBigInt::from_u64((1 << 53) + 1)),
            JsValue::BigInt(JsBigInt::from_u64(1 << 53)),
            large(false, 17),
            large(true, 17),
            large(false, 18),
        ];
        for (index, value) in values.iter().enumerate() {
            vm.collection_insert(id, value.clone(), JsValue::Number(index as f64))
                .unwrap();
        }
        vm.collection_insert(id, large(false, 17), JsValue::Number(99.0))
            .unwrap();
        assert_eq!(vm.collection(id).unwrap().length, values.len());
        for value in &values {
            assert!(vm.collection_has(id, value).unwrap());
        }
        if map {
            assert_eq!(
                vm.collection_get(id, &large(false, 17)).unwrap(),
                JsValue::Number(99.0)
            );
        }
        assert!(vm.collection_delete(id, &large(true, 17)).unwrap());
        assert!(vm.collection_has(id, &large(false, 17)).unwrap());
        vm.collection(id).unwrap().assert_invariants();
    }
}

#[test]
fn bigint_prefix_comparison_admits_all_examined_limbs_before_collection_mutation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let id = setup(&mut vm, false);
    let a = large(false, 17);
    let b = large(false, 18);
    vm.collection_insert(id, a.clone(), JsValue::Undefined)
        .unwrap();
    let retained = vm.collection(id).unwrap().heap_bytes();
    let owned = vm.stats.owned_heap_bytes;
    vm.limits.fuel = vm.job_fuel + 100;
    assert!(matches!(
        vm.collection_insert(id, b.clone(), JsValue::Undefined),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.collection(id).unwrap().length, 1);
    assert_eq!(vm.collection(id).unwrap().heap_bytes(), retained);
    assert_eq!(vm.stats.owned_heap_bytes, owned);
    vm.limits.fuel = JsLimits::default().fuel;
    let before = vm.job_fuel;
    assert!(!vm.collection_has(id, &b).unwrap());
    assert!(vm.job_fuel - before >= 2048);
    assert!(vm.collection_has(id, &a).unwrap());
}

#[test]
fn bigint_key_and_value_storage_recounts_and_releases_payload_on_delete() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let id = setup(&mut vm, true);
    let key = large(false, 17);
    let value = large(true, 18);
    let payload = value_bytes(&key) + value_bytes(&value) - 2 * std::mem::size_of::<JsValue>();
    vm.collection_insert(id, key.clone(), value).unwrap();
    vm.collect();
    let retained = vm.collection(id).unwrap().heap_bytes();
    let owned = vm.stats.owned_heap_bytes;
    assert!(retained >= payload);
    assert_eq!(vm.collection_get(id, &key).unwrap(), large(true, 18));
    // Recount discards temporary lookup-result admission before testing release.
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, owned);
    assert!(vm.collection_delete(id, &key).unwrap());
    assert_eq!(vm.collection(id).unwrap().heap_bytes(), retained - payload);
    assert_eq!(vm.stats.owned_heap_bytes, owned - payload);
    vm.collection(id).unwrap().assert_invariants();
}
