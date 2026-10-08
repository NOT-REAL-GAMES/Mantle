use super::*;

fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("test object");
    };
    *id
}
fn run(
    vm: &mut JsRuntime,
    callee: JsValue,
    receiver: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, receiver, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn bind(vm: &mut JsRuntime, target: JsValue, args: Vec<JsValue>) -> Result<JsValue, JsError> {
    let method = vm.builtin("Function.prototype.bind").unwrap();
    run(vm, method, target, args)
}
fn pending(vm: &mut JsRuntime) -> JsValue {
    let target = vm.builtin("Math.max").unwrap();
    let bound = vm
        .object(
            ObjectKind::Bound {
                target,
                this: JsValue::Undefined,
                args: vec![],
            },
            Some(vm.function_prototype),
        )
        .unwrap();
    vm.reserve_bound_metadata(id(&bound)).unwrap();
    bound
}
fn getter(vm: &mut JsRuntime, spin: bool, thrown: bool) -> JsValue {
    let mut code = vec![];
    if spin {
        code.extend([
            I::Constant {
                dst: 0,
                value: C::Number(0.0),
            },
            I::Constant {
                dst: 1,
                value: C::Number(1.0),
            },
            I::Constant {
                dst: 2,
                value: C::Number(2000.0),
            },
            I::Binary {
                dst: 0,
                op: JsBinaryOp::Add,
                left: 0,
                right: 1,
            },
            I::Binary {
                dst: 3,
                op: JsBinaryOp::Less,
                left: 0,
                right: 2,
            },
            I::JumpIfFalse {
                condition: 3,
                target: 7,
            },
            I::Jump { target: 3 },
        ]);
    }
    code.push(I::Constant {
        dst: 0,
        value: C::Number(7.0),
    });
    code.push(if thrown {
        I::Throw { value: 0 }
    } else {
        I::Return { value: 0 }
    });
    vm.save_helper(format!("test:boundGetter:{spin}:{thrown}"), vec![], code, 4)
        .unwrap()
}

#[test]
fn helper_verifies_and_private_intrinsics_are_cached_and_rooted() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let first = vm.function_bind_helper().unwrap();
    let programs = vm.programs.len();
    assert_eq!(vm.function_bind_helper().unwrap(), first);
    assert_eq!(vm.programs.len(), programs);
    let length = vm.function_bind_intrinsic(0).unwrap();
    let name = vm.function_bind_intrinsic(1).unwrap();
    vm.collect();
    assert_eq!(vm.function_bind_intrinsic(0).unwrap(), length);
    assert_eq!(vm.function_bind_intrinsic(1).unwrap(), name);
    assert!(vm.get_object(id(&length)).is_ok());
    assert!(vm.get_object(id(&name)).is_ok());
    let target = vm.builtin("Math.max").unwrap();
    let result = bind(&mut vm, target, vec![JsValue::Null, JsValue::Number(1.0)]).unwrap();
    assert_eq!(
        vm.get(&result, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(1.0)
    );
}

#[test]
fn bound_metadata_is_own_readonly_non_enumerable_configurable_and_has_no_prototype() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.builtin("Math.max").unwrap();
    let bound = bind(&mut vm, target, vec![JsValue::Null]).unwrap();
    for (key, value) in [
        ("name", JsValue::string("bound max")),
        ("length", JsValue::Number(2.0)),
    ] {
        let descriptor = vm.own_descriptor(id(&bound), &pkey(key)).unwrap().unwrap();
        assert_eq!(descriptor.value, value);
        assert!(
            !descriptor.accessor
                && !descriptor.writable
                && !descriptor.enumerable
                && descriptor.configurable
        );
    }
    for key in ["prototype", "caller", "arguments"] {
        assert!(vm.own_descriptor(id(&bound), &pkey(key)).unwrap().is_none());
    }
    assert_eq!(
        vm.get_object(id(&bound)).unwrap().prototype,
        Some(vm.function_prototype)
    );
}

#[test]
fn null_target_prototype_is_preserved_without_affecting_call_forwarding() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.builtin("Math.max").unwrap();
    vm.get_object_mut(id(&target)).unwrap().prototype = None;
    let bound = bind(&mut vm, target, vec![JsValue::Null, JsValue::Number(17.0)]).unwrap();
    assert_eq!(vm.get_object(id(&bound)).unwrap().prototype, None);
    assert_eq!(
        run(
            &mut vm,
            bound,
            JsValue::Undefined,
            vec![JsValue::Number(42.0)]
        )
        .unwrap(),
        JsValue::Number(42.0)
    );
}

#[test]
fn helper_and_bound_slots_are_sufficient_gc_roots_during_metadata_getter() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let length = getter(&mut vm, true, false);
    let target = vm.builtin("Math.max").unwrap();
    vm.define_accessor(id(&target), pkey("length"), Some(length), None)
        .unwrap();
    let receiver = vm.ordinary().unwrap();
    let argument = vm.ordinary().unwrap();
    let receiver_id = id(&receiver);
    let argument_id = id(&argument);
    let target_id = id(&target);
    let method = vm.builtin("Function.prototype.bind").unwrap();
    // No authored caller frame/global/retain handle stores these objects.
    vm.enqueue_call(method, target, vec![receiver, argument])
        .unwrap();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert!(vm.frames.len() >= 2);
    assert!(vm.argument_scratch.is_empty());
    vm.collect();
    for id in [receiver_id, argument_id, target_id] {
        assert!(vm.get_object(id).is_ok());
    }
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    let bound = vm.last_result().clone();
    let object = vm.get_object(id(&bound)).unwrap();
    let ObjectKind::Bound { target, this, args } = &object.kind else {
        panic!("bound result");
    };
    assert_eq!(id(target), target_id);
    assert_eq!(id(this), receiver_id);
    assert_eq!(id(&args[0]), argument_id);
    assert_eq!(
        vm.get(&bound, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(6.0)
    );
}

#[test]
fn cancellation_releases_unfinished_bound_arguments_and_spare_descriptor_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let length = getter(&mut vm, true, false);
    let target = vm.builtin("Math.max").unwrap();
    vm.define_accessor(id(&target), pkey("length"), Some(length), None)
        .unwrap();
    let argument = vm.ordinary().unwrap();
    let target_id = id(&target);
    let argument_id = id(&argument);
    let method = vm.builtin("Function.prototype.bind").unwrap();
    vm.enqueue_call(method, target, vec![JsValue::Undefined, argument])
        .unwrap();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    vm.collect();
    assert!(vm.get_object(argument_id).is_ok());
    let before = vm.stats.owned_heap_bytes;
    vm.cancel();
    vm.collect();
    assert!(vm.get_object(argument_id).is_err());
    assert!(vm.get_object(target_id).is_err());
    assert!(vm.stats.owned_heap_bytes < before);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}

#[test]
fn unfinished_bound_spare_property_capacity_survives_recount() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.builtin("Math.max").unwrap();
    let hold = vm.retain(target.clone());
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    let bound = vm
        .object(
            ObjectKind::Bound {
                target,
                this: JsValue::Undefined,
                args: vec![],
            },
            None,
        )
        .unwrap();
    vm.reserve_bound_metadata(id(&bound)).unwrap();
    let reserved =
        vm.get_object(id(&bound)).unwrap().properties.capacity() * std::mem::size_of::<Property>();
    let root = vm.retain(bound);
    vm.collect();
    assert!(vm.stats.owned_heap_bytes >= before + reserved);
    vm.release(root);
    vm.release(hold);
}

#[test]
fn name_output_overlap_admission_prevents_partial_metadata_definition() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let bound = pending(&mut vm);
    vm.call_function_bind_metadata(INTRINSICS[0], vec![bound.clone(), JsValue::Number(2.0)])
        .unwrap();
    let root = vm.retain(bound.clone());
    vm.collect();
    let name = JsValue::utf16(vec![120; 4096]);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 4096 * 2;
    let failure = vm.call_function_bind_metadata(INTRINSICS[1], vec![bound.clone(), name]);
    assert!(
        matches!(failure, Err(Fault::Fatal(JsError::Resource(ref message))) if message.contains("heap"))
    );
    let properties = &vm.get_object(id(&bound)).unwrap().properties;
    assert_eq!(properties.len(), 1);
    assert_eq!(properties[0].key, pkey("length"));
    vm.collect();
    assert!(vm.stats.owned_heap_bytes <= vm.limits.heap_bytes);
    vm.release(root);
}

#[test]
fn length_and_name_do_not_coerce_objects_or_lose_utf16_units() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.builtin("Math.max").unwrap();
    let nonscalar = JsValue::utf16(vec![0xd800, 0, 0xdc00]);
    vm.own_set(id(&target), pkey("name"), nonscalar).unwrap();
    let length_object = vm.ordinary().unwrap();
    vm.own_set(id(&target), pkey("length"), length_object)
        .unwrap();
    let bound = bind(&mut vm, target, vec![JsValue::Undefined]).unwrap();
    assert_eq!(
        vm.get(&bound, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(0.0)
    );
    assert_eq!(
        vm.get(&bound, &pkey("name"), &mut JsEmptyHost).unwrap(),
        JsValue::utf16([PREFIX.as_slice(), &[0xd800, 0, 0xdc00]].concat())
    );
}

#[test]
fn metadata_intrinsics_reject_invalid_brand_order_and_reuse_without_mutation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let ordinary = vm.ordinary().unwrap();
    assert!(matches!(
        vm.call_function_bind_metadata(INTRINSICS[0], vec![ordinary]),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    let bound = pending(&mut vm);
    assert!(matches!(
        vm.call_function_bind_metadata(
            INTRINSICS[1],
            vec![bound.clone(), JsValue::string("early")]
        ),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    assert!(vm.get_object(id(&bound)).unwrap().properties.is_empty());
    vm.call_function_bind_metadata(INTRINSICS[0], vec![bound.clone(), JsValue::Number(2.0)])
        .unwrap();
    vm.call_function_bind_metadata(INTRINSICS[1], vec![bound.clone(), JsValue::string("ok")])
        .unwrap();
    assert!(matches!(
        vm.call_function_bind_metadata(INTRINSICS[0], vec![bound.clone(), JsValue::Number(99.0)]),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    assert_eq!(
        vm.get(&bound, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(2.0)
    );
}
