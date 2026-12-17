use super::*;
use JsConstant as C;

#[test]
fn class_records_trace_public_symbol_keys_and_private_symbol_values() {
    let public = JsSymbol::new(None);
    let private = JsSymbol::new(None);
    let public_id = public.identity();
    let private_id = private.identity();
    let elements = Elements {
        records: vec![Element::Field {
            key: FieldKey::Public(Key::Symbol(public)),
            initializer: None,
            is_static: false,
        }],
        ready: true,
    };
    let data = ObjectData {
        private: vec![PrivateElement {
            name: 7,
            kind: PrivateKind::Field(JsValue::Symbol(private)),
        }],
        ..ObjectData::default()
    };
    let mut identities = [public_id, private_id];
    identities.sort_unstable();
    let mut pending = GcTrace::with_symbols(identities.into_iter(), 2, 1).unwrap();
    assert!(!pending.symbol_is_marked(public_id));
    assert!(!pending.symbol_is_marked(private_id));
    elements.trace(&mut pending);
    assert!(pending.symbol_is_marked(public_id));
    assert!(!pending.symbol_is_marked(private_id));
    data.trace(&mut pending);
    assert!(pending.symbol_is_marked(private_id));
}

fn f(name: &str, code: Vec<I>, register_count: u16) -> JsFunction {
    JsFunction {
        name: name.into(),
        params: vec![],
        parameter_plan: None,
        locals: vec![],
        lexicals: vec![],
        arrow: false,
        generator: false,
        async_function: false,
        code,
        register_count,
        strict: true,
        locations: vec![],
    }
}
fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object")
    };
    *id
}
fn finish(vm: &mut JsRuntime, host: &mut impl JsHost) -> Result<JsValue, JsError> {
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result.clone())
}
fn install_class(vm: &mut JsRuntime, initializer: Vec<I>) -> JsValue {
    install_field_class(vm, initializer, true)
}
fn install_field_class(vm: &mut JsRuntime, initializer: Vec<I>, is_private: bool) -> JsValue {
    let program = JsProgram {
        module: None,
        source: None,
        source_url: "fixture:class-elements-storage.js".into(),
        entry: 0,
        functions: vec![
            f(
                "class evaluation",
                vec![
                    I::EnterPrivateScope {
                        names: vec!["x".into()],
                    },
                    I::Class {
                        dst: 0,
                        constructor: 1,
                        name: "C".into(),
                        superclass: None,
                    },
                    I::Constant {
                        dst: 1,
                        value: C::String(key("x").into()),
                    },
                    I::ClassField {
                        class: 0,
                        key: 1,
                        initializer: Some(2),
                        is_static: false,
                        is_private,
                    },
                    I::ClassInitialize { class: 0 },
                    I::ExitScope,
                    I::Return { value: 0 },
                ],
                2,
            ),
            f(
                "constructor",
                vec![
                    I::Constant {
                        dst: 0,
                        value: C::Undefined,
                    },
                    I::Return { value: 0 },
                ],
                1,
            ),
            f("initializer", initializer, 8),
        ],
    };
    vm.install(program).unwrap();
    finish(vm, &mut JsEmptyHost).unwrap()
}
fn enqueue_construct(vm: &mut JsRuntime, class: JsValue) {
    let reflect = vm.builtin("Reflect.construct").unwrap();
    let list = vm.array(vec![]).unwrap();
    vm.enqueue_call(reflect, JsValue::Undefined, vec![class, list])
        .unwrap();
}
struct Factory {
    payload: Option<JsValue>,
    calls: usize,
}
impl JsHost for Factory {
    fn roots(&self) -> Vec<JsValue> {
        self.payload.iter().cloned().collect()
    }
    fn call(&mut self, name: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        assert_eq!(name, "factory");
        self.calls += 1;
        Ok(self.payload.take().unwrap())
    }
}
#[test]
fn private_value_is_sole_gc_root_and_is_never_a_reflectable_property() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let class = install_class(
        &mut vm,
        vec![
            I::GetName {
                dst: 0,
                name: "factory".into(),
            },
            I::Constant {
                dst: 1,
                value: C::Undefined,
            },
            I::Call {
                dst: 2,
                callee: 0,
                this: 1,
                args: vec![],
            },
            I::Return { value: 2 },
        ],
    );
    vm.define_global("factory", JsValue::HostFunction("factory".into()));
    let payload = vm.ordinary().unwrap();
    let text: Arc<[u16]> = vec![0xd800; 2048].into();
    let weak = Arc::downgrade(&text);
    vm.own_set(oid(&payload), pkey("text"), JsValue::String(text))
        .unwrap();
    let mut host = Factory {
        payload: Some(payload.clone()),
        calls: 0,
    };
    enqueue_construct(&mut vm, class);
    let instance = finish(&mut vm, &mut host).unwrap();
    assert_eq!(host.calls, 1);
    let root = vm.retain(instance.clone());
    vm.last_result = JsValue::Undefined;
    vm.collect();
    let data = vm
        .get_object(oid(&instance))
        .unwrap()
        .class_data
        .as_ref()
        .unwrap();
    assert_eq!(data.private.len(), 1);
    assert!(matches!(&data.private[0].kind,PrivateKind::Field(value) if *value==payload));
    assert!(vm.get_object(oid(&instance)).unwrap().properties.is_empty());
    assert!(weak.upgrade().is_some());
    let bytes = vm.stats.owned_heap_bytes;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, bytes);
    vm.release(root);
    vm.collect();
    assert!(weak.upgrade().is_none());
    assert!(vm.get_object(oid(&payload)).is_err());
    assert!(vm.deferred_fault.is_none());
}
#[test]
fn same_class_instances_share_private_identity_but_new_evaluations_do_not() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let init = vec![
        I::Constant {
            dst: 0,
            value: C::Number(7.0),
        },
        I::Return { value: 0 },
    ];
    let a = install_class(&mut vm, init.clone());
    let ra = vm.retain(a.clone());
    let b = install_class(&mut vm, init);
    let rb = vm.retain(b.clone());
    enqueue_construct(&mut vm, a.clone());
    let first = finish(&mut vm, &mut JsEmptyHost).unwrap();
    let r1 = vm.retain(first.clone());
    enqueue_construct(&mut vm, a);
    let second = finish(&mut vm, &mut JsEmptyHost).unwrap();
    let r2 = vm.retain(second.clone());
    enqueue_construct(&mut vm, b);
    let third = finish(&mut vm, &mut JsEmptyHost).unwrap();
    let name = |vm: &JsRuntime, v: &JsValue| {
        vm.get_object(oid(v))
            .unwrap()
            .class_data
            .as_ref()
            .unwrap()
            .private[0]
            .name
    };
    assert_eq!(name(&vm, &first), name(&vm, &second));
    assert_ne!(name(&vm, &first), name(&vm, &third));
    for root in [ra, rb, r1, r2] {
        vm.release(root);
    }
}
#[test]
fn private_add_ignores_extensibility_preserves_first_value_and_rejects_duplicate_stamp() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = vm.ordinary().unwrap();
    let id = oid(&object);
    vm.get_object_mut(id).unwrap().extensible = false;
    let name = vm.allocate(HeapEntry::PrivateName("p".into())).unwrap();
    vm.private_add(
        id,
        PrivateElement {
            name,
            kind: PrivateKind::Field(JsValue::Number(1.0)),
        },
    )
    .unwrap();
    let error = vm
        .private_add(
            id,
            PrivateElement {
                name,
                kind: PrivateKind::Field(JsValue::Number(2.0)),
            },
        )
        .unwrap_err();
    assert!(matches!(error,Fault::Native(error) if error.name=="TypeError"));
    let data = vm.get_object(id).unwrap().class_data.as_ref().unwrap();
    assert_eq!(data.private.len(), 1);
    assert!(matches!(
        data.private[0].kind,
        PrivateKind::Field(JsValue::Number(1.0))
    ));
    assert!(vm.get_object(id).unwrap().properties.is_empty());
}
#[test]
fn pending_instance_and_element_closure_are_traced_before_first_initializer_instruction() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let class = install_class(
        &mut vm,
        vec![
            I::Constant {
                dst: 0,
                value: C::Number(4.0),
            },
            I::Return { value: 0 },
        ],
    );
    vm.job_active = true;
    vm.job_fuel = 0;
    vm.job_time = Duration::ZERO;
    let target = vm.ordinary().unwrap();
    vm.invoke_guest_prepared(
        oid(&class),
        JsValue::Undefined,
        vec![],
        None,
        Some(class.clone()),
        Some(target.clone()),
        &mut JsEmptyHost,
    )
    .unwrap();
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert_eq!(
        vm.frames.last().unwrap().pending_class_init,
        Some((oid(&class), oid(&target)))
    );
    assert!(vm.get_object(oid(&target)).unwrap().class_data.is_none());
    let result = finish(&mut vm, &mut JsEmptyHost).unwrap();
    assert_eq!(result, target);
    assert!(matches!(
        vm.get_object(oid(&result))
            .unwrap()
            .class_data
            .as_ref()
            .unwrap()
            .private[0]
            .kind,
        PrivateKind::Field(JsValue::Number(4.0))
    ));
}
#[test]
fn cancel_suspended_field_initialization_reclaims_unpublished_receiver_and_keeps_class_records() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let class = install_class(&mut vm, vec![I::Jump { target: 0 }]);
    // Cancellation deliberately clears embedding retain tokens. A guest global
    // is the persistent root whose class records must survive this cancellation.
    vm.define_global("savedClass", class.clone());
    let class_id = oid(&class);
    let records = vm.class_records(class_id).unwrap().unwrap();
    enqueue_construct(&mut vm, class);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    let receiver = vm
        .frames
        .iter()
        .find_map(|frame| frame.constructed.as_ref())
        .cloned()
        .unwrap();
    vm.cancel();
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(vm.get_object(oid(&receiver)).is_err());
    assert_eq!(vm.class_records(class_id).unwrap(), Some(records));
    assert!(vm.heap.get(&records).is_some());
    assert!(vm.frames.is_empty());
    assert!(vm.deferred_fault.is_none());
    vm.define_global("savedClass", JsValue::Undefined);
    vm.collect();
    assert!(vm.get_object(class_id).is_err());
    assert!(vm.heap.get(&records).is_none());
}
#[test]
fn failed_private_storage_admission_does_not_publish_a_partial_slot() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let root = vm.retain(target.clone());
    let name = vm.allocate(HeapEntry::PrivateName("p".into())).unwrap();
    // Pre-create the sparse extension so failure specifically exercises new entry storage.
    vm.ensure_class_data(oid(&target)).unwrap();
    let limit = vm.limits.heap_bytes;
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1;
    let error = vm
        .private_add(
            oid(&target),
            PrivateElement {
                name,
                kind: PrivateKind::Field(JsValue::Number(3.0)),
            },
        )
        .unwrap_err();
    assert!(matches!(error,Fault::Fatal(JsError::Resource(message)) if message.contains("heap")));
    assert_eq!(
        vm.get_object(oid(&target))
            .unwrap()
            .class_data
            .as_ref()
            .unwrap()
            .private
            .capacity(),
        0
    );
    vm.limits.heap_bytes = limit;
    vm.collect();
    assert!(
        vm.get_object(oid(&target))
            .unwrap()
            .class_data
            .as_ref()
            .unwrap()
            .private
            .is_empty()
    );
    assert!(vm.deferred_fault.is_none());
    vm.release(root);
}

#[test]
fn public_field_retains_native_function_payload_after_initializer_frames_are_gone() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let class = install_field_class(
        &mut vm,
        vec![
            I::GetName {
                dst: 0,
                name: "factory".into(),
            },
            I::Constant {
                dst: 1,
                value: C::Undefined,
            },
            I::Call {
                dst: 2,
                callee: 0,
                this: 1,
                args: vec![],
            },
            I::Return { value: 2 },
        ],
        false,
    );
    vm.define_global("factory", JsValue::HostFunction("factory".into()));
    let payload = JsValue::HostFunction("native-name-".repeat(1024));
    let mut host = Factory {
        payload: Some(payload.clone()),
        calls: 0,
    };
    enqueue_construct(&mut vm, class);
    let instance = finish(&mut vm, &mut host).unwrap();
    assert_eq!(host.calls, 1);
    let root = vm.retain(instance.clone());
    vm.last_result = JsValue::Undefined;
    vm.collect();
    let property = vm
        .own_descriptor(oid(&instance), &pkey("x"))
        .unwrap()
        .unwrap();
    assert_eq!(property.value, payload);
    assert!(property.writable && property.enumerable && property.configurable);
    let retained = vm.stats.owned_heap_bytes;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, retained);
    vm.release(root);
    vm.collect();
    assert!(vm.get_object(oid(&instance)).is_err());
    assert!(vm.deferred_fault.is_none());
}
