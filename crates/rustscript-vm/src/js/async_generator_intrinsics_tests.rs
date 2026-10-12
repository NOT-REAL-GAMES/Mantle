use super::*;

fn object_id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected intrinsic object")
    };
    *id
}
fn data(vm: &JsRuntime, object: u64, name: &str) -> Property {
    vm.own_descriptor(object, &pkey(name)).unwrap().unwrap()
}
fn metadata(vm: &JsRuntime, object: u64, name: &str, length: f64) {
    for (key, expected) in [
        ("name", JsValue::string(name)),
        ("length", JsValue::Number(length)),
    ] {
        let property = data(vm, object, key);
        assert_eq!(property.value, expected);
        assert!(
            !property.accessor
                && !property.writable
                && !property.enumerable
                && property.configurable
        );
    }
}

#[test]
fn async_generator_intrinsics_have_exact_distinct_prototype_links() {
    let vm = JsRuntime::new(JsLimits::default());
    let constructor = vm.async_generator_function_constructor;
    let function_prototype = vm.async_generator_function_prototype;
    let generator_prototype = vm.async_generator_prototype;
    assert_eq!(vm.get_global("AsyncGeneratorFunction"), JsValue::Undefined);
    assert_eq!(vm.get_global("AsyncIterator"), JsValue::Undefined);
    metadata(&vm, constructor, "AsyncGeneratorFunction", 1.0);
    let function = data(&vm, vm.function_prototype, "constructor").value;
    for (object, prototype) in [
        (constructor, object_id(&function)),
        (function_prototype, vm.function_prototype),
        (generator_prototype, vm.async_iterator_prototype),
        (
            vm.async_from_sync_iterator_prototype,
            vm.async_iterator_prototype,
        ),
        (vm.async_iterator_prototype, vm.object_prototype),
    ] {
        assert_eq!(vm.get_object(object).unwrap().prototype, Some(prototype));
    }
    for object in [
        function_prototype,
        generator_prototype,
        vm.async_iterator_prototype,
        vm.async_from_sync_iterator_prototype,
    ] {
        assert!(!vm.is_callable(&JsValue::Object(object)));
        assert!(matches!(
            vm.get_object(object).unwrap().kind,
            ObjectKind::Ordinary
        ));
    }
    let property = data(&vm, constructor, "prototype");
    assert_eq!(property.value, JsValue::Object(function_prototype));
    assert!(!property.writable && !property.enumerable && !property.configurable);
    for (object, key, value) in [
        (function_prototype, "constructor", constructor),
        (function_prototype, "prototype", generator_prototype),
        (generator_prototype, "constructor", function_prototype),
    ] {
        let property = data(&vm, object, key);
        assert_eq!(property.value, JsValue::Object(value));
        assert!(!property.writable && !property.enumerable && property.configurable);
    }
}

#[test]
fn async_generator_and_adapter_methods_have_metadata_and_no_construct_capability() {
    let vm = JsRuntime::new(JsLimits::default());
    for object in [
        vm.async_generator_prototype,
        vm.async_from_sync_iterator_prototype,
    ] {
        for name in ["next", "return", "throw"] {
            let property = data(&vm, object, name);
            assert!(property.writable && !property.enumerable && property.configurable);
            let method = object_id(&property.value);
            metadata(&vm, method, name, 1.0);
            let ObjectKind::Builtin(name) = &vm.get_object(method).unwrap().kind else {
                panic!("expected builtin")
            };
            assert!(!builtin_metadata::is_constructor(name));
            assert!(
                vm.own_descriptor(method, &pkey("prototype"))
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[test]
fn async_iterator_identity_is_generic_and_inherited_by_both_protocols() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let key = Key::Symbol(JsWellKnownSymbol::AsyncIterator.symbol());
    let property = vm
        .own_descriptor(vm.async_iterator_prototype, &key)
        .unwrap()
        .unwrap();
    assert!(property.writable && !property.enumerable && property.configurable);
    metadata(
        &vm,
        object_id(&property.value),
        "[Symbol.asyncIterator]",
        0.0,
    );
    assert!(!builtin_metadata::is_constructor("[[asyncIterator.self]]"));
    for prototype in [
        vm.async_generator_prototype,
        vm.async_from_sync_iterator_prototype,
    ] {
        assert!(vm.own_descriptor(prototype, &key).unwrap().is_none());
        assert_eq!(
            vm.descriptor(prototype, &key).unwrap().unwrap().value,
            property.value
        );
    }
    let receiver = vm.ordinary().unwrap();
    for value in [receiver, JsValue::Null, JsValue::Number(7.0)] {
        vm.enqueue_call(property.value.clone(), value.clone(), vec![])
            .unwrap();
        while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
        assert_eq!(vm.last_result(), &value);
    }
}

#[test]
fn async_generator_tags_are_present_but_adapter_has_no_invented_tag() {
    let vm = JsRuntime::new(JsLimits::default());
    let key = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
    for (object, tag) in [
        (
            vm.async_generator_function_prototype,
            "AsyncGeneratorFunction",
        ),
        (vm.async_generator_prototype, "AsyncGenerator"),
    ] {
        let property = vm.own_descriptor(object, &key).unwrap().unwrap();
        assert_eq!(property.value, JsValue::string(tag));
        assert!(!property.writable && !property.enumerable && property.configurable);
    }
    assert!(
        vm.own_descriptor(vm.async_iterator_prototype, &key)
            .unwrap()
            .is_none()
    );
    assert!(
        vm.own_descriptor(vm.async_from_sync_iterator_prototype, &key)
            .unwrap()
            .is_none()
    );
}

#[test]
fn realm_roots_keep_async_intrinsics_after_guest_backlink_changes() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let roots = [
        vm.async_generator_function_constructor,
        vm.async_generator_function_prototype,
        vm.async_generator_prototype,
        vm.async_iterator_prototype,
        vm.async_from_sync_iterator_prototype,
    ];
    vm.define_global("Function", JsValue::Null);
    vm.define_global("Promise", JsValue::Undefined);
    for object in [
        vm.async_generator_function_prototype,
        vm.async_generator_prototype,
    ] {
        vm.get_object_mut(object)
            .unwrap()
            .properties
            .retain(|p| p.key != key("constructor"));
    }
    vm.collect();
    for root in roots {
        assert!(vm.get_object(root).is_ok());
    }
}
