use super::*;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected object");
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
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let function = vm.builtin(name).unwrap();
    vm.enqueue_call(function, JsValue::Undefined, args)?;
    finish(vm, host)
}
fn get(vm: &mut JsRuntime, value: &JsValue, name: &str) -> JsValue {
    vm.get(value, &pkey(name), &mut JsEmptyHost).unwrap()
}
fn error_name(vm: &mut JsRuntime, result: Result<JsValue, JsError>) -> JsValue {
    let Err(JsError::Exception { value, .. }) = result else {
        panic!("expected exception: {result:?}");
    };
    get(vm, &value, "name")
}
fn construct(vm: &mut JsRuntime, name: &str, values: Vec<JsValue>) -> JsValue {
    let helper = if let Some(value) = vm.cached_helper("test:reflectOperationConstruct") {
        value
    } else {
        vm.save_helper(
            "test:reflectOperationConstruct".into(),
            vec!["ctor".into(), "a".into(), "b".into(), "c".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "ctor".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "a".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "b".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "c".into(),
                },
                I::Construct {
                    dst: 4,
                    callee: 0,
                    args: vec![1, 2, 3],
                },
                I::Return { value: 4 },
            ],
            5,
        )
        .unwrap()
    };
    let mut args = vec![vm.get_global(name)];
    args.extend(values);
    vm.enqueue_call(helper, JsValue::Undefined, args).unwrap();
    finish(vm, &mut JsEmptyHost).unwrap()
}

#[test]
fn installed_reflect_metadata_and_private_cache_survive_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let reflect = vm.get_global("Reflect");
    for (name, length) in [
        ("apply", 3.0),
        ("defineProperty", 3.0),
        ("deleteProperty", 2.0),
        ("getOwnPropertyDescriptor", 2.0),
        ("getPrototypeOf", 1.0),
        ("has", 2.0),
        ("isExtensible", 1.0),
        ("preventExtensions", 1.0),
        ("setPrototypeOf", 2.0),
    ] {
        let property = vm
            .own_descriptor(oid(&reflect), &pkey(name))
            .unwrap()
            .unwrap();
        assert!(property.writable && property.configurable && !property.enumerable);
        assert_eq!(get(&mut vm, &property.value, "name"), JsValue::string(name));
        assert_eq!(
            get(&mut vm, &property.value, "length"),
            JsValue::Number(length)
        );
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
    let intrinsic = vm.reflect_operations_function().unwrap();
    let helper = vm.reflect_operation_key_helper().unwrap();
    let apply = vm.reflect_arguments_helper(false).unwrap();
    let count = vm.programs.len();
    vm.collect();
    assert_eq!(vm.reflect_operations_function().unwrap(), intrinsic);
    assert_eq!(vm.reflect_operation_key_helper().unwrap(), helper);
    assert_eq!(vm.reflect_arguments_helper(false).unwrap(), apply);
    assert_eq!(vm.programs.len(), count);
    assert!(vm.get_object(oid(&intrinsic)).is_ok());
    assert!(vm.deferred_fault.is_none());
}

#[derive(Default)]
struct Observer {
    keys: usize,
    reads: usize,
    deletes: usize,
    calls: usize,
    this: Option<JsValue>,
}
impl JsHost for Observer {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls += 1;
        self.this = Some(this.clone());
        if name == "key" {
            assert_eq!(args, &[JsValue::string("string")]);
            Ok(JsValue::string("x"))
        } else if name == "target" {
            assert_eq!(args, &[JsValue::Number(42.0)]);
            Ok(this.clone())
        } else {
            panic!("accessor must not run")
        }
    }
    fn get(&mut self, _: u64, _: &[u16]) -> Result<JsValue, JsException> {
        self.reads += 1;
        Err(JsException::new("RangeError", "unexpected host Get"))
    }
    fn own_keys(&mut self, _: u64) -> Result<Vec<Key>, JsException> {
        self.keys += 1;
        Ok(vec![pkey("x")])
    }
    fn delete_key(&mut self, object: u64, key: &Key) -> Result<bool, JsException> {
        assert_eq!(object, 7);
        assert_eq!(key, &pkey("x"));
        self.deletes += 1;
        Ok(false)
    }
}
fn key_object(vm: &mut JsRuntime) -> JsValue {
    let value = vm.ordinary().unwrap();
    vm.own_set(
        oid(&value),
        Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
        JsValue::HostFunction("key".into()),
    )
    .unwrap();
    vm.define_global("fixtureKey", value.clone());
    value
}

#[test]
fn primitive_targets_fail_before_property_key_coercion_and_ownkeys_never_boxes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key = key_object(&mut vm);
    let mut host = Observer::default();
    for method in [
        "Reflect.deleteProperty",
        "Reflect.has",
        "Reflect.getOwnPropertyDescriptor",
        "Reflect.getPrototypeOf",
        "Reflect.isExtensible",
        "Reflect.preventExtensions",
        "Reflect.setPrototypeOf",
        "Reflect.ownKeys",
    ] {
        for target in [
            JsValue::Undefined,
            JsValue::Null,
            JsValue::string("abc"),
            JsValue::Number(1.0),
            JsValue::Boolean(true),
            JsValue::Symbol(JsWellKnownSymbol::Iterator.symbol()),
        ] {
            let result = call(&mut vm, method, vec![target, key.clone()], &mut host);
            assert_eq!(
                error_name(&mut vm, result),
                JsValue::string("TypeError"),
                "{method}"
            );
        }
    }
    assert_eq!(host.calls, 0);
}

#[test]
fn converted_key_is_once_and_has_or_descriptor_does_not_invoke_described_getter() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key = key_object(&mut vm);
    let target = vm.ordinary().unwrap();
    vm.define_global("fixtureTarget", target.clone());
    vm.define_accessor(
        oid(&target),
        pkey("x"),
        Some(JsValue::HostFunction("must not run".into())),
        None,
    )
    .unwrap();
    vm.get_object_mut(oid(&target))
        .unwrap()
        .properties
        .last_mut()
        .unwrap()
        .configurable = false;
    let mut host = Observer::default();
    assert_eq!(
        call(
            &mut vm,
            "Reflect.has",
            vec![target.clone(), key.clone()],
            &mut host
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    let descriptor = call(
        &mut vm,
        "Reflect.getOwnPropertyDescriptor",
        vec![target.clone(), key.clone()],
        &mut host,
    )
    .unwrap();
    assert_eq!(
        get(&mut vm, &descriptor, "get"),
        JsValue::HostFunction("must not run".into())
    );
    assert_eq!(
        get(&mut vm, &descriptor, "configurable"),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.deleteProperty",
            vec![target, key.clone()],
            &mut host
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(host.calls, 3);
    assert_eq!(host.this, Some(key));
}

#[test]
fn prototype_rejection_returns_false_but_identical_prototype_succeeds() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let base = JsValue::Object(vm.object_prototype);
    let a = vm.ordinary().unwrap();
    let b = vm.ordinary().unwrap();
    vm.define_global("fixtureA", a.clone());
    vm.define_global("fixtureB", b.clone());
    for (target, proto, expected) in [
        (base.clone(), JsValue::Null, true),
        (base.clone(), a.clone(), false),
        (a.clone(), b.clone(), true),
        (b.clone(), a.clone(), false),
        (a.clone(), a.clone(), false),
    ] {
        assert_eq!(
            call(
                &mut vm,
                "Reflect.setPrototypeOf",
                vec![target, proto],
                &mut JsEmptyHost
            )
            .unwrap(),
            JsValue::Boolean(expected)
        );
    }
    assert_eq!(
        call(
            &mut vm,
            "Reflect.preventExtensions",
            vec![a.clone()],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.isExtensible",
            vec![a.clone()],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.setPrototypeOf",
            vec![a.clone(), b.clone()],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.setPrototypeOf",
            vec![a.clone(), base],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(&mut vm, "Reflect.getPrototypeOf", vec![a], &mut JsEmptyHost).unwrap(),
        b
    );
}

#[test]
fn typed_virtual_indices_and_resizable_integrity_use_actual_internal_outcomes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let options = vm.ordinary().unwrap();
    vm.own_set(oid(&options), pkey("maxByteLength"), JsValue::Number(8.0))
        .unwrap();
    let buffer = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(2.0), options]);
    let target = construct(&mut vm, "Uint8Array", vec![buffer]);
    vm.define_global("fixtureTA", target.clone());
    let prototype = vm.get_object(oid(&target)).unwrap().prototype.unwrap();
    vm.own_set(prototype, pkey("2"), JsValue::Boolean(true))
        .unwrap();
    assert_eq!(
        call(
            &mut vm,
            "Reflect.has",
            vec![target.clone(), JsValue::string("2")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.has",
            vec![target.clone(), JsValue::string("0")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.deleteProperty",
            vec![target.clone(), JsValue::string("0")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    let descriptor = call(
        &mut vm,
        "Reflect.getOwnPropertyDescriptor",
        vec![target.clone(), JsValue::string("0")],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(
        get(&mut vm, &descriptor, "configurable"),
        JsValue::Boolean(true)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.preventExtensions",
            vec![target.clone()],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.isExtensible",
            vec![target],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    let fixed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1.0)]);
    assert_eq!(
        call(
            &mut vm,
            "Reflect.preventExtensions",
            vec![fixed],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
}

#[test]
fn string_virtual_lone_surrogate_descriptor_and_delete_are_preserved() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.box_value(JsValue::utf16(vec![0xD800])).unwrap();
    vm.define_global("fixtureString", target.clone());
    let descriptor = call(
        &mut vm,
        "Reflect.getOwnPropertyDescriptor",
        vec![target.clone(), JsValue::string("0")],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(
        get(&mut vm, &descriptor, "value"),
        JsValue::utf16(vec![0xD800])
    );
    assert_eq!(
        get(&mut vm, &descriptor, "writable"),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.deleteProperty",
            vec![target.clone(), JsValue::string("0")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        call(
            &mut vm,
            "Reflect.has",
            vec![target, JsValue::string("0")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
}

#[test]
fn native_capability_errors_follow_key_conversion_without_approximating_presence() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key = key_object(&mut vm);
    let mut host = Observer::default();
    for method in ["Reflect.has", "Reflect.getOwnPropertyDescriptor"] {
        let calls = host.calls;
        let result = call(
            &mut vm,
            method,
            vec![JsValue::HostObject(7), key.clone()],
            &mut host,
        );
        assert_eq!(
            error_name(&mut vm, result),
            JsValue::string("UnsupportedError")
        );
        assert_eq!(host.calls, calls + 1);
    }
    for method in [
        "Reflect.getPrototypeOf",
        "Reflect.isExtensible",
        "Reflect.preventExtensions",
        "Reflect.setPrototypeOf",
    ] {
        let result = call(
            &mut vm,
            method,
            vec![JsValue::HostObject(7), JsValue::Null],
            &mut host,
        );
        assert_eq!(
            error_name(&mut vm, result),
            JsValue::string("UnsupportedError")
        );
    }
    let result = call(
        &mut vm,
        "Reflect.ownKeys",
        vec![JsValue::HostFunction("native".into())],
        &mut host,
    );
    assert_eq!(
        error_name(&mut vm, result),
        JsValue::string("UnsupportedError")
    );
    assert_eq!(host.reads, 0);
    assert_eq!(host.keys, 0);
    assert_eq!(vm.unsupported_operations(), 7);
    assert_eq!(
        call(
            &mut vm,
            "Reflect.deleteProperty",
            vec![JsValue::HostObject(7), key],
            &mut host
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(host.deletes, 1);
}

#[test]
fn apply_checks_callable_before_list_and_forwards_exact_this_without_iterator() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut host = Observer::default();
    let result = call(
        &mut vm,
        "Reflect.apply",
        vec![JsValue::Number(0.0), JsValue::Null, JsValue::HostObject(7)],
        &mut host,
    );
    assert_eq!(error_name(&mut vm, result), JsValue::string("TypeError"));
    assert_eq!(host.reads, 0);
    let target = JsValue::HostFunction("target".into());
    let result = call(
        &mut vm,
        "Reflect.apply",
        vec![target.clone(), JsValue::Null, JsValue::Null],
        &mut host,
    );
    assert_eq!(error_name(&mut vm, result), JsValue::string("TypeError"));
    assert_eq!(host.calls, 0);
    let list = vm.array(vec![Some(JsValue::Number(42.0))]).unwrap();
    vm.define_accessor(
        oid(&list),
        Key::Symbol(JsWellKnownSymbol::Iterator.symbol()),
        Some(JsValue::HostFunction("must not run".into())),
        None,
    )
    .unwrap();
    assert_eq!(
        call(
            &mut vm,
            "Reflect.apply",
            vec![target, JsValue::Null, list],
            &mut host
        )
        .unwrap(),
        JsValue::Null
    );
    assert_eq!(host.calls, 1);
    assert!(vm.frames.is_empty() && vm.argument_scratch.is_empty());
}

struct GrowingArguments {
    first: Option<Arc<[u16]>>,
    gets: usize,
    calls: usize,
}
impl JsHost for GrowingArguments {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        self.calls += 1;
        panic!("unfinished argument enumeration must not invoke target")
    }
    fn get(&mut self, _: u64, name: &[u16]) -> Result<JsValue, JsException> {
        if name == key("length") {
            return Ok(JsValue::Number(1_000_000.0));
        }
        self.gets += 1;
        Ok(self
            .first
            .take()
            .map_or(JsValue::Number(1.0), JsValue::String))
    }
}

#[test]
fn apply_list_survives_gc_and_releases_real_storage_on_cancel_or_fatal_fuel() {
    for fatal in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        vm.reflect_arguments_helper(false).unwrap();
        vm.reflect_construct_intrinsic().unwrap();
        vm.collect();
        let text: Arc<[u16]> = Arc::from(vec![0xD800; 4096]);
        let weak = Arc::downgrade(&text);
        let mut host = GrowingArguments {
            first: Some(text),
            gets: 0,
            calls: 0,
        };
        let apply = vm.builtin("Reflect.apply").unwrap();
        vm.enqueue_call(
            apply,
            JsValue::Undefined,
            vec![
                JsValue::HostFunction("target".into()),
                JsValue::Undefined,
                JsValue::HostObject(1),
            ],
        )
        .unwrap();
        let mut owner = None;
        for _ in 0..32 {
            assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
            if let Some(id) = vm.frames.iter().find_map(|frame| frame.typed_list)
                && vm.arguments_length(&JsValue::Object(id)).unwrap() > 2
            {
                owner = Some(id);
                break;
            }
        }
        let id = owner.expect("queued apply must accumulate an owned List");
        assert!(host.first.is_none());
        assert!(vm.frames.iter().all(|frame| {
            frame
                .registers
                .iter()
                .all(|value| !matches!(value, JsValue::String(text) if text.len() == 4096))
        }));
        vm.collect();
        assert!(
            weak.upgrade().is_some(),
            "List is the sole remaining text owner"
        );
        if fatal {
            vm.limits.fuel = vm.job_fuel + 16;
            let result = vm.run(&mut host);
            assert!(
                matches!(&result, Err(JsError::Resource(message)) if message.contains("fuel")),
                "{result:?}"
            );
        } else {
            vm.cancel();
        }
        let ObjectKind::ArgumentList(state) = &vm.get_object(id).unwrap().kind else {
            panic!("List");
        };
        assert_eq!(
            state.heap_bytes(),
            std::mem::size_of::<arguments_list::ArgumentList>()
        );
        assert!(
            weak.upgrade().is_none(),
            "release payload without requiring GC"
        );
        assert!(vm.frames.is_empty() && vm.argument_scratch.is_empty());
        vm.collect();
        assert!(vm.get_object(id).is_err());
        let gets = host.gets;
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Idle);
        assert_eq!(host.gets, gets);
        assert_eq!(host.calls, 0);
    }
}

#[test]
fn long_common_prefix_property_search_is_proportionally_fuel_bounded() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    for index in 0..64u16 {
        let mut name = vec![b'a' as u16; 1024];
        name[1023] = index;
        vm.own_set(oid(&target), Key::String(name), JsValue::Number(1.0))
            .unwrap();
    }
    let mut missing = vec![b'a' as u16; 1024];
    missing[1023] = 100;
    vm.limits.fuel = 32_000;
    let result = call(
        &mut vm,
        "Reflect.has",
        vec![target, JsValue::utf16(missing)],
        &mut JsEmptyHost,
    );
    assert!(
        matches!(&result, Err(JsError::Resource(message)) if message.contains("fuel")),
        "{result:?}"
    );
    assert!(vm.frames.is_empty());
}

#[test]
fn object_descriptor_boxes_before_yielding_key_and_preserves_utf16() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let conversion = vm
        .save_helper(
            "test:reflect-key-yield".into(),
            vec!["hint".into()],
            vec![
                I::Constant {
                    dst: 0,
                    value: C::Number(1500.0),
                },
                I::Constant {
                    dst: 1,
                    value: C::Number(1.0),
                },
                I::Constant {
                    dst: 2,
                    value: C::Number(0.0),
                },
                I::Binary {
                    dst: 0,
                    op: JsBinaryOp::Subtract,
                    left: 0,
                    right: 1,
                },
                I::Binary {
                    dst: 3,
                    op: JsBinaryOp::Greater,
                    left: 0,
                    right: 2,
                },
                I::JumpIfFalse {
                    condition: 3,
                    target: 7,
                },
                I::Jump { target: 3 },
                I::Constant {
                    dst: 0,
                    value: C::String(key("0").into()),
                },
                I::Return { value: 0 },
            ],
            4,
        )
        .unwrap();
    let property_key = vm.ordinary().unwrap();
    vm.own_set(
        oid(&property_key),
        Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
        conversion,
    )
    .unwrap();
    let result = call(
        &mut vm,
        "Object.getOwnPropertyDescriptor",
        vec![JsValue::utf16(vec![0xD800]), property_key],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert!(vm.stats.yields > 0);
    assert_eq!(get(&mut vm, &result, "value"), JsValue::utf16(vec![0xD800]));
    assert_eq!(
        get(&mut vm, &result, "configurable"),
        JsValue::Boolean(false)
    );
    let key = key_object(&mut vm);
    let mut host = Observer::default();
    let result = call(
        &mut vm,
        "Object.getOwnPropertyDescriptor",
        vec![JsValue::Null, key],
        &mut host,
    );
    assert_eq!(error_name(&mut vm, result), JsValue::string("TypeError"));
    assert_eq!(host.calls, 0);
}

#[test]
fn descriptor_reads_live_mapped_argument_and_delete_removes_the_mapping() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let program = vm
        .add_program(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:reflect-mapped.js".into(),
            entry: 0,
            functions: vec![JsFunction {
                name: "mapped".into(),
                params: vec!["x".into()],
                parameter_plan: None,
                locals: Vec::new(),
                lexicals: Vec::new(),
                arrow: false,
                generator: false,
                async_function: false,
                strict: false,
                register_count: 2,
                locations: Vec::new(),
                code: vec![
                    I::GetName {
                        dst: 0,
                        name: "arguments".into(),
                    },
                    I::Constant {
                        dst: 1,
                        value: C::Number(99.0),
                    },
                    I::SetName {
                        name: "x".into(),
                        src: 1,
                    },
                    I::Return { value: 0 },
                ],
            }],
        })
        .unwrap();
    let function = vm.closure(program, 0, vm.global_env).unwrap();
    vm.enqueue_call(function, JsValue::Undefined, vec![JsValue::Number(1.0)])
        .unwrap();
    let arguments = finish(&mut vm, &mut JsEmptyHost).unwrap();
    vm.define_global("fixtureArguments", arguments.clone());
    for method in [
        "Reflect.getOwnPropertyDescriptor",
        "Object.getOwnPropertyDescriptor",
    ] {
        let descriptor = call(
            &mut vm,
            method,
            vec![arguments.clone(), JsValue::string("0")],
            &mut JsEmptyHost,
        )
        .unwrap();
        assert_eq!(get(&mut vm, &descriptor, "value"), JsValue::Number(99.0));
    }
    assert_eq!(
        call(
            &mut vm,
            "Reflect.deleteProperty",
            vec![arguments.clone(), JsValue::string("0")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    let ObjectKind::Arguments {
        environment,
        mapped,
    } = &vm.get_object(oid(&arguments)).unwrap().kind
    else {
        panic!("Arguments");
    };
    assert!(mapped.is_empty());
    assert_eq!(vm.name(*environment, "x"), Some(JsValue::Number(99.0)));
    assert_eq!(
        call(
            &mut vm,
            "Reflect.has",
            vec![arguments, JsValue::string("0")],
            &mut JsEmptyHost
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
}
