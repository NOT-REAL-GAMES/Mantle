use super::*;
use JsConstant as C;
use JsInstruction as I;
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    for _ in 0..20_000 {
        if vm.run(&mut JsEmptyHost)? != JsRunResult::Yielded {
            return Ok(());
        }
    }
    panic!("bounded async generator fixture did not quiesce");
}
fn function(vm: &mut JsRuntime, generator: bool, params: Vec<String>, code: Vec<I>) -> JsValue {
    let f = JsFunction {
        name: "async generator storage".into(),
        params,
        parameter_plan: None,
        locals: vec![],
        lexicals: vec![],
        arrow: false,
        generator,
        async_function: generator,
        code,
        register_count: 8,
        strict: true,
        locations: vec![],
    };
    let program = vm
        .add_program(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:async-generator-storage.js".into(),
            functions: vec![f],
            entry: 0,
        })
        .unwrap();
    vm.closure(program, 0, vm.global_env).unwrap()
}
fn method(vm: &JsRuntime, name: &str) -> JsValue {
    vm.descriptor(vm.async_generator_prototype, &pkey(name))
        .unwrap()
        .unwrap()
        .value
}
fn call(vm: &mut JsRuntime, callee: JsValue, this: JsValue, args: Vec<JsValue>) -> JsValue {
    vm.enqueue_call(callee, this, args).unwrap();
    finish(vm).unwrap();
    vm.last_result.clone()
}
fn suspended(vm: &mut JsRuntime, payload: JsValue) -> (u64, JsValue) {
    let pending = vm.new_intrinsic_promise().unwrap();
    let cap = vm.resolving_capability(pending).unwrap();
    let (_, resolve, _) = vm.promise_capability_parts(&JsValue::Object(cap)).unwrap();
    vm.define_global("gate", JsValue::Object(pending));
    vm.define_global("releaseGate", resolve.clone());
    let f = function(
        vm,
        true,
        vec!["payload".into()],
        vec![
            I::GeneratorStart,
            I::GetName {
                dst: 0,
                name: "payload".into(),
            },
            I::GetName {
                dst: 1,
                name: "gate".into(),
            },
            I::Await { dst: 2, value: 1 },
            I::Yield { dst: 3, value: 0 },
            I::Await { dst: 3, value: 3 },
            I::Return { value: 3 },
        ],
    );
    let generator = call(vm, f, JsValue::Undefined, vec![payload]);
    let generator_id = id(&generator).unwrap();
    vm.define_global("iter", generator.clone());
    let next = method(vm, "next");
    call(vm, next, generator, vec![]);
    assert!(vm.async_generator(generator_id).unwrap().waiting);
    (generator_id, resolve)
}
fn observe(vm: &mut JsRuntime, promise: JsValue, name: &str) {
    let object = vm.ordinary().unwrap();
    vm.define_global(name, object);
    let make = |vm: &mut JsRuntime, rejected: bool| {
        function(
            vm,
            false,
            vec!["value".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: name.into(),
                },
                I::GetName {
                    dst: 1,
                    name: "value".into(),
                },
                I::Constant {
                    dst: 2,
                    value: C::String(key("value").into()),
                },
                I::SetProperty {
                    object: 0,
                    key: 2,
                    value: 1,
                },
                I::Constant {
                    dst: 2,
                    value: C::String(key("rejected").into()),
                },
                I::Constant {
                    dst: 3,
                    value: C::Boolean(rejected),
                },
                I::SetProperty {
                    object: 0,
                    key: 2,
                    value: 3,
                },
                I::Return { value: 3 },
            ],
        )
    };
    let fulfilled = make(vm, false);
    let rejected = make(vm, true);
    vm.perform_promise_then(id(&promise).unwrap(), fulfilled, rejected, None)
        .unwrap();
}
fn field(vm: &JsRuntime, object: JsValue, name: &str) -> JsValue {
    vm.descriptor(id(&object).unwrap(), &pkey(name))
        .unwrap()
        .unwrap()
        .value
}

#[test]
fn pending_requests_and_frames_root_payloads_and_cancel_drops_actual_backing() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let parameter: Arc<[u16]> = vec![0xd800; 4096].into();
    let parameter_weak = Arc::downgrade(&parameter);
    let (generator, release) = suspended(&mut vm, JsValue::String(parameter));
    let sent: Arc<[u16]> = vec![0xdc00; 8192].into();
    let sent_weak = Arc::downgrade(&sent);
    let next = method(&vm, "next");
    call(
        &mut vm,
        next,
        JsValue::Object(generator),
        vec![JsValue::String(sent)],
    );
    vm.last_result = JsValue::Undefined;
    vm.collect();
    let state = vm.async_generator(generator).unwrap();
    assert_eq!(state.queue.len(), 2);
    assert!(state.execution.frames.len() > 1);
    assert!(parameter_weak.upgrade().is_some() && sent_weak.upgrade().is_some());
    vm.cancel();
    let state = vm.async_generator(generator).unwrap();
    assert_eq!(
        state.queue.capacity(),
        0,
        "cancel frees request backing, not only logical entries"
    );
    assert_eq!(
        state.execution.frames.capacity(),
        0,
        "cancel frees paused frame backing"
    );
    vm.collect();
    assert!(parameter_weak.upgrade().is_none() && sent_weak.upgrade().is_none());
    let epoch = vm.async_generator(generator).unwrap().epoch;
    call(
        &mut vm,
        release,
        JsValue::Undefined,
        vec![JsValue::Number(1.0)],
    );
    assert_eq!(vm.async_generator(generator).unwrap().epoch, epoch);
    assert!(vm.async_generator(generator).unwrap().queue.is_empty());
    assert!(
        vm.frames.is_empty(),
        "old pending await reactions cannot resurrect cancelled frames"
    );
}

#[test]
fn queued_requests_resume_fifo_after_collection_and_settle_real_capabilities() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (generator, release) = suspended(&mut vm, JsValue::Number(7.0));
    let cap = vm
        .async_generator(generator)
        .unwrap()
        .queue
        .front()
        .unwrap()
        .capability;
    let (first, _, _) = vm.promise_capability_parts(&JsValue::Object(cap)).unwrap();
    observe(&mut vm, first, "first");
    let next = method(&vm, "next");
    let second = call(
        &mut vm,
        next,
        JsValue::Object(generator),
        vec![JsValue::Number(42.0)],
    );
    observe(&mut vm, second, "second");
    vm.last_result = JsValue::Undefined;
    vm.collect();
    call(&mut vm, release, JsValue::Undefined, vec![]);
    for (name, value, done) in [("first", 7.0, false), ("second", 42.0, true)] {
        let observation = vm.get_global(name);
        assert_eq!(
            field(&vm, observation.clone(), "rejected"),
            JsValue::Boolean(false)
        );
        let result = field(&vm, observation, "value");
        assert_eq!(field(&vm, result.clone(), "value"), JsValue::Number(value));
        assert_eq!(field(&vm, result, "done"), JsValue::Boolean(done));
    }
    assert_eq!(vm.generator(generator).unwrap().state, State::Completed);
    assert!(vm.async_generator(generator).unwrap().queue.is_empty());
}

#[test]
fn parameter_abrupt_completion_is_synchronous_before_generator_creation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let f = function(
        &mut vm,
        true,
        vec![],
        vec![
            I::Constant {
                dst: 0,
                value: C::String(key("parameter failure").into()),
            },
            I::Throw { value: 0 },
            I::GeneratorStart,
            I::Return { value: 0 },
        ],
    );
    vm.enqueue_call(f, JsValue::Undefined, vec![]).unwrap();
    let error = finish(&mut vm).unwrap_err();
    assert!(
        matches!(error,JsError::Exception { value:JsValue::String(ref s),.. } if s.as_ref()==key("parameter failure"))
    );
    assert!(vm.async_states.is_empty());
}

#[test]
fn authored_private_yield_result_cannot_forge_async_generator_continuations() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let f = function(
        &mut vm,
        true,
        vec![],
        vec![
            I::GeneratorStart,
            I::YieldResult {
                mode: 0,
                value: 1,
                result: 2,
            },
            I::Return { value: 1 },
        ],
    );
    let generator = call(&mut vm, f, JsValue::Undefined, vec![]);
    let next = method(&vm, "next");
    vm.enqueue_call(next, generator, vec![]).unwrap();
    assert!(matches!(finish(&mut vm), Err(JsError::Verification(_))));
    assert!(vm.frames.is_empty() && vm.microtasks.is_empty());
}

#[test]
fn fatal_admission_with_pending_requests_releases_paused_storage_without_guest_cleanup() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let text: Arc<[u16]> = vec![0xd800; 8192].into();
    let weak = Arc::downgrade(&text);
    let (generator, release) = suspended(&mut vm, JsValue::String(text));
    vm.last_result = JsValue::Undefined;
    vm.collect();
    vm.enqueue_call(release, JsValue::Undefined, vec![JsValue::Number(1.0)])
        .unwrap();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 8;
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    let state = vm.async_generator(generator).unwrap();
    assert_eq!(state.execution.frames.capacity(), 0);
    assert_eq!(state.queue.capacity(), 0);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(weak.upgrade().is_none());
    assert!(vm.frames.is_empty() && vm.microtasks.is_empty());
}

#[test]
fn queued_next_calls_share_job_fuel_and_fatal_cancellation_clears_the_queue() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let f = function(
        &mut vm,
        true,
        vec![],
        vec![
            I::GeneratorStart,
            I::Constant {
                dst: 0,
                value: C::Number(1.0),
            },
            I::Yield { dst: 1, value: 0 },
            I::Jump { target: 1 },
        ],
    );
    let generator = call(&mut vm, f, JsValue::Undefined, vec![]);
    let generator_id = id(&generator).unwrap();
    vm.define_global("iter", generator);
    let loop_fn = function(
        &mut vm,
        false,
        vec![],
        vec![
            I::GetName {
                dst: 0,
                name: "iter".into(),
            },
            I::Constant {
                dst: 1,
                value: C::String(key("next").into()),
            },
            I::GetProperty {
                dst: 1,
                object: 0,
                key: 1,
            },
            I::Call {
                dst: 2,
                callee: 1,
                this: 0,
                args: vec![],
            },
            I::Jump { target: 3 },
        ],
    );
    vm.limits.fuel = 30_000;
    vm.enqueue_call(loop_fn, JsValue::Undefined, vec![])
        .unwrap();
    assert!(
        matches!(finish(&mut vm),Err(JsError::Resource(ref message)) if message.contains("fuel"))
    );
    assert!(vm.stats.max_job_charged_units > 30_000);
    assert_eq!(
        vm.async_generator(generator_id).unwrap().queue.capacity(),
        0
    );
    assert_eq!(vm.generator(generator_id).unwrap().frames.capacity(), 0);
    assert!(vm.microtasks.is_empty());
}
