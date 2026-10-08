use super::*;

fn run(vm: &mut JsRuntime, callee: JsValue, this: JsValue, args: Vec<JsValue>) -> JsValue {
    vm.enqueue_call(callee, this, args).unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    vm.last_result().clone()
}

fn numeric_view(vm: &mut JsRuntime) -> JsValue {
    let helper = vm
        .save_helper(
            "test:integer-normalization-view".into(),
            vec!["constructor".into()],
            vec![
                JsInstruction::GetName {
                    dst: 0,
                    name: "constructor".into(),
                },
                JsInstruction::Constant {
                    dst: 1,
                    value: JsConstant::Number(2.0),
                },
                JsInstruction::Construct {
                    dst: 2,
                    callee: 0,
                    args: vec![1],
                },
                JsInstruction::Return { value: 2 },
            ],
            3,
        )
        .unwrap();
    let constructor = vm.get_global("Float64Array");
    let value = run(vm, helper, JsValue::Undefined, vec![constructor]);
    let JsValue::Object(id) = value else {
        panic!("expected typed-array object")
    };
    vm.typed_write_number(id, 0.0, 42.0).unwrap();
    vm.typed_write_number(id, 1.0, 17.0).unwrap();
    vm.retain(value.clone());
    value
}

#[test]
fn mathematical_integer_conversion_has_no_negative_zero_and_keeps_infinities() {
    for input in [-0.5, -0.999, -f64::from_bits(1), -0.0, 0.0, 0.5, f64::NAN] {
        assert_eq!(
            to_integer_or_infinity(input).to_bits(),
            0.0f64.to_bits(),
            "{input:?}"
        );
    }
    for (input, expected) in [
        (-1.5, -1.0),
        (1.5, 1.0),
        (-42.99, -42.0),
        (42.99, 42.0),
        (f64::NEG_INFINITY, f64::NEG_INFINITY),
        (f64::INFINITY, f64::INFINITY),
    ] {
        assert_eq!(to_integer_or_infinity(input), expected);
    }
}

#[test]
fn typed_with_normalizes_fractional_index_without_normalizing_replacement_value() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = numeric_view(&mut vm);
    let with = vm.builtin("TypedArray.prototype.with").unwrap();
    vm.retain(with.clone());
    for index in [-0.5, -0.999, -f64::from_bits(1), -0.0, f64::NAN] {
        let result = run(
            &mut vm,
            with.clone(),
            source.clone(),
            vec![JsValue::Number(index), JsValue::Number(-0.0)],
        );
        let JsValue::Object(id) = result else {
            panic!("expected typed-array result")
        };
        let view = vm.typed_view(id).unwrap().unwrap();
        assert_eq!(
            vm.typed_read(view, 0).unwrap().to_bits(),
            (-0.0f64).to_bits()
        );
        assert_eq!(vm.typed_read(view, 1).unwrap(), 17.0);
    }
}

#[test]
fn typed_and_generic_array_search_results_observe_positive_zero() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let typed = numeric_view(&mut vm);
    let generic = vm.ordinary().unwrap();
    let JsValue::Object(id) = generic else {
        panic!("expected ordinary object")
    };
    vm.own_set(id, pkey("length"), JsValue::Number(2.0))
        .unwrap();
    vm.own_set(id, pkey("0"), JsValue::Number(42.0)).unwrap();
    vm.own_set(id, pkey("1"), JsValue::Number(17.0)).unwrap();
    vm.retain(generic.clone());
    for (prefix, receiver) in [("TypedArray", typed), ("Array", generic)] {
        for method in ["indexOf", "lastIndexOf"] {
            let function = vm.builtin(&format!("{prefix}.prototype.{method}")).unwrap();
            vm.retain(function.clone());
            for index in [-0.5, -0.999, -f64::from_bits(1), -0.0, f64::NAN] {
                let result = run(
                    &mut vm,
                    function.clone(),
                    receiver.clone(),
                    vec![JsValue::Number(42.0), JsValue::Number(index)],
                );
                let JsValue::Number(index) = result else {
                    panic!("expected search result")
                };
                assert_eq!(index.to_bits(), 0.0f64.to_bits(), "{prefix}.{method}");
            }
        }
    }
}
