use super::*;

fn run(vm: &mut JsRuntime, function: JsValue, args: Vec<JsValue>) -> Result<JsValue, JsError> {
    vm.enqueue_call(function, JsValue::Undefined, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn group(
    vm: &mut JsRuntime,
    kind: Kind,
    capability: JsValue,
    values: Vec<Element>,
    remaining: usize,
) -> JsValue {
    let payload_bytes = values.iter().map(|entry| payload(&entry.value)).sum();
    vm.object(
        ObjectKind::PromiseCombinator(Box::new(CombinatorState::Group {
            kind,
            capability,
            remaining,
            completed: false,
            values,
            payload_bytes,
        })),
        None,
    )
    .unwrap()
}
fn capability(vm: &mut JsRuntime) -> JsValue {
    let native = vm.promise_combinator_intrinsic().unwrap();
    let constructor = JsValue::Object(vm.promise_constructor);
    run(vm, native, vec![JsValue::string("capability"), constructor]).unwrap()
}
fn finish_pending(vm: &mut JsRuntime, state: &JsValue) {
    let native = vm.promise_combinator_intrinsic().unwrap();
    vm.enqueue_call(
        native,
        JsValue::Undefined,
        vec![JsValue::string("done"), state.clone()],
    )
    .unwrap();
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm
            .frames
            .iter()
            .any(|frame| frame.promise_combinator_finish == Some(id(state).unwrap()))
        {
            return;
        }
    }
    panic!("finisher must become an owned suspended frame");
}

#[test]
fn helper_programs_verify_and_cached_intrinsic_is_a_realm_root() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for kind in [Kind::All, Kind::Settled, Kind::Any, Kind::Race] {
        let helper = vm.promise_combination_helper(kind).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.promise_combination_helper(kind).unwrap(), helper);
        assert_eq!(vm.programs.len(), count);
    }
    vm.promise_finally_helper().unwrap();
    vm.promise_finally_callback_helper().unwrap();
    vm.promise_combinator_finish_helper().unwrap();
    let native = vm.promise_combinator_intrinsic().unwrap();
    vm.define_global("Promise", JsValue::Undefined);
    vm.collect();
    assert_eq!(vm.promise_combinator_intrinsic().unwrap(), native);
    assert!(vm.get_object(id(&native).unwrap()).is_ok());
}

#[test]
fn settled_pair_shares_one_call_guard_and_preserves_the_first_result() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let state = group(
        &mut vm,
        Kind::Settled,
        JsValue::Null,
        vec![Element {
            value: JsValue::Undefined,
            called: false,
        }],
        2,
    );
    let state_id = id(&state).unwrap();
    let fulfilled = vm
        .promise_function(
            promises::Function::Combinator(CombinatorFunction::Element {
                state: state_id,
                index: 0,
                rejected: false,
            }),
            1,
        )
        .unwrap();
    let rejected = vm
        .promise_function(
            promises::Function::Combinator(CombinatorFunction::Element {
                state: state_id,
                index: 0,
                rejected: true,
            }),
            1,
        )
        .unwrap();
    let held = vm.retain(rejected.clone());
    assert_eq!(
        run(&mut vm, fulfilled, vec![JsValue::Number(7.0)]).unwrap(),
        JsValue::Undefined
    );
    assert_eq!(
        run(&mut vm, rejected, vec![JsValue::Number(99.0)]).unwrap(),
        JsValue::Undefined
    );
    let CombinatorState::Group {
        remaining, values, ..
    } = vm.combinator_state(&state).unwrap()
    else {
        panic!()
    };
    assert_eq!(*remaining, 1);
    assert!(values[0].called);
    let result_id = id(&values[0].value).unwrap();
    assert_eq!(
        vm.own_descriptor(result_id, &pkey("status"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::string("fulfilled")
    );
    assert_eq!(
        vm.own_descriptor(result_id, &pkey("value"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::Number(7.0)
    );
    assert!(
        vm.own_descriptor(result_id, &pkey("reason"))
            .unwrap()
            .is_none()
    );
    vm.release(held);
}

#[test]
fn retained_element_function_roots_group_values_across_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.ordinary().unwrap();
    let value_id = id(&value).unwrap();
    vm.own_set(value_id, pkey("marker"), JsValue::string("kept"))
        .unwrap();
    let state = group(
        &mut vm,
        Kind::All,
        JsValue::Null,
        vec![Element {
            value,
            called: true,
        }],
        1,
    );
    let callback = vm
        .promise_function(
            promises::Function::Combinator(CombinatorFunction::Element {
                state: id(&state).unwrap(),
                index: 0,
                rejected: false,
            }),
            1,
        )
        .unwrap();
    let held = vm.retain(callback);
    vm.collect();
    assert_eq!(
        vm.own_descriptor(value_id, &pkey("marker"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::string("kept")
    );
    vm.release(held);
    vm.collect();
    assert!(vm.get_object(value_id).is_err());
}

#[test]
fn cancellation_releases_actual_completed_result_buffer_even_with_leaked_callback() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let cap = capability(&mut vm);
    let state = group(
        &mut vm,
        Kind::All,
        cap,
        (0..4096)
            .map(|_| Element {
                value: JsValue::string("\u{fffd}"),
                called: true,
            })
            .collect(),
        1,
    );
    let callback = vm
        .promise_function(
            promises::Function::Combinator(CombinatorFunction::Element {
                state: id(&state).unwrap(),
                index: 0,
                rejected: false,
            }),
            1,
        )
        .unwrap();
    // A custom then can leak this function into guest state. cancel() clears
    // host retain handles, so use a guest root that actually survives it. The
    // group itself has no separate retain handle or global binding.
    vm.define_global("leakedCombinatorCallback", callback.clone());
    finish_pending(&mut vm, &state);
    assert!(
        matches!(vm.combinator_state(&state).unwrap(), CombinatorState::Group { values, .. } if values.capacity() >= 4096)
    );
    vm.cancel();
    assert!(
        matches!(vm.combinator_state(&state).unwrap(), CombinatorState::Group { values, payload_bytes: 0, completed: true, .. } if values.capacity() == 0)
    );
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    // The guest may have retained an element function through a custom then.
    // It remains callable, but cannot restart a cancelled final copy.
    assert_eq!(
        run(&mut vm, callback, vec![JsValue::Number(9.0)]).unwrap(),
        JsValue::Undefined
    );
    vm.collect();
    assert!(vm.get_object(id(&state).unwrap()).is_ok());
    vm.define_global("leakedCombinatorCallback", JsValue::Undefined);
    vm.collect();
    assert!(vm.get_object(id(&state).unwrap()).is_err());
}

#[test]
fn fatal_fuel_releases_actual_result_buffer_and_unwinds_owning_frames() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let cap = capability(&mut vm);
    let state = group(
        &mut vm,
        Kind::All,
        cap,
        (0..4096)
            .map(|i| Element {
                value: JsValue::Number(f64::from(i)),
                called: true,
            })
            .collect(),
        1,
    );
    let held = vm.retain(state.clone());
    finish_pending(&mut vm, &state);
    vm.limits.fuel = vm.job_fuel + 1;
    let error = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            Err(error) => break error,
            other => panic!("expected fatal fuel, got {other:?}"),
        }
    };
    assert!(matches!(error, JsError::Resource(_)));
    assert!(
        matches!(vm.combinator_state(&state).unwrap(), CombinatorState::Group { values, payload_bytes: 0, .. } if values.capacity() == 0)
    );
    assert!(vm.frames.is_empty());
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    vm.release(held);
}

#[test]
fn group_growth_admission_failure_happens_before_capacity_or_length_changes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let state = group(&mut vm, Kind::All, JsValue::Null, vec![], 1);
    let held = vm.retain(state.clone());
    vm.collect();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes;
    assert!(matches!(
        vm.combinator_append(&state),
        Err(JsError::Resource(_))
    ));
    assert!(
        matches!(vm.combinator_state(&state).unwrap(), CombinatorState::Group { values, remaining: 1, .. } if values.capacity() == 0 && values.is_empty())
    );
    vm.release(held);
}
