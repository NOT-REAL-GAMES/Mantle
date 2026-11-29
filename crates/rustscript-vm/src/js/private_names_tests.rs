use super::*;

fn frame() -> JsRuntime {
    let mut vm = JsRuntime::new(JsLimits::default());
    let program = vm
        .add_program(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:private-name-table.js".into(),
            entry: 0,
            functions: vec![JsFunction {
                name: "scope owner".into(),
                params: vec![],
                parameter_plan: None,
                locals: vec![],
                lexicals: vec![],
                arrow: false,
                generator: false,
                async_function: false,
                code: vec![JsInstruction::Jump { target: 0 }],
                register_count: 1,
                strict: true,
                locations: vec![],
            }],
        })
        .unwrap();
    vm.push_frame(
        program,
        0,
        vm.global_env,
        JsValue::Undefined,
        vec![],
        None,
        None,
        FrameKind::Function,
    )
    .unwrap();
    vm.job_active = true;
    vm.job_fuel = 0;
    vm.job_time = Duration::ZERO;
    vm
}
fn names(count: usize) -> Vec<String> {
    (0..count).rev().map(|i| format!("界_{i:05}")).collect()
}
fn lookup_work(vm: &mut JsRuntime, name: &str) -> (u64, u64) {
    let before = vm.stats.charged_units;
    let identity = vm.private_name(name).unwrap();
    (identity, vm.stats.charged_units - before)
}

#[test]
fn construction_and_lookup_scale_with_sort_and_binary_search_work() {
    let mut small = frame();
    let before = small.stats.charged_units;
    small.enter_private_scope(names(128)).unwrap();
    let small_build = small.stats.charged_units - before;
    let (_, small_lookup) = lookup_work(&mut small, "界_00000");
    let mut large = frame();
    let before = large.stats.charged_units;
    large.enter_private_scope(names(512)).unwrap();
    let large_build = large.stats.charged_units - before;
    let (_, large_lookup) = lookup_work(&mut large, "界_00000");
    // Four times as many declarations must not reproduce quadratic admission;
    // comparison work remains real and charged, including both sort passes.
    assert!(large_build > small_build);
    assert!(large_build < small_build * 7);
    assert!(large_lookup < small_lookup * 2);
    assert!(large_lookup < 1024);
    let mut wide = frame();
    wide.enter_private_scope(names(4096)).unwrap();
    let (_, wide_lookup) = lookup_work(&mut wide, "界_00000");
    assert!(wide_lookup < large_lookup * 2);
    assert!(wide_lookup < 1024);
}

#[test]
fn long_common_prefix_is_charged_before_inspection_and_keeps_identities_intact() {
    let mut vm = frame();
    let prefix = "界".repeat(700);
    let a = format!("{prefix}a");
    let b = format!("{prefix}b");
    vm.enter_private_scope(vec![b.clone(), a.clone()]).unwrap();
    let a_id = vm.private_name(&a).unwrap();
    let b_id = vm.private_name(&b).unwrap();
    assert_ne!(a_id, b_id);
    let environment = vm.frames.last().unwrap().environment;
    let fuel = vm.limits.fuel;
    vm.limits.fuel = vm.job_fuel + 64;
    let error = vm.private_name(&a).unwrap_err();
    assert!(matches!(error, Fault::Fatal(JsError::Resource(message)) if message.contains("fuel")));
    assert_eq!(vm.frames.last().unwrap().environment, environment);
    vm.limits.fuel = fuel;
    assert_eq!(vm.private_name(&a).unwrap(), a_id);
    assert_eq!(vm.private_name(&b).unwrap(), b_id);
    let before = vm.stats.charged_units;
    assert!(
        matches!(vm.private_name("z"), Err(Fault::Native(error)) if error.name == "SyntaxError")
    );
    // A first-byte mismatch must not pay for either 2100-byte suffix.
    assert!(vm.stats.charged_units - before < 64);
}

#[test]
fn shadowed_names_keep_fresh_identity_and_direct_eval_gets_one_visible_spelling() {
    let mut vm = frame();
    vm.enter_private_scope(vec!["outer".into(), "shared".into()])
        .unwrap();
    let outer_id = vm.private_name("shared").unwrap();
    let outer_scope = vm.frames.last().unwrap().environment;
    vm.enter_private_scope(vec!["shared".into(), "inner".into()])
        .unwrap();
    let inner_id = vm.private_name("shared").unwrap();
    assert_ne!(outer_id, inner_id);
    let inner_scope = vm.frames.last().unwrap().environment;
    assert_eq!(
        vm.eval_private_names(Some(inner_scope)).unwrap(),
        vec!["inner", "outer", "shared"]
    );
    assert_eq!(
        vm.eval_private_names(Some(outer_scope)).unwrap(),
        vec!["outer", "shared"]
    );
    vm.frames.last_mut().unwrap().environment = outer_scope;
    assert_eq!(vm.private_name("shared").unwrap(), outer_id);
}

#[test]
fn captured_private_table_is_sole_identity_root_after_cancel_and_recounts_capacity() {
    let mut vm = frame();
    vm.enter_private_scope(names(128)).unwrap();
    let environment = vm.frames.last().unwrap().environment;
    let ids = vm.scope_private_ids(environment).unwrap().to_vec();
    let closure = vm
        .closure(vm.frames.last().unwrap().program, 0, environment)
        .unwrap();
    vm.define_global("privateScopeKeeper", closure);
    vm.cancel();
    vm.last_result = JsValue::Undefined;
    vm.collect();
    for id in &ids {
        assert!(matches!(vm.heap.get(id), Some(HeapEntry::PrivateName(_))));
    }
    let Some(HeapEntry::Environment {
        private_names: Some(table),
        ..
    }) = vm.heap.get(&environment)
    else {
        panic!("captured scope");
    };
    assert_eq!(
        table.bytes(),
        std::mem::size_of::<PrivateNames>()
            + table.identities.capacity() * std::mem::size_of::<u64>()
    );
    let retained = vm.stats.owned_heap_bytes;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, retained);
    vm.define_global("privateScopeKeeper", JsValue::Undefined);
    vm.collect();
    assert!(vm.heap.get(&environment).is_none());
    for id in ids {
        assert!(vm.heap.get(&id).is_none());
    }
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn failed_table_buffer_admission_does_not_publish_or_keep_scratch_debt() {
    let mut vm = frame();
    let environment = vm.frames.last().unwrap().environment;
    let owned = vm.stats.owned_heap_bytes;
    let debt = vm.bytes_since_collection;
    let heap = vm.limits.heap_bytes;
    vm.limits.heap_bytes = owned + 1;
    let error = vm.enter_private_scope(names(128)).unwrap_err();
    assert!(matches!(error, Fault::Fatal(JsError::Resource(message)) if message.contains("heap")));
    assert_eq!(vm.frames.last().unwrap().environment, environment);
    assert_eq!(vm.stats.owned_heap_bytes, owned);
    assert_eq!(vm.bytes_since_collection, debt);
    vm.limits.heap_bytes = heap;
    vm.cancel();
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn fuel_failure_during_sort_drops_unpublished_table_and_gc_reclaims_names() {
    let mut vm = frame();
    let environment = vm.frames.last().unwrap().environment;
    let fuel = vm.limits.fuel;
    vm.limits.fuel = vm.job_fuel + 200;
    let error = vm.enter_private_scope(names(128)).unwrap_err();
    assert!(matches!(error, Fault::Fatal(JsError::Resource(message)) if message.contains("fuel")));
    assert_eq!(vm.frames.last().unwrap().environment, environment);
    assert!(
        vm.heap
            .keys()
            .any(|id| matches!(vm.heap.get(id), Some(HeapEntry::PrivateName(_))))
    );
    vm.limits.fuel = fuel;
    vm.cancel();
    vm.collect();
    assert!(
        !vm.heap
            .keys()
            .any(|id| matches!(vm.heap.get(id), Some(HeapEntry::PrivateName(_))))
    );
    assert!(vm.deferred_fault.is_none());
}
