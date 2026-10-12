use super::*;
use JsInstruction as I;
use binary_data::ViewElement;

fn object(value: &JsValue) -> u64 {
    match value {
        JsValue::Object(id) => *id,
        _ => panic!("object required"),
    }
}
fn big(value: i64) -> JsValue {
    JsValue::BigInt(JsBigInt::from_i64(value))
}
fn unsigned(value: u64) -> JsValue {
    JsValue::BigInt(JsBigInt::from_u64(value))
}
fn run(
    vm: &mut JsRuntime,
    callee: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, this, args)?;
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn call(
    vm: &mut JsRuntime,
    name: &str,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    let callee = vm.builtin(name)?;
    run(vm, callee, this, args, &mut JsEmptyHost)
}
fn construct(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> Result<JsValue, JsError> {
    let helper = if let Some(helper) = vm.cached_helper("test:bigintBinaryConstruct") {
        helper
    } else {
        vm.save_helper(
            "test:bigintBinaryConstruct".into(),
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
        )?
    };
    let mut values = vec![vm.get_global(name)];
    values.extend(args);
    run(vm, helper, JsValue::Undefined, values, &mut JsEmptyHost)
}
fn get(vm: &JsRuntime, value: &JsValue, at: u64) -> JsValue {
    vm.typed_read_value(vm.typed_view(object(value)).unwrap().unwrap(), at)
        .unwrap()
}
fn assert_error(vm: &JsRuntime, result: Result<JsValue, JsError>, kind: &str) {
    let error = result.unwrap_err();
    assert!(
        vm.describe_error(&error).contains(kind),
        "{}",
        vm.describe_error(&error)
    );
}

#[test]
fn shared_bigint_codecs_preserve_all_64_bits_signedness_and_endianness() {
    for bits in [
        0,
        1,
        (1u64 << 53) + 1,
        i64::MAX as u64,
        1u64 << 63,
        u64::MAX - 1,
        u64::MAX,
    ] {
        for little in [false, true] {
            let bytes = if little {
                bits.to_le_bytes()
            } else {
                bits.to_be_bytes()
            };
            let mut unaligned = [0xAA; 10];
            unaligned[1..9].copy_from_slice(&bytes);
            assert_eq!(
                ViewElement::BigInt64.read_value(&unaligned[1..], little),
                big(bits as i64)
            );
            assert_eq!(
                ViewElement::BigUint64.read_value(&unaligned[1..], little),
                unsigned(bits)
            );
            for element in [ViewElement::BigInt64, ViewElement::BigUint64] {
                assert_eq!(
                    element.write_value(&unsigned(bits), little).unwrap(),
                    (bytes, 8)
                );
                assert_eq!(
                    element.write_value(&big(bits as i64), little).unwrap(),
                    (bytes, 8)
                );
                assert!(element.write_value(&JsValue::Number(1.0), little).is_none());
            }
            assert!(
                ViewElement::Float64
                    .write_value(&unsigned(bits), little)
                    .is_none()
            );
        }
    }
}

#[test]
fn typed_and_dataview_aliases_use_exact_same_bytes_without_numeric_roundtrips() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let buffer = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(16.0)]).unwrap();
    vm.define_global("retainedBuffer", buffer.clone());
    let signed = construct(&mut vm, "BigInt64Array", vec![buffer.clone()]).unwrap();
    vm.define_global("signedView", signed.clone());
    let unsigned_view = construct(&mut vm, "BigUint64Array", vec![buffer.clone()]).unwrap();
    vm.define_global("unsignedView", unsigned_view.clone());
    let view = construct(&mut vm, "DataView", vec![buffer]).unwrap();
    vm.define_global("dataView", view.clone());
    call(
        &mut vm,
        "DataView.prototype.setBigInt64",
        view.clone(),
        vec![
            JsValue::Number(0.0),
            big(-1),
            JsValue::Boolean(cfg!(target_endian = "little")),
        ],
    )
    .unwrap();
    assert_eq!(get(&vm, &signed, 0), big(-1));
    assert_eq!(get(&vm, &unsigned_view, 0), unsigned(u64::MAX));
    let exact = unsigned((1u64 << 53) + 1);
    vm.typed_write_value(object(&unsigned_view), 1.0, &exact)
        .unwrap();
    vm.collect();
    assert_eq!(
        call(
            &mut vm,
            "DataView.prototype.getBigUint64",
            view,
            vec![
                JsValue::Number(8.0),
                JsValue::Boolean(cfg!(target_endian = "little"))
            ]
        )
        .unwrap(),
        exact
    );
    let JsValue::BigInt(value) = get(&vm, &unsigned_view, 1) else {
        panic!("BigInt read");
    };
    assert_eq!(
        value.owned_bytes(),
        0,
        "64-bit reads must remain allocation-free"
    );
}

#[test]
fn empty_typed_content_mismatch_rejects_before_any_copy_but_after_range_checks() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let numeric = construct(&mut vm, "Uint8Array", vec![JsValue::Number(0.0)]).unwrap();
    vm.define_global("numericSource", numeric.clone());
    let bigint = construct(&mut vm, "BigInt64Array", vec![JsValue::Number(0.0)]).unwrap();
    vm.define_global("bigintTarget", bigint.clone());
    let result = construct(&mut vm, "BigInt64Array", vec![numeric.clone()]);
    assert_error(&vm, result, "TypeError");
    let result = call(
        &mut vm,
        "TypedArray.prototype.set",
        bigint.clone(),
        vec![numeric.clone()],
    );
    assert_error(&vm, result, "TypeError");
    let result = call(
        &mut vm,
        "TypedArray.prototype.set",
        bigint,
        vec![numeric, JsValue::Number(1.0)],
    );
    assert_error(&vm, result, "RangeError");
}

#[test]
fn indexed_writes_convert_even_invalid_index_and_never_accept_numbers_as_bigints() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let array = construct(&mut vm, "BigInt64Array", vec![JsValue::Number(1.0)]).unwrap();
    vm.define_global("array", array.clone());
    let setter = vm
        .save_helper(
            "test:bigintSet".into(),
            vec!["array".into(), "index".into(), "value".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "array".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "index".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "value".into(),
                },
                I::SetProperty {
                    object: 0,
                    key: 1,
                    value: 2,
                },
                I::Return { value: 2 },
            ],
            3,
        )
        .unwrap();
    let result = run(
        &mut vm,
        setter.clone(),
        JsValue::Undefined,
        vec![array.clone(), JsValue::Number(-1.0), JsValue::Number(2.0)],
        &mut JsEmptyHost,
    );
    assert_error(&vm, result, "TypeError");
    run(
        &mut vm,
        setter,
        JsValue::Undefined,
        vec![
            array.clone(),
            JsValue::Number(0.0),
            JsValue::string("18446744073709551615"),
        ],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(get(&vm, &array, 0), big(-1));
}

#[derive(Default)]
struct Conversions {
    calls: Vec<String>,
}
impl JsHost for Conversions {
    fn call(
        &mut self,
        name: &str,
        _this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push(name.into());
        assert_eq!(args, &[JsValue::string("number")]);
        Ok(if name == "offset" {
            JsValue::Number(0.0)
        } else {
            unsigned((1u64 << 53) + 1)
        })
    }
}
fn coercible(vm: &mut JsRuntime, name: &str) -> JsValue {
    let value = vm.ordinary().unwrap();
    vm.own_set(
        object(&value),
        Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
        JsValue::HostFunction(name.into()),
    )
    .unwrap();
    value
}
#[test]
fn dataview_bigint_set_orders_offset_then_number_hint_value_and_ignores_endian_hooks() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let buffer = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(8.0)]).unwrap();
    let view = construct(&mut vm, "DataView", vec![buffer]).unwrap();
    let offset = coercible(&mut vm, "offset");
    let value = coercible(&mut vm, "value");
    let endian = coercible(&mut vm, "must not call");
    let callee = vm.builtin("DataView.prototype.setBigUint64").unwrap();
    let mut host = Conversions::default();
    run(
        &mut vm,
        callee,
        view.clone(),
        vec![offset, value, endian],
        &mut host,
    )
    .unwrap();
    assert_eq!(host.calls, ["offset", "value"]);
    assert_eq!(
        call(
            &mut vm,
            "DataView.prototype.getBigUint64",
            view.clone(),
            vec![JsValue::Number(0.0), JsValue::Boolean(true)]
        )
        .unwrap(),
        unsigned((1u64 << 53) + 1)
    );
    let result = call(
        &mut vm,
        "DataView.prototype.setBigInt64",
        view,
        vec![JsValue::Number(0.0), JsValue::Number(7.0)],
    );
    assert_error(&vm, result, "TypeError");
}

#[test]
fn bigint_fill_with_and_default_sort_preserve_exact_values_and_custom_comparator_tonumber() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let constructor = vm.get_global("BigUint64Array");
    let array = call(
        &mut vm,
        "TypedArray.of",
        constructor,
        vec![unsigned(u64::MAX), unsigned((1u64 << 53) + 1), unsigned(2)],
    )
    .unwrap();
    vm.define_global("array", array.clone());
    call(&mut vm, "TypedArray.prototype.sort", array.clone(), vec![]).unwrap();
    assert_eq!(get(&vm, &array, 0), unsigned(2));
    assert_eq!(get(&vm, &array, 1), unsigned((1u64 << 53) + 1));
    assert_eq!(get(&vm, &array, 2), unsigned(u64::MAX));
    let copy = call(
        &mut vm,
        "TypedArray.prototype.with",
        array.clone(),
        vec![
            JsValue::Number(1.0),
            JsValue::string("18446744073709551614"),
        ],
    )
    .unwrap();
    assert_eq!(get(&vm, &copy, 1), unsigned(u64::MAX - 1));
    call(
        &mut vm,
        "TypedArray.prototype.fill",
        array.clone(),
        vec![JsValue::Boolean(true)],
    )
    .unwrap();
    for i in 0..3 {
        assert_eq!(get(&vm, &array, i), big(1));
    }
    let comparator = vm
        .save_helper(
            "test:bigintCompareResult".into(),
            vec![],
            vec![
                I::BigIntLiteral {
                    dst: 0,
                    value: vec![48].into(),
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    let result = call(
        &mut vm,
        "TypedArray.prototype.sort",
        array,
        vec![comparator],
    );
    assert_error(&vm, result, "TypeError");
}

#[test]
fn species_must_retain_content_type_even_when_requested_length_is_zero() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let array = construct(&mut vm, "BigInt64Array", vec![JsValue::Number(0.0)]).unwrap();
    let constructor = vm.ordinary().unwrap();
    let numeric = vm.get_global("Uint8Array");
    vm.own_set(
        object(&constructor),
        Key::Symbol(JsWellKnownSymbol::Species.symbol()),
        numeric,
    )
    .unwrap();
    vm.own_set(object(&array), pkey("constructor"), constructor)
        .unwrap();
    let result = call(&mut vm, "TypedArray.prototype.slice", array, vec![]);
    assert_error(&vm, result, "TypeError");
}

#[test]
fn overlapping_cross_signed_bigint_set_reads_snapshot_exactly() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let buffer = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(32.0)]).unwrap();
    vm.define_global("buffer", buffer.clone());
    let target = construct(&mut vm, "BigUint64Array", vec![buffer.clone()]).unwrap();
    vm.define_global("target", target.clone());
    let source = construct(
        &mut vm,
        "BigInt64Array",
        vec![buffer, JsValue::Number(0.0), JsValue::Number(3.0)],
    )
    .unwrap();
    for (i, value) in [big(-1), big(-2), big(7)].into_iter().enumerate() {
        vm.typed_write_value(object(&source), i as f64, &value)
            .unwrap();
    }
    call(
        &mut vm,
        "TypedArray.prototype.set",
        target.clone(),
        vec![source, JsValue::Number(1.0)],
    )
    .unwrap();
    for (i, value) in [
        unsigned(u64::MAX),
        unsigned(u64::MAX),
        unsigned(u64::MAX - 1),
        big(7),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(get(&vm, &target, i as u64), value);
    }
}

#[test]
fn cancelled_method_scratch_releases_actual_large_bigint_payload_after_gc() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let helper = vm
        .save_helper(
            "test:bigintScratchOwner".into(),
            vec![],
            vec![
                I::Constant {
                    dst: 0,
                    value: JsConstant::Undefined,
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
    let state = vm.method_scratch_new().unwrap();
    let value = JsValue::BigInt(JsBigInt::from_normalized_parts(false, vec![u32::MAX; 2048]));
    let owned = payload(&value);
    vm.method_store(&state, false, 0, value).unwrap();
    vm.collect();
    assert!(vm.method_scratch(&state).unwrap().heap_bytes() >= owned);
    assert!(vm.stats.owned_heap_bytes >= owned);
    vm.cancel();
    let scratch = vm.method_scratch(&state).unwrap();
    assert_eq!(
        scratch.heap_bytes(),
        std::mem::size_of::<TypedMethodScratch>()
    );
    assert_eq!(scratch.values.capacity(), 0);
    assert_eq!(scratch.payload_bytes, 0);
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn detach_during_bigint_conversion_rechecks_live_backing_with_exotic_specific_completion() {
    for data_view in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let buffer = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(8.0)]).unwrap();
        vm.define_global("coercionBuffer", buffer.clone());
        let detacher = vm.create_array_buffer_detacher().unwrap();
        vm.define_global("coercionDetach", detacher);
        let target = construct(
            &mut vm,
            if data_view {
                "DataView"
            } else {
                "BigInt64Array"
            },
            vec![buffer.clone()],
        )
        .unwrap();
        vm.define_global("coercionTarget", target.clone());
        let primitive = vm
            .save_helper(
                "test:detachThenBigInt".into(),
                vec![],
                vec![
                    I::GetName {
                        dst: 0,
                        name: "coercionDetach".into(),
                    },
                    I::GetName {
                        dst: 1,
                        name: "coercionBuffer".into(),
                    },
                    I::Constant {
                        dst: 2,
                        value: JsConstant::Undefined,
                    },
                    I::Call {
                        dst: 3,
                        callee: 0,
                        this: 2,
                        args: vec![1],
                    },
                    I::BigIntLiteral {
                        dst: 4,
                        value: vec![49].into(),
                    },
                    I::Unary {
                        dst: 4,
                        op: JsUnaryOp::Negate,
                        value: 4,
                    },
                    I::Return { value: 4 },
                ],
                5,
            )
            .unwrap();
        let input = vm.ordinary().unwrap();
        vm.own_set(
            object(&input),
            Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
            primitive,
        )
        .unwrap();
        if data_view {
            let result = call(
                &mut vm,
                "DataView.prototype.setBigInt64",
                target,
                vec![JsValue::Number(0.0), input],
            );
            assert_error(&vm, result, "TypeError");
        } else {
            let setter = vm
                .save_helper(
                    "test:detachingBigIntSet".into(),
                    vec!["target".into(), "value".into()],
                    vec![
                        I::GetName {
                            dst: 0,
                            name: "target".into(),
                        },
                        I::GetName {
                            dst: 1,
                            name: "value".into(),
                        },
                        I::Constant {
                            dst: 2,
                            value: JsConstant::Number(0.0),
                        },
                        I::SetProperty {
                            object: 0,
                            key: 2,
                            value: 1,
                        },
                        I::Return { value: 2 },
                    ],
                    3,
                )
                .unwrap();
            assert_eq!(
                run(
                    &mut vm,
                    setter,
                    JsValue::Undefined,
                    vec![target, input],
                    &mut JsEmptyHost
                )
                .unwrap(),
                JsValue::Number(0.0)
            );
        }
        assert!(vm.buffer(object(&buffer)).unwrap().data.is_none());
    }
}

#[test]
fn reflect_and_descriptor_paths_use_bigint_conversion_and_return_exact_virtual_values() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let array = construct(&mut vm, "BigUint64Array", vec![JsValue::Number(1.0)]).unwrap();
    vm.define_global("descriptorArray", array.clone());
    assert_eq!(
        call(
            &mut vm,
            "Reflect.set",
            JsValue::Undefined,
            vec![
                array.clone(),
                JsValue::string("0"),
                JsValue::string("18446744073709551615")
            ]
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(get(&vm, &array, 0), unsigned(u64::MAX));
    let descriptor = vm.ordinary().unwrap();
    vm.own_set(object(&descriptor), pkey("value"), JsValue::Boolean(true))
        .unwrap();
    assert_eq!(
        call(
            &mut vm,
            "Reflect.defineProperty",
            JsValue::Undefined,
            vec![array.clone(), JsValue::string("0"), descriptor]
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(get(&vm, &array, 0), big(1));
    let descriptor = vm.ordinary().unwrap();
    vm.own_set(object(&descriptor), pkey("value"), big(-1))
        .unwrap();
    call(
        &mut vm,
        "Object.defineProperty",
        JsValue::Undefined,
        vec![array.clone(), JsValue::string("0"), descriptor],
    )
    .unwrap();
    let descriptors = call(
        &mut vm,
        "Object.getOwnPropertyDescriptors",
        JsValue::Undefined,
        vec![array],
    )
    .unwrap();
    let descriptor = vm
        .own_descriptor(object(&descriptors), &pkey("0"))
        .unwrap()
        .unwrap()
        .value;
    assert_eq!(
        vm.own_descriptor(object(&descriptor), &pkey("value"))
            .unwrap()
            .unwrap()
            .value,
        unsigned(u64::MAX)
    );
}
