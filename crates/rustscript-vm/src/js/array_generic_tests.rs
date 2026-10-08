use super::*;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected object")
    };
    *id
}
fn finish(vm: &mut JsRuntime, host: &mut impl JsHost) -> Result<JsValue, JsError> {
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn call(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let function = vm.builtin(name).unwrap();
    vm.enqueue_call(function, this, args)?;
    finish(vm, host)
}
fn get(vm: &mut JsRuntime, value: &JsValue, name: &str) -> JsValue {
    vm.get(value, &pkey(name), &mut JsEmptyHost).unwrap()
}
fn object(vm: &mut JsRuntime, length: f64) -> JsValue {
    let value = vm.ordinary().unwrap();
    vm.own_set(oid(&value), pkey("length"), JsValue::Number(length))
        .unwrap();
    vm.retain(value.clone());
    value
}
fn put(vm: &mut JsRuntime, object: &JsValue, name: &str, value: JsValue) {
    vm.own_set(oid(object), pkey(name), value).unwrap();
}
fn looping(vm: &mut JsRuntime, name: &str) -> JsValue {
    // Shadow Arguments so the callback/constructor does not accidentally root
    // the original Array.of items independently of its owned private List.
    vm.save_helper(
        name.into(),
        vec!["arguments".into()],
        vec![I::Jump { target: 0 }],
        1,
    )
    .unwrap()
}
fn exception_name(vm: &mut JsRuntime, result: Result<JsValue, JsError>) -> JsValue {
    let Err(JsError::Exception { value, .. }) = result else {
        panic!("expected exception: {result:?}")
    };
    get(vm, &value, "name")
}

#[test]
fn templates_verify_and_installed_methods_have_standard_metadata_and_cache_roots() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for (name, length) in [
        ("of", 0.0),
        ("at", 1.0),
        ("copyWithin", 2.0),
        ("fill", 1.0),
        ("find", 1.0),
        ("findIndex", 1.0),
        ("findLast", 1.0),
        ("findLastIndex", 1.0),
        ("toLocaleString", 0.0),
    ] {
        let full = if name == "of" {
            "Array.of".to_owned()
        } else {
            format!("Array.prototype.{name}")
        };
        let helper = vm.array_generic_helper(&full).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.array_generic_helper(&full).unwrap(), helper);
        assert_eq!(vm.programs.len(), count);
        let parent = if name == "of" {
            oid(&vm.get_global("Array"))
        } else {
            vm.array_prototype
        };
        let property = vm.own_descriptor(parent, &pkey(name)).unwrap().unwrap();
        assert!(property.writable && property.configurable && !property.enumerable);
        assert_eq!(
            get(&mut vm, &property.value, "length"),
            JsValue::Number(length)
        );
        assert_eq!(get(&mut vm, &property.value, "name"), JsValue::string(name));
        assert!(
            !vm.array_from_is_constructor(property.value.clone())
                .unwrap()
        );
        assert!(
            vm.own_descriptor(oid(&property.value), &pkey("prototype"))
                .unwrap()
                .is_none()
        );
    }
    let locale = vm
        .own_descriptor(vm.object_prototype, &pkey("toLocaleString"))
        .unwrap()
        .unwrap();
    assert_eq!(get(&mut vm, &locale.value, "length"), JsValue::Number(0.0));
    assert!(!locale.enumerable && locale.writable && locale.configurable);
    vm.object_locale_helper().unwrap();
    let intrinsic = vm.array_generic_function().unwrap();
    vm.collect();
    assert_eq!(vm.array_generic_function().unwrap(), intrinsic);
    assert!(vm.get_object(oid(&intrinsic)).is_ok());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn at_fill_and_copy_within_use_exact_safe_integer_tail_indices_without_dense_allocation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let receiver = object(&mut vm, MAX_LENGTH as f64);
    put(
        &mut vm,
        &receiver,
        "9007199254740990",
        JsValue::Number(42.0),
    );
    assert_eq!(
        call(
            &mut vm,
            "Array.prototype.at",
            receiver.clone(),
            vec![JsValue::Number(-1.0)],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Number(42.0)
    );
    call(
        &mut vm,
        "Array.prototype.fill",
        receiver.clone(),
        vec![
            JsValue::Number(17.0),
            JsValue::Number(-2.0),
            JsValue::Number(-1.0),
        ],
        &mut JsEmptyHost,
    )
    .unwrap();
    call(
        &mut vm,
        "Array.prototype.copyWithin",
        receiver.clone(),
        vec![
            JsValue::Number(-1.0),
            JsValue::Number(-2.0),
            JsValue::Number(-1.0),
        ],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(
        get(&mut vm, &receiver, "9007199254740990"),
        JsValue::Number(17.0)
    );
    assert_eq!(vm.get_object(oid(&receiver)).unwrap().properties.len(), 3);
    assert_eq!(
        get(&mut vm, &receiver, "length"),
        JsValue::Number(MAX_LENGTH as f64)
    );
}

#[test]
fn copy_within_uses_overlap_direction_inherited_values_and_strict_hole_deletion() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let receiver = object(&mut vm, 4.0);
    put(&mut vm, &receiver, "0", JsValue::Number(1.0));
    put(&mut vm, &receiver, "1", JsValue::Number(2.0));
    put(&mut vm, &receiver, "3", JsValue::Number(4.0));
    call(
        &mut vm,
        "Array.prototype.copyWithin",
        receiver.clone(),
        vec![
            JsValue::Number(1.0),
            JsValue::Number(0.0),
            JsValue::Number(3.0),
        ],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &receiver, "1"), JsValue::Number(1.0));
    assert_eq!(get(&mut vm, &receiver, "2"), JsValue::Number(2.0));
    assert!(
        vm.own_descriptor(oid(&receiver), &pkey("3"))
            .unwrap()
            .is_none()
    );
    let proto = vm.ordinary().unwrap();
    put(&mut vm, &proto, "3", JsValue::Number(8.0));
    vm.get_object_mut(oid(&receiver)).unwrap().prototype = Some(oid(&proto));
    call(
        &mut vm,
        "Array.prototype.copyWithin",
        receiver.clone(),
        vec![JsValue::Number(0.0), JsValue::Number(3.0)],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &receiver, "0"), JsValue::Number(8.0));
    // Source index 2 is now a hole. DeletePropertyOrThrow must reject the
    // nonconfigurable destination, not treat failed deletion as success.
    vm.get_object_mut(oid(&receiver))
        .unwrap()
        .properties
        .retain(|p| p.key != pkey("2"));
    vm.get_object_mut(oid(&receiver))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == pkey("0"))
        .unwrap()
        .configurable = false;
    let result = call(
        &mut vm,
        "Array.prototype.copyWithin",
        receiver.clone(),
        vec![
            JsValue::Number(0.0),
            JsValue::Number(2.0),
            JsValue::Number(3.0),
        ],
        &mut JsEmptyHost,
    );
    assert_eq!(
        exception_name(&mut vm, result),
        JsValue::string("TypeError")
    );
    assert_eq!(get(&mut vm, &receiver, "0"), JsValue::Number(8.0));
}

#[derive(Default)]
struct Observer {
    calls: Vec<(String, JsValue, Vec<JsValue>)>,
    reads: Vec<Vec<u16>>,
    keys: usize,
}
impl JsHost for Observer {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), this.clone(), args.to_vec()));
        match name {
            "predicate" => Ok(JsValue::Boolean(true)),
            "locale" => Ok(JsValue::utf16(vec![0xD800, 0, 0xDC00])),
            "text" => Ok(JsValue::Number(42.0)),
            "index" => Ok(JsValue::Number(0.0)),
            _ => Err(JsException::type_error("unexpected host call")),
        }
    }
    fn get(&mut self, _: u64, name: &[u16]) -> Result<JsValue, JsException> {
        self.reads.push(name.to_vec());
        if name == key("length") {
            Ok(JsValue::Number(2.0))
        } else {
            panic!("native presence must not be approximated by Get")
        }
    }
    fn own_keys(&mut self, _: u64) -> Result<Vec<Key>, JsException> {
        self.keys += 1;
        panic!("native presence must not be approximated by ownKeys")
    }
}
#[test]
fn find_visits_holes_and_find_last_starts_at_the_large_snapshotted_tail() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let receiver = object(&mut vm, MAX_LENGTH as f64);
    let callback = JsValue::HostFunction("predicate".into());
    let context = JsValue::string("context");
    let mut host = Observer::default();
    assert_eq!(
        call(
            &mut vm,
            "Array.prototype.findIndex",
            receiver.clone(),
            vec![callback.clone(), context.clone()],
            &mut host
        )
        .unwrap(),
        JsValue::Number(0.0)
    );
    assert_eq!(
        call(
            &mut vm,
            "Array.prototype.findLastIndex",
            receiver.clone(),
            vec![callback, context.clone()],
            &mut host
        )
        .unwrap(),
        JsValue::Number(MAX_LENGTH as f64 - 1.0)
    );
    assert_eq!(host.calls.len(), 2);
    for (i, (_, this, args)) in host.calls.iter().enumerate() {
        assert_eq!(this, &context);
        assert_eq!(
            args,
            &vec![
                JsValue::Undefined,
                JsValue::Number(if i == 0 { 0.0 } else { MAX_LENGTH as f64 - 1.0 }),
                receiver.clone()
            ]
        );
    }
    let empty = object(&mut vm, 0.0);
    let result = call(&mut vm, "Array.prototype.find", empty, vec![], &mut host);
    assert_eq!(
        exception_name(&mut vm, result),
        JsValue::string("TypeError")
    );
    assert_eq!(host.calls.len(), 2);
}
#[test]
fn native_copy_within_admits_coercions_but_never_guesses_has_property() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let index = vm.ordinary().unwrap();
    put(
        &mut vm,
        &index,
        "valueOf",
        JsValue::HostFunction("index".into()),
    );
    let mut host = Observer::default();
    let result = call(
        &mut vm,
        "Array.prototype.copyWithin",
        JsValue::HostObject(7),
        vec![index, JsValue::Number(0.0), JsValue::Number(1.0)],
        &mut host,
    );
    assert_eq!(
        exception_name(&mut vm, result),
        JsValue::string("UnsupportedError")
    );
    assert_eq!(host.reads, vec![key("length")]);
    assert_eq!(host.calls.len(), 1);
    assert_eq!(host.calls[0].0, "index");
    assert_eq!(host.keys, 0);
    assert_eq!(vm.unsupported_operations(), 1);
}

#[test]
fn locale_preserves_utf16_original_receivers_and_non_intl_zero_argument_calls() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let element = vm.ordinary().unwrap();
    put(
        &mut vm,
        &element,
        "toLocaleString",
        JsValue::HostFunction("locale".into()),
    );
    vm.retain(element.clone());
    let source = vm
        .array(vec![
            Some(JsValue::Null),
            Some(element.clone()),
            None,
            Some(JsValue::Number(7.0)),
        ])
        .unwrap();
    let mut host = Observer::default();
    let result = call(
        &mut vm,
        "Array.prototype.toLocaleString",
        source,
        vec![JsValue::string("ignored locales"), JsValue::Number(17.0)],
        &mut host,
    )
    .unwrap();
    assert_eq!(
        result,
        JsValue::utf16(vec![44, 0xD800, 0, 0xDC00, 44, 44, 55])
    );
    assert_eq!(host.calls, vec![("locale".into(), element, vec![])]);
    let object = vm.ordinary().unwrap();
    put(
        &mut vm,
        &object,
        "toString",
        JsValue::HostFunction("text".into()),
    );
    let result = call(
        &mut vm,
        "Object.prototype.toLocaleString",
        object.clone(),
        vec![JsValue::Number(1.0)],
        &mut host,
    )
    .unwrap();
    assert_eq!(
        result,
        JsValue::Number(42.0),
        "Object locale returns Invoke result without ToString"
    );
    assert_eq!(host.calls.last().unwrap(), &("text".into(), object, vec![]));
    for primitive in [JsValue::Null, JsValue::Undefined] {
        let result = call(
            &mut vm,
            "Object.prototype.toLocaleString",
            primitive,
            vec![],
            &mut host,
        );
        assert_eq!(
            exception_name(&mut vm, result),
            JsValue::string("TypeError")
        );
    }
}

fn suspended_of() -> (JsRuntime, u64, u64, std::sync::Weak<[u16]>) {
    let mut vm = JsRuntime::new(JsLimits::default());
    let constructor = looping(&mut vm, "test:generic-of-infinite-constructor");
    let payload = vm.ordinary().unwrap();
    let payload_id = oid(&payload);
    let text: Arc<[u16]> = vec![0xD800; 4096].into();
    let weak = Arc::downgrade(&text);
    let method = vm.builtin("Array.of").unwrap();
    vm.enqueue_call(method, constructor, vec![payload, JsValue::String(text)])
        .unwrap();
    for _ in 0..32 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if let Some(list) = vm.frames.iter().find_map(|f| f.typed_list) {
            assert_eq!(vm.arguments_length(&JsValue::Object(list)).unwrap(), 2);
            assert!(
                vm.frames
                    .iter()
                    .all(|f| !f.registers.contains(&JsValue::Object(payload_id)))
            );
            vm.collect();
            assert!(vm.get_object(payload_id).is_ok());
            assert!(weak.upgrade().is_some());
            return (vm, list, payload_id, weak);
        }
    }
    panic!("Array.of did not suspend while owning its input List")
}
fn assert_list_released(vm: &mut JsRuntime, list: u64) {
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("list")
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert!(vm.frames.is_empty());
    vm.collect();
    assert!(vm.get_object(list).is_err());
    assert!(vm.deferred_fault.is_none());
}
#[test]
fn array_of_cancel_releases_sole_list_payload_and_actual_backing_before_collection() {
    let (mut vm, list, payload, weak) = suspended_of();
    vm.cancel();
    assert_list_released(&mut vm, list);
    assert!(vm.get_object(payload).is_err());
    assert!(weak.upgrade().is_none());
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}
#[test]
fn array_of_fatal_fuel_releases_sole_list_payload_without_guest_finally() {
    let (mut vm, list, payload, weak) = suspended_of();
    vm.job_fuel = vm.limits.fuel - 1;
    assert!(
        matches!(vm.run(&mut JsEmptyHost),Err(JsError::Resource(message)) if message.contains("fuel"))
    );
    assert_list_released(&mut vm, list);
    assert!(vm.get_object(payload).is_err());
    assert!(weak.upgrade().is_none());
}
fn suspended_locale() -> (JsRuntime, u64) {
    let mut vm = JsRuntime::new(JsLimits::default());
    let pause = looping(&mut vm, "test:generic-locale-infinite-element");
    let element = vm.ordinary().unwrap();
    put(&mut vm, &element, "toLocaleString", pause);
    let source = vm
        .array(vec![
            Some(JsValue::utf16(vec![0xDC00; 4096])),
            Some(element),
        ])
        .unwrap();
    let method = vm.builtin("Array.prototype.toLocaleString").unwrap();
    vm.enqueue_call(method, source, vec![]).unwrap();
    for _ in 0..32 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if let Some(id) = vm.frames.iter().find_map(|f| f.typed_method_scratch) {
            let ObjectKind::TypedMethodScratch(state) = &vm.get_object(id).unwrap().kind else {
                panic!("scratch")
            };
            if state.heap_bytes()
                > std::mem::size_of::<typed_array_methods::TypedMethodScratch>() + 8192
            {
                vm.collect();
                assert!(vm.get_object(id).is_ok());
                return (vm, id);
            }
        }
    }
    panic!("locale did not suspend with accumulated text")
}
fn assert_text_released(vm: &mut JsRuntime, id: u64) {
    let ObjectKind::TypedMethodScratch(state) = &vm.get_object(id).unwrap().kind else {
        panic!("scratch")
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<typed_array_methods::TypedMethodScratch>()
    );
    assert!(vm.frames.is_empty());
    vm.collect();
    assert!(vm.get_object(id).is_err());
    assert!(vm.deferred_fault.is_none());
}
#[test]
fn locale_cancel_releases_actual_accumulated_text_backing() {
    let (mut vm, id) = suspended_locale();
    vm.cancel();
    assert_text_released(&mut vm, id);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}
#[test]
fn locale_fatal_fuel_releases_actual_accumulated_text_backing() {
    let (mut vm, id) = suspended_locale();
    vm.job_fuel = vm.limits.fuel - 1;
    assert!(
        matches!(vm.run(&mut JsEmptyHost),Err(JsError::Resource(message)) if message.contains("fuel"))
    );
    assert_text_released(&mut vm, id);
}

#[test]
fn array_of_defines_own_data_before_strict_final_length_and_ignores_inherited_setter() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = object(&mut vm, 0.0);
    let proto = vm.ordinary().unwrap();
    vm.define_accessor(
        oid(&proto),
        pkey("0"),
        None,
        Some(JsValue::HostFunction("must not run".into())),
    )
    .unwrap();
    vm.get_object_mut(oid(&target)).unwrap().prototype = Some(oid(&proto));
    vm.get_object_mut(oid(&target))
        .unwrap()
        .properties
        .iter_mut()
        .find(|p| p.key == pkey("length"))
        .unwrap()
        .writable = false;
    vm.define_global("genericResult", target.clone());
    let constructor = vm
        .save_helper(
            "test:generic-of-result".into(),
            vec!["arguments".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "genericResult".into(),
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    let mut host = Observer::default();
    let result = call(
        &mut vm,
        "Array.of",
        constructor,
        vec![JsValue::Number(42.0)],
        &mut host,
    );
    assert_eq!(
        exception_name(&mut vm, result),
        JsValue::string("TypeError")
    );
    let index = vm
        .own_descriptor(oid(&target), &pkey("0"))
        .unwrap()
        .unwrap();
    assert_eq!(index.value, JsValue::Number(42.0));
    assert!(index.writable && index.enumerable && index.configurable && !index.accessor);
    assert_eq!(get(&mut vm, &target, "length"), JsValue::Number(0.0));
    assert!(host.calls.is_empty());
    assert!(vm.frames.is_empty());
}

#[test]
fn array_of_default_creation_keeps_intrinsic_array_and_actual_argument_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let item = vm.ordinary().unwrap();
    vm.retain(item.clone());
    vm.define_global("Array", JsValue::Undefined);
    let result = call(
        &mut vm,
        "Array.of",
        JsValue::Number(1.0),
        vec![
            item.clone(),
            JsValue::Undefined,
            JsValue::utf16(vec![0xD800]),
        ],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert!(matches!(
        vm.get_object(oid(&result)).unwrap().kind,
        ObjectKind::Array(3)
    ));
    assert_eq!(
        vm.get_object(oid(&result)).unwrap().prototype,
        Some(vm.array_prototype)
    );
    assert_eq!(get(&mut vm, &result, "0"), item);
    assert_eq!(get(&mut vm, &result, "1"), JsValue::Undefined);
    assert!(
        vm.own_descriptor(oid(&result), &pkey("1"))
            .unwrap()
            .is_some()
    );
    assert_eq!(get(&mut vm, &result, "2"), JsValue::utf16(vec![0xD800]));
    assert_eq!(get(&mut vm, &result, "length"), JsValue::Number(3.0));
}
