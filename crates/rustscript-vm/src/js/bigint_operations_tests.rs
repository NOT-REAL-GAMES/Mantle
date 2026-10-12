use super::*;

fn integer(value: i128) -> JsBigInt {
    let mut n = value.unsigned_abs();
    let mut limbs = Vec::new();
    while n != 0 {
        limbs.push(n as u32);
        n >>= 32;
    }
    JsBigInt::from_normalized_parts(value < 0, limbs)
}
fn narrow(value: &JsBigInt) -> i128 {
    assert!(value.bit_len() < 128);
    let mut n = 0u128;
    for i in (0..value.limb_len()).rev() {
        n = (n << 32) | u128::from(value.limb(i));
    }
    if value.negative() {
        -(n as i128)
    } else {
        n as i128
    }
}
// Exercise the general limb kernel even when the public dispatcher has an
// allocation-free inline fast path. All mutations still use production storage
// admission and the same bounded terminal operation.
fn core(vm: &mut JsRuntime, request: BigIntRequest) -> Result<JsValue, Fault> {
    let state = BigIntOperation::new(request)?;
    let JsValue::Object(id) = vm.object(ObjectKind::BigIntOperation(Box::new(state)), None)? else {
        panic!("state")
    };
    for _ in 0..100_000 {
        let result = vm.call_bigint_operation_builtin(
            "[[bigint]]",
            JsValue::Undefined,
            vec![JsValue::Object(id), JsValue::Boolean(false)],
            None,
            &mut JsEmptyHost,
        )?;
        if matches!(result, InvocationResult::Value(JsValue::Boolean(true))) {
            let value = vm.bigint_state(id)?.result.clone().unwrap();
            vm.release_bigint_scratch(id);
            return Ok(value);
        }
    }
    panic!("bounded fixture did not finish")
}
fn calculate(vm: &mut JsRuntime, op: JsBinaryOp, a: i128, b: i128) -> i128 {
    let JsValue::BigInt(value) = core(
        vm,
        BigIntRequest::Binary {
            op,
            left: integer(a),
            right: integer(b),
        },
    )
    .unwrap() else {
        panic!("integer")
    };
    narrow(&value)
}
fn parse(vm: &mut JsRuntime, source: &str) -> JsBigInt {
    let JsValue::BigInt(value) = core(
        vm,
        BigIntRequest::Parse {
            source: source.encode_utf16().collect(),
            invalid_is_undefined: false,
        },
    )
    .unwrap() else {
        panic!("integer")
    };
    value
}
fn format(vm: &mut JsRuntime, value: JsBigInt, radix: u32) -> String {
    let JsValue::String(text) = core(vm, BigIntRequest::Format { value, radix }).unwrap() else {
        panic!("text")
    };
    String::from_utf16(&text).unwrap()
}
#[test]
fn inline_values_canonicalize_zero_and_large_values_share_the_original_capacity() {
    for magnitude in [0, 1, u32::MAX as u64, 1u64 << 63, u64::MAX] {
        let value = JsBigInt::from_sign_magnitude(true, magnitude);
        assert_eq!(value.negative(), magnitude != 0);
        assert_eq!(value.owned_bytes(), 0);
        assert_eq!(value.low_u64(), magnitude.wrapping_neg());
    }
    let mut limbs = Vec::with_capacity(17);
    limbs.extend([0, 1, 2]);
    let capacity = limbs.capacity();
    let value = JsBigInt::from_normalized_parts(true, limbs);
    let copy = value.clone();
    assert!(value.same_allocation(&copy));
    assert_eq!(value.owned_bytes(), JsBigInt::allocation_bytes(capacity));
    drop(value);
    assert_eq!(copy.limb(2), 2);
}
#[test]
fn limb_arithmetic_matches_independent_i128_across_carry_borrow_sign_and_division() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let values = [
        0,
        1,
        -1,
        (1i128 << 32) - 1,
        -(1i128 << 32),
        (1i128 << 63) + 5,
        -((1i128 << 63) + 5),
    ];
    for a in values {
        for b in values {
            assert_eq!(calculate(&mut vm, JsBinaryOp::Add, a, b), a + b);
            assert_eq!(calculate(&mut vm, JsBinaryOp::Subtract, a, b), a - b);
            assert_eq!(calculate(&mut vm, JsBinaryOp::Multiply, a, b), a * b);
            assert_eq!(calculate(&mut vm, JsBinaryOp::BitAnd, a, b), a & b);
            assert_eq!(calculate(&mut vm, JsBinaryOp::BitOr, a, b), a | b);
            assert_eq!(calculate(&mut vm, JsBinaryOp::BitXor, a, b), a ^ b);
            if b != 0 {
                assert_eq!(calculate(&mut vm, JsBinaryOp::Divide, a, b), a / b);
                assert_eq!(calculate(&mut vm, JsBinaryOp::Remainder, a, b), a % b);
            }
        }
    }
}
#[test]
fn signed_shifts_and_width_truncation_preserve_infinite_twos_complement() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for a in [0, 1, -1, (1i128 << 65) + 3, -((1i128 << 65) + 3)] {
        for shift in [0, 1, 31, 32, 33, 62] {
            assert_eq!(
                calculate(&mut vm, JsBinaryOp::RightShift, a, shift),
                a >> shift
            );
            assert_eq!(
                calculate(&mut vm, JsBinaryOp::LeftShift, a, -shift),
                a >> shift
            );
        }
        for bits in [0u64, 1, 31, 32, 33, 63, 64, 65, 95] {
            let modulus = 1i128 << bits;
            let unsigned = a.rem_euclid(modulus);
            for signed in [false, true] {
                let expected = if signed && bits != 0 && unsigned >= modulus / 2 {
                    unsigned - modulus
                } else {
                    unsigned
                };
                let JsValue::BigInt(value) = core(
                    &mut vm,
                    BigIntRequest::Truncate {
                        value: integer(a),
                        bits,
                        signed,
                    },
                )
                .unwrap() else {
                    panic!("integer")
                };
                assert_eq!(
                    narrow(&value),
                    expected,
                    "a={a}, bits={bits}, signed={signed}"
                );
            }
        }
    }
    assert_eq!(
        calculate(&mut vm, JsBinaryOp::LeftShift, 3, 95),
        3i128 << 95
    );
}
#[test]
fn parser_formatter_and_power_cover_nondecimal_grammar_and_values_beyond_inline() {
    let mut vm = JsRuntime::new(JsLimits::default());
    // A newly appended carry limb is already the output for this digit. It
    // must not be multiplied by the radix again on the following transition.
    for (source, expected) in [
        ("0x1", 1),
        ("0b1", 1),
        ("-123", -123),
        ("+123", 123),
        ("18446744073709551616", 1i128 << 64),
    ] {
        assert_eq!(narrow(&parse(&mut vm, source)), expected, "{source}");
    }
    let decimal = "340282366920938463463374607431768211455";
    let value = parse(&mut vm, decimal);
    assert_eq!(value.bit_len(), 128);
    assert_eq!(
        format(&mut vm, value.clone(), 16),
        "ffffffffffffffffffffffffffffffff"
    );
    assert_eq!(format(&mut vm, value.clone(), 10), decimal);
    assert_eq!(parse(&mut vm, "0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"), value);
    assert_eq!(narrow(&parse(&mut vm, "\u{feff} -00017\u{2029}")), -17);
    for invalid in ["-0x1", "+0b1", "0o8", "1n", "1_0", "1.0", "\u{85}1"] {
        assert_eq!(
            core(
                &mut vm,
                BigIntRequest::Parse {
                    source: invalid.encode_utf16().collect(),
                    invalid_is_undefined: true
                }
            )
            .unwrap(),
            JsValue::Undefined
        );
    }
    let JsValue::BigInt(power) = core(
        &mut vm,
        BigIntRequest::Binary {
            op: JsBinaryOp::Exponent,
            left: integer(-3),
            right: integer(41),
        },
    )
    .unwrap() else {
        panic!("integer")
    };
    assert_eq!(narrow(&power), (-3i128).pow(41));
    assert_eq!(format(&mut vm, power, 10), (-3i128).pow(41).to_string());
}
#[test]
fn sign_and_length_comparisons_do_not_scan_the_longer_operand() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let large = JsBigInt::from_normalized_parts(false, vec![u32::MAX; 8192]);
    let start = vm.job_fuel;
    assert_eq!(
        core(
            &mut vm,
            BigIntRequest::Binary {
                op: JsBinaryOp::Greater,
                left: large.clone(),
                right: integer(1)
            }
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert!(vm.job_fuel - start < 20);
    let start = vm.job_fuel;
    assert_eq!(
        core(
            &mut vm,
            BigIntRequest::Binary {
                op: JsBinaryOp::StrictEqual,
                left: large.clone(),
                right: large
            }
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert!(vm.job_fuel - start < 20);
}
fn started(vm: &mut JsRuntime, request: BigIntRequest) -> u64 {
    assert!(matches!(
        vm.bigint_operation(request, None, &mut JsEmptyHost)
            .unwrap(),
        InvocationResult::Frame
    ));
    vm.job_active = true;
    vm.job_time = Duration::ZERO;
    vm.frames.last().unwrap().bigint_scratch.unwrap()
}
#[test]
fn parsing_yields_roots_source_across_gc_and_cancel_drops_real_scratch() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let text: Arc<[u16]> = vec![57; 8000].into();
    let weak = Arc::downgrade(&text);
    let id = started(
        &mut vm,
        BigIntRequest::Parse {
            source: text,
            invalid_is_undefined: false,
        },
    );
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    vm.collect();
    assert!(weak.upgrade().is_some());
    assert!(vm.bigint_state(id).unwrap().heap_bytes() > std::mem::size_of::<BigIntOperation>());
    vm.cancel();
    assert!(weak.upgrade().is_none());
    let state = vm.bigint_state(id).unwrap();
    assert_eq!(
        state.digits.capacity()
            + state.work.capacity()
            + state.quotient.capacity()
            + state.text.capacity(),
        0
    );
    vm.collect();
    assert!(vm.get_object(id).is_err());
    assert!(vm.deferred_fault.is_none());
}
#[test]
fn denied_growth_and_fatal_fuel_release_buffers_without_publishing_partial_values() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let id = started(
        &mut vm,
        BigIntRequest::Binary {
            op: JsBinaryOp::LeftShift,
            left: integer(1),
            right: integer(100_000),
        },
    );
    let before = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = before;
    assert!(matches!(
        vm.bigint_grow(id, 0, 3126),
        Err(JsError::Resource(_))
    ));
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bigint_state(id).unwrap().digits.capacity(), 0);
    vm.cancel();
    let mut vm = JsRuntime::new(JsLimits::default());
    let text: Arc<[u16]> = vec![57; 1000].into();
    let weak = Arc::downgrade(&text);
    let id = started(
        &mut vm,
        BigIntRequest::Parse {
            source: text,
            invalid_is_undefined: false,
        },
    );
    vm.limits.fuel = vm.job_fuel + 500;
    assert!(matches!(
        vm.run(&mut JsEmptyHost),
        Err(JsError::Resource(_))
    ));
    assert!(weak.upgrade().is_none());
    assert_eq!(
        vm.bigint_state(id).unwrap().heap_bytes(),
        std::mem::size_of::<BigIntOperation>()
    );
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}

#[test]
fn denied_power_continuation_releases_published_payload_accounting_before_gc() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let id = started(
        &mut vm,
        BigIntRequest::Binary {
            op: JsBinaryOp::Exponent,
            left: JsBigInt::from_u64((1u64 << 63) + 1),
            right: JsBigInt::from_u64(2),
        },
    );
    let baseline = vm.stats.owned_heap_bytes;
    // Admit the real first multiplication buffer, then leave room for its
    // publication but not the next power continuation's retained-value owners.
    vm.bigint_grow(id, 0, 4).unwrap();
    let capacity = vm.bigint_state(id).unwrap().digits.capacity();
    let published_bytes = JsBigInt::allocation_bytes(capacity);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + JsBigInt::allocation_bytes(0);
    let collections = vm.stats.collections;
    assert!(matches!(
        vm.call_bigint_operation_builtin(
            "[[bigint]]",
            JsValue::Undefined,
            vec![JsValue::Object(id), JsValue::Boolean(false)],
            None,
            &mut JsEmptyHost,
        ),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert_eq!(vm.bigint_state(id).unwrap().digits.capacity(), 0);
    assert_eq!(vm.stats.owned_heap_bytes, baseline + published_bytes);
    vm.cancel();
    assert_eq!(
        vm.bigint_state(id).unwrap().heap_bytes(),
        std::mem::size_of::<BigIntOperation>()
    );
    assert_eq!(vm.stats.owned_heap_bytes, baseline);
    assert_eq!(vm.stats.collections, collections);
    assert!(vm.deferred_fault.is_none());
}
