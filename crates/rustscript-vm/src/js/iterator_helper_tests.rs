use super::*;
use JsConstant as C;
use JsInstruction as I;

fn native(vm: &mut JsRuntime, operation: u8, args: Vec<JsValue>) -> ResultValue {
    let mut input = vec![JsValue::Number(f64::from(operation))];
    input.extend(args);
    match vm.iterator_helper_operation(input, None, &mut JsEmptyHost)? {
        InvocationResult::Value(value) => Ok(value),
        InvocationResult::Frame => panic!("state operation unexpectedly yielded"),
    }
}
fn record(vm: &mut JsRuntime, iterator: JsValue, next: JsValue) -> JsValue {
    native(vm, 1, vec![iterator, next]).unwrap()
}
fn helper(vm: &mut JsRuntime, record: JsValue, callback: JsValue, kind: u8) -> JsValue {
    native(
        vm,
        4,
        vec![
            record,
            JsValue::Number(f64::from(kind)),
            callback,
            JsValue::Number(1.0),
        ],
    )
    .unwrap()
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
fn method(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let method = vm.builtin(name)?;
    run(vm, method, this, args, host)
}
fn get(vm: &mut JsRuntime, object: &JsValue, name: &str) -> JsValue {
    vm.get(object, &pkey(name), &mut JsEmptyHost).unwrap()
}

#[test]
fn all_iterator_helper_programs_verify_cache_and_keep_their_intrinsic_root() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for operation in [
        "from",
        "wrapperNext",
        "wrapperReturn",
        "setConstructor",
        "setTag",
        "helperReturn",
        "nextMap",
        "nextFilter",
        "nextTake",
        "nextDrop",
        "nextFlatMap",
        "map",
        "filter",
        "take",
        "drop",
        "flatMap",
        "reduce",
        "toArray",
        "forEach",
        "some",
        "every",
        "find",
    ] {
        let value = vm.iterator_public_code(operation).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.iterator_public_code(operation).unwrap(), value);
        assert_eq!(vm.programs.len(), count);
    }
    vm.iterator_constructor_code().unwrap();
    vm.iterator_flattenable_code().unwrap();
    let intrinsic = vm.iterator_helper_native().unwrap();
    vm.collect();
    assert!(vm.get_object(id(&intrinsic).unwrap()).is_ok());
    assert!(vm.get_object(vm.iterator_constructor).is_ok());
    assert!(vm.get_object(vm.iterator_helper_prototype).is_ok());
    assert!(vm.get_object(vm.iterator_wrapper_prototype).is_ok());
}

#[test]
fn helper_alone_roots_both_records_and_callback_and_completion_releases_them() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let outer = vm.ordinary().unwrap();
    let inner = vm.ordinary().unwrap();
    let callback = vm.builtin("Object").unwrap();
    let outer_record = record(&mut vm, outer.clone(), callback.clone());
    let inner_record = record(&mut vm, inner.clone(), callback.clone());
    let h = helper(&mut vm, outer_record.clone(), callback.clone(), 4);
    native(&mut vm, 9, vec![h.clone(), inner_record.clone()]).unwrap();
    vm.define_global("retainedHelper", h.clone());
    vm.collect();
    for value in [&outer, &inner, &outer_record, &inner_record, &callback] {
        assert!(vm.get_object(id(value).unwrap()).is_ok());
    }
    vm.helper_complete(&h).unwrap();
    vm.collect();
    for value in [&outer, &inner, &outer_record, &inner_record] {
        assert!(vm.get_object(id(value).unwrap()).is_err());
    }
    let state = vm.helper_state(&h).unwrap();
    assert!(state.completed && !state.executing);
    assert!(state.outer.is_none() && state.inner.is_none());
}

#[test]
fn callback_payload_clone_is_admitted_before_copy_without_advancing_helper() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let iterator = vm.ordinary().unwrap();
    let record = record(&mut vm, iterator, JsValue::Undefined);
    let h = helper(
        &mut vm,
        record,
        JsValue::HostFunction("callback".repeat(1024)),
        0,
    );
    let before = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = before + 64;
    assert!(matches!(
        vm.helper_read(&h, 2),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    let state = vm.helper_state(&h).unwrap();
    assert_eq!(state.counter, 0);
    assert!(!state.started && !state.executing && !state.completed);
    assert!(matches!(&state.callback, JsValue::HostFunction(name) if name.len()==8192));
}

#[derive(Default)]
struct Host {
    calls: Vec<(String, usize)>,
    result: Option<JsValue>,
}
impl JsHost for Host {
    fn call(
        &mut self,
        name: &str,
        _this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), args.len()));
        match name {
            "cached" | "close" => Ok(self.result.clone().unwrap_or(JsValue::Undefined)),
            "poison" | "nextGet" => Err(JsException::type_error("unexpected operation")),
            _ => Ok(JsValue::Number(42.0)),
        }
    }
}

#[test]
fn from_wrapper_keeps_cached_next_raw_result_and_zero_argument_calls() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.ordinary().unwrap();
    vm.own_set(
        id(&source).unwrap(),
        pkey("next"),
        JsValue::HostFunction("cached".into()),
    )
    .unwrap();
    vm.own_set(
        id(&source).unwrap(),
        pkey("return"),
        JsValue::HostFunction("close".into()),
    )
    .unwrap();
    let mut host = Host {
        result: Some(JsValue::Number(17.0)),
        ..Host::default()
    };
    let wrapper = method(
        &mut vm,
        "Iterator.from",
        JsValue::Undefined,
        vec![source.clone()],
        &mut host,
    )
    .unwrap();
    vm.retain(wrapper.clone());
    vm.own_set(
        id(&source).unwrap(),
        pkey("next"),
        JsValue::HostFunction("poison".into()),
    )
    .unwrap();
    let result = method(
        &mut vm,
        "IteratorWrapper.prototype.next",
        wrapper.clone(),
        vec![JsValue::Number(1.0)],
        &mut host,
    )
    .unwrap();
    assert_eq!(result, JsValue::Number(17.0));
    assert_eq!(
        method(
            &mut vm,
            "IteratorWrapper.prototype.return",
            wrapper,
            vec![JsValue::Number(2.0)],
            &mut host
        )
        .unwrap(),
        JsValue::Number(17.0)
    );
    assert_eq!(host.calls, [("cached".into(), 0), ("close".into(), 0)]);
}

#[test]
fn invalid_callback_closes_before_next_getter_and_preserves_original_error() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.ordinary().unwrap();
    vm.define_accessor(
        id(&source).unwrap(),
        pkey("next"),
        Some(JsValue::HostFunction("nextGet".into())),
        None,
    )
    .unwrap();
    vm.own_set(
        id(&source).unwrap(),
        pkey("return"),
        JsValue::HostFunction("poison".into()),
    )
    .unwrap();
    let mut host = Host::default();
    let error = method(
        &mut vm,
        "Iterator.prototype.map",
        source,
        vec![JsValue::Null],
        &mut host,
    )
    .unwrap_err();
    let JsError::Exception { value, .. } = error else {
        panic!("guest TypeError");
    };
    assert_eq!(get(&mut vm, &value, "name"), JsValue::string("TypeError"));
    assert_eq!(
        get(&mut vm, &value, "message"),
        JsValue::string("Iterator callback is not callable")
    );
    assert_eq!(host.calls, [("poison".into(), 0)]);
}

#[test]
fn limit_validation_preserves_negative_fraction_zero_and_rejects_nan() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for (input, output) in [(-0.5, 0.0), (-0.0, 0.0), (f64::INFINITY, f64::INFINITY)] {
        let JsValue::Number(value) = native(&mut vm, 3, vec![JsValue::Number(input)]).unwrap()
        else {
            panic!("limit");
        };
        assert_eq!(value, output);
        assert!(!value.is_sign_negative());
    }
    for input in [f64::NAN, -1.0, f64::NEG_INFINITY] {
        assert!(matches!(
            native(&mut vm, 3, vec![JsValue::Number(input)]),
            Err(Fault::Native(_))
        ));
    }
}

fn suspended(vm: &mut JsRuntime) -> (JsValue, JsValue, std::sync::Weak<[u16]>) {
    let next = vm
        .save_helper(
            "test:IteratorNextPause".into(),
            vec![],
            vec![I::Jump { target: 0 }],
            1,
        )
        .unwrap();
    let iterator = vm.ordinary().unwrap();
    let record = record(vm, iterator.clone(), next);
    // A noncallable payload is sufficient for this storage-only fixture: the
    // never-returning next suspends before callback validation/call is reached.
    let text: Arc<[u16]> = Arc::from(vec![0xD800; 4096]);
    let weak = Arc::downgrade(&text);
    let h = helper(vm, record, JsValue::String(text), 0);
    vm.define_global("retainedHelper", h.clone());
    let next = vm.builtin("IteratorHelper.prototype.next").unwrap();
    vm.enqueue_call(next, h.clone(), vec![]).unwrap();
    (h, iterator, weak)
}

#[test]
fn cancellation_clears_real_callback_payload_and_private_record_roots() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (h, iterator, weak) = suspended(&mut vm);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert!(vm.helper_state(&h).unwrap().executing);
    vm.collect();
    assert!(weak.upgrade().is_some());
    assert!(vm.get_object(id(&iterator).unwrap()).is_ok());
    vm.cancel();
    let state = vm.helper_state(&h).unwrap();
    assert!(state.completed && !state.executing);
    assert!(state.outer.is_none() && state.inner.is_none());
    assert_eq!(state.callback, JsValue::Undefined);
    assert!(weak.upgrade().is_none());
    vm.collect();
    assert!(vm.get_object(id(&iterator).unwrap()).is_err());
}

#[test]
fn fatal_execution_clears_active_helper_payload_even_when_helper_is_retained() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (h, _, weak) = suspended(&mut vm);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert!(vm.helper_state(&h).unwrap().executing);
    vm.limits.fuel = vm.job_fuel + 512;
    let result = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            value => break value,
        }
    };
    assert!(matches!(result, Err(JsError::Resource(_))));
    assert!(vm.helper_state(&h).unwrap().completed);
    assert_eq!(vm.helper_state(&h).unwrap().callback, JsValue::Undefined);
    assert!(weak.upgrade().is_none());
}

#[test]
fn initial_return_is_completed_before_underlying_close_but_started_return_is_busy() {
    for started in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let iterator = vm.ordinary().unwrap();
        let record = record(&mut vm, iterator, JsValue::Undefined);
        let h = helper(&mut vm, record, JsValue::Undefined, 0);
        vm.helper_state_mut(&h).unwrap().started = started;
        let code = vm
            .save_helper(
                "test:claimReturn".into(),
                vec![],
                vec![
                    I::Constant {
                        dst: 0,
                        value: C::Undefined,
                    },
                    I::Return { value: 0 },
                ],
                1,
            )
            .unwrap();
        assert!(matches!(
            vm.invoke(
                code,
                JsValue::Undefined,
                vec![],
                None,
                false,
                &mut JsEmptyHost
            )
            .unwrap(),
            InvocationResult::Frame
        ));
        native(&mut vm, 24, vec![h.clone()]).unwrap();
        let state = vm.helper_state(&h).unwrap();
        assert_eq!(state.completed, !started);
        assert_eq!(state.executing, started);
        let result = vm.call_iterator_helper_builtin(
            "IteratorHelper.prototype.next",
            h.clone(),
            vec![],
            None,
            None,
            &mut JsEmptyHost,
        );
        if started {
            assert!(matches!(result, Err(Fault::Native(_))));
        } else {
            assert!(matches!(result, Ok(InvocationResult::Value(_))));
        }
        vm.cancel();
        assert!(vm.helper_state(&h).unwrap().completed);
    }
}
