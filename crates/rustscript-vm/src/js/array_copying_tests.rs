use super::*;

fn id(value: &JsValue) -> u64 {
    oid(value).unwrap()
}
fn call(
    vm: &mut JsRuntime,
    method: &str,
    this: JsValue,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let callee = vm.builtin(&format!("Array.prototype.{method}")).unwrap();
    vm.enqueue_call(callee, this, args)?;
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn get(vm: &mut JsRuntime, value: &JsValue, key: &str) -> JsValue {
    vm.get(value, &pkey(key), &mut JsEmptyHost).unwrap()
}
fn return_global(vm: &mut JsRuntime, name: &str, value: JsValue) -> JsValue {
    vm.define_global(name, value);
    vm.save_helper(
        format!("test:{name}"),
        vec![],
        vec![
            I::GetName {
                dst: 0,
                name: name.into(),
            },
            I::Return { value: 0 },
        ],
        1,
    )
    .unwrap()
}
fn forever(vm: &mut JsRuntime) -> JsValue {
    vm.save_helper(
        "test:arrayCopyPause".into(),
        vec![],
        vec![I::Jump { target: 0 }],
        1,
    )
    .unwrap()
}
#[derive(Default)]
struct Host {
    calls: Vec<(String, JsValue, Vec<JsValue>)>,
}
impl JsHost for Host {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push((name.into(), this.clone(), args.to_vec()));
        match name {
            "zero" | "one" | "two" => Ok(JsValue::Number(match name {
                "zero" => 3.0,
                "one" => 2.0,
                _ => 1.0,
            })),
            "stable" => Ok(JsValue::Number(0.0)),
            "map" => Ok(args[0].clone()),
            "length" => Ok(JsValue::Number(3.0)),
            "rightString" => Ok(JsValue::string("right")),
            _ => Err(JsException::type_error("poisoned Array copying callback")),
        }
    }
}

#[test]
fn copying_helpers_verify_cache_and_intrinsic_survives_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for method in [
        "toReversed",
        "toSorted",
        "toSpliced",
        "with",
        "flat",
        "flatMap",
    ] {
        let function = vm.array_copy_helper(method).unwrap();
        let programs = vm.programs.len();
        assert_eq!(function, vm.array_copy_helper(method).unwrap());
        assert_eq!(programs, vm.programs.len());
    }
    let intrinsic = vm.array_copy_function().unwrap();
    vm.define_global("Array", JsValue::Null);
    vm.collect();
    assert!(vm.get_object(id(&intrinsic)).is_ok());
    assert_eq!(intrinsic, vm.array_copy_function().unwrap());
}

#[test]
fn copies_densify_holes_and_ignore_species_and_inherited_output_setters() {
    for method in ["toReversed", "toSorted", "toSpliced", "with"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let source = vm
            .array(vec![
                Some(JsValue::Number(1.0)),
                None,
                Some(JsValue::Number(3.0)),
            ])
            .unwrap();
        vm.define_accessor(
            id(&source),
            pkey("constructor"),
            Some(JsValue::HostFunction("poison".into())),
            None,
        )
        .unwrap();
        vm.define_accessor(
            vm.array_prototype,
            pkey("0"),
            None,
            Some(JsValue::HostFunction("poison".into())),
        )
        .unwrap();
        let retained = vm.retain(source.clone());
        let args = if method == "with" {
            vec![JsValue::Number(0.0), JsValue::Number(9.0)]
        } else {
            vec![]
        };
        let mut host = Host::default();
        let result = call(&mut vm, method, source.clone(), args, &mut host).unwrap();
        assert_ne!(result, source);
        assert!(host.calls.is_empty());
        assert_eq!(get(&mut vm, &result, "length"), JsValue::Number(3.0));
        assert!(
            vm.own_descriptor(id(&source), &pkey("1"))
                .unwrap()
                .is_none()
        );
        for index in 0..3 {
            let p = vm
                .own_descriptor(id(&result), &pkey(&index.to_string()))
                .unwrap()
                .unwrap();
            assert!(p.writable && p.enumerable && p.configurable && !p.accessor);
        }
        vm.release(retained);
    }
}

#[test]
fn with_skips_replaced_getter_and_range_checks_before_result_reads() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.array(vec![None, Some(JsValue::Number(2.0))]).unwrap();
    vm.define_accessor(
        id(&source),
        pkey("0"),
        Some(JsValue::HostFunction("poison".into())),
        None,
    )
    .unwrap();
    let mut host = Host::default();
    let result = call(
        &mut vm,
        "with",
        source.clone(),
        vec![JsValue::Number(-2.0), JsValue::utf16(vec![0xD800, 0])],
        &mut host,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &result, "0"), JsValue::utf16(vec![0xD800, 0]));
    let error = call(
        &mut vm,
        "with",
        source,
        vec![JsValue::Number(2.0)],
        &mut host,
    )
    .unwrap_err();
    assert!(vm.describe_error(&error).contains("RangeError"));
    assert!(host.calls.is_empty());
}

#[test]
fn spliced_preserves_argument_count_and_does_not_get_deleted_range() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm
        .array(vec![
            Some(JsValue::Number(1.0)),
            None,
            Some(JsValue::Number(3.0)),
        ])
        .unwrap();
    vm.define_accessor(
        id(&source),
        pkey("1"),
        Some(JsValue::HostFunction("poison".into())),
        None,
    )
    .unwrap();
    let hold = vm.retain(source.clone());
    let mut host = Host::default();
    let a = call(
        &mut vm,
        "toSpliced",
        source.clone(),
        vec![JsValue::Number(1.0)],
        &mut host,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &a, "length"), JsValue::Number(1.0));
    let b = call(
        &mut vm,
        "toSpliced",
        source,
        vec![
            JsValue::Number(1.0),
            JsValue::Number(1.0),
            JsValue::Number(7.0),
            JsValue::Number(8.0),
        ],
        &mut host,
    )
    .unwrap();
    assert_eq!(get(&mut vm, &b, "length"), JsValue::Number(4.0));
    assert_eq!(get(&mut vm, &b, "1"), JsValue::Number(7.0));
    assert_eq!(get(&mut vm, &b, "2"), JsValue::Number(8.0));
    assert_eq!(get(&mut vm, &b, "3"), JsValue::Number(3.0));
    assert!(host.calls.is_empty());
    vm.release(hold);
}

#[test]
fn sort_validates_first_gathers_all_gets_then_uses_stable_comparator() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.ordinary().unwrap();
    vm.define_accessor(
        id(&source),
        pkey("length"),
        Some(JsValue::HostFunction("length".into())),
        None,
    )
    .unwrap();
    for (index, name) in ["zero", "one", "two"].iter().enumerate() {
        vm.define_accessor(
            id(&source),
            pkey(&index.to_string()),
            Some(JsValue::HostFunction((*name).into())),
            None,
        )
        .unwrap();
    }
    let hold = vm.retain(source.clone());
    let mut host = Host::default();
    assert!(
        call(
            &mut vm,
            "toSorted",
            source.clone(),
            vec![JsValue::Null],
            &mut host
        )
        .is_err()
    );
    assert!(host.calls.is_empty());
    let result = call(
        &mut vm,
        "toSorted",
        source.clone(),
        vec![JsValue::HostFunction("stable".into())],
        &mut host,
    )
    .unwrap();
    assert_eq!(
        host.calls
            .iter()
            .take(4)
            .map(|x| x.0.as_str())
            .collect::<Vec<_>>(),
        ["length", "zero", "one", "two"]
    );
    assert!(
        host.calls[4..]
            .iter()
            .all(|x| x.0 == "stable" && x.1 == JsValue::Undefined)
    );
    assert!(host.calls[..4].iter().all(|x| x.1 == source));
    assert_eq!(get(&mut vm, &result, "0"), JsValue::Number(3.0));
    assert_eq!(get(&mut vm, &result, "2"), JsValue::Number(1.0));
    vm.release(hold);
}

#[test]
fn default_sort_tostring_failure_precedes_the_next_operand_conversion() {
    for method in ["sort", "toSorted"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let right = vm.ordinary().unwrap();
        vm.own_set(
            id(&right),
            pkey("toString"),
            JsValue::HostFunction("rightString".into()),
        )
        .unwrap();
        let left = JsValue::Symbol(JsSymbol::new(None));
        let source = vm.array(vec![Some(left), Some(right)]).unwrap();
        let mut host = Host::default();
        let error = call(&mut vm, method, source, vec![], &mut host).unwrap_err();
        assert!(vm.describe_error(&error).contains("TypeError"));
        assert!(host.calls.is_empty());
    }
}

#[test]
fn flatmap_maps_only_outer_present_values_and_defines_custom_result_without_length_set() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.ordinary().unwrap();
    vm.own_set(id(&target), pkey("length"), JsValue::Number(77.0))
        .unwrap();
    vm.get_object_mut(id(&target)).unwrap().properties[0].writable = false;
    let constructor = return_global(&mut vm, "flatSpeciesResult", target.clone());
    let holder = vm.ordinary().unwrap();
    vm.own_set(
        id(&holder),
        Key::Symbol(JsWellKnownSymbol::Species.symbol()),
        constructor,
    )
    .unwrap();
    let inner = vm
        .array(vec![
            Some(JsValue::Number(3.0)),
            None,
            Some(JsValue::Number(4.0)),
        ])
        .unwrap();
    let source = vm
        .array(vec![None, Some(inner), Some(JsValue::Number(5.0))])
        .unwrap();
    vm.own_set(id(&source), pkey("constructor"), holder)
        .unwrap();
    let receiver = vm.ordinary().unwrap();
    let mut host = Host::default();
    let result = call(
        &mut vm,
        "flatMap",
        source.clone(),
        vec![JsValue::HostFunction("map".into()), receiver.clone()],
        &mut host,
    )
    .unwrap();
    assert_eq!(result, target);
    assert_eq!(host.calls.len(), 2);
    assert!(
        host.calls
            .iter()
            .all(|x| x.0 == "map" && x.1 == receiver && x.2[2] == source)
    );
    assert_eq!(host.calls[0].2[1], JsValue::Number(1.0));
    assert_eq!(host.calls[1].2[1], JsValue::Number(2.0));
    for (index, number) in [3.0, 4.0, 5.0].iter().enumerate() {
        assert_eq!(
            get(&mut vm, &result, &index.to_string()),
            JsValue::Number(*number)
        );
    }
    assert_eq!(get(&mut vm, &result, "length"), JsValue::Number(77.0));
}

fn owner(vm: &mut JsRuntime) -> JsValue {
    let helper = vm
        .save_helper(
            "test:copyOwner".into(),
            vec![],
            vec![
                I::Constant {
                    dst: 0,
                    value: C::Undefined,
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    assert!(matches!(
        vm.invoke(
            helper,
            JsValue::Undefined,
            vec![],
            None,
            false,
            &mut JsEmptyHost
        )
        .unwrap(),
        InvocationResult::Frame
    ));
    vm.copy_scratch_new().unwrap()
}
fn empty(vm: &JsRuntime, state: &JsValue) {
    let s = vm.copy_scratch(state).unwrap();
    assert_eq!(s.heap_bytes(), std::mem::size_of::<ArrayCopyScratch>());
    assert!(s.values.is_empty() && s.merge.is_empty() && s.stack.is_empty());
}
#[test]
fn scratch_roots_sole_sources_and_values_and_releases_actual_capacity_on_return() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let state = owner(&mut vm);
    let source = vm.ordinary().unwrap();
    let source_id = id(&source);
    vm.flat_push(&state, source, 20, f64::INFINITY).unwrap();
    let element = vm.ordinary().unwrap();
    let element_id = id(&element);
    vm.copy_store(&state, false, 0, element).unwrap();
    vm.copy_store(&state, true, 0, JsValue::utf16(vec![0xD800; 4096]))
        .unwrap();
    let bytes = vm.copy_scratch(&state).unwrap().heap_bytes();
    vm.collect();
    assert!(vm.get_object(source_id).is_ok() && vm.get_object(element_id).is_ok());
    assert_eq!(vm.copy_scratch(&state).unwrap().heap_bytes(), bytes);
    assert!(vm.stats.owned_heap_bytes >= bytes);
    vm.finish_return(JsValue::Undefined).unwrap();
    empty(&vm, &state);
    vm.collect();
    assert!(vm.get_object(source_id).is_err() && vm.get_object(element_id).is_err());
}

#[test]
fn sort_public_helper_cancellation_and_fatal_failure_empty_private_buffers() {
    for fatal in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let source = vm
            .array(
                (0..512)
                    .map(|n| Some(JsValue::utf16(vec![65 + (n % 20) as u16; 32])))
                    .collect(),
            )
            .unwrap();
        let callee = vm.builtin("Array.prototype.toSorted").unwrap();
        vm.enqueue_call(callee, source, vec![]).unwrap();
        let state = loop {
            assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
            if let Some(id) = vm.frames.iter().find_map(|f| f.array_copy_scratch)
                && !vm
                    .copy_scratch(&JsValue::Object(id))
                    .unwrap()
                    .values
                    .is_empty()
            {
                break JsValue::Object(id);
            }
        };
        assert!(
            vm.copy_scratch(&state).unwrap().heap_bytes() > std::mem::size_of::<ArrayCopyScratch>()
        );
        let retained = vm.retain(state.clone());
        vm.collect();
        if fatal {
            vm.limits.fuel = vm.job_fuel + 1;
            assert!(matches!(
                vm.run(&mut JsEmptyHost),
                Err(JsError::Resource(_))
            ));
        } else {
            vm.cancel();
        }
        assert!(vm.frames.is_empty());
        empty(&vm, &state);
        assert!(vm.deferred_fault.is_none());
        vm.release(retained);
    }
}

#[test]
fn flattened_empty_frames_retire_one_at_a_time_and_growth_is_preadmitted() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let state = owner(&mut vm);
    let source = vm.ordinary().unwrap();
    for _ in 0..8 {
        vm.flat_push(&state, source.clone(), 0, f64::INFINITY)
            .unwrap();
    }
    assert_eq!(vm.flat_ready(&state).unwrap(), 1.0);
    assert_eq!(vm.copy_scratch(&state).unwrap().stack.len(), 7);
    let cap = vm.copy_scratch(&state).unwrap().stack.capacity();
    while vm.copy_scratch(&state).unwrap().stack.len() < cap {
        vm.flat_push(&state, source.clone(), 0, 1.0).unwrap();
    }
    vm.collect();
    let bytes = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = bytes + 1;
    assert!(matches!(
        vm.flat_push(&state, source, 0, 1.0),
        Err(JsError::Resource(_))
    ));
    assert_eq!(vm.copy_scratch(&state).unwrap().stack.capacity(), cap);
    assert_eq!(vm.stats.owned_heap_bytes, bytes);
    vm.cancel();
    empty(&vm, &state);
}

#[test]
fn cyclic_infinite_flattening_terminates_with_resource_and_releases_stack() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.array(vec![None]).unwrap();
    vm.own_set(id(&source), pkey("0"), source.clone()).unwrap();
    let callee = vm.builtin("Array.prototype.flat").unwrap();
    vm.enqueue_call(callee, source, vec![JsValue::Number(f64::INFINITY)])
        .unwrap();
    let state = loop {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if let Some(id) = vm.frames.iter().find_map(|f| f.array_copy_scratch) {
            break JsValue::Object(id);
        }
    };
    let retained = vm.retain(state.clone());
    vm.limits.fuel = vm.job_fuel + 256;
    loop {
        match vm.run(&mut JsEmptyHost) {
            Err(JsError::Resource(_)) => break,
            Ok(JsRunResult::Yielded) => {}
            other => panic!("expected resource, got {other:?}"),
        }
    }
    empty(&vm, &state);
    assert!(vm.frames.is_empty());
    vm.release(retained);
}

#[test]
fn spliced_adopted_arguments_are_rooted_and_cancellation_clears_real_list_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.ordinary().unwrap();
    let getter = forever(&mut vm);
    vm.define_accessor(id(&source), pkey("length"), Some(getter), None)
        .unwrap();
    let child = vm.ordinary().unwrap();
    let child_id = id(&child);
    let callee = vm.builtin("Array.prototype.toSpliced").unwrap();
    vm.enqueue_call(
        callee,
        source,
        vec![
            JsValue::Number(0.0),
            JsValue::Number(0.0),
            JsValue::utf16(vec![0xDC00; 4096]),
            child,
        ],
    )
    .unwrap();
    let list = loop {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if let Some(id) = vm.frames.iter().find_map(|f| f.typed_list) {
            break id;
        }
    };
    vm.collect();
    assert!(vm.get_object(child_id).is_ok());
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("List");
    };
    assert!(state.heap_bytes() > std::mem::size_of::<arguments_list::ArgumentList>() + 8192);
    vm.cancel();
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("List");
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert!(vm.frames.is_empty());
    vm.collect();
    assert!(vm.get_object(child_id).is_err());
}

#[test]
fn native_flat_hasproperty_is_explicit_after_length_without_index_get_or_ownkeys() {
    #[derive(Default)]
    struct Native {
        reads: Vec<Key>,
        keys: usize,
        calls: usize,
    }
    impl JsHost for Native {
        fn get_key(&mut self, _: u64, key: &Key) -> Result<JsValue, JsException> {
            self.reads.push(key.clone());
            Ok(if key == &pkey("length") {
                JsValue::Number(1.0)
            } else {
                JsValue::Undefined
            })
        }
        fn own_keys(&mut self, _: u64) -> Result<Vec<Key>, JsException> {
            self.keys += 1;
            Ok(vec![])
        }
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            self.calls += 1;
            Ok(JsValue::Undefined)
        }
    }
    for method in ["flat", "flatMap"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut host = Native::default();
        let args = if method == "flatMap" {
            vec![JsValue::HostFunction("callback".into())]
        } else {
            vec![]
        };
        let error = call(&mut vm, method, JsValue::HostObject(42), args, &mut host).unwrap_err();
        assert!(vm.describe_error(&error).contains("exact capability"));
        assert_eq!(host.reads, [pkey("length")]);
        assert_eq!(host.keys, 0);
        assert_eq!(host.calls, 0);
        assert_eq!(vm.unsupported_operations(), 1);
    }
}
