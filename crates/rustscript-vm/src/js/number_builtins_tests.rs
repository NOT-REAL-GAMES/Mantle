use super::*;

struct Host;
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        panic!("primitive numeric parsing must not call the host")
    }
}
fn id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("fixture object expected")
    };
    id
}
fn parsed(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> Result<f64, Fault> {
    match vm.call_number_parser(name, args, None, &mut Host)? {
        InvocationResult::Value(JsValue::Number(value)) => Ok(value),
        _ => panic!("synchronous numeric value expected"),
    }
}
fn assert_float(actual: f64, expected: f64, label: &str) {
    if expected.is_nan() {
        assert!(actual.is_nan(), "{label}: {actual}");
    } else {
        assert_eq!(actual.to_bits(), expected.to_bits(), "{label}");
    }
}

#[test]
fn number_constants_predicate_metadata_and_parser_alias_identity_are_exact() {
    let vm = JsRuntime::new(JsLimits::default());
    let number = id(vm.get_global("Number"));
    for (name, value) in [
        ("EPSILON", f64::from_bits(0x3cb0_0000_0000_0000)),
        ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0),
        ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0),
    ] {
        let descriptor = vm.own_descriptor(number, &pkey(name)).unwrap().unwrap();
        assert_eq!(descriptor.value, JsValue::Number(value));
        assert!(
            !descriptor.writable
                && !descriptor.enumerable
                && !descriptor.configurable
                && !descriptor.accessor
        );
    }
    for (name, arity) in [
        ("parseInt", 2.0),
        ("parseFloat", 1.0),
        ("isSafeInteger", 1.0),
    ] {
        let descriptor = vm.own_descriptor(number, &pkey(name)).unwrap().unwrap();
        assert!(
            descriptor.writable
                && !descriptor.enumerable
                && descriptor.configurable
                && !descriptor.accessor
        );
        if name != "isSafeInteger" {
            assert_eq!(descriptor.value, vm.get_global(name));
        }
        let function = id(descriptor.value);
        let ObjectKind::Builtin(builtin) = &vm.get_object(function).unwrap().kind else {
            panic!("intrinsic expected")
        };
        assert!(!builtin_metadata::is_constructor(builtin));
        assert!(
            vm.own_descriptor(function, &pkey("prototype"))
                .unwrap()
                .is_none()
        );
        for (field, value) in [
            ("name", JsValue::string(name)),
            ("length", JsValue::Number(arity)),
        ] {
            let descriptor = vm.own_descriptor(function, &pkey(field)).unwrap().unwrap();
            assert_eq!(descriptor.value, value);
            assert!(!descriptor.writable && !descriptor.enumerable && descriptor.configurable);
        }
    }
}

#[test]
fn integer_parser_handles_radix_prefix_signed_zero_and_utf16_boundaries() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for (text, radix, expected) in [
        ("", 0, f64::NAN),
        ("-", 10, f64::NAN),
        ("-0", 10, -0.0),
        ("-0x0tail", 0, -0.0),
        ("+0Xffrest", 0, 255.0),
        ("0x10", 8, 0.0),
        ("0b11", 0, 0.0),
        ("077", 0, 77.0),
        ("  +101z", 2, 5.0),
        ("zz!", 36, 1295.0),
        ("Infinity", 10, f64::NAN),
        ("1", 1, f64::NAN),
        ("1", 37, f64::NAN),
        ("\u{feff}12", 10, 12.0),
        ("\u{85}12", 10, f64::NAN),
        ("\u{180e}12", 10, f64::NAN),
    ] {
        assert_float(
            vm.parse_integer_units(&key(text), radix).unwrap(),
            expected,
            text,
        );
    }
    for (units, expected) in [
        (vec![49, 50, 0xd800, 51], 12.0),
        (vec![0xd800, 49], f64::NAN),
        (vec![0xff11], f64::NAN),
    ] {
        assert_float(
            vm.parse_integer_units(&units, 10).unwrap(),
            expected,
            "UTF16 prefix",
        );
    }
    for unit in [
        0x9, 0xa, 0xb, 0xc, 0xd, 0x20, 0xa0, 0x1680, 0x2000, 0x200a, 0x2028, 0x2029, 0x202f,
        0x205f, 0x3000, 0xfeff,
    ] {
        assert_eq!(vm.parse_integer_units(&[unit, 52, 50], 10).unwrap(), 42.0);
    }
}

#[test]
fn integer_rounding_is_once_nearest_even_in_every_radix() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for (text, expected) in [
        ("9007199254740991", 9_007_199_254_740_991.0),
        ("9007199254740993", 9_007_199_254_740_992.0),
        ("9007199254740995", 9_007_199_254_740_996.0),
        ("18014398509481986", 18_014_398_509_481_984.0),
        ("18014398509481987", 18_014_398_509_481_988.0),
    ] {
        assert_float(
            vm.parse_integer_units(&key(text), 10).unwrap(),
            expected,
            text,
        );
    }
    let integers = [
        u128::MAX,
        (1u128 << 127) + (1u128 << 74),
        (1u128 << 127) + (1u128 << 74) + 1,
        (1u128 << 100) + (3u128 << 46),
        (1u128 << 53) + 1,
    ];
    for radix in 2..=36 {
        for integer in integers {
            let mut value = integer;
            let mut digits = Vec::new();
            while value != 0 {
                let digit = (value % radix as u128) as u16;
                digits.push(if digit < 10 {
                    48 + digit
                } else {
                    97 + digit - 10
                });
                value /= radix as u128;
            }
            digits.reverse();
            assert_float(
                vm.parse_integer_units(&digits, radix).unwrap(),
                integer as f64,
                &format!("radix={radix}, integer={integer}"),
            );
        }
    }
}

#[test]
fn integer_finite_infinity_boundary_and_long_leading_zeroes_need_bounded_storage() {
    let mut max = BinaryInteger {
        used: 32,
        ..BinaryInteger::default()
    };
    for bit in 971..1024 {
        max.words[bit / 32] |= 1 << (bit % 32);
    }
    assert_float(max.round(), f64::MAX, "exact maximum");
    max.words[970 / 32] |= 1 << (970 % 32);
    assert_float(
        max.round(),
        f64::INFINITY,
        "overflow halfway rounds to even infinity",
    );
    let mut below = BinaryInteger {
        words: max.words,
        used: 32,
        overflow: false,
    };
    for word in &mut below.words {
        let (value, borrow) = word.overflowing_sub(1);
        *word = value;
        if !borrow {
            break;
        }
    }
    assert_float(
        below.round(),
        f64::MAX,
        "one integer below overflow midpoint",
    );
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut binary = vec![49];
    binary.extend(std::iter::repeat_n(48, 1024));
    assert_float(
        vm.parse_integer_units(&binary, 2).unwrap(),
        f64::INFINITY,
        "2^1024",
    );
    let mut input = vec![48; 10_000];
    input.extend(key("42tail"));
    let before = vm.stats.owned_heap_bytes;
    assert_eq!(vm.parse_integer_units(&input, 10).unwrap(), 42.0);
    assert_eq!(vm.stats.owned_heap_bytes, before);
}

#[test]
fn float_parser_uses_longest_decimal_prefix_and_exact_rounding() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for (text, expected) in [
        ("-0tail", -0.0),
        ("+.5e2tail", 50.0),
        ("1.e2tail", 100.0),
        ("1e+tail", 1.0),
        (".e2", f64::NAN),
        ("0x10", 0.0),
        ("0b10", 0.0),
        ("+Infinity!", f64::INFINITY),
        ("-Infinity!", f64::NEG_INFINITY),
        ("infinity", f64::NAN),
        ("\u{feff}42.5", 42.5),
        ("\u{85}42", f64::NAN),
        ("-1e-999999", -0.0),
        ("1e999999", f64::INFINITY),
        (
            "1.00000000000000011102230246251565404236316680908203125",
            1.0,
        ),
        (
            "1.000000000000000111022302462515654042363166809082031251",
            1.0 + f64::EPSILON,
        ),
        ("2.4703282292062327e-324", 0.0),
        ("2.4703282292062328e-324", f64::from_bits(1)),
        ("4.9406564584124654e-324", f64::from_bits(1)),
        ("1.7976931348623157e308", f64::MAX),
    ] {
        assert_float(vm.parse_float_units(&key(text)).unwrap(), expected, text);
    }
    assert_eq!(vm.parse_float_units(&[52, 50, 0xd800]).unwrap(), 42.0);
    assert!(vm.parse_float_units(&[0xd800, 52, 50]).unwrap().is_nan());
}

#[test]
fn shared_string_numeric_value_requires_full_consumption_and_exact_ecmascript_whitespace() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for (text, expected) in [
        ("", 0.0),
        (" \u{feff}\n", 0.0),
        ("\u{85}", f64::NAN),
        ("\u{feff}-0\u{feff}", -0.0),
        ("1e+", f64::NAN),
        ("1x", f64::NAN),
        ("Infinityx", f64::NAN),
        ("-0x1", f64::NAN),
        ("0b", f64::NAN),
        ("0b2", f64::NAN),
        ("0o10", 8.0),
        ("0x20000000000001", 9_007_199_254_740_992.0),
        ("0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF", u128::MAX as f64),
        ("+Infinity", f64::INFINITY),
    ] {
        assert_float(vm.string_numeric_value(&key(text)).unwrap(), expected, text);
        assert_float(
            vm.number_value(&JsValue::string(text)).unwrap(),
            expected,
            text,
        );
    }
    assert!(vm.string_numeric_value(&[49, 0xd800]).unwrap().is_nan());
    assert_eq!(
        vm.number_parser_radix(&JsValue::string("0x100000010"))
            .unwrap(),
        16
    );
    assert_eq!(
        vm.number_parser_radix(&JsValue::string("\u{85}16"))
            .unwrap(),
        0
    );
}

#[test]
fn numeric_scratch_is_admitted_released_and_charged_before_work_even_on_failure() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let before = vm.stats.owned_heap_bytes;
    let debt = vm.bytes_since_collection;
    let fuel = vm.job_fuel;
    assert_eq!(vm.parse_float_units(&key("123.5tail")).unwrap(), 123.5);
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bytes_since_collection, debt);
    assert!(vm.job_fuel - fuel >= 8 + 5 * 3);
    assert!(vm.stats.peak_heap_bytes >= before + 5);
    vm.limits.heap_bytes = before + 1;
    assert!(
        matches!(vm.parse_float_units(&key("123.5")), Err(JsError::Resource(message)) if message.contains("heap"))
    );
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert_eq!(vm.bytes_since_collection, debt);
    vm.limits.fuel = vm.job_fuel + 2;
    assert!(
        matches!(vm.parse_integer_units(&vec![48; 1024], 10), Err(JsError::Resource(message)) if message.contains("fuel"))
    );
    assert_eq!(vm.stats.owned_heap_bytes, before);
}

#[test]
fn parser_intrinsics_reject_malformed_normalized_arguments_and_do_not_coerce_ignored_values() {
    let mut vm = JsRuntime::new(JsLimits::default());
    assert!(matches!(
        parsed(&mut vm, "[[number.parseInt]]", vec![JsValue::Null]),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    assert!(matches!(
        parsed(&mut vm, "[[number.parseFloat]]", vec![JsValue::Null]),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    let object = vm.ordinary().unwrap();
    assert!(matches!(
        parsed(
            &mut vm,
            "[[number.parseInt]]",
            vec![JsValue::string("1"), object.clone()]
        ),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    assert_eq!(
        parsed(&mut vm, "parseFloat", vec![JsValue::string("42"), object]).unwrap(),
        42.0
    );
    assert_float(
        parsed(
            &mut vm,
            "parseInt",
            vec![JsValue::string(""), JsValue::Number(10.0)],
        )
        .unwrap(),
        f64::NAN,
        "empty input",
    );
    let symbol = JsValue::Symbol(JsSymbol::new(None));
    assert!(
        matches!(parsed(&mut vm, "parseInt", vec![JsValue::string(""), symbol]), Err(Fault::Native(error)) if error.name == "TypeError")
    );
}

#[test]
fn numeric_helpers_and_private_intrinsic_cache_survive_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let int = vm.number_parser_helper(true).unwrap();
    let float = vm.number_parser_helper(false).unwrap();
    let int_finish = vm.number_parser_intrinsic(0).unwrap();
    let float_finish = vm.number_parser_intrinsic(1).unwrap();
    vm.collect();
    for value in [int, float, int_finish, float_finish] {
        assert!(vm.get_object(id(value)).is_ok());
    }
    for program in &vm.programs {
        verify_js(program).unwrap();
    }
}

#[test]
fn public_small_parses_fit_bounded_work_and_long_scans_still_terminate() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.limits.fuel = vm.job_fuel + 128;
    let heap = vm.stats.owned_heap_bytes;
    for _ in 0..4 {
        assert_eq!(
            parsed(
                &mut vm,
                "parseInt",
                vec![JsValue::string("1Z!"), JsValue::Number(36.0)]
            )
            .unwrap(),
            71.0
        );
    }
    assert_eq!(vm.stats.owned_heap_bytes, heap);
    assert!(matches!(
        parsed(&mut vm, "parseInt", vec![JsValue::utf16(vec![48; 1024]), JsValue::Number(10.0)]),
        Err(Fault::Fatal(JsError::Resource(message))) if message.contains("fuel")
    ));
    assert_eq!(vm.stats.owned_heap_bytes, heap);
}
