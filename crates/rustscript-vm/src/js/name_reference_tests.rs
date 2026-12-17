use super::*;

fn environment(vm: &mut JsRuntime, parent: Option<u64>, name: &str, binding: Binding) -> u64 {
    vm.allocate(HeapEntry::Environment {
        private_names: None,
        parent,
        bindings: BTreeMap::from([(name.to_owned(), binding)]),
    })
    .unwrap()
}
fn binding_value(vm: &JsRuntime, environment: u64, name: &str) -> Option<JsValue> {
    let Some(HeapEntry::Environment { bindings, .. }) = vm.heap.get(&environment) else {
        panic!("environment")
    };
    bindings.get(name).and_then(|binding| binding.value.clone())
}
fn remove_binding(vm: &mut JsRuntime, environment: u64, name: &str) {
    let Some(HeapEntry::Environment { bindings, .. }) = vm.heap.get_mut(&environment) else {
        panic!("environment")
    };
    bindings.remove(name);
}
fn native_error(fault: Fault, name: &str) {
    assert!(matches!(fault, Fault::Native(error) if error.name == name));
}

#[test]
fn captured_environment_survives_gc_and_does_not_rebind_to_nearer_scope() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let global = vm.global_env;
    let outer = environment(
        &mut vm,
        Some(global),
        "x",
        Binding::variable(JsValue::Number(1.0), true),
    );
    let inner = vm
        .allocate(HeapEntry::Environment {
            private_names: None,
            parent: Some(outer),
            bindings: BTreeMap::new(),
        })
        .unwrap();
    let reference = vm.capture_name_reference(inner, "x".into(), false).unwrap();
    let token = vm.retain(reference.clone());
    let Some(HeapEntry::Environment { bindings, .. }) = vm.heap.get_mut(&inner) else {
        unreachable!()
    };
    bindings.insert("x".into(), Binding::variable(JsValue::Number(5.0), true));
    vm.collect();
    assert!(vm.heap.get(&inner).is_none());
    assert!(vm.heap.get(&outer).is_some());
    vm.store_name_reference(reference, JsValue::Number(9.0), &mut JsEmptyHost)
        .unwrap();
    assert_eq!(binding_value(&vm, outer, "x"), Some(JsValue::Number(9.0)));
    vm.release(token);
    vm.collect();
    assert!(vm.heap.get(&outer).is_none());
}

#[test]
fn strict_unresolvable_does_not_become_resolved_after_global_creation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let reference = vm
        .capture_name_reference(vm.global_env, "capturedMissing".into(), true)
        .unwrap();
    vm.own_set(
        vm.global_object,
        pkey("capturedMissing"),
        JsValue::Number(5.0),
    )
    .unwrap();
    native_error(
        vm.store_name_reference(reference, JsValue::Number(9.0), &mut JsEmptyHost)
            .unwrap_err(),
        "ReferenceError",
    );
    assert_eq!(
        vm.global_data_value("capturedMissing").unwrap(),
        Some(JsValue::Number(5.0))
    );
}

#[test]
fn sloppy_unresolvable_writes_global_object_despite_a_new_lexical_binding() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let reference = vm
        .capture_name_reference(vm.global_env, "laterLexical".into(), false)
        .unwrap();
    vm.declare_lexicals(
        vm.global_env,
        &[JsLexicalBinding {
            name: "laterLexical".into(),
            mutable: true,
        }],
    )
    .unwrap();
    vm.initialize_name(vm.global_env, "laterLexical".into(), JsValue::Number(5.0))
        .unwrap();
    vm.store_name_reference(reference, JsValue::Number(9.0), &mut JsEmptyHost)
        .unwrap();
    assert_eq!(
        binding_value(&vm, vm.global_env, "laterLexical"),
        Some(JsValue::Number(5.0))
    );
    assert_eq!(
        vm.global_data_value("laterLexical").unwrap(),
        Some(JsValue::Number(9.0))
    );
}

#[test]
fn deleted_declarative_binding_recreation_obeys_captured_strictness() {
    for strict in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let global = vm.global_env;
        let local = environment(
            &mut vm,
            Some(global),
            "x",
            Binding::variable(JsValue::Number(1.0), true),
        );
        let reference = vm
            .capture_name_reference(local, "x".into(), strict)
            .unwrap();
        remove_binding(&mut vm, local, "x");
        vm.own_set(vm.global_object, pkey("x"), JsValue::Number(5.0))
            .unwrap();
        let result = vm.store_name_reference(reference, JsValue::Number(9.0), &mut JsEmptyHost);
        if strict {
            native_error(result.unwrap_err(), "ReferenceError");
            assert_eq!(binding_value(&vm, local, "x"), None);
        } else {
            result.unwrap();
            assert_eq!(binding_value(&vm, local, "x"), Some(JsValue::Number(9.0)));
        }
        assert_eq!(
            vm.global_data_value("x").unwrap(),
            Some(JsValue::Number(5.0))
        );
    }
}

#[test]
fn capture_does_not_read_tdz_but_store_checks_current_binding() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let global = vm.global_env;
    let local = environment(&mut vm, Some(global), "x", Binding::lexical(true));
    let reference = vm.capture_name_reference(local, "x".into(), true).unwrap();
    native_error(
        vm.store_name_reference(reference.clone(), JsValue::Number(1.0), &mut JsEmptyHost)
            .unwrap_err(),
        "ReferenceError",
    );
    vm.initialize_name(local, "x".into(), JsValue::Number(2.0))
        .unwrap();
    vm.store_name_reference(reference, JsValue::Number(3.0), &mut JsEmptyHost)
        .unwrap();
    assert_eq!(binding_value(&vm, local, "x"), Some(JsValue::Number(3.0)));
    let constant = environment(&mut vm, Some(global), "c", Binding::lexical(false));
    vm.initialize_name(constant, "c".into(), JsValue::Number(4.0))
        .unwrap();
    let reference = vm
        .capture_name_reference(constant, "c".into(), false)
        .unwrap();
    native_error(
        vm.store_name_reference(reference, JsValue::Number(5.0), &mut JsEmptyHost)
            .unwrap_err(),
        "TypeError",
    );
}

#[derive(Default)]
struct SetterHost {
    calls: Vec<(String, JsValue, Vec<JsValue>)>,
}
impl JsHost for SetterHost {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls
            .push((name.to_owned(), this.clone(), args.to_vec()));
        Ok(JsValue::Undefined)
    }
}

#[test]
fn global_setter_is_looked_up_live_and_receives_original_global_receiver() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.own_set(vm.global_object, pkey("liveSetter"), JsValue::Number(1.0))
        .unwrap();
    let reference = vm
        .capture_name_reference(vm.global_env, "liveSetter".into(), false)
        .unwrap();
    let prototype = vm.ordinary().unwrap();
    let JsValue::Object(prototype) = prototype else {
        unreachable!()
    };
    vm.define_accessor(
        prototype,
        pkey("liveSetter"),
        Some(JsValue::HostFunction("getter-must-not-run".into())),
        Some(JsValue::HostFunction("setter".into())),
    )
    .unwrap();
    vm.get_object_mut(vm.global_object)
        .unwrap()
        .properties
        .retain(|p| p.key != pkey("liveSetter"));
    vm.get_object_mut(vm.global_object).unwrap().prototype = Some(prototype);
    let mut host = SetterHost::default();
    // Enter through a real queued job so the yielded setter continuation is
    // runnable; direct private invoke does not start a runtime job.
    let helper = vm
        .save_helper(
            "test:capturedGlobalSet".into(),
            vec!["reference".into(), "value".into()],
            vec![
                JsInstruction::GetName {
                    dst: 0,
                    name: "reference".into(),
                },
                JsInstruction::GetName {
                    dst: 1,
                    name: "value".into(),
                },
                JsInstruction::StoreNameReference {
                    reference: 0,
                    src: 1,
                },
                JsInstruction::Return { value: 1 },
            ],
            2,
        )
        .unwrap();
    vm.enqueue_call(
        helper,
        JsValue::Undefined,
        vec![reference, JsValue::Number(7.0)],
    )
    .unwrap();
    while vm.run(&mut host).unwrap() == JsRunResult::Yielded {}
    assert_eq!(
        host.calls,
        vec![(
            "setter".into(),
            JsValue::Object(vm.global_object),
            vec![JsValue::Number(7.0)]
        )]
    );
}

#[test]
fn deleted_strict_global_binding_rejects_before_property_creation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.own_set(
        vm.global_object,
        pkey("removedGlobal"),
        JsValue::Number(1.0),
    )
    .unwrap();
    let reference = vm
        .capture_name_reference(vm.global_env, "removedGlobal".into(), true)
        .unwrap();
    vm.get_object_mut(vm.global_object)
        .unwrap()
        .properties
        .retain(|p| p.key != pkey("removedGlobal"));
    native_error(
        vm.store_name_reference(reference, JsValue::Number(7.0), &mut JsEmptyHost)
            .unwrap_err(),
        "ReferenceError",
    );
    assert_eq!(vm.global_data_value("removedGlobal").unwrap(), None);
}

#[test]
fn reference_name_capacity_is_accounted_and_denied_capture_publishes_nothing() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let global = vm.global_env;
    let local = environment(
        &mut vm,
        Some(global),
        "x",
        Binding::variable(JsValue::Number(1.0), false),
    );
    let mut name = String::with_capacity(8192);
    name.push('x');
    let reference = vm.capture_name_reference(local, name, true).unwrap();
    let JsValue::Object(id) = reference else {
        unreachable!()
    };
    let ObjectKind::NameReference(record) = &vm.get_object(id).unwrap().kind else {
        unreachable!()
    };
    assert!(record.heap_bytes() >= 8192 + std::mem::size_of::<NameReference>());
    let token = vm.retain(JsValue::Object(id));
    vm.collect();
    assert!(vm.stats.owned_heap_bytes >= record_size(&vm, id));
    vm.release(token);
    let next = vm.next_id;
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes;
    assert!(matches!(
        vm.capture_name_reference(local, "x".into(), true),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.next_id, next);
}
fn record_size(vm: &JsRuntime, id: u64) -> usize {
    let ObjectKind::NameReference(record) = &vm.get_object(id).unwrap().kind else {
        unreachable!()
    };
    record.heap_bytes()
}

#[test]
fn non_strict_immutable_self_binding_ignores_only_sloppy_references() {
    for strict in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let global = vm.global_env;
        let local = environment(
            &mut vm,
            Some(global),
            "self",
            Binding {
                value: Some(JsValue::Number(1.0)),
                mutable: false,
                lexical: false,
                deletable: false,
                alias: None,
            },
        );
        let reference = vm
            .capture_name_reference(local, "self".into(), strict)
            .unwrap();
        let result = vm.store_name_reference(reference, JsValue::Number(9.0), &mut JsEmptyHost);
        if strict {
            native_error(result.unwrap_err(), "TypeError");
        } else {
            result.unwrap();
        }
        assert_eq!(
            binding_value(&vm, local, "self"),
            Some(JsValue::Number(1.0))
        );
    }
}
