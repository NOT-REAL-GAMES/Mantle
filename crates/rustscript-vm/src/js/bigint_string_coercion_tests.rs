use super::*;

#[test]
fn normalization_helper_shapes_verify_and_cache_with_bounded_program_count() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let before = vm.programs.len();
    for mode in [
        Mode::Receiver,
        Mode::Index,
        Mode::Range,
        Mode::Search,
        Mode::Input,
        Mode::Exec,
        Mode::Test,
        Mode::Concat,
    ] {
        let helper = vm.string_normalization_helper(mode).unwrap();
        let programs = vm.programs.len();
        assert_eq!(vm.string_normalization_helper(mode).unwrap(), helper);
        assert_eq!(vm.programs.len(), programs);
    }
    assert_eq!(vm.programs.len(), before + 8);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn string_input_regex_fast_paths_require_current_intrinsic_data_method() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let regex = vm.new_regex(key("x"), vec![]).unwrap();
    let JsValue::Object(id) = regex else { panic!() };
    let args = [JsValue::string("x")];
    let programs = vm.programs.len();
    assert!(
        !vm.needs_bigint_string_coercion("RegExp.prototype.exec", &regex, &args)
            .unwrap()
    );
    assert!(
        !vm.needs_bigint_string_coercion("RegExp.prototype.test", &regex, &args)
            .unwrap()
    );
    assert_eq!(vm.programs.len(), programs);
    vm.own_set(id, pkey("exec"), JsValue::Number(0.0)).unwrap();
    assert!(
        vm.needs_bigint_string_coercion("RegExp.prototype.test", &regex, &args)
            .unwrap()
    );
    let intrinsic = vm.builtin("RegExp.prototype.exec").unwrap();
    vm.own_set(id, pkey("exec"), intrinsic).unwrap();
    assert!(
        !vm.needs_bigint_string_coercion("RegExp.prototype.test", &regex, &args)
            .unwrap()
    );
    vm.define_accessor(
        id,
        pkey("exec"),
        Some(JsValue::HostFunction(
            "must not invoke while proving".into(),
        )),
        None,
    )
    .unwrap();
    assert!(
        vm.needs_bigint_string_coercion("RegExp.prototype.test", &regex, &args)
            .unwrap()
    );
}

#[test]
fn cancelled_and_fatal_concat_release_real_argument_and_output_buffers_after_gc() {
    for cancel in [true, false] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let stalled = vm
            .save_helper(
                "test:stalledStringConversion".into(),
                vec![],
                vec![I::Jump { target: 0 }],
                1,
            )
            .unwrap();
        let argument = vm.ordinary().unwrap();
        let JsValue::Object(id) = argument else {
            panic!()
        };
        vm.own_set(
            id,
            Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
            stalled,
        )
        .unwrap();
        let bigint = JsValue::BigInt(JsBigInt::from_normalized_parts(false, vec![u32::MAX; 2048]));
        let function = vm.builtin("String.prototype.concat").unwrap();
        vm.enqueue_call(
            function,
            JsValue::utf16(vec![97; 4096]),
            vec![argument, bigint],
        )
        .unwrap();
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        let frame = vm
            .frames
            .iter()
            .find(|frame| frame.typed_list.is_some() && frame.typed_method_scratch.is_some())
            .expect("concat owns both allocations before its getter stalls");
        let list = frame.typed_list.unwrap();
        let scratch = frame.typed_method_scratch.unwrap();
        vm.collect();
        let ObjectKind::ArgumentList(values) = &vm.get_object(list).unwrap().kind else {
            panic!()
        };
        assert!(values.heap_bytes() > std::mem::size_of::<arguments_list::ArgumentList>() + 8192);
        let ObjectKind::TypedMethodScratch(text) = &vm.get_object(scratch).unwrap().kind else {
            panic!()
        };
        assert!(
            text.heap_bytes()
                >= std::mem::size_of::<typed_array_methods::TypedMethodScratch>() + 8192
        );
        if cancel {
            vm.cancel();
        } else {
            vm.limits.fuel = vm.job_fuel + 1;
            assert!(matches!(
                vm.run(&mut JsEmptyHost),
                Err(JsError::Resource(_))
            ));
        }
        let ObjectKind::ArgumentList(values) = &vm.get_object(list).unwrap().kind else {
            panic!()
        };
        assert_eq!(
            values.heap_bytes(),
            std::mem::size_of::<arguments_list::ArgumentList>()
        );
        let ObjectKind::TypedMethodScratch(text) = &vm.get_object(scratch).unwrap().kind else {
            panic!()
        };
        assert_eq!(
            text.heap_bytes(),
            std::mem::size_of::<typed_array_methods::TypedMethodScratch>()
        );
        assert!(vm.deferred_fault.is_none());
    }
}
