use super::*;

fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object required")
    };
    *id
}
fn create(vm: &mut JsRuntime, registry: bool, argument: JsValue) -> JsValue {
    let prototype = vm.weak_ref_intrinsics[if registry { 3 } else { 1 }];
    vm.weak_ref_operation(vec![
        JsValue::string("new"),
        JsValue::Boolean(registry),
        JsValue::Object(prototype),
        argument,
    ])
    .unwrap()
}
fn call(vm: &mut JsRuntime, name: &str, this: &JsValue, args: Vec<JsValue>) -> JsValue {
    match vm.call_weak_ref_builtin(name, this.clone(), args) {
        Ok(InvocationResult::Value(value)) => value,
        _ => panic!("{name} did not return a value"),
    }
}
fn deref(vm: &mut JsRuntime, reference: &JsValue) -> JsValue {
    call(vm, "WeakRef.prototype.deref", reference, Vec::new())
}
fn collect(vm: &mut JsRuntime) {
    vm.collect();
    assert!(vm.deferred_fault.is_none(), "{:?}", vm.deferred_fault);
}
fn cells(vm: &JsRuntime, registry: &JsValue) -> usize {
    let ObjectKind::FinalizationRegistry(state) = &vm.get_object(id(registry)).unwrap().kind else {
        panic!()
    };
    state.cells.len()
}

#[test]
fn a_new_reference_keeps_its_target_only_until_the_job_ends() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let reference = create(&mut vm, false, target.clone());
    vm.retain(reference.clone());
    collect(&mut vm);
    assert_eq!(deref(&mut vm, &reference), target);
    vm.finish_weak_job().unwrap();
    collect(&mut vm);
    assert_eq!(deref(&mut vm, &reference), JsValue::Undefined);
    assert!(vm.heap.get(&id(&target)).is_none());
    assert!(vm.kept_objects.is_empty());
}

#[test]
fn deref_keeps_a_live_target_for_the_rest_of_the_job() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let token = vm.retain(target.clone());
    let reference = create(&mut vm, false, target.clone());
    vm.retain(reference.clone());
    vm.finish_weak_job().unwrap();
    assert_eq!(deref(&mut vm, &reference), target);
    assert_eq!(deref(&mut vm, &reference), target);
    assert_eq!(vm.kept_objects.len(), 1);
    vm.release(token);
    collect(&mut vm);
    assert_eq!(deref(&mut vm, &reference), target);
    vm.finish_weak_job().unwrap();
    collect(&mut vm);
    assert_eq!(deref(&mut vm, &reference), JsValue::Undefined);
}

#[test]
fn a_target_that_points_back_at_its_reference_is_still_collected() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let reference = create(&mut vm, false, target.clone());
    vm.own_set(id(&target), pkey("back"), reference.clone())
        .unwrap();
    vm.retain(reference.clone());
    vm.finish_weak_job().unwrap();
    collect(&mut vm);
    assert!(vm.heap.get(&id(&target)).is_none());
    assert_eq!(deref(&mut vm, &reference), JsValue::Undefined);
}

#[test]
fn unreachable_references_leave_the_index_and_symbol_targets_stay() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let before = vm.weak_cells.len();
    let target = vm.ordinary().unwrap();
    let dropped = create(&mut vm, false, target);
    let symbol = JsValue::Symbol(JsSymbol::new(None));
    let kept = create(&mut vm, false, symbol.clone());
    vm.retain(kept.clone());
    assert_eq!(vm.weak_cells.len(), before + 2);
    vm.finish_weak_job().unwrap();
    collect(&mut vm);
    assert!(vm.heap.get(&id(&dropped)).is_none());
    assert_eq!(vm.weak_cells.len(), before + 1);
    assert_eq!(deref(&mut vm, &kept), symbol);
}

#[test]
fn dead_targets_queue_one_cleanup_job_with_the_held_value() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let callback = JsValue::HostFunction("cleanup".into());
    let registry = create(&mut vm, true, callback.clone());
    vm.retain(registry.clone());
    let dead = vm.ordinary().unwrap();
    let live = vm.ordinary().unwrap();
    vm.retain(live.clone());
    let held = vm.ordinary().unwrap();
    for (target, held) in [(dead.clone(), held.clone()), (live, JsValue::Number(2.0))] {
        call(
            &mut vm,
            "FinalizationRegistry.prototype.register",
            &registry,
            vec![target, held],
        );
    }
    collect(&mut vm);
    assert!(vm.heap.get(&id(&dead)).is_none());
    // The held value outlives its cell until the cleanup job has run.
    assert!(vm.heap.get(&id(&held)).is_some());
    assert_eq!(cells(&vm, &registry), 1);
    assert!(vm.finalization_pending);
    assert!(vm.jobs.is_empty());
    vm.finish_weak_job().unwrap();
    assert_eq!(vm.jobs.len(), 1);
    assert_eq!(vm.jobs[0].args[0], registry);
    collect(&mut vm);
    assert!(vm.heap.get(&id(&held)).is_some());
    vm.finish_weak_job().unwrap();
    assert_eq!(vm.jobs.len(), 1);
    let operation = |name: &str| vec![JsValue::string(name), registry.clone()];
    assert_eq!(
        vm.weak_ref_operation(operation("callback")).unwrap(),
        callback
    );
    assert_eq!(
        vm.weak_ref_operation(operation("pending")).unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(vm.weak_ref_operation(operation("take")).unwrap(), held);
    assert_eq!(
        vm.weak_ref_operation(operation("pending")).unwrap(),
        JsValue::Boolean(false)
    );
    assert!(vm.weak_ref_operation(operation("take")).is_err());
}

#[test]
fn a_full_job_queue_defers_cleanup_instead_of_failing() {
    let mut vm = JsRuntime::new(JsLimits {
        pending_jobs: 1,
        ..JsLimits::default()
    });
    let registry = create(&mut vm, true, JsValue::HostFunction("cleanup".into()));
    vm.retain(registry.clone());
    let target = vm.ordinary().unwrap();
    call(
        &mut vm,
        "FinalizationRegistry.prototype.register",
        &registry,
        vec![target, JsValue::Number(1.0)],
    );
    vm.enqueue_call(
        JsValue::HostFunction("other".into()),
        JsValue::Undefined,
        Vec::new(),
    )
    .unwrap();
    collect(&mut vm);
    vm.finish_weak_job().unwrap();
    assert_eq!(vm.jobs.len(), 1);
    assert!(vm.finalization_pending);
    vm.jobs.clear();
    vm.finish_weak_job().unwrap();
    assert_eq!(vm.jobs.len(), 1);
    assert!(!vm.finalization_pending);
}

#[test]
fn unregister_removes_matching_cells_and_dead_tokens_are_dropped() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let registry = create(&mut vm, true, JsValue::HostFunction("cleanup".into()));
    vm.retain(registry.clone());
    let target = vm.ordinary().unwrap();
    vm.retain(target.clone());
    let token = vm.ordinary().unwrap();
    let token_root = vm.retain(token.clone());
    let symbol = JsValue::Symbol(JsSymbol::new(None));
    for token in [token.clone(), token.clone(), symbol.clone()] {
        call(
            &mut vm,
            "FinalizationRegistry.prototype.register",
            &registry,
            vec![target.clone(), JsValue::Number(1.0), token],
        );
    }
    let unregister = "FinalizationRegistry.prototype.unregister";
    assert_eq!(
        call(&mut vm, unregister, &registry, vec![symbol.clone()]),
        JsValue::Boolean(true)
    );
    assert_eq!(
        call(&mut vm, unregister, &registry, vec![symbol]),
        JsValue::Boolean(false)
    );
    assert_eq!(cells(&vm, &registry), 2);
    vm.release(token_root);
    collect(&mut vm);
    // The target is alive, so both cells stay, but their token is gone.
    assert_eq!(cells(&vm, &registry), 2);
    assert!(!vm.finalization_pending);
    let other = vm.ordinary().unwrap();
    assert_eq!(
        call(&mut vm, unregister, &registry, vec![other]),
        JsValue::Boolean(false)
    );
}

#[test]
fn an_unreachable_registry_never_queues_cleanup() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let registry = create(&mut vm, true, JsValue::HostFunction("cleanup".into()));
    let target = vm.ordinary().unwrap();
    call(
        &mut vm,
        "FinalizationRegistry.prototype.register",
        &registry,
        vec![target, JsValue::Number(1.0)],
    );
    collect(&mut vm);
    assert!(vm.heap.get(&id(&registry)).is_none());
    assert!(!vm.finalization_pending);
    vm.finish_weak_job().unwrap();
    assert!(vm.jobs.is_empty());
}

#[test]
fn collection_recomputes_owned_bytes_without_growing() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let registry = create(&mut vm, true, JsValue::HostFunction("cleanup".into()));
    vm.retain(registry.clone());
    for _ in 0..64 {
        let target = vm.ordinary().unwrap();
        call(
            &mut vm,
            "FinalizationRegistry.prototype.register",
            &registry,
            vec![target, JsValue::Number(1.0)],
        );
    }
    collect(&mut vm);
    let first = vm.stats.owned_heap_bytes;
    collect(&mut vm);
    assert!(vm.stats.owned_heap_bytes <= first);
    assert_eq!(cells(&vm, &registry), 0);
}
