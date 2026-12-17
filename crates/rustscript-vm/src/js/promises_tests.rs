use super::*;
use JsConstant as C;
use JsInstruction as I;

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(())
}
fn function(vm: &mut JsRuntime, asynchronous: bool, params: Vec<String>, code: Vec<I>) -> JsValue {
    let definition = JsFunction {
        name: "Promise storage control".into(),
        params,
        parameter_plan: None,
        locals: vec![],
        lexicals: vec![],
        arrow: false,
        generator: false,
        async_function: asynchronous,
        code,
        register_count: 8,
        strict: true,
        locations: vec![],
    };
    let program = vm
        .add_program(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:promise-storage.js".into(),
            entry: 0,
            functions: vec![definition],
        })
        .unwrap();
    vm.closure(program, 0, vm.global_env).unwrap()
}
fn await_argument(vm: &mut JsRuntime) -> JsValue {
    function(
        vm,
        true,
        vec!["payload".into()],
        vec![
            I::GetName {
                dst: 0,
                name: "payload".into(),
            },
            I::GetName {
                dst: 1,
                name: "waiting".into(),
            },
            I::Await { dst: 2, value: 1 },
            I::Return { value: 0 },
        ],
    )
}
fn drain(vm: &mut JsRuntime, promise: u64) {
    while vm.drain_promise_reactions(promise).unwrap() {}
}

#[test]
fn pending_reactions_and_queued_jobs_are_independent_gc_roots() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.new_intrinsic_promise().unwrap();
    let result = vm.new_intrinsic_promise().unwrap();
    let cap = vm.resolving_capability(result).unwrap();
    vm.define_global("source", JsValue::Object(source));
    vm.define_global("result", JsValue::Object(result));
    vm.perform_promise_then(source, JsValue::Undefined, JsValue::Undefined, Some(cap))
        .unwrap();
    vm.collect();
    assert!(vm.heap.get(&cap).is_some());
    let payload = vm
        .object(ObjectKind::Ordinary, Some(vm.object_prototype))
        .unwrap();
    let id = object_id(&payload).unwrap();
    vm.settle_promise(source, payload, false).unwrap();
    drain(&mut vm, source);
    vm.define_global("source", JsValue::Undefined);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(
        vm.heap.get(&id).is_some(),
        "queued reaction owns its argument after source becomes unreachable"
    );
    finish(&mut vm).unwrap();
    assert_eq!(vm.promise(result).unwrap().result, JsValue::Object(id));
    vm.define_global("result", JsValue::Undefined);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(vm.heap.get(&id).is_none());
}

#[test]
fn capability_executor_checks_undefined_slots_not_an_extra_once_flag() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let cap = vm.new_capability().unwrap();
    vm.define_global("cap", JsValue::Object(cap));
    let executor = vm
        .promise_function(Function::Executor { capability: cap }, 2)
        .unwrap();
    vm.define_global("executor", executor.clone());
    vm.enqueue_call(executor.clone(), JsValue::Undefined, vec![])
        .unwrap();
    finish(&mut vm).unwrap();
    let p = vm.new_intrinsic_promise().unwrap();
    let resolving = vm.resolving_capability(p).unwrap();
    let (_, resolve, reject) = vm
        .promise_capability_parts(&JsValue::Object(resolving))
        .unwrap();
    vm.enqueue_call(
        executor.clone(),
        JsValue::Undefined,
        vec![resolve.clone(), reject.clone()],
    )
    .unwrap();
    finish(&mut vm).unwrap();
    assert_eq!(vm.capability(cap).unwrap().resolve, resolve);
    assert_eq!(vm.capability(cap).unwrap().reject, reject);
    vm.enqueue_call(executor, JsValue::Undefined, vec![])
        .unwrap();
    assert!(matches!(finish(&mut vm), Err(JsError::Exception { .. })));
}

#[test]
fn rejection_observation_waits_for_quiescence_and_later_handling_clears_candidate() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let promise = vm.new_intrinsic_promise().unwrap();
    let reason = vm
        .object(ObjectKind::Ordinary, Some(vm.object_prototype))
        .unwrap();
    vm.settle_promise(promise, reason.clone(), true).unwrap();
    vm.collect();
    assert!(vm.heap.get(&object_id(&reason).unwrap()).is_some());
    let target = vm.new_intrinsic_promise().unwrap();
    let cap = vm.resolving_capability(target).unwrap();
    let handler = function(&mut vm, false, vec![], vec![I::Return { value: 0 }]);
    vm.perform_promise_then(promise, JsValue::Undefined, handler, Some(cap))
        .unwrap();
    assert!(matches!(
        vm.take_unhandled_rejections(64),
        Err(JsError::Verification(_))
    ));
    finish(&mut vm).unwrap();
    assert!(vm.take_unhandled_rejections(64).unwrap().0 == 0);
    let second = vm.new_intrinsic_promise().unwrap();
    vm.settle_promise(second, reason.clone(), true).unwrap();
    let (total, details) = vm.take_unhandled_rejections(64).unwrap();
    assert_eq!(total, 1);
    assert_eq!(details.len(), 1);
    assert_eq!(details[0].value_type, "object");
    assert!(vm.take_unhandled_rejections(64).unwrap().0 == 0);
}

#[test]
fn awaiting_frames_are_sole_payload_owner_and_cancel_releases_actual_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let waiting = vm.new_intrinsic_promise().unwrap();
    vm.define_global("waiting", JsValue::Object(waiting));
    let f = await_argument(&mut vm);
    let text: Arc<[u16]> = vec![0xd800; 8192].into();
    let weak = Arc::downgrade(&text);
    vm.enqueue_call(f, JsValue::Undefined, vec![JsValue::String(text)])
        .unwrap();
    finish(&mut vm).unwrap();
    assert!(vm.frames.is_empty());
    assert_eq!(vm.async_states.len(), 1);
    let state = vm.async_states[0];
    vm.collect();
    assert!(weak.upgrade().is_some());
    let Some(HeapEntry::AsyncState(before)) = vm.heap.get(&state) else {
        panic!("paused async state")
    };
    assert!(before.bytes() > std::mem::size_of::<async_functions::AsyncState>());
    vm.cancel();
    let Some(HeapEntry::AsyncState(after)) = vm.heap.get(&state) else {
        panic!("state retained by pending await callbacks")
    };
    assert_eq!(
        after.bytes(),
        std::mem::size_of::<async_functions::AsyncState>()
    );
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(
        weak.upgrade().is_none(),
        "all paused register/arguments payloads must physically drop"
    );
    vm.settle_promise(waiting, JsValue::Undefined, false)
        .unwrap();
    drain(&mut vm, waiting);
    finish(&mut vm).unwrap();
    assert!(vm.frames.is_empty());
}

#[test]
fn resumed_async_completion_survives_collection_and_preserves_utf16_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let waiting = vm.new_intrinsic_promise().unwrap();
    vm.define_global("waiting", JsValue::Object(waiting));
    let f = await_argument(&mut vm);
    let text: Arc<[u16]> = vec![0, 0xd800, 0xffff, 0xdc00].into();
    let weak = Arc::downgrade(&text);
    vm.enqueue_call(f, JsValue::Undefined, vec![JsValue::String(text)])
        .unwrap();
    finish(&mut vm).unwrap();
    let returned = object_id(&vm.last_result).unwrap();
    vm.define_global("returned", JsValue::Object(returned));
    vm.collect();
    vm.settle_promise(waiting, JsValue::Number(1.0), false)
        .unwrap();
    drain(&mut vm, waiting);
    vm.collect();
    finish(&mut vm).unwrap();
    assert!(vm.async_states.is_empty());
    assert_eq!(vm.promise(returned).unwrap().status, Status::Fulfilled);
    let JsValue::String(actual) = &vm.promise(returned).unwrap().result else {
        panic!("original UTF16 result")
    };
    assert!(Arc::ptr_eq(actual, &weak.upgrade().unwrap()));
    vm.define_global("returned", JsValue::Undefined);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(weak.upgrade().is_none());
}

#[test]
fn repeated_await_microtasks_share_one_fatal_fuel_budget() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let f = function(
        &mut vm,
        true,
        vec![],
        vec![
            I::Constant {
                dst: 0,
                value: C::Number(1.0),
            },
            I::Await { dst: 1, value: 0 },
            I::Jump { target: 1 },
        ],
    );
    vm.limits.fuel = 20_000;
    vm.enqueue_call(f, JsValue::Undefined, vec![]).unwrap();
    let error = finish(&mut vm).unwrap_err();
    assert!(matches!(error,JsError::Resource(ref message) if message.contains("fuel")));
    assert!(vm.frames.is_empty() && vm.microtasks.is_empty() && vm.async_states.is_empty());
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}

#[test]
fn failed_resume_heap_admission_cancels_paused_owners_without_guest_handlers() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let waiting = vm.new_intrinsic_promise().unwrap();
    vm.define_global("waiting", JsValue::Object(waiting));
    let f = await_argument(&mut vm);
    let text: Arc<[u16]> = vec![65; 4096].into();
    let weak = Arc::downgrade(&text);
    vm.enqueue_call(f, JsValue::Undefined, vec![JsValue::String(text)])
        .unwrap();
    finish(&mut vm).unwrap();
    let state = vm.async_states[0];
    vm.collect();
    vm.settle_promise(waiting, JsValue::Number(2.0), false)
        .unwrap();
    drain(&mut vm, waiting);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1;
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert!(vm.frames.is_empty() && vm.async_states.is_empty());
    let Some(HeapEntry::AsyncState(after)) = vm.heap.get(&state) else {
        panic!("state still present before collection")
    };
    assert_eq!(
        after.bytes(),
        std::mem::size_of::<async_functions::AsyncState>()
    );
    vm.limits.heap_bytes = MAX_HEAP;
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(weak.upgrade().is_none());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn bounded_rejection_diagnostics_do_not_change_completed_job_admission() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for _ in 0..80 {
        let p = vm.new_intrinsic_promise().unwrap();
        let value = vm.error_object("Error", &"x".repeat(2048)).unwrap();
        vm.settle_promise(p, value, true).unwrap();
    }
    let owned = vm.stats.owned_heap_bytes;
    let fuel = vm.stats.charged_units;
    vm.limits.heap_bytes = owned;
    let (total, details) = vm.take_unhandled_rejections(usize::MAX).unwrap();
    assert_eq!(total, 80);
    assert_eq!(details.len(), 64);
    assert!(
        details
            .iter()
            .all(|info| info.text_truncated && info.message.as_ref().unwrap().len() == 1024)
    );
    assert_eq!(vm.stats.owned_heap_bytes, owned);
    assert_eq!(vm.stats.charged_units, fuel);
    assert_eq!(vm.take_unhandled_rejections(0).unwrap(), (0, vec![]));
}
