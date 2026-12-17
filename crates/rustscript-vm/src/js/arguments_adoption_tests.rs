use super::*;

fn list_id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("expected object")
    };
    *id
}
fn finish(vm: &mut JsRuntime) -> Result<JsValue, JsError> {
    while vm.run(&mut JsEmptyHost)? == JsRunResult::Yielded {}
    Ok(vm.last_result().clone())
}
fn bound(vm: &mut JsRuntime, target: JsValue, this: JsValue, args: Vec<JsValue>) -> JsValue {
    vm.object(
        ObjectKind::Bound { target, this, args },
        Some(vm.function_prototype),
    )
    .unwrap()
}

#[test]
fn exact_fixed_copy_receipt_moves_same_buffer_and_preserves_gc_payloads() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = vm.ordinary().unwrap();
    let id = list_id(&object);
    let symbol = JsValue::Symbol(JsSymbol::new(Some(Arc::from(vec![0xD800; 1024]))));
    let text = JsValue::utf16(vec![0xDC00; 8192]);
    let input = vm
        .copy_arguments(&[object, symbol.clone(), text.clone()])
        .unwrap();
    let pointer = input.as_ptr();
    let bytes = input.capacity() * std::mem::size_of::<JsValue>();
    let list = vm.arguments_adopt(input).unwrap();
    assert_eq!(vm.argument_list(&list).unwrap().values.as_ptr(), pointer);
    assert!(vm.argument_list(&list).unwrap().heap_bytes() > bytes + 16_384);
    assert!(
        vm.argument_scratch
            .iter()
            .all(|entry| entry.bytes == 0 && entry.debt == 0)
    );
    vm.release_argument_scratch().unwrap();
    let root = vm.retain(list.clone());
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert!(vm.get_object(id).is_ok());
    assert_eq!(vm.arguments_value(&list, 1).unwrap(), symbol);
    assert_eq!(vm.arguments_value(&list, 2).unwrap(), text);
    vm.release(root);
    vm.collect();
    assert!(vm.get_object(id).is_err());
}

#[test]
fn heap_list_receipt_after_collection_has_no_invented_allocation_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let source = vm.arguments_new().unwrap();
    vm.arguments_append(&source, JsValue::utf16(vec![65; 4096]))
        .unwrap();
    let root = vm.retain(source.clone());
    vm.collect();
    assert_eq!(vm.bytes_since_collection, 0);
    let pointer = vm.argument_list(&source).unwrap().values.as_ptr();
    let moved = vm.arguments_take_for_call(&source).unwrap();
    assert_eq!(vm.argument_scratch.last().unwrap().debt, 0);
    let target = vm.arguments_adopt(moved).unwrap();
    assert_eq!(vm.argument_list(&target).unwrap().values.as_ptr(), pointer);
    vm.release_argument_scratch().unwrap();
    vm.release(root);
    vm.retain(target.clone());
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert_eq!(vm.arguments_length(&target).unwrap(), 1);
    vm.arguments_drop(&target).unwrap();
    let ObjectKind::ArgumentList(state) = &vm.get_object(list_id(&target)).unwrap().kind else {
        panic!("wrong brand")
    };
    assert_eq!(state.heap_bytes(), std::mem::size_of::<ArgumentList>());
}

#[test]
fn nested_bound_receipt_transfers_payload_once_and_leaves_old_capacity_for_release() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.builtin("TypedArray.of").unwrap();
    let receiver = vm.get_global("Uint8Array");
    let inner = bound(
        &mut vm,
        target,
        receiver.clone(),
        vec![JsValue::string("1")],
    );
    let outer = bound(
        &mut vm,
        inner,
        JsValue::Undefined,
        vec![JsValue::string("2")],
    );
    let supplied = vm.copy_arguments(&[JsValue::string("3")]).unwrap();
    let (_, this, merged, _) = vm
        .flatten_bound_arguments(outer, JsValue::Undefined, supplied, None)
        .unwrap();
    assert_eq!(this, receiver);
    let pointer = merged.as_ptr();
    let list = vm.arguments_adopt(merged).unwrap();
    assert_eq!(vm.argument_list(&list).unwrap().values.as_ptr(), pointer);
    for (index, text) in ["1", "2", "3"].into_iter().enumerate() {
        assert_eq!(
            vm.arguments_value(&list, index).unwrap(),
            JsValue::string(text)
        );
    }
    vm.release_argument_scratch().unwrap();
    vm.retain(list);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn bound_of_with_no_supplied_arguments_uses_exact_empty_source_receipt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let target = vm.builtin("TypedArray.of").unwrap();
    let ctor = vm.get_global("Uint8Array");
    let target = bound(&mut vm, target, ctor, vec![JsValue::Number(42.0)]);
    vm.enqueue_call(target, JsValue::Undefined, vec![]).unwrap();
    let value = finish(&mut vm).unwrap();
    let (_, view, len) = vm.typed_validate(&value).unwrap();
    assert_eq!(len, 1);
    assert_eq!(vm.typed_read(view, 0).unwrap(), 42.0);
    assert!(vm.argument_scratch.is_empty());
}

#[test]
fn queued_of_adopts_original_allocation_and_cancel_releases_real_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let function = vm.builtin("TypedArray.of").unwrap();
    let ctor = vm.get_global("Uint8Array");
    let mut input = Vec::with_capacity(8192);
    input.resize(4096, JsValue::Number(7.0));
    let pointer = input.as_ptr();
    let capacity = input.capacity();
    vm.enqueue_call(function, ctor, input).unwrap();
    // The queue survives a GC before dispatch, exercising cached payload/capacity
    // and debt-zero transfer rather than a fresh temporary buffer assumption.
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    let owner = vm
        .frames
        .iter()
        .find_map(|f| f.typed_list)
        .expect("resumable of owner");
    let value = JsValue::Object(owner);
    assert_eq!(vm.argument_list(&value).unwrap().values.as_ptr(), pointer);
    assert_eq!(
        vm.argument_list(&value).unwrap().values.capacity(),
        capacity
    );
    assert!(vm.argument_scratch.is_empty());
    vm.cancel();
    let ObjectKind::ArgumentList(state) = &vm.get_object(owner).unwrap().kind else {
        panic!("wrong brand")
    };
    assert_eq!(state.heap_bytes(), std::mem::size_of::<ArgumentList>());
    vm.collect();
    assert!(vm.get_object(owner).is_err());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn of_call_and_apply_keep_original_argument_order_after_receipt_slicing() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let of = vm.builtin("TypedArray.of").unwrap();
    let ctor = vm.get_global("Uint8Array");
    let call = vm.builtin("Function.prototype.call").unwrap();
    vm.enqueue_call(
        call,
        of.clone(),
        vec![ctor.clone(), JsValue::Number(1.0), JsValue::Number(2.0)],
    )
    .unwrap();
    let value = finish(&mut vm).unwrap();
    let (_, view, len) = vm.typed_validate(&value).unwrap();
    assert_eq!(len, 2);
    assert_eq!(vm.typed_read(view, 0).unwrap(), 1.0);
    assert_eq!(vm.typed_read(view, 1).unwrap(), 2.0);
    let args = vm
        .array(vec![Some(JsValue::Number(3.0)), Some(JsValue::Number(4.0))])
        .unwrap();
    let apply = vm.builtin("Function.prototype.apply").unwrap();
    vm.enqueue_call(apply, of, vec![ctor, args]).unwrap();
    let value = finish(&mut vm).unwrap();
    let (_, view, len) = vm.typed_validate(&value).unwrap();
    assert_eq!(len, 2);
    assert_eq!(vm.typed_read(view, 0).unwrap(), 3.0);
    assert_eq!(vm.typed_read(view, 1).unwrap(), 4.0);
    assert!(vm.argument_scratch.is_empty());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn denied_adoption_allocation_releases_receipt_and_original_payload_without_copy() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let text: Arc<[u16]> = Arc::from(vec![65; 4096]);
    let weak = Arc::downgrade(&text);
    let input = vm.copy_arguments(&[JsValue::String(text)]).unwrap();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes;
    assert!(matches!(
        vm.arguments_adopt(input),
        Err(JsError::Resource(_))
    ));
    vm.release_argument_scratch().unwrap();
    assert!(weak.upgrade().is_none());
    assert!(vm.argument_scratch.is_empty());
}

#[test]
fn bound_transfer_from_old_heap_list_preserves_payload_without_debt_underflow() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let list = vm.arguments_new().unwrap();
    vm.arguments_append(&list, JsValue::utf16(vec![65; 4096]))
        .unwrap();
    vm.retain(list.clone());
    vm.collect();
    let input = vm.arguments_take_for_call(&list).unwrap();
    let target = vm.builtin("TypedArray.of").unwrap();
    let ctor = vm.get_global("Uint8Array");
    let target = bound(&mut vm, target, ctor, vec![JsValue::string("prefix")]);
    let (_, _, args, _) = vm
        .flatten_bound_arguments(target, JsValue::Undefined, input, None)
        .unwrap();
    let adopted = vm.arguments_adopt(args).unwrap();
    vm.release_argument_scratch().unwrap();
    vm.retain(adopted.clone());
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert_eq!(vm.arguments_length(&adopted).unwrap(), 2);
    assert!(
        matches!(vm.arguments_value(&adopted,1).unwrap(),JsValue::String(text) if text.len()==4096)
    );
}

#[test]
fn old_list_receipt_promotes_into_forwarding_frame_without_fresh_payload_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let program = JsProgram {
        module: None,
        source: None,
        source_url: "fixture:old-argument-receipt.js".into(),
        entry: 0,
        functions: vec![JsFunction {
            name: "forward".into(),
            params: vec!["arguments".into()],
            parameter_plan: None,
            locals: vec![],
            lexicals: vec![],
            arrow: false,
            generator: false,
            async_function: false,
            strict: false,
            locations: vec![],
            register_count: 1,
            code: vec![JsInstruction::ForwardSuper { dst: 0 }],
        }],
    };
    let program = vm.add_program(program).unwrap();
    let object = vm.ordinary().unwrap();
    let object_id = list_id(&object);
    let symbol = JsValue::Symbol(JsSymbol::new(Some(Arc::from(vec![0xD800; 1024]))));
    let text = JsValue::utf16(vec![0xDC00; 4096]);
    let list = vm.arguments_new().unwrap();
    for value in [object, symbol.clone(), text.clone()] {
        vm.arguments_append(&list, value).unwrap();
    }
    let root = vm.retain(list.clone());
    vm.collect();
    assert_eq!(vm.bytes_since_collection, 0);
    let input = vm.arguments_take_for_call(&list).unwrap();
    let object_ctor = vm.get_global("Object");
    let target = bound(
        &mut vm,
        object_ctor,
        JsValue::Undefined,
        vec![JsValue::Number(17.0)],
    );
    let (_, _, input, _) = vm
        .flatten_bound_arguments(target.clone(), JsValue::Undefined, input, Some(target))
        .unwrap();
    let pointer = input.as_ptr();
    vm.push_frame(
        program,
        0,
        vm.global_env,
        JsValue::Undefined,
        input,
        None,
        None,
        FrameKind::Function,
    )
    .unwrap();
    vm.release_argument_scratch().unwrap();
    vm.release(root);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert!(vm.get_object(object_id).is_ok());
    let incoming = vm.frames[0].incoming_arguments.as_ref().unwrap();
    assert_eq!(incoming.as_ptr(), pointer);
    assert_eq!(incoming.len(), 4);
    assert_eq!(incoming[2], symbol);
    assert_eq!(incoming[3], text);
    vm.cancel();
    vm.collect();
    assert!(vm.get_object(object_id).is_err());
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn queued_immediate_symbol_result_owns_payload_after_argument_receipt_release() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let eval = vm.get_global("eval");
    vm.enqueue_call(eval.clone(), JsValue::Undefined, vec![JsValue::Number(1.0)])
        .unwrap();
    finish(&mut vm).unwrap();
    vm.last_result = JsValue::Undefined;
    vm.collect();
    let baseline = vm.stats.owned_heap_bytes;
    let symbol = JsSymbol::new(Some(Arc::from(vec![0xD800; 8192])));
    let expected = symbol.clone();
    let payload = symbol.owned_bytes();
    vm.enqueue_call(eval, JsValue::Undefined, vec![JsValue::Symbol(symbol)])
        .unwrap();
    assert_eq!(finish(&mut vm).unwrap(), JsValue::Symbol(expected));
    assert!(vm.argument_scratch.is_empty());
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert!(vm.stats.owned_heap_bytes >= baseline + payload);
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, baseline);
}

#[test]
fn denied_queued_result_payload_still_releases_all_transient_arguments() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let eval = vm.get_global("eval");
    vm.enqueue_call(eval.clone(), JsValue::Undefined, vec![JsValue::Number(1.0)])
        .unwrap();
    finish(&mut vm).unwrap();
    vm.last_result = JsValue::Undefined;
    vm.collect();
    // Stay below the collection-debt threshold so the deliberately tightened
    // limit tests publication admission, after exact input-receipt release.
    let text: Arc<[u16]> = Arc::from(vec![0xD800; 1024]);
    let weak = Arc::downgrade(&text);
    let symbol = JsSymbol::new(Some(text));
    let payload = symbol.owned_bytes();
    let args = vec![JsValue::Symbol(symbol)];
    let input_bytes = args.capacity() * std::mem::size_of::<JsValue>() + payload;
    vm.enqueue_call(eval, JsValue::Undefined, args).unwrap();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes - input_bytes + payload - 1;
    assert!(matches!(finish(&mut vm), Err(JsError::Resource(_))));
    assert!(vm.argument_scratch.is_empty());
    assert!(weak.upgrade().is_none());
    assert_eq!(vm.last_result, JsValue::Undefined);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}
