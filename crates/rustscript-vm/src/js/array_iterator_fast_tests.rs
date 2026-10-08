use super::*;

fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object")
    };
    *id
}
fn run(
    vm: &mut JsRuntime,
    callee: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, this, args)?;
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn get(vm: &mut JsRuntime, value: &JsValue, name: &str) -> JsValue {
    vm.get(value, &pkey(name), &mut JsEmptyHost).unwrap()
}
fn iterator(vm: &mut JsRuntime, target: JsValue, kind: &str) -> JsValue {
    let method = vm.builtin(&format!("Array.prototype.{kind}")).unwrap();
    let value = run(vm, method, target, vec![], &mut JsEmptyHost).unwrap();
    vm.retain(value.clone());
    value
}
fn next(
    vm: &mut JsRuntime,
    iterator: &JsValue,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let next = vm.builtin("ArrayIterator.prototype.next").unwrap();
    run(vm, next, iterator.clone(), vec![], host)
}
fn get_record(vm: &mut JsRuntime, source: JsValue, host: &mut impl JsHost) -> JsValue {
    let helper = vm
        .save_helper(
            "test:fastIteratorAcquire".into(),
            vec!["source".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "source".into(),
                },
                I::GetIterator { dst: 1, value: 0 },
                I::Return { value: 1 },
            ],
            2,
        )
        .unwrap();
    let record = run(vm, helper, JsValue::Undefined, vec![source], host).unwrap();
    vm.retain(record.clone());
    record
}
fn step(vm: &mut JsRuntime, record: &JsValue, host: &mut impl JsHost) -> Result<JsValue, JsError> {
    let helper = if let Some(helper) = vm.cached_helper("test:fastIteratorStep") {
        helper
    } else {
        vm.save_helper(
            "test:fastIteratorStep".into(),
            vec!["record".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "record".into(),
                },
                I::IteratorStep {
                    dst: 1,
                    iterator: 0,
                },
                I::Return { value: 1 },
            ],
            2,
        )
        .unwrap()
    };
    run(vm, helper, JsValue::Undefined, vec![record.clone()], host)
}

#[derive(Default)]
struct Host {
    calls: Vec<(String, JsValue)>,
    iterator: Option<JsValue>,
    cached_next: Option<JsValue>,
}
impl JsHost for Host {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        _args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), this.clone()));
        match name {
            "get" => Ok(JsValue::Number(42.0)),
            "method" => Ok(self.iterator.clone().unwrap()),
            "nextGetter" => Ok(self.cached_next.clone().unwrap()),
            _ => Err(JsException::type_error("iterator poison")),
        }
    }
}

#[test]
fn public_dense_next_keeps_fresh_results_pairs_and_intrinsic_prototypes() {
    for kind in ["values", "keys", "entries"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let source = vm
            .array(vec![Some(JsValue::Number(7.0)), Some(JsValue::Undefined)])
            .unwrap();
        let property = &mut vm.get_object_mut(id(&source)).unwrap().properties[2];
        property.writable = false;
        property.enumerable = false;
        property.configurable = false;
        let it = iterator(&mut vm, source, kind);
        vm.define_global("Array", JsValue::Null);
        for name in ["value", "done"] {
            vm.define_accessor(
                vm.object_prototype,
                pkey(name),
                None,
                Some(JsValue::HostFunction("poison".into())),
            )
            .unwrap();
        }
        vm.define_accessor(
            vm.array_prototype,
            pkey("0"),
            None,
            Some(JsValue::HostFunction("poison".into())),
        )
        .unwrap();
        let mut host = Host::default();
        let a = next(&mut vm, &it, &mut host).unwrap();
        vm.retain(a.clone());
        let b = next(&mut vm, &it, &mut host).unwrap();
        vm.retain(b.clone());
        assert_ne!(a, b);
        assert_eq!(get(&mut vm, &a, "done"), JsValue::Boolean(false));
        let av = get(&mut vm, &a, "value");
        let bv = get(&mut vm, &b, "value");
        match kind {
            "values" => {
                assert_eq!(av, JsValue::Number(7.0));
                assert_eq!(bv, JsValue::Undefined);
            }
            "keys" => {
                assert_eq!(av, JsValue::Number(0.0));
                assert_eq!(bv, JsValue::Number(1.0));
            }
            _ => {
                assert_ne!(av, bv);
                assert_eq!(get(&mut vm, &av, "0"), JsValue::Number(0.0));
                assert_eq!(get(&mut vm, &av, "1"), JsValue::Number(7.0));
                assert_eq!(get(&mut vm, &bv, "1"), JsValue::Undefined);
            }
        }
        let end = next(&mut vm, &it, &mut host).unwrap();
        vm.retain(end.clone());
        let again = next(&mut vm, &it, &mut host).unwrap();
        assert_ne!(end, again);
        assert_eq!(get(&mut vm, &end, "done"), JsValue::Boolean(true));
        assert_eq!(get(&mut vm, &again, "value"), JsValue::Undefined);
        assert!(host.calls.is_empty());
        assert!(vm.cached_helper("[[ArrayIteratorNext]]").is_none());
    }
}

#[test]
fn live_growth_shrink_and_mutated_slots_are_rechecked_each_step() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array(vec![Some(JsValue::Number(1.0)), Some(JsValue::Number(2.0))])
        .unwrap();
    let it = iterator(&mut vm, source.clone(), "values");
    let first = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &first, "value"), JsValue::Number(1.0));
    vm.own_set(id(&source), pkey("1"), JsValue::Number(20.0))
        .unwrap();
    vm.own_set(id(&source), pkey("2"), JsValue::Number(30.0))
        .unwrap();
    let second = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &second, "value"), JsValue::Number(20.0));
    let third = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &third, "value"), JsValue::Number(30.0));
    vm.array_set_normalized_length(id(&source), 0).unwrap();
    let end = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &end, "done"), JsValue::Boolean(true));
    vm.own_set(id(&source), pkey("3"), JsValue::Number(40.0))
        .unwrap();
    let end = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &end, "done"), JsValue::Boolean(true));
}

#[test]
fn keys_skip_accessors_while_values_preserve_holes_prototypes_and_receivers() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array(vec![Some(JsValue::Number(1.0)), Some(JsValue::Number(2.0))])
        .unwrap();
    vm.define_accessor(
        id(&source),
        pkey("0"),
        Some(JsValue::HostFunction("get".into())),
        None,
    )
    .unwrap();
    vm.delete(&source, &pkey("1"), &mut JsEmptyHost).unwrap();
    vm.define_accessor(
        vm.array_prototype,
        pkey("1"),
        Some(JsValue::HostFunction("get".into())),
        None,
    )
    .unwrap();
    let keys = iterator(&mut vm, source.clone(), "keys");
    let values = iterator(&mut vm, source.clone(), "values");
    let mut host = Host::default();
    for n in [0.0, 1.0] {
        let result = next(&mut vm, &keys, &mut host).unwrap();
        assert_eq!(get(&mut vm, &result, "value"), JsValue::Number(n));
    }
    assert!(host.calls.is_empty());
    for _ in 0..2 {
        let result = next(&mut vm, &values, &mut host).unwrap();
        assert_eq!(get(&mut vm, &result, "value"), JsValue::Number(42.0));
    }
    assert_eq!(
        host.calls,
        vec![("get".into(), source.clone()), ("get".into(), source)]
    );
    assert!(vm.cached_helper("[[ArrayIteratorNext]]").is_some());
}

#[test]
fn reordered_descriptors_fall_back_without_advancing_and_observe_valid_shrink() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array(vec![Some(JsValue::Number(1.0)), Some(JsValue::Number(2.0))])
        .unwrap();
    vm.get_object_mut(id(&source)).unwrap().properties.reverse();
    let it = iterator(&mut vm, source.clone(), "values");
    assert!(vm.array_iterator_fast_next(&it).unwrap().is_none());
    let result = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &result, "value"), JsValue::Number(1.0));
    // Use the actual Array length operation: private own_set("length", ...)
    // changes only the descriptor and fabricates an inconsistent internal slot.
    assert!(vm.array_set_normalized_length(id(&source), 0).unwrap());
    let result = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &result, "done"), JsValue::Boolean(true));
}

#[test]
fn iterator_step_keeps_acquisition_callbacks_and_captured_builtin_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.array(vec![Some(JsValue::Number(17.0))]).unwrap();
    let it = iterator(&mut vm, source.clone(), "values");
    let builtin = vm.builtin("ArrayIterator.prototype.next").unwrap();
    vm.retain(builtin.clone());
    vm.define_accessor(
        id(&it),
        pkey("next"),
        Some(JsValue::HostFunction("nextGetter".into())),
        None,
    )
    .unwrap();
    vm.own_set(
        id(&source),
        Key::Symbol(JsWellKnownSymbol::Iterator.symbol()),
        JsValue::HostFunction("method".into()),
    )
    .unwrap();
    let mut host = Host {
        iterator: Some(it.clone()),
        cached_next: Some(builtin),
        ..Host::default()
    };
    let record = get_record(&mut vm, source.clone(), &mut host);
    assert_eq!(
        host.calls,
        vec![("method".into(), source), ("nextGetter".into(), it.clone())]
    );
    vm.define_accessor(
        id(&it),
        pkey("next"),
        Some(JsValue::HostFunction("poison".into())),
        None,
    )
    .unwrap();
    vm.own_set(
        vm.array_iterator_prototype,
        pkey("next"),
        JsValue::HostFunction("poison".into()),
    )
    .unwrap();
    assert_eq!(
        step(&mut vm, &record, &mut host).unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(vm.iterator_value(&record).unwrap(), JsValue::Number(17.0));
    assert_eq!(
        step(&mut vm, &record, &mut host).unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(host.calls.len(), 2);
    assert!(vm.cached_helper("[[IteratorStepValue]]").is_none());
    assert!(vm.cached_helper("[[ArrayIteratorNext]]").is_none());
}

#[test]
fn same_named_guest_next_cannot_enter_the_intrinsic_step_path() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.array(vec![Some(JsValue::Number(7.0))]).unwrap();
    let it = iterator(&mut vm, source.clone(), "values");
    let marker = vm.iterator_result(JsValue::Number(99.0), false).unwrap();
    vm.define_global("markerResult", marker);
    let fake = vm
        .save_helper(
            "test:fakeArrayNext".into(),
            vec![],
            vec![
                I::GetName {
                    dst: 0,
                    name: "markerResult".into(),
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    vm.own_set(
        id(&fake),
        pkey("name"),
        JsValue::string("ArrayIterator.prototype.next"),
    )
    .unwrap();
    vm.own_set(id(&it), pkey("next"), fake).unwrap();
    vm.own_set(
        id(&source),
        Key::Symbol(JsWellKnownSymbol::Iterator.symbol()),
        JsValue::HostFunction("method".into()),
    )
    .unwrap();
    let mut host = Host {
        iterator: Some(it),
        ..Host::default()
    };
    let record = get_record(&mut vm, source, &mut host);
    assert_eq!(
        step(&mut vm, &record, &mut host).unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(vm.iterator_value(&record).unwrap(), JsValue::Number(99.0));
    assert!(vm.cached_helper("[[IteratorStepValue]]").is_some());
}

#[test]
fn accessor_reentry_keeps_outer_iterator_executing_until_callback_completes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.array(vec![Some(JsValue::Number(1.0))]).unwrap();
    let it = iterator(&mut vm, source.clone(), "values");
    let builtin = vm.builtin("ArrayIterator.prototype.next").unwrap();
    vm.define_global("activeIterator", it.clone());
    vm.define_global("activeNext", builtin);
    let getter = vm
        .save_helper(
            "test:reentrantNextGetter".into(),
            vec![],
            vec![
                I::GetName {
                    dst: 0,
                    name: "activeNext".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "activeIterator".into(),
                },
                I::PushCatch {
                    target: 6,
                    register: 2,
                },
                I::Call {
                    dst: 2,
                    callee: 0,
                    this: 1,
                    args: vec![],
                },
                I::PopCatch,
                I::Return { value: 2 },
                I::Constant {
                    dst: 2,
                    value: C::Number(42.0),
                },
                I::Return { value: 2 },
            ],
            3,
        )
        .unwrap();
    vm.define_accessor(id(&source), pkey("0"), Some(getter), None)
        .unwrap();
    let first = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &first, "value"), JsValue::Number(42.0));
    let second = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(get(&mut vm, &second, "done"), JsValue::Boolean(true));
}

#[test]
fn fused_record_roots_current_object_after_source_mutation_and_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = vm.ordinary().unwrap();
    let object_id = id(&object);
    let source = vm.array(vec![Some(object)]).unwrap();
    let record = get_record(&mut vm, source.clone(), &mut JsEmptyHost);
    assert_eq!(
        step(&mut vm, &record, &mut JsEmptyHost).unwrap(),
        JsValue::Boolean(true)
    );
    vm.array_set_normalized_length(id(&source), 0).unwrap();
    vm.collect();
    assert!(vm.get_object(object_id).is_ok());
    assert_eq!(
        vm.iterator_value(&record).unwrap(),
        JsValue::Object(object_id)
    );
    assert_eq!(
        step(&mut vm, &record, &mut JsEmptyHost).unwrap(),
        JsValue::Boolean(false)
    );
    vm.collect();
    assert!(vm.get_object(object_id).is_err());
    assert!(vm.record(&record).unwrap().done);
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn failed_fast_admission_does_not_advance_or_leave_an_executing_iterator() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array(vec![Some(JsValue::utf16(vec![0xD800; 64]))])
        .unwrap();
    let it = iterator(&mut vm, source, "values");
    vm.limits.fuel = vm.job_fuel;
    assert!(matches!(
        vm.array_iterator_fast_next(&it),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert!(matches!(
        vm.native_iterator(&it, true).unwrap().data,
        Data::Array { index: 0, .. }
    ));
    assert_eq!(
        vm.native_iterator(&it, true).unwrap().state,
        State::Suspended
    );
    vm.limits.fuel = JsLimits::default().fuel;
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes;
    assert!(matches!(
        vm.array_iterator_fast_next(&it),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert!(matches!(
        vm.native_iterator(&it, true).unwrap().data,
        Data::Array { index: 0, .. }
    ));
    assert_eq!(
        vm.native_iterator(&it, true).unwrap().state,
        State::Suspended
    );
    vm.limits.heap_bytes = JsLimits::default().heap_bytes;
    vm.collect();
    let result = next(&mut vm, &it, &mut JsEmptyHost).unwrap();
    assert_eq!(
        get(&mut vm, &result, "value"),
        JsValue::utf16(vec![0xD800; 64])
    );
}

#[test]
fn dense_step_loop_uses_bounded_native_work_instead_of_per_element_frames() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array((0..512).map(|_| Some(JsValue::Number(1.0))).collect())
        .unwrap();
    let helper = vm
        .save_helper(
            "test:fastIteratorSum".into(),
            vec!["source".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "source".into(),
                },
                I::GetIterator { dst: 1, value: 0 },
                I::Constant {
                    dst: 2,
                    value: C::Number(0.0),
                },
                I::IteratorStep {
                    dst: 3,
                    iterator: 1,
                },
                I::JumpIfFalse {
                    condition: 3,
                    target: 8,
                },
                I::IteratorValue {
                    dst: 4,
                    iterator: 1,
                },
                I::Binary {
                    dst: 2,
                    op: JsBinaryOp::Add,
                    left: 2,
                    right: 4,
                },
                I::Jump { target: 3 },
                I::Return { value: 2 },
            ],
            5,
        )
        .unwrap();
    let before = vm.stats.instructions;
    assert_eq!(
        run(
            &mut vm,
            helper,
            JsValue::Undefined,
            vec![source],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Number(512.0)
    );
    // A deterministic structural work bound, not a wall-time performance test.
    assert!(vm.stats.instructions - before < 512 * 12 + 128);
    assert!(vm.cached_helper("[[IteratorStepValue]]").is_none());
    assert!(vm.cached_helper("[[ArrayIteratorNext]]").is_none());
}

#[test]
fn typed_constructor_cancellation_releases_list_collected_by_fused_steps() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array((0..4096).map(|_| Some(JsValue::Number(7.0))).collect())
        .unwrap();
    let helper = vm
        .save_helper(
            "test:fastIteratorTypedConstruction".into(),
            vec!["source".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "Uint8Array".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "source".into(),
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
    vm.enqueue_call(helper, JsValue::Undefined, vec![source])
        .unwrap();
    let list = loop {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if let Some(list) = vm.frames.iter().find_map(|frame| frame.typed_list) {
            let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
                panic!("owned list")
            };
            if state.heap_bytes() > std::mem::size_of::<arguments_list::ArgumentList>() {
                break list;
            }
        }
    };
    // Observe the actual private buffer after cancellation, rather than merely
    // a lower heap counter. Retaining its test handle does not preserve contents.
    vm.retain(JsValue::Object(list));
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    vm.cancel();
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("owned list")
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert!(vm.frames.is_empty());
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert!(vm.cached_helper("[[IteratorStepValue]]").is_none());
}

#[test]
fn host_function_payload_copies_are_admitted_before_result_allocation_or_advance() {
    for second_copy in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut name = String::with_capacity(32 * 1024);
        name.push_str(&"callback".repeat(1024));
        let original_bytes = std::mem::size_of::<JsValue>() + name.capacity();
        let copy_bytes = std::mem::size_of::<JsValue>() + name.len();
        let source = vm.array(vec![Some(JsValue::HostFunction(name))]).unwrap();
        let it = iterator(&mut vm, source, "values");
        vm.collect();
        let before_id = vm.next_id;
        let before_owned = vm.stats.owned_heap_bytes;
        vm.limits.heap_bytes = before_owned
            + if second_copy {
                original_bytes + copy_bytes - 1
            } else {
                original_bytes - 1
            };
        assert!(matches!(
            vm.array_iterator_fast_next(&it),
            Err(Fault::Fatal(JsError::Resource(_)))
        ));
        assert_eq!(
            vm.next_id, before_id,
            "neither rejected clone reaches result allocation"
        );
        assert!(matches!(
            vm.native_iterator(&it, true).unwrap().data,
            Data::Array { index: 0, .. }
        ));
        assert_eq!(
            vm.native_iterator(&it, true).unwrap().state,
            State::Suspended
        );
        vm.limits.heap_bytes = JsLimits::default().heap_bytes;
        vm.collect();
        let before_work = vm.job_fuel;
        let result = vm
            .array_iterator_fast_next(&it)
            .unwrap()
            .expect("dense data");
        assert!(
            vm.job_fuel - before_work >= 2 * 8192,
            "both owning String copies are metered"
        );
        assert_eq!(result.value, JsValue::HostFunction("callback".repeat(1024)));
        assert_eq!(get(&mut vm, &result.result, "value"), result.value);
    }
}
