use super::*;
use JsInstruction as I;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object required")
    };
    *id
}
fn big() -> JsValue {
    JsValue::BigInt(JsBigInt::from_normalized_parts(false, vec![0, 0, 1]))
}
fn call(
    vm: &mut JsRuntime,
    name: &str,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    let callee = vm.builtin(name)?;
    vm.enqueue_call(callee, JsValue::Undefined, args)?;
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
#[derive(Default)]
struct JsonHost {
    calls: Vec<String>,
}
impl JsHost for JsonHost {
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        self.calls.push(name.into());
        match name {
            "getToJSON" => {
                assert_eq!(this, &big());
                assert!(args.is_empty());
                Ok(JsValue::HostFunction("toJSON".into()))
            }
            "toJSON" => {
                assert_eq!(this, &big());
                assert_eq!(args, &[JsValue::string("")]);
                Ok(JsValue::Number(7.0))
            }
            "replacer" => {
                assert!(matches!(this, JsValue::Object(_)));
                assert_eq!(args, &[JsValue::string(""), JsValue::Number(7.0)]);
                Ok(JsValue::string("done"))
            }
            "omit" => {
                assert_eq!(args[1], big());
                Ok(JsValue::Undefined)
            }
            "reviver" => Ok(big()),
            _ => panic!("unexpected conversion callback: {name}"),
        }
    }
}

#[test]
fn primitive_bigint_tojson_get_and_call_precede_replacer_with_original_receiver() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.define_accessor(
        vm.bigint_prototype,
        pkey("toJSON"),
        Some(JsValue::HostFunction("getToJSON".into())),
        None,
    )
    .unwrap();
    let mut host = JsonHost::default();
    let result = call(
        &mut vm,
        "JSON.stringify",
        vec![big(), JsValue::HostFunction("replacer".into())],
        &mut host,
    )
    .unwrap();
    assert_eq!(result, JsValue::string("\"done\""));
    assert_eq!(host.calls, ["getToJSON", "toJSON", "replacer"]);
}

#[test]
fn boxed_bigint_unboxes_without_custom_conversion_and_unhandled_primitive_throws() {
    for boxed in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let value = if boxed {
            let value = vm.box_value(big()).unwrap();
            for name in [
                pkey("valueOf"),
                pkey("toString"),
                super::super::Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
            ] {
                vm.own_set(
                    oid(&value),
                    name,
                    JsValue::HostFunction("must not call".into()),
                )
                .unwrap();
            }
            value
        } else {
            big()
        };
        let mut host = JsonHost::default();
        let error = call(&mut vm, "JSON.stringify", vec![value], &mut host).unwrap_err();
        assert!(vm.describe_error(&error).contains("TypeError"));
        assert!(host.calls.is_empty());
        assert_eq!(vm.unsupported_operations(), 0);
    }
}

#[test]
fn replacer_can_omit_bigint_before_the_typeerror_checkpoint() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut host = JsonHost::default();
    assert_eq!(
        call(
            &mut vm,
            "JSON.stringify",
            vec![big(), JsValue::HostFunction("omit".into())],
            &mut host
        )
        .unwrap(),
        JsValue::Undefined
    );
    assert_eq!(host.calls, ["omit"]);
}

#[test]
fn parse_uses_yielding_tostring_for_large_bigint_and_reviver_may_return_bigint() {
    let mut vm = JsRuntime::new(JsLimits::default());
    assert_eq!(
        call(&mut vm, "JSON.parse", vec![big()], &mut JsEmptyHost).unwrap(),
        JsValue::Number(18446744073709551616.0)
    );
    let mut host = JsonHost::default();
    assert_eq!(
        call(
            &mut vm,
            "JSON.parse",
            vec![
                JsValue::string("0"),
                JsValue::HostFunction("reviver".into())
            ],
            &mut host
        )
        .unwrap(),
        big()
    );
    assert_eq!(host.calls, ["reviver"]);
}

#[test]
fn reflected_number_constructor_accepts_bigint_without_loosening_abstract_tonumber() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let helper = vm
        .save_helper(
            "test:bigintNumberConstruct".into(),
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
    let ctor = vm.get_global("Number");
    vm.enqueue_call(helper, JsValue::Undefined, vec![ctor, big()])
        .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    let result = vm.last_result().clone();
    assert!(
        matches!(&vm.get_object(oid(&result)).unwrap().kind, ObjectKind::Boxed(JsValue::Number(n)) if *n == 18446744073709551616.0)
    );
    assert!(
        matches!(vm.number_value(&big()), Err(Fault::Native(error)) if error.name == "TypeError")
    );
}

#[test]
fn boxed_bigint_uses_intrinsic_fallback_but_custom_ordinary_conversion_is_guarded() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.box_value(big()).unwrap();
    assert_eq!(vm.primitive(&value).unwrap(), big());
    vm.own_set(
        oid(&value),
        pkey("valueOf"),
        JsValue::HostFunction("custom".into()),
    )
    .unwrap();
    assert!(
        matches!(vm.primitive(&value), Err(Fault::Native(error)) if error.name == "UnsupportedError")
    );
}

#[test]
fn object_is_compares_large_distinct_integer_allocations_without_number_rounding() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let integer = |low| {
        let mut limbs = vec![u32::MAX; 2048];
        limbs[0] = low;
        JsValue::BigInt(JsBigInt::from_normalized_parts(false, limbs))
    };
    for (right, expected) in [
        (integer(7), true),
        (integer(8), false),
        (JsValue::Number(f64::INFINITY), false),
    ] {
        assert_eq!(
            call(
                &mut vm,
                "Object.is",
                vec![integer(7), right],
                &mut JsEmptyHost
            )
            .unwrap(),
            JsValue::Boolean(expected)
        );
    }
}

#[test]
fn readonly_bigint_descriptor_comparison_is_metered_before_any_definition() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let integer = || JsValue::BigInt(JsBigInt::from_normalized_parts(false, vec![u32::MAX; 4096]));
    let target = vm.ordinary().unwrap();
    vm.own_set(oid(&target), pkey("x"), integer()).unwrap();
    let property = vm
        .get_object_mut(oid(&target))
        .unwrap()
        .properties
        .last_mut()
        .unwrap();
    property.writable = false;
    property.configurable = false;
    let descriptor = vm.ordinary().unwrap();
    vm.own_set(oid(&descriptor), pkey("value"), integer())
        .unwrap();
    vm.limits.fuel = vm.job_fuel + 128;
    assert!(matches!(
        vm.define_descriptor_result(
            target.clone(),
            pkey("x"),
            descriptor.clone(),
            &mut JsEmptyHost
        ),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    vm.limits.fuel = JsLimits::default().fuel;
    let before = vm.job_fuel;
    assert!(
        vm.define_descriptor_result(target.clone(), pkey("x"), descriptor, &mut JsEmptyHost)
            .unwrap()
    );
    assert!(vm.job_fuel - before >= 4096);
    let property = vm
        .own_descriptor(oid(&target), &pkey("x"))
        .unwrap()
        .unwrap();
    assert_eq!(property.value, integer());
    assert!(!property.writable && !property.configurable);
}

#[test]
fn bigint_construct_capability_allows_newtarget_but_own_construction_rejects_before_hooks() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let bigint = vm.get_global("BigInt");
    assert!(vm.array_from_is_constructor(bigint.clone()).unwrap());
    let object = vm.get_global("Object");
    let empty = vm.array(vec![]).unwrap();
    let ordinary = call(
        &mut vm,
        "Reflect.construct",
        vec![object, empty, bigint.clone()],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(
        vm.get_object(oid(&ordinary)).unwrap().prototype,
        Some(vm.bigint_prototype)
    );
    let target = vm.get_global("Number");
    let new_target = vm
        .object(
            ObjectKind::Bound {
                target,
                this: JsValue::Undefined,
                args: vec![],
            },
            Some(vm.function_prototype),
        )
        .unwrap();
    vm.define_accessor(
        oid(&new_target),
        pkey("prototype"),
        Some(JsValue::HostFunction("must not read prototype".into())),
        None,
    )
    .unwrap();
    let value = vm.ordinary().unwrap();
    vm.own_set(
        oid(&value),
        pkey("valueOf"),
        JsValue::HostFunction("must not convert".into()),
    )
    .unwrap();
    let arguments = vm.array(vec![Some(value)]).unwrap();
    let mut host = JsonHost::default();
    let error = call(
        &mut vm,
        "Reflect.construct",
        vec![bigint, arguments, new_target],
        &mut host,
    )
    .unwrap_err();
    assert!(vm.describe_error(&error).contains("TypeError"));
    assert!(host.calls.is_empty());
}
