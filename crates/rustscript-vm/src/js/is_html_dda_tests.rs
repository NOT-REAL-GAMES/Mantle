use super::*;
use JsInstruction as I;

fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object")
    };
    *id
}
fn call(
    vm: &mut JsRuntime,
    callee: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, this, args)?;
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result.clone())
}
fn method(vm: &JsRuntime, prototype: u64, name: &str) -> JsValue {
    vm.descriptor(prototype, &pkey(name))
        .unwrap()
        .unwrap()
        .value
}

#[test]
fn host_brand_has_separate_observable_type_and_internal_capabilities() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.create_is_html_dda().unwrap();
    assert!(!value.is_truthy());
    assert_eq!(value.type_of(), "undefined");
    assert_eq!(vm.type_of(&value), "undefined");
    assert!(is_object(&value));
    assert!(!is_object(&JsValue::Null));
    assert!(vm.is_callable(&value));
    assert!(!vm.array_from_is_constructor(value.clone()).unwrap());
    assert!(matches!(
        vm.get_object(id(&value)).unwrap().kind,
        ObjectKind::IsHtmlDda
    ));
    assert!(vm.get_object(id(&value) & !IS_HTML_DDA_BIT).is_err());
    let ordinary = vm.ordinary().unwrap();
    assert!(ordinary.is_truthy());
    assert_eq!(vm.type_of(&ordinary), "object");
    assert!(!vm.is_callable(&ordinary));
    let root = vm.retain(value.clone());
    let callable = vm
        .save_helper(
            "[[DdaCallableTest]]".into(),
            vec!["value".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "value".into(),
                },
                I::Unary {
                    dst: 0,
                    op: JsUnaryOp::IsCallable,
                    value: 0,
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    assert_eq!(
        call(&mut vm, callable, JsValue::Undefined, vec![value.clone()]).unwrap(),
        JsValue::Boolean(true)
    );
    let object = vm
        .save_helper(
            "[[DdaObjectTest]]".into(),
            vec!["value".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "value".into(),
                },
                I::Unary {
                    dst: 0,
                    op: JsUnaryOp::IsObject,
                    value: 0,
                },
                I::Return { value: 0 },
            ],
            1,
        )
        .unwrap();
    assert_eq!(
        call(&mut vm, object, JsValue::Undefined, vec![value]).unwrap(),
        JsValue::Boolean(true)
    );
    vm.release(root);
}

#[test]
fn host_call_uses_actual_argument_presence_and_never_coerces() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.create_is_html_dda().unwrap();
    let root = vm.retain(value.clone());
    let poison = vm.ordinary().unwrap();
    let thrower = vm.builtin("ThrowTypeError").unwrap();
    vm.define_accessor(id(&poison), pkey("toString"), Some(thrower), None)
        .unwrap();
    let poison_root = vm.retain(poison.clone());
    for (args, expected) in [
        (vec![], JsValue::Null),
        (vec![JsValue::string("")], JsValue::Null),
        (vec![JsValue::string(""), poison.clone()], JsValue::Null),
        (vec![JsValue::Undefined], JsValue::Undefined),
        (vec![JsValue::Null], JsValue::Undefined),
        (vec![JsValue::string("x")], JsValue::Undefined),
        (vec![JsValue::utf16(vec![0xd800])], JsValue::Undefined),
        (vec![poison], JsValue::Undefined),
    ] {
        assert_eq!(
            call(&mut vm, value.clone(), JsValue::Undefined, args).unwrap(),
            expected
        );
    }
    assert_eq!(vm.unsupported_operations(), 0);
    assert!(
        matches!(vm.invoke(value, JsValue::Undefined, vec![], None, true, &mut JsEmptyHost), Err(Fault::Native(error)) if error.name == "TypeError")
    );
    vm.release(poison_root);
    vm.release(root);
}

#[test]
fn loose_nullish_comparison_does_not_convert_and_identity_is_ordinary() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.create_is_html_dda().unwrap();
    let other = vm.create_is_html_dda().unwrap();
    let thrower = vm.builtin("ThrowTypeError").unwrap();
    vm.own_set(
        id(&value),
        Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
        thrower,
    )
    .unwrap();
    for nullish in [JsValue::Undefined, JsValue::Null] {
        assert!(vm.loose_equal(&value, &nullish).unwrap());
        assert!(vm.loose_equal(&nullish, &value).unwrap());
        assert!(!strict_equal(&value, &nullish));
    }
    assert!(vm.loose_equal(&value, &value).unwrap());
    assert!(!vm.loose_equal(&value, &other).unwrap());
    assert!(strict_equal(&value, &value));
    assert!(!strict_equal(&value, &other));
}

#[test]
fn ordinary_conversion_calls_host_brand_and_rejects_it_as_a_primitive_result() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.create_is_html_dda().unwrap();
    let root = vm.retain(value.clone());
    let primitive = vm.primitive_function().unwrap();
    let ordinary = vm.ordinary().unwrap();
    vm.own_set(id(&ordinary), pkey("valueOf"), value.clone())
        .unwrap();
    assert_eq!(
        call(
            &mut vm,
            primitive.clone(),
            JsValue::Undefined,
            vec![ordinary, JsValue::string("number")]
        )
        .unwrap(),
        JsValue::Null
    );
    let return_object = vm
        .save_helper(
            "[[DdaReturnObject]]".into(),
            vec!["hint".into()],
            vec![I::This { dst: 0 }, I::Return { value: 0 }],
            1,
        )
        .unwrap();
    vm.own_set(
        id(&value),
        Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
        return_object,
    )
    .unwrap();
    assert!(matches!(
        call(
            &mut vm,
            primitive,
            JsValue::Undefined,
            vec![value, JsValue::string("number")]
        ),
        Err(JsError::Exception { .. })
    ));
    vm.release(root);
}

#[test]
fn native_function_tag_and_bound_wrapper_use_actual_callability() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.create_is_html_dda().unwrap();
    let root = vm.retain(value.clone());
    let string = method(&vm, vm.function_prototype, "toString");
    assert_eq!(
        call(&mut vm, string, value.clone(), vec![]).unwrap(),
        JsValue::string("function () { [native code] }")
    );
    let tag = method(&vm, vm.object_prototype, "toString");
    assert_eq!(
        call(&mut vm, tag, value.clone(), vec![]).unwrap(),
        JsValue::string("[object Function]")
    );
    let bind = method(&vm, vm.function_prototype, "bind");
    let bound = call(&mut vm, bind, value, vec![JsValue::Undefined]).unwrap();
    assert!(bound.is_truthy());
    assert_eq!(id(&bound) & IS_HTML_DDA_BIT, 0);
    assert_eq!(vm.type_of(&bound), "function");
    assert!(vm.is_callable(&bound));
    assert!(!vm.array_from_is_constructor(bound.clone()).unwrap());
    assert_eq!(
        call(&mut vm, bound, JsValue::Undefined, vec![]).unwrap(),
        JsValue::Null
    );
    vm.release(root);
}

#[test]
fn full_identity_survives_prototype_and_property_gc_edges_without_aliases() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.create_is_html_dda().unwrap();
    let child = vm.ordinary().unwrap();
    let text: Arc<[u16]> = vec![0xd800; 256].into();
    let weak = Arc::downgrade(&text);
    vm.own_set(id(&child), pkey("payload"), JsValue::String(text))
        .unwrap();
    vm.own_set(id(&value), pkey("child"), child.clone())
        .unwrap();
    for n in 0..5 {
        vm.own_set(
            id(&value),
            pkey(&format!("p{n}")),
            JsValue::Number(f64::from(n)),
        )
        .unwrap();
    }
    let carrier = vm.object(ObjectKind::Ordinary, Some(id(&value))).unwrap();
    let root = vm.retain(carrier.clone());
    vm.collect();
    assert_eq!(
        vm.get_object(id(&carrier)).unwrap().prototype,
        Some(id(&value))
    );
    assert_eq!(
        vm.descriptor(id(&carrier), &pkey("child"))
            .unwrap()
            .unwrap()
            .value,
        child
    );
    assert!(vm.is_callable(&value));
    assert!(!value.is_truthy());
    assert!(weak.upgrade().is_some());
    assert!(vm.get_object(id(&value) & !IS_HTML_DDA_BIT).is_err());
    let accounted = vm.stats.owned_heap_bytes;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, accounted);
    vm.release(root);
    vm.collect();
    assert!(vm.get_object(id(&value)).is_err());
    assert!(vm.get_object(id(&child)).is_err());
    assert!(weak.upgrade().is_none());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn direct_creation_heap_failure_admits_no_object_or_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    assert!(
        vm.deferred_fault.is_none(),
        "initialization must have succeeded"
    );
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    let count = vm.heap.keys().count();
    let next = vm.next_id;
    let limit = vm.limits.heap_bytes;
    vm.limits.heap_bytes = before + 1;
    assert!(
        matches!(vm.create_is_html_dda(), Err(JsError::Resource(message)) if message.contains("heap"))
    );
    assert_eq!(vm.heap.keys().count(), count);
    assert_eq!(vm.next_id, next);
    vm.limits.heap_bytes = limit;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, before);
    let value = vm.create_is_html_dda().unwrap();
    assert!(vm.is_callable(&value));
}

#[test]
fn realm_namespace_never_wraps_into_brand_and_foreign_handles_are_not_callable() {
    assert_eq!(next_realm_namespace(0), None);
    assert_eq!(next_realm_namespace(1), Some(2));
    assert_eq!(next_realm_namespace((1 << 31) - 1), Some(1 << 31));
    assert_eq!(next_realm_namespace(1 << 31), None);
    assert_eq!(next_realm_namespace(u64::MAX), None);
    assert_eq!(((1u64 << 31) - 1) << 32 & IS_HTML_DDA_BIT, 0);
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut other = JsRuntime::new(JsLimits::default());
    let local = vm.create_is_html_dda().unwrap();
    let foreign = other.create_is_html_dda().unwrap();
    assert_ne!(local, foreign);
    assert!(other.is_callable(&foreign));
    assert!(!vm.is_callable(&foreign));
    assert!(
        vm.invoke(
            foreign,
            JsValue::Undefined,
            vec![],
            None,
            false,
            &mut JsEmptyHost
        )
        .is_err()
    );
    let ordinary = vm.ordinary().unwrap();
    let manufactured = JsValue::Object(id(&ordinary) | IS_HTML_DDA_BIT);
    assert!(!vm.is_callable(&manufactured));
    assert!(
        vm.invoke(
            manufactured,
            JsValue::Undefined,
            vec![],
            None,
            false,
            &mut JsEmptyHost
        )
        .is_err()
    );
}

#[test]
fn assign_copies_branded_source_properties_and_invokes_its_accessor() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.create_is_html_dda().unwrap();
    vm.own_set(id(&source), pkey("x"), JsValue::Number(42.0))
        .unwrap();
    vm.define_accessor(id(&source), pkey("y"), Some(source.clone()), None)
        .unwrap();
    let target = vm.ordinary().unwrap();
    let assign = vm.builtin("Object.assign").unwrap();
    let result = call(
        &mut vm,
        assign,
        JsValue::Undefined,
        vec![target.clone(), JsValue::Null, source, JsValue::Undefined],
    )
    .unwrap();
    assert_eq!(result, target);
    assert_eq!(
        vm.own_descriptor(id(&result), &pkey("x"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::Number(42.0)
    );
    assert_eq!(
        vm.own_descriptor(id(&result), &pkey("y"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::Null
    );
}
