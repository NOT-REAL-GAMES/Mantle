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

fn metadata(vm: &JsRuntime, function: u64, name: &str, length: f64) {
    for (key, value) in [
        ("name", JsValue::string(name)),
        ("length", JsValue::Number(length)),
    ] {
        let property = data(vm, function, key);
        assert_eq!(property.value, value);
        assert!(
            !property.accessor
                && !property.writable
                && !property.enumerable
                && property.configurable
        );
    }
}

#[test]
fn promise_constructor_prototype_and_global_have_intrinsic_descriptors() {
    let vm = JsRuntime::new(JsLimits::default());
    let constructor = vm.promise_constructor;
    assert_ne!(constructor, 0);
    assert_eq!(vm.get_global("Promise"), JsValue::Object(constructor));
    assert_eq!(
        vm.get_object(constructor).unwrap().prototype,
        Some(vm.function_prototype)
    );
    metadata(&vm, constructor, "Promise", 1.0);
    let prototype = data(&vm, constructor, "prototype");
    assert_eq!(prototype.value, JsValue::Object(vm.promise_prototype));
    assert!(!prototype.writable && !prototype.enumerable && !prototype.configurable);
    let back = data(&vm, vm.promise_prototype, "constructor");
    assert_eq!(back.value, JsValue::Object(constructor));
    assert!(back.writable && !back.enumerable && back.configurable);
    let global = data(&vm, vm.global_object, "Promise");
    assert!(global.writable && !global.enumerable && global.configurable);
    assert!(matches!(
        vm.get_object(vm.promise_prototype).unwrap().kind,
        ObjectKind::Ordinary
    ));
    assert!(!vm.is_callable(&JsValue::Object(vm.promise_prototype)));
}

#[test]
fn async_function_intrinsics_are_non_global_and_have_distinct_function_inheritance() {
    let vm = JsRuntime::new(JsLimits::default());
    assert_eq!(vm.get_global("AsyncFunction"), JsValue::Undefined);
    let constructor = vm.async_function_constructor;
    let prototype = vm.async_function_prototype;
    metadata(&vm, constructor, "AsyncFunction", 1.0);
    let intrinsic_function = data(&vm, vm.function_prototype, "constructor").value;
    assert_eq!(
        vm.get_object(constructor).unwrap().prototype,
        Some(object_id(&intrinsic_function))
    );
    assert_eq!(
        vm.get_object(prototype).unwrap().prototype,
        Some(vm.function_prototype)
    );
    assert!(matches!(
        vm.get_object(prototype).unwrap().kind,
        ObjectKind::Ordinary
    ));
    assert!(!vm.is_callable(&JsValue::Object(prototype)));
    let constructor_prototype = data(&vm, constructor, "prototype");
    assert_eq!(constructor_prototype.value, JsValue::Object(prototype));
    assert!(
        !constructor_prototype.writable
            && !constructor_prototype.enumerable
            && !constructor_prototype.configurable
    );
    let back = data(&vm, prototype, "constructor");
    assert_eq!(back.value, JsValue::Object(constructor));
    assert!(!back.writable && !back.enumerable && back.configurable);
    assert!(
        vm.own_descriptor(prototype, &pkey("prototype"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn promise_methods_have_exact_metadata_and_are_not_constructors() {
    let vm = JsRuntime::new(JsLimits::default());
    for (owner, method, length) in [
        (vm.promise_prototype, "then", 2.0),
        (vm.promise_prototype, "catch", 1.0),
        (vm.promise_prototype, "finally", 1.0),
        (vm.promise_constructor, "all", 1.0),
        (vm.promise_constructor, "allSettled", 1.0),
        (vm.promise_constructor, "any", 1.0),
        (vm.promise_constructor, "race", 1.0),
        (vm.promise_constructor, "resolve", 1.0),
        (vm.promise_constructor, "reject", 1.0),
        (vm.promise_constructor, "withResolvers", 0.0),
        (vm.promise_constructor, "try", 1.0),
    ] {
        let property = data(&vm, owner, method);
        assert!(property.writable && !property.enumerable && property.configurable);
        let id = object_id(&property.value);
        metadata(&vm, id, method, length);
        let ObjectKind::Builtin(name) = &vm.get_object(id).unwrap().kind else {
            panic!("expected builtin method")
        };
        assert!(!builtin_metadata::is_constructor(name));
        assert!(vm.own_descriptor(id, &pkey("prototype")).unwrap().is_none());
    }
}

#[test]
fn promise_species_getter_is_generic_and_does_not_construct() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let species = Key::Symbol(JsWellKnownSymbol::Species.symbol());
    let descriptor = vm
        .own_descriptor(vm.promise_constructor, &species)
        .unwrap()
        .unwrap();
    assert!(descriptor.accessor && !descriptor.enumerable && descriptor.configurable);
    assert!(descriptor.setter.is_none());
    let getter = descriptor.getter.unwrap();
    metadata(&vm, object_id(&getter), "get [Symbol.species]", 0.0);
    assert!(!builtin_metadata::is_constructor(
        "get Promise[Symbol.species]"
    ));
    let receiver = vm.ordinary().unwrap();
    for value in [receiver, JsValue::Null, JsValue::Number(17.0)] {
        vm.enqueue_call(getter.clone(), value.clone(), vec![])
            .unwrap();
        while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
        assert_eq!(vm.last_result(), &value);
    }
}

#[test]
fn promise_and_async_intrinsics_remain_rooted_after_global_and_backlink_mutation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let roots = [
        vm.promise_constructor,
        vm.promise_prototype,
        vm.async_function_constructor,
        vm.async_function_prototype,
    ];
    vm.define_global("Promise", JsValue::Undefined);
    vm.define_global("Function", JsValue::Null);
    // Remove the guest-writable/reconfigurable backlink; no local JsValue is a
    // GC root. The explicit realm roots must keep all intrinsic objects alive.
    vm.get_object_mut(vm.async_function_prototype)
        .unwrap()
        .properties
        .retain(|p| p.key != key("constructor"));
    vm.collect();
    for root in roots {
        assert!(vm.get_object(root).is_ok());
    }
    for (prototype, expected) in [
        (vm.promise_prototype, "Promise"),
        (vm.async_function_prototype, "AsyncFunction"),
    ] {
        let tag = vm
            .own_descriptor(
                prototype,
                &Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            )
            .unwrap()
            .unwrap();
        assert_eq!(tag.value, JsValue::string(expected));
        assert!(!tag.writable && !tag.enumerable && tag.configurable);
    }
}
