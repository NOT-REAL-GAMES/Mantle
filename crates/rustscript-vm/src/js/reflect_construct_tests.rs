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
fn guest(vm: &mut JsRuntime, name: &str, code: Vec<I>, registers: u16) -> JsValue {
    // The formal shadows the implicit Arguments object, isolating List roots.
    vm.save_helper(name.into(), vec!["arguments".into()], code, registers)
        .unwrap()
}
fn returning_guest(vm: &mut JsRuntime) -> JsValue {
    guest(
        vm,
        "test:reflect-return",
        vec![
            I::GetName {
                dst: 0,
                name: "arguments".into(),
            },
            I::Return { value: 0 },
        ],
        1,
    )
}
fn bound_target(vm: &mut JsRuntime, target: JsValue, getter: JsValue) -> JsValue {
    let value = vm
        .object(
            ObjectKind::Bound {
                target,
                this: JsValue::Undefined,
                args: Vec::new(),
            },
            Some(vm.function_prototype),
        )
        .unwrap();
    vm.define_accessor(oid(&value), pkey("prototype"), Some(getter), None)
        .unwrap();
    value
}
fn empty_list(vm: &mut JsRuntime) -> JsValue {
    vm.array(Vec::new()).unwrap()
}
fn reflect(
    vm: &mut JsRuntime,
    target: JsValue,
    list: JsValue,
    new_target: JsValue,
) -> Result<JsValue, JsError> {
    let function = vm.builtin("Reflect.construct").unwrap();
    vm.enqueue_call(function, JsValue::Undefined, vec![target, list, new_target])?;
    finish(vm, &mut JsEmptyHost)
}

#[test]
fn all_constructor_helpers_verify_and_cache_without_duplicating_programs() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for name in [
        "Object",
        "Number",
        "String",
        "Boolean",
        "RegExp",
        "Error",
        "TypeError",
        "RangeError",
        "SyntaxError",
        "ReferenceError",
        "URIError",
        "EvalError",
        "AggregateError",
    ] {
        let helper = vm.native_constructor_helper(name, 0).unwrap();
        let programs = vm.programs.len();
        assert_eq!(vm.native_constructor_helper(name, 7).unwrap(), helper);
        assert_eq!(vm.programs.len(), programs);
    }
    for count in 0..=7 {
        let helper = vm.native_constructor_helper("Date", count).unwrap();
        let programs = vm.programs.len();
        assert_eq!(vm.native_constructor_helper("Date", count).unwrap(), helper);
        assert_eq!(vm.programs.len(), programs);
    }
    vm.reflect_construct_helper().unwrap();
    vm.guest_constructor_helper().unwrap();
    let intrinsic = vm.reflect_construct_intrinsic().unwrap();
    vm.collect();
    assert!(vm.get_object(oid(&intrinsic)).is_ok());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn ordinary_own_data_prototype_uses_direct_constructor_frame() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = guest(
        &mut vm,
        "test:reflect-direct-constructor",
        vec![
            I::GetName {
                dst: 0,
                name: "arguments".into(),
            },
            I::Constant {
                dst: 1,
                value: C::Number(5000.0),
            },
            I::Constant {
                dst: 2,
                value: C::Number(1.0),
            },
            I::Constant {
                dst: 3,
                value: C::Number(0.0),
            },
            I::Binary {
                dst: 1,
                op: B::Subtract,
                left: 1,
                right: 2,
            },
            I::Binary {
                dst: 4,
                op: B::Greater,
                left: 1,
                right: 3,
            },
            I::JumpIfFalse {
                condition: 4,
                target: 8,
            },
            I::Jump { target: 4 },
            I::Return { value: 0 },
        ],
        5,
    );
    let wrapper = vm
        .save_helper(
            "test:reflect-construct-entry".into(),
            vec!["ctor".into(), "value".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "ctor".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "value".into(),
                },
                I::Construct {
                    dst: 2,
                    callee: 0,
                    args: vec![1],
                },
                I::Return { value: 2 },
            ],
            3,
        )
        .unwrap();
    let ObjectKind::Function {
        program, function, ..
    } = vm.get_object(oid(&target)).unwrap().kind
    else {
        panic!("function")
    };
    let payload = vm.ordinary().unwrap();
    vm.enqueue_call(wrapper, JsValue::Undefined, vec![target, payload.clone()])
        .unwrap();
    let mut entered = false;
    for _ in 0..16 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm
            .frames
            .last()
            .is_some_and(|f| f.program == program && f.function == function)
        {
            entered = true;
            break;
        }
    }
    assert!(
        entered,
        "queued Construct must enter the actual constructor body"
    );
    assert_eq!(
        vm.frames.len(),
        2,
        "wrapper plus direct constructor; no prototype helper"
    );
    assert!(vm.frames.iter().all(|f| f.typed_list.is_none()));
    assert!(vm.cached_helper("[[GuestConstructorPrototype]]").is_none());
    assert_eq!(finish(&mut vm, &mut JsEmptyHost).unwrap(), payload);
}

#[test]
fn implicit_derived_forwarding_can_suspend_in_new_target_getter() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let base = returning_guest(&mut vm);
    let derived = guest(
        &mut vm,
        "test:reflect-derived",
        vec![I::ForwardSuper { dst: 0 }, I::Return { value: 0 }],
        1,
    );
    let derived_id = oid(&derived);
    vm.get_object_mut(derived_id).unwrap().prototype = Some(oid(&base));
    let ObjectKind::Function { class_derived, .. } =
        &mut vm.get_object_mut(derived_id).unwrap().kind
    else {
        panic!("function")
    };
    *class_derived = Some(true);
    let getter = vm
        .save_helper(
            "test:reflect-prototype-yield".into(),
            Vec::new(),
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
                    op: B::Subtract,
                    left: 0,
                    right: 1,
                },
                I::Binary {
                    dst: 3,
                    op: B::Greater,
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
                    value: C::Undefined,
                },
                I::Return { value: 0 },
            ],
            4,
        )
        .unwrap();
    let new_target = bound_target(&mut vm, base, getter);
    let payload = vm.ordinary().unwrap();
    let list = vm.array(vec![Some(payload.clone())]).unwrap();
    let result = reflect(&mut vm, derived, list, new_target).unwrap();
    assert_eq!(result, payload);
    assert!(vm.stats.yields > 0);
    assert!(vm.argument_scratch.is_empty());
    assert!(vm.deferred_fault.is_none());
}

struct GrowingList {
    payload: JsValue,
    gets: usize,
}
impl JsHost for GrowingList {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        panic!("array-like construction must not call host functions")
    }
    fn get(&mut self, object: u64, name: &[u16]) -> Result<JsValue, JsException> {
        assert_eq!(object, 1);
        self.gets += 1;
        if name == key("length") {
            return Ok(JsValue::Number(1_000_000.0));
        }
        Ok(self.payload.clone())
    }
    fn roots(&self) -> Vec<JsValue> {
        // Keep the host-supplied object alive until the first indexed Get has
        // placed it in a VM register/List. Subsequent Gets repeat that object.
        if self.gets <= 1 {
            vec![self.payload.clone()]
        } else {
            Vec::new()
        }
    }
}
fn accumulating() -> (JsRuntime, GrowingList, u64) {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.get_global("Object");
    vm.reflect_construct_helper().unwrap();
    vm.collect();
    // Allocate the standalone callable after the explicit collection; unlike
    // the installed global method, this fresh test callable has no realm root.
    let function = vm.builtin("Reflect.construct").unwrap();
    let payload = vm.ordinary().unwrap();
    let mut host = GrowingList { payload, gets: 0 };
    vm.enqueue_call(
        function,
        JsValue::Undefined,
        vec![target, JsValue::HostObject(1)],
    )
    .unwrap();
    for _ in 0..32 {
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
        if let Some(list) = vm.frames.iter().find_map(|f| f.typed_list)
            && vm.arguments_length(&JsValue::Object(list)).unwrap() > 0
        {
            vm.host_roots = host.roots();
            assert!(
                vm.host_roots.is_empty(),
                "payload root has transferred to the VM List"
            );
            return (vm, host, list);
        }
    }
    panic!("list never accumulated")
}
fn assert_released(vm: &mut JsRuntime, list: u64) {
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("private list")
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert!(vm.frames.is_empty());
    vm.collect();
    assert!(vm.get_object(list).is_err());
}
#[test]
fn reflect_argument_list_cancel_releases_actual_storage_without_guest_cleanup() {
    let (mut vm, mut host, list) = accumulating();
    vm.collect();
    assert!(vm.get_object(oid(&host.payload)).is_ok());
    let gets = host.gets;
    vm.cancel();
    assert_released(&mut vm, list);
    assert!(vm.get_object(oid(&host.payload)).is_err());
    assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Idle);
    assert_eq!(host.gets, gets);
}
#[test]
fn reflect_argument_list_fatal_growth_releases_actual_storage() {
    let (mut vm, mut host, list) = accumulating();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1024;
    let mut exhausted = false;
    for _ in 0..64 {
        match vm.run(&mut host) {
            Err(JsError::Resource(message)) => {
                assert!(message.contains("heap"), "{message}");
                exhausted = true;
                break;
            }
            Ok(JsRunResult::Yielded) => {}
            other => panic!("expected heap exhaustion, got {other:?}"),
        }
    }
    assert!(exhausted);
    assert_released(&mut vm, list);
}

struct FiniteArguments {
    values: Vec<JsValue>,
    indexed_gets: usize,
}
impl JsHost for FiniteArguments {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        panic!("no host calls expected")
    }
    fn get(&mut self, object: u64, name: &[u16]) -> Result<JsValue, JsException> {
        assert_eq!(object, 1);
        if name == key("length") {
            return Ok(JsValue::Number(self.values.len() as f64));
        }
        let index: usize = String::from_utf16(name).unwrap().parse().unwrap();
        self.indexed_gets += 1;
        Ok(self.values[index].clone())
    }
    fn roots(&self) -> Vec<JsValue> {
        // Until the first Get returns it, the host owns the object. Afterwards
        // the VM register/List traces it; no host root masks the ownership test.
        if self.indexed_gets == 0 {
            self.values.clone()
        } else {
            Vec::new()
        }
    }
}

#[test]
fn suspended_prototype_getter_roots_adopted_arguments_and_cancel_drops_them() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = returning_guest(&mut vm);
    let getter = vm
        .save_helper(
            "test:reflect-infinite-prototype".into(),
            Vec::new(),
            vec![I::Jump { target: 0 }],
            1,
        )
        .unwrap();
    let ObjectKind::Function {
        program: getter_program,
        function: getter_function,
        ..
    } = vm.get_object(oid(&getter)).unwrap().kind
    else {
        panic!("getter function")
    };
    vm.reflect_construct_helper().unwrap();
    vm.guest_constructor_helper().unwrap();
    vm.reflect_construct_intrinsic().unwrap();
    vm.collect();
    let new_target = bound_target(&mut vm, target.clone(), getter);
    let payload = vm.ordinary().unwrap();
    let mut host = FiniteArguments {
        values: vec![payload.clone(), JsValue::utf16(vec![0xD800; 4096])],
        indexed_gets: 0,
    };
    let entry = vm.builtin("Reflect.construct").unwrap();
    vm.enqueue_call(
        entry,
        JsValue::Undefined,
        vec![target, JsValue::HostObject(1), new_target],
    )
    .unwrap();
    let mut entered = false;
    for _ in 0..32 {
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
        if vm
            .frames
            .last()
            .is_some_and(|f| f.program == getter_program && f.function == getter_function)
        {
            entered = true;
            break;
        }
    }
    assert!(
        entered,
        "the real queued construction must suspend in its prototype getter"
    );
    assert_eq!(host.indexed_gets, 2);
    let owners: Vec<u64> = vm.frames.iter().filter_map(|f| f.typed_list).collect();
    assert_eq!(
        owners.len(),
        1,
        "outer Reflect List consumed; prototype helper owns adopted input"
    );
    let list = owners[0];
    // The outer helper's final Get value is the second (string) argument.
    // Refresh the embedder roots as run_quantum does before its own GC.
    assert!(vm.frames.iter().all(|f| !f.registers.contains(&payload)));
    vm.host_roots = host.roots();
    assert!(vm.host_roots.is_empty());
    vm.collect();
    assert!(vm.get_object(oid(&payload)).is_ok());
    assert_eq!(vm.arguments_length(&JsValue::Object(list)).unwrap(), 2);
    vm.cancel();
    assert_released(&mut vm, list);
    assert!(vm.get_object(oid(&payload)).is_err());
    assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Idle);
    assert_eq!(host.indexed_gets, 2);
}

#[test]
fn invalid_new_target_is_rejected_before_host_argument_length_get() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.get_global("Object");
    let function = vm.builtin("Reflect.construct").unwrap();
    let mut host = GrowingList {
        payload: JsValue::Undefined,
        gets: 0,
    };
    vm.enqueue_call(
        function,
        JsValue::Undefined,
        vec![target, JsValue::HostObject(1), JsValue::Undefined],
    )
    .unwrap();
    assert!(matches!(
        finish(&mut vm, &mut host),
        Err(JsError::Exception { .. })
    ));
    assert_eq!(host.gets, 0);
}

#[test]
fn symbol_constructibility_does_not_require_successful_symbol_construction() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.get_global("Object");
    let symbol = vm.get_global("Symbol");
    assert!(vm.array_from_is_constructor(symbol.clone()).unwrap());
    let list = empty_list(&mut vm);
    let value = reflect(&mut vm, target, list, symbol.clone()).unwrap();
    let prototype = vm
        .get(&symbol, &pkey("prototype"), &mut JsEmptyHost)
        .unwrap();
    assert_eq!(
        vm.get_object(oid(&value)).unwrap().prototype,
        Some(oid(&prototype))
    );
}

struct ErrorOptionsHost {
    message_calls: usize,
    option_reads: usize,
    throw_message: bool,
}
impl JsHost for ErrorOptionsHost {
    fn call(&mut self, name: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        assert_eq!(name, "message conversion");
        self.message_calls += 1;
        if self.throw_message {
            Err(JsException::new("RangeError", "message marker"))
        } else {
            Ok(JsValue::utf16(vec![0xD800]))
        }
    }
    fn get(&mut self, _: u64, _: &[u16]) -> Result<JsValue, JsException> {
        self.option_reads += 1;
        Ok(JsValue::Undefined)
    }
    fn own_keys(&mut self, _: u64) -> Result<Vec<JsPropertyKey>, JsException> {
        self.option_reads += 1;
        Ok(vec![pkey("cause")])
    }
}
#[test]
fn native_error_options_require_presence_capability_after_message_conversion() {
    for options in [
        JsValue::HostObject(9),
        JsValue::HostFunction("native options".into()),
    ] {
        for throw_message in [false, true] {
            let mut vm = JsRuntime::new(JsLimits::default());
            let message = vm.ordinary().unwrap();
            vm.own_set(
                oid(&message),
                pkey("toString"),
                JsValue::HostFunction("message conversion".into()),
            )
            .unwrap();
            let error = vm.get_global("Error");
            vm.enqueue_call(error, JsValue::Undefined, vec![message, options.clone()])
                .unwrap();
            let mut host = ErrorOptionsHost {
                message_calls: 0,
                option_reads: 0,
                throw_message,
            };
            let result = finish(&mut vm, &mut host);
            let Err(JsError::Exception { value, .. }) = result else {
                panic!("expected uncaught ordinary Error object, got {result:?}");
            };
            let (name, message, unsupported) = if throw_message {
                ("RangeError", "message marker", 0)
            } else {
                (
                    "UnsupportedError",
                    "native Error options require exact HasProperty support",
                    1,
                )
            };
            assert_eq!(
                vm.get(&value, &pkey("name"), &mut JsEmptyHost).unwrap(),
                JsValue::string(name)
            );
            assert_eq!(
                vm.get(&value, &pkey("message"), &mut JsEmptyHost).unwrap(),
                JsValue::string(message)
            );
            assert_eq!(vm.unsupported_operations(), unsupported);
            assert_eq!(host.message_calls, 1);
            assert_eq!(host.option_reads, 0);
        }
    }
}
