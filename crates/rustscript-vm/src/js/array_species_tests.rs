use super::*;

fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("test object")
    };
    *id
}
fn run(
    vm: &mut JsRuntime,
    callee: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, this, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn method(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    let function = vm.builtin(name).unwrap();
    run(vm, function, this, args)
}
fn named_result(vm: &mut JsRuntime, name: &str, value: JsValue, spin: bool) -> JsValue {
    vm.define_global(name, value);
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
                op: B::Add,
                left: 0,
                right: 1,
            },
            I::Binary {
                dst: 3,
                op: B::Less,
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
    code.push(I::GetName {
        dst: 0,
        name: name.into(),
    });
    code.push(I::Return { value: 0 });
    vm.save_helper(format!("test:{name}"), vec![], code, 4)
        .unwrap()
}
fn set_species(vm: &mut JsRuntime, array: &JsValue, constructor: JsValue) {
    let holder = vm.ordinary().unwrap();
    vm.own_set(
        id(&holder),
        Key::Symbol(JsWellKnownSymbol::Species.symbol()),
        constructor,
    )
    .unwrap();
    vm.own_set(id(array), pkey("constructor"), holder).unwrap();
}
fn species(vm: &mut JsRuntime, array: JsValue, length: f64) -> Result<JsValue, JsError> {
    let helper = vm.array_species_helper().unwrap();
    let intrinsic = vm.array_species_intrinsic().unwrap();
    run(
        vm,
        helper,
        JsValue::Undefined,
        vec![array, JsValue::Number(length), intrinsic],
    )
}

#[test]
fn species_helpers_verify_cache_and_intrinsics_survive_global_replacement_gc() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for constructor in [false, true] {
        let helper = if constructor {
            vm.array_constructor_helper().unwrap()
        } else {
            vm.array_species_helper().unwrap()
        };
        let count = vm.programs.len();
        let again = if constructor {
            vm.array_constructor_helper().unwrap()
        } else {
            vm.array_species_helper().unwrap()
        };
        assert_eq!(helper, again);
        assert_eq!(count, vm.programs.len());
    }
    vm.concat_spreadable_helper().unwrap();
    let original = vm.array(vec![]).unwrap();
    vm.own_set(id(&original), pkey("constructor"), JsValue::Undefined)
        .unwrap();
    let hold = vm.retain(original.clone());
    let canonical = vm.array_constructor;
    vm.define_global("Array", JsValue::Null);
    vm.array_species_intrinsic().unwrap();
    vm.collect();
    assert!(vm.get_object(canonical).is_ok());
    let result = species(&mut vm, original, 3.0).unwrap();
    assert!(matches!(
        vm.get_object(id(&result)).unwrap().kind,
        ObjectKind::Array(3)
    ));
    assert_eq!(
        vm.get_object(id(&result)).unwrap().prototype,
        Some(vm.array_prototype)
    );
    vm.release(hold);
}
#[test]
fn species_getter_metadata_and_receiver_are_real() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let descriptor = vm
        .own_descriptor(
            vm.array_constructor,
            &Key::Symbol(JsWellKnownSymbol::Species.symbol()),
        )
        .unwrap()
        .unwrap();
    assert!(descriptor.accessor && !descriptor.enumerable && descriptor.configurable);
    assert!(descriptor.setter.is_none());
    let getter = descriptor.getter.unwrap();
    assert_eq!(
        vm.get(&getter, &pkey("name"), &mut JsEmptyHost).unwrap(),
        JsValue::string("get [Symbol.species]")
    );
    assert_eq!(
        vm.get(&getter, &pkey("length"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(0.0)
    );
    assert!(
        vm.own_descriptor(id(&getter), &pkey("prototype"))
            .unwrap()
            .is_none()
    );
    for receiver in [JsValue::Null, JsValue::Undefined, JsValue::Number(42.0)] {
        assert_eq!(
            run(&mut vm, getter.clone(), receiver.clone(), vec![]).unwrap(),
            receiver
        );
    }
}
#[test]
fn constructor_null_is_error_but_species_null_is_default() {
    for value in [JsValue::Null, JsValue::Number(1.0), JsValue::Boolean(false)] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let array = vm.array(vec![]).unwrap();
        vm.own_set(id(&array), pkey("constructor"), value).unwrap();
        let error = species(&mut vm, array, 0.0).unwrap_err();
        assert!(vm.describe_error(&error).contains("TypeError"));
    }
    for value in [JsValue::Null, JsValue::Undefined] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let array = vm.array(vec![]).unwrap();
        set_species(&mut vm, &array, value);
        let result = species(&mut vm, array, 2.0).unwrap();
        assert!(matches!(
            vm.get_object(id(&result)).unwrap().kind,
            ObjectKind::Array(2)
        ));
    }
}
#[test]
fn custom_result_map_filter_do_not_write_length_and_define_own_data() {
    for name in ["Array.prototype.map", "Array.prototype.filter"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let target = vm.ordinary().unwrap();
        vm.own_set(id(&target), pkey("length"), JsValue::Number(77.0))
            .unwrap();
        vm.get_object_mut(id(&target)).unwrap().properties[0].writable = false;
        let constructor = named_result(&mut vm, "speciesResult", target.clone(), false);
        let callback = named_result(&mut vm, "callbackResult", JsValue::Number(42.0), false);
        let array = vm.array(vec![Some(JsValue::Number(7.0))]).unwrap();
        set_species(&mut vm, &array, constructor);
        let result = method(&mut vm, name, array, vec![callback]).unwrap();
        assert_eq!(result, target);
        assert_eq!(
            vm.get(&result, &pkey("length"), &mut JsEmptyHost).unwrap(),
            JsValue::Number(77.0)
        );
        let item = vm.own_descriptor(id(&result), &pkey("0")).unwrap().unwrap();
        assert!(item.writable && item.enumerable && item.configurable && !item.accessor);
        assert_eq!(
            item.value,
            JsValue::Number(if name.ends_with("map") { 42.0 } else { 7.0 })
        );
    }
}
#[test]
fn species_creation_above_array_length_range_is_custom_constructor_decision() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let constructor = named_result(&mut vm, "largeSpecies", target.clone(), false);
    let array = vm.array(vec![]).unwrap();
    set_species(&mut vm, &array, constructor);
    assert_eq!(
        species(&mut vm, array, array_like::MAX_LENGTH as f64).unwrap(),
        target
    );
    let ordinary = vm.ordinary().unwrap();
    let error = species(&mut vm, ordinary, 4_294_967_296.0).unwrap_err();
    assert!(vm.describe_error(&error).contains("RangeError"));
}
#[test]
fn custom_result_nonconfigurable_index_is_not_silently_overwritten() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    vm.own_set(id(&target), pkey("0"), JsValue::Number(9.0))
        .unwrap();
    vm.get_object_mut(id(&target)).unwrap().properties[0].configurable = false;
    let constructor = named_result(&mut vm, "fixedSpecies", target.clone(), false);
    let callback = named_result(&mut vm, "mapValue", JsValue::Number(42.0), false);
    let array = vm.array(vec![Some(JsValue::Number(7.0))]).unwrap();
    set_species(&mut vm, &array, constructor);
    let error = method(&mut vm, "Array.prototype.map", array, vec![callback]).unwrap_err();
    assert!(vm.describe_error(&error).contains("TypeError"));
    assert_eq!(
        vm.get(&target, &pkey("0"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(9.0)
    );
}
#[test]
fn species_getter_yields_and_keeps_source_and_result_roots_during_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    let constructor = named_result(&mut vm, "afterYieldSpecies", target.clone(), false);
    let getter = named_result(&mut vm, "speciesConstructor", constructor, true);
    let holder = vm.ordinary().unwrap();
    vm.define_accessor(
        id(&holder),
        Key::Symbol(JsWellKnownSymbol::Species.symbol()),
        Some(getter),
        None,
    )
    .unwrap();
    let original = vm.array(vec![]).unwrap();
    vm.own_set(id(&original), pkey("constructor"), holder)
        .unwrap();
    let helper = vm.array_species_helper().unwrap();
    let intrinsic = vm.array_species_intrinsic().unwrap();
    vm.enqueue_call(
        helper,
        JsValue::Undefined,
        vec![original, JsValue::Number(0.0), intrinsic],
    )
    .unwrap();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    vm.collect();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {
        vm.collect();
    }
    assert_eq!(vm.last_result(), &target);
}
#[test]
fn native_array_alternate_target_gets_prototype_before_length_validation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let marker = vm.ordinary().unwrap();
    vm.define_global("prototypeFailure", marker.clone());
    let getter = vm
        .save_helper(
            "test:prototypeFailure".into(),
            vec![],
            vec![
                I::GetName {
                    dst: 0,
                    name: "prototypeFailure".into(),
                },
                I::Throw { value: 0 },
            ],
            1,
        )
        .unwrap();
    let target = vm.ordinary().unwrap();
    vm.define_accessor(id(&target), pkey("prototype"), Some(getter), None)
        .unwrap();
    let args = vm.copy_arguments(&[JsValue::Number(-1.0)]).unwrap();
    assert!(matches!(
        vm.construct_array_target(target, args, None, &mut JsEmptyHost)
            .unwrap(),
        InvocationResult::Frame
    ));
    let list = JsValue::Object(
        vm.frames
            .last()
            .unwrap()
            .typed_list
            .expect("owned constructor List"),
    );
    vm.release_argument_scratch().unwrap();
    // Enter the active job that normally surrounds this internal constructor
    // entry. Calling the helper directly would bypass its List ownership claim.
    vm.job_active = true;
    vm.job_fuel = 0;
    vm.job_time = Duration::ZERO;
    let outcome = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            result => break result,
        }
    };
    assert!(matches!(outcome, Err(JsError::Exception { value, .. }) if value==marker));
    assert!(matches!(
        vm.arguments_take(&list),
        Err(JsError::Verification(_))
    ));
    let ObjectKind::ArgumentList(state) = &vm.get_object(id(&list)).unwrap().kind else {
        panic!("List")
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
}
#[test]
fn concat_hook_truthiness_does_not_run_conversion_and_primitives_skip_hooks() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let hook = vm.ordinary().unwrap();
    let item = vm.ordinary().unwrap();
    vm.own_set(
        id(&item),
        Key::Symbol(JsWellKnownSymbol::IsConcatSpreadable.symbol()),
        hook,
    )
    .unwrap();
    vm.own_set(id(&item), pkey("length"), JsValue::Number(1.0))
        .unwrap();
    vm.own_set(id(&item), pkey("0"), JsValue::Number(42.0))
        .unwrap();
    let source = vm.array(vec![]).unwrap();
    let result = method(
        &mut vm,
        "Array.prototype.concat",
        source,
        vec![item, JsValue::Number(7.0)],
    )
    .unwrap();
    assert_eq!(
        vm.get(&result, &pkey("0"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(42.0)
    );
    assert_eq!(
        vm.get(&result, &pkey("1"), &mut JsEmptyHost).unwrap(),
        JsValue::Number(7.0)
    );
}
#[test]
fn pending_species_callback_cancels_and_fuel_remains_fatal() {
    for cancel in [true, false] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let getter = named_result(&mut vm, "slowConstructor", JsValue::Undefined, true);
        let holder = vm.ordinary().unwrap();
        vm.define_accessor(
            id(&holder),
            Key::Symbol(JsWellKnownSymbol::Species.symbol()),
            Some(getter),
            None,
        )
        .unwrap();
        let original = vm.array(vec![]).unwrap();
        vm.own_set(id(&original), pkey("constructor"), holder)
            .unwrap();
        let helper = vm.array_species_helper().unwrap();
        let intrinsic = vm.array_species_intrinsic().unwrap();
        if !cancel {
            vm.limits.fuel = 512;
        }
        vm.enqueue_call(
            helper,
            JsValue::Undefined,
            vec![original, JsValue::Number(0.0), intrinsic],
        )
        .unwrap();
        if cancel {
            assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
            vm.cancel();
            vm.collect();
            assert!(vm.frames.is_empty());
            assert!(vm.jobs.is_empty());
            assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
        } else {
            assert!(
                matches!(vm.run(&mut JsEmptyHost), Err(JsError::Resource(message)) if message.contains("fuel"))
            );
            assert!(vm.frames.is_empty());
        }
    }
}
#[test]
fn custom_species_definition_pre_admits_payload_before_mutating_target() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    vm.retain(target.clone());
    vm.collect();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 32;
    let result = vm.array_from_define(target.clone(), pkey("0"), JsValue::utf16(vec![65; 4096]));
    assert!(
        matches!(result, Err(Fault::Fatal(JsError::Resource(message))) if message.contains("heap"))
    );
    assert!(
        vm.own_descriptor(id(&target), &pkey("0"))
            .unwrap()
            .is_none()
    );
}
#[test]
fn ordinary_constructor_metadata_preserves_prototype_data_invariant() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let function = named_result(&mut vm, "metadataValue", JsValue::Undefined, false);
    for name in ["name", "length"] {
        let property = vm
            .own_descriptor(id(&function), &pkey(name))
            .unwrap()
            .unwrap();
        assert!(
            !property.writable
                && !property.enumerable
                && property.configurable
                && !property.accessor
        );
    }
    let property = vm
        .own_descriptor(id(&function), &pkey("prototype"))
        .unwrap()
        .unwrap();
    assert!(
        property.writable && !property.enumerable && !property.configurable && !property.accessor
    );
}
