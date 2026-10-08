use super::*;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected a heap object")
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
) -> Result<JsValue, JsError> {
    let function = vm.builtin(name).unwrap();
    vm.enqueue_call(function, this, args)?;
    finish(vm, &mut JsEmptyHost)
}
fn construct(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> JsValue {
    let helper = if let Some(value) = vm.cached_helper("test:typedAlgorithmConstruct") {
        value
    } else {
        vm.save_helper(
            "test:typedAlgorithmConstruct".into(),
            vec!["C".into(), "a".into(), "b".into(), "c".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "C".into(),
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
    let mut inputs = vec![vm.get_global(name)];
    inputs.extend(args);
    vm.enqueue_call(helper, JsValue::Undefined, inputs).unwrap();
    finish(vm, &mut JsEmptyHost).unwrap()
}
fn property(vm: &mut JsRuntime, value: &JsValue, key: &str) -> JsValue {
    vm.read_property(value, key, &mut JsEmptyHost).unwrap()
}
fn next(vm: &mut JsRuntime, iterator: &JsValue) -> Result<JsValue, JsError> {
    call(vm, "ArrayIterator.prototype.next", iterator.clone(), vec![])
}

#[test]
fn shared_helpers_verify_metadata_aliases_and_intrinsic_roots() {
    let mut vm = JsRuntime::new(JsLimits::default());
    assert!(vm.deferred_fault.is_none());
    for operation in ["species", "same", "from", "of"] {
        let helper = vm.typed_algorithm_helper(operation).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.typed_algorithm_helper(operation).unwrap(), helper);
        assert_eq!(vm.programs.len(), count);
    }
    let prototype = JsValue::Object(vm.typed_intrinsics[1]);
    let array = JsValue::Object(vm.array_prototype);
    assert_eq!(
        property(&mut vm, &prototype, "toString"),
        property(&mut vm, &array, "toString")
    );
    let values = property(&mut vm, &prototype, "values");
    assert_eq!(
        vm.get(
            &prototype,
            &Key::Symbol(JsWellKnownSymbol::Iterator.symbol()),
            &mut JsEmptyHost
        )
        .unwrap(),
        values
    );
    let constructor = vm.get_global("Uint8Array");
    let from = property(&mut vm, &constructor, "from");
    assert_eq!(property(&mut vm, &from, "length"), JsValue::Number(1.0));
    assert_eq!(property(&mut vm, &from, "name"), JsValue::string("from"));
    let of = property(&mut vm, &constructor, "of");
    assert_eq!(property(&mut vm, &of, "length"), JsValue::Number(0.0));
    let ids = [
        oid(&vm.typed_algorithm_intrinsic().unwrap()),
        oid(&vm.typed_methods_intrinsic().unwrap()),
    ];
    for element in typed_arrays::Element::ALL {
        vm.define_global(element.name(), JsValue::Null);
    }
    vm.collect();
    for id in ids {
        assert!(vm.get_object(id).is_ok());
    }
    for slot in vm.typed_intrinsics {
        if slot != 0 {
            assert!(vm.get_object(slot).is_ok());
        }
    }
}

#[test]
fn typed_and_borrowed_array_iterators_ignore_public_length_and_use_internal_values() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint16Array", vec![JsValue::Number(2.0)]);
    vm.retain(typed.clone());
    vm.typed_write_number(oid(&typed), 0.0, 42.0).unwrap();
    vm.typed_write_number(oid(&typed), 1.0, 513.0).unwrap();
    vm.define_accessor(
        oid(&typed),
        pkey("length"),
        Some(JsValue::HostFunction("must not read length".into())),
        None,
    )
    .unwrap();
    for method in ["Array.prototype.values", "TypedArray.prototype.values"] {
        let iterator = call(&mut vm, method, typed.clone(), vec![]).unwrap();
        vm.retain(iterator.clone());
        for expected in [42.0, 513.0] {
            let result = next(&mut vm, &iterator).unwrap();
            assert_eq!(
                property(&mut vm, &result, "value"),
                JsValue::Number(expected)
            );
            assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(false));
        }
        let result = next(&mut vm, &iterator).unwrap();
        assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(true));
    }
    let iterator = call(
        &mut vm,
        "TypedArray.prototype.entries",
        typed.clone(),
        vec![],
    )
    .unwrap();
    let result = next(&mut vm, &iterator).unwrap();
    let entry = property(&mut vm, &result, "value");
    assert_eq!(property(&mut vm, &entry, "0"), JsValue::Number(0.0));
    assert_eq!(property(&mut vm, &entry, "1"), JsValue::Number(42.0));
    let iterator = call(&mut vm, "TypedArray.prototype.keys", typed, vec![]).unwrap();
    let result = next(&mut vm, &iterator).unwrap();
    assert_eq!(property(&mut vm, &result, "value"), JsValue::Number(0.0));
}

#[test]
fn detached_next_throws_once_and_completed_iterator_releases_buffer_edge() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1024.0)]);
    let view = vm.typed_view(oid(&typed)).unwrap().unwrap();
    let root = vm.retain(typed.clone());
    let iterator = call(&mut vm, "Array.prototype.values", typed.clone(), vec![]).unwrap();
    vm.retain(iterator.clone());
    let detacher = vm.create_array_buffer_detacher().unwrap();
    vm.enqueue_call(
        detacher,
        JsValue::Undefined,
        vec![JsValue::Object(view.buffer)],
    )
    .unwrap();
    finish(&mut vm, &mut JsEmptyHost).unwrap();
    assert!(matches!(
        next(&mut vm, &iterator),
        Err(JsError::Exception { .. })
    ));
    let result = next(&mut vm, &iterator).unwrap();
    assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(true));
    assert!(matches!(
        call(
            &mut vm,
            "TypedArray.prototype.values",
            typed.clone(),
            vec![]
        ),
        Err(JsError::Exception { .. })
    ));
    let borrowed = call(&mut vm, "Array.prototype.values", typed, vec![]).unwrap();
    assert!(matches!(
        next(&mut vm, &borrowed),
        Err(JsError::Exception { .. })
    ));
    vm.release(root);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(
        vm.get_object(view.buffer).is_err(),
        "completed iterators must not retain the target"
    );
}

#[test]
fn auto_iterator_tracks_growth_but_out_of_bounds_fixed_iterator_stays_completed() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let options = vm.ordinary().unwrap();
    vm.own_set(oid(&options), pkey("maxByteLength"), JsValue::Number(8.0))
        .unwrap();
    let buffer = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(4.0), options]);
    vm.retain(buffer.clone());
    let auto = construct(&mut vm, "Uint8Array", vec![buffer.clone()]);
    vm.retain(auto.clone());
    let fixed = construct(
        &mut vm,
        "Uint8Array",
        vec![buffer.clone(), JsValue::Number(0.0), JsValue::Number(4.0)],
    );
    vm.retain(fixed.clone());
    let live = call(&mut vm, "TypedArray.prototype.values", auto.clone(), vec![]).unwrap();
    vm.retain(live.clone());
    let closed = call(&mut vm, "Array.prototype.values", fixed, vec![]).unwrap();
    vm.retain(closed.clone());
    next(&mut vm, &live).unwrap();
    call(
        &mut vm,
        "ArrayBuffer.prototype.resize",
        buffer.clone(),
        vec![JsValue::Number(2.0)],
    )
    .unwrap();
    assert!(matches!(
        next(&mut vm, &closed),
        Err(JsError::Exception { .. })
    ));
    call(
        &mut vm,
        "ArrayBuffer.prototype.resize",
        buffer,
        vec![JsValue::Number(8.0)],
    )
    .unwrap();
    vm.typed_write_number(oid(&auto), 7.0, 99.0).unwrap();
    for expected in [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 99.0] {
        let result = next(&mut vm, &live).unwrap();
        assert_eq!(
            property(&mut vm, &result, "value"),
            JsValue::Number(expected)
        );
    }
    let result = next(&mut vm, &closed).unwrap();
    assert_eq!(property(&mut vm, &result, "done"), JsValue::Boolean(true));
}

struct Source {
    remaining: Option<usize>,
    next_calls: usize,
    mapper_calls: usize,
    return_reads: usize,
    payload: JsValue,
}
impl JsHost for Source {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        match name {
            "iterator" => {
                assert_eq!(*this, JsValue::HostObject(1));
                Ok(JsValue::HostObject(2))
            }
            "next" => {
                self.next_calls += 1;
                Ok(JsValue::HostObject(3))
            }
            "mapper" => {
                assert_eq!(*this, JsValue::Number(17.0));
                assert_eq!(args.len(), 2);
                assert_eq!(self.remaining, Some(0));
                assert_eq!(args[1], JsValue::Number(self.mapper_calls as f64));
                self.mapper_calls += 1;
                Ok(JsValue::Number(42.0))
            }
            _ => panic!("unexpected callback {name}"),
        }
    }
    fn get(&mut self, object: u64, name: &[u16]) -> Result<JsValue, JsException> {
        match (object, String::from_utf16(name).unwrap().as_str()) {
            (2, "next") => Ok(JsValue::HostFunction("next".into())),
            (2, "return") => {
                self.return_reads += 1;
                Ok(JsValue::HostFunction("must not close".into()))
            }
            (3, "done") => Ok(JsValue::Boolean(self.remaining == Some(0))),
            (3, "value") => {
                if let Some(n) = &mut self.remaining {
                    *n -= 1;
                }
                Ok(self.payload.clone())
            }
            _ => Ok(JsValue::Undefined),
        }
    }
    fn get_key(&mut self, object: u64, key: &Key) -> Result<JsValue, JsException> {
        if object == 1 && *key == Key::Symbol(JsWellKnownSymbol::Iterator.symbol()) {
            return Ok(JsValue::HostFunction("iterator".into()));
        }
        match key.as_string() {
            Some(name) => self.get(object, name),
            None => Ok(JsValue::Undefined),
        }
    }
}
fn source(remaining: Option<usize>) -> Source {
    Source {
        remaining,
        next_calls: 0,
        mapper_calls: 0,
        return_reads: 0,
        payload: JsValue::utf16(vec![49; 512]),
    }
}

#[test]
fn from_collects_before_mapping_and_of_uses_real_number_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut host = source(Some(3));
    let from = vm.builtin("TypedArray.from").unwrap();
    let ctor = vm.get_global("Uint8Array");
    vm.enqueue_call(
        from,
        ctor.clone(),
        vec![
            JsValue::HostObject(1),
            JsValue::HostFunction("mapper".into()),
            JsValue::Number(17.0),
        ],
    )
    .unwrap();
    let result = finish(&mut vm, &mut host).unwrap();
    assert_eq!(
        (host.next_calls, host.mapper_calls, host.return_reads),
        (4, 3, 0)
    );
    let view = vm.typed_validate(&result).unwrap().1;
    for i in 0..3 {
        assert_eq!(vm.typed_read(view, i).unwrap(), 42.0);
    }
    let result = call(
        &mut vm,
        "TypedArray.of",
        ctor,
        vec![JsValue::Number(-1.0), JsValue::Number(257.0)],
    )
    .unwrap();
    let view = vm.typed_validate(&result).unwrap().1;
    assert_eq!(vm.typed_read(view, 0).unwrap(), 255.0);
    assert_eq!(vm.typed_read(view, 1).unwrap(), 1.0);
}
fn accumulating_from() -> (JsRuntime, Source, u64) {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut host = source(None);
    let function = vm.builtin("TypedArray.from").unwrap();
    let ctor = vm.get_global("Uint8Array");
    vm.enqueue_call(function, ctor, vec![JsValue::HostObject(1)])
        .unwrap();
    for _ in 0..64 {
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
        if let Some(list) = vm.frames.iter().find_map(|f| f.typed_list) {
            let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
                panic!("wrong private brand")
            };
            if state.heap_bytes() > std::mem::size_of::<arguments_list::ArgumentList>() {
                return (vm, host, list);
            }
        }
    }
    panic!("iterator did not accumulate in bounded slices")
}
fn assert_list_released(vm: &mut JsRuntime, list: u64) {
    let ObjectKind::ArgumentList(state) = &vm.get_object(list).unwrap().kind else {
        panic!("wrong private brand")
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
fn cancelling_from_releases_actual_collected_storage_without_iterator_close() {
    let (mut vm, mut host, list) = accumulating_from();
    vm.collect();
    assert!(
        vm.get_object(list).is_ok(),
        "active helper must root its List"
    );
    let calls = host.next_calls;
    vm.cancel();
    assert_list_released(&mut vm, list);
    assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Idle);
    assert_eq!(host.next_calls, calls);
    assert_eq!(host.return_reads, 0);
}
#[test]
fn fatal_from_allocation_releases_actual_collected_storage_without_iterator_close() {
    let (mut vm, mut host, list) = accumulating_from();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 1024;
    let mut failed = false;
    for _ in 0..64 {
        match vm.run(&mut host) {
            Err(JsError::Resource(_)) => {
                failed = true;
                break;
            }
            Ok(JsRunResult::Yielded) => {}
            other => panic!("expected fatal heap error, got {other:?}"),
        }
    }
    assert!(failed);
    assert_list_released(&mut vm, list);
    assert_eq!(host.return_reads, 0);
}
#[test]
fn non_intl_number_locale_format_is_branded_and_does_not_read_reserved_options() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let options = vm.ordinary().unwrap();
    vm.retain(options.clone());
    vm.own_set(
        oid(&options),
        pkey("toString"),
        JsValue::HostFunction("must not coerce".into()),
    )
    .unwrap();
    for (number, text) in [
        (1234.5, "1234.5"),
        (-0.0, "0"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"),
    ] {
        assert_eq!(
            call(
                &mut vm,
                "Number.prototype.toLocaleString",
                JsValue::Number(number),
                vec![options.clone(), options.clone()]
            )
            .unwrap(),
            JsValue::string(text)
        );
    }
    assert!(matches!(
        call(&mut vm, "Number.prototype.toLocaleString", options, vec![]),
        Err(JsError::Exception { .. })
    ));
}

#[test]
fn species_keeps_exact_construct_argument_count_and_same_type_ignores_public_constructor() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let exemplar = construct(&mut vm, "Uint8Array", vec![JsValue::Number(1.0)]);
    vm.retain(exemplar.clone());
    let result = construct(&mut vm, "Uint8Array", vec![JsValue::Number(4.0)]);
    vm.define_global("speciesResult", result.clone());
    vm.define_global("speciesCount", JsValue::Undefined);
    let constructor = vm
        .save_helper(
            "test:speciesConstructor".into(),
            vec![],
            vec![
                I::GetName {
                    dst: 0,
                    name: "arguments".into(),
                },
                I::Constant {
                    dst: 1,
                    value: C::String(key("length").into()),
                },
                I::GetProperty {
                    dst: 2,
                    object: 0,
                    key: 1,
                },
                I::SetName {
                    name: "speciesCount".into(),
                    src: 2,
                },
                I::GetName {
                    dst: 0,
                    name: "speciesResult".into(),
                },
                I::Return { value: 0 },
            ],
            3,
        )
        .unwrap();
    let holder = vm.ordinary().unwrap();
    vm.own_set(
        oid(&holder),
        Key::Symbol(JsWellKnownSymbol::Species.symbol()),
        constructor,
    )
    .unwrap();
    vm.own_set(oid(&exemplar), pkey("constructor"), holder)
        .unwrap();
    for count in 0..=3 {
        let helper = vm.typed_algorithm_helper("species").unwrap();
        let intrinsic = vm.typed_algorithm_intrinsic().unwrap();
        vm.enqueue_call(
            helper,
            JsValue::Undefined,
            vec![
                exemplar.clone(),
                JsValue::Number(2.0),
                JsValue::Undefined,
                JsValue::Undefined,
                JsValue::Number(count as f64),
                intrinsic,
            ],
        )
        .unwrap();
        assert_eq!(finish(&mut vm, &mut JsEmptyHost).unwrap(), result);
        assert_eq!(vm.get_global("speciesCount"), JsValue::Number(count as f64));
    }
    vm.define_accessor(
        oid(&exemplar),
        pkey("constructor"),
        Some(JsValue::HostFunction("must not read species".into())),
        None,
    )
    .unwrap();
    vm.define_global("Uint8Array", JsValue::Null);
    let helper = vm.typed_algorithm_helper("same").unwrap();
    let intrinsic = vm.typed_algorithm_intrinsic().unwrap();
    vm.enqueue_call(
        helper,
        JsValue::Undefined,
        vec![
            exemplar,
            JsValue::Number(3.0),
            JsValue::Undefined,
            JsValue::Undefined,
            JsValue::Number(1.0),
            intrinsic,
        ],
    )
    .unwrap();
    let value = finish(&mut vm, &mut JsEmptyHost).unwrap();
    let (_, view, length) = vm.typed_validate(&value).unwrap();
    assert_eq!(view.element, typed_arrays::Element::Uint8);
    assert_eq!(length, 3);
}
