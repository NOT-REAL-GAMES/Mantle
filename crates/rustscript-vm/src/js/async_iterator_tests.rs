use super::*;

fn native(vm: &mut JsRuntime, operation: u8, args: Vec<JsValue>) -> ResultValue {
    let mut input = vec![JsValue::Number(f64::from(operation))];
    input.extend(args);
    match vm.call_async_iterator_builtin(
        "[[asyncIterator]]",
        JsValue::Undefined,
        input,
        None,
        &mut JsEmptyHost,
    )? {
        InvocationResult::Value(value) => Ok(value),
        InvocationResult::Frame => panic!("private state operation must be immediate"),
    }
}
fn record(vm: &mut JsRuntime, iterator: JsValue, next: JsValue) -> JsValue {
    native(vm, 2, vec![iterator, next]).unwrap()
}

#[test]
fn all_async_iterator_helpers_verify_and_cache_without_duplicate_programs() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for operation in ["get", "step", "close", "next", "return", "throw"] {
        let helper = vm.async_iterator_helper(operation).unwrap();
        let count = vm.programs.len();
        assert_eq!(vm.async_iterator_helper(operation).unwrap(), helper);
        assert_eq!(vm.programs.len(), count);
        let ObjectKind::Function {
            program, function, ..
        } = &vm.get_object(id(&helper).unwrap()).unwrap().kind
        else {
            panic!("helper")
        };
        let definition = &vm.programs[*program as usize].functions[*function as usize];
        assert_eq!(
            definition.async_function,
            matches!(operation, "next" | "return" | "throw")
        );
    }
    let intrinsic = vm.async_iterator_native().unwrap();
    vm.collect();
    assert!(vm.get_object(id(&intrinsic).unwrap()).is_ok());
}

#[test]
fn adapter_alone_roots_record_iterator_and_cached_next_across_collection() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let iterator = vm.ordinary().unwrap();
    let next = vm.builtin("ArrayIterator.prototype.next").unwrap();
    let record = record(&mut vm, iterator.clone(), next.clone());
    let adapter = native(&mut vm, 3, vec![record.clone()]).unwrap();
    vm.define_global("adapterRoot", adapter.clone());
    vm.collect();
    for value in [&adapter, &record, &iterator, &next] {
        assert!(vm.get_object(id(value).unwrap()).is_ok());
    }
    assert_eq!(native(&mut vm, 4, vec![adapter]).unwrap(), record);
    vm.define_global("adapterRoot", JsValue::Undefined);
    vm.collect();
    assert!(vm.get_object(id(&record).unwrap()).is_err());
}

#[test]
fn close_snapshot_cannot_consume_or_overwrite_reusable_adapter_record() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let iterator = vm.ordinary().unwrap();
    let next = vm.builtin("ArrayIterator.prototype.next").unwrap();
    let record = record(&mut vm, iterator.clone(), next.clone());
    let snapshot = native(&mut vm, 8, vec![record.clone()]).unwrap();
    assert_ne!(record, snapshot);
    vm.store_iterator_value(&snapshot, true, JsValue::Undefined)
        .unwrap();
    let original = vm.record(&record).unwrap();
    assert!(!original.done && !original.has_value);
    assert_eq!(original.iterator, iterator);
    assert_eq!(original.next, next);
    assert!(vm.record(&snapshot).unwrap().done);
}

#[test]
fn native_name_copy_is_admitted_before_clone_without_advancing_record() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let iterator = vm.ordinary().unwrap();
    let record = record(&mut vm, iterator, JsValue::HostFunction("x".repeat(8192)));
    let before = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = before + 64;
    assert!(matches!(
        vm.async_record_read(&record, 2),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    let state = vm.record(&record).unwrap();
    assert!(!state.done && !state.has_value);
    assert!(matches!(&state.next,JsValue::HostFunction(name) if name.len()==8192));
}

#[test]
fn get_method_uses_real_callability_and_exact_nullish_values() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let html_dda = vm.create_is_html_dda().unwrap();
    assert_eq!(
        native(&mut vm, 1, vec![html_dda.clone()]).unwrap(),
        html_dda
    );
    for absent in [JsValue::Null, JsValue::Undefined] {
        assert_eq!(
            native(&mut vm, 1, vec![absent]).unwrap(),
            JsValue::Undefined
        );
    }
    for invalid in [
        JsValue::Boolean(false),
        JsValue::Number(0.0),
        JsValue::string(""),
    ] {
        assert!(matches!(
            native(&mut vm, 1, vec![invalid]),
            Err(Fault::Native(_))
        ));
    }
}
