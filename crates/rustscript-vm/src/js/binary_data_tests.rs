use super::*;
use JsInstruction as I;

fn oid(value: &JsValue) -> u64 {
    object_id(value).unwrap()
}
fn buffer(vm: &mut JsRuntime, length: u64, max: Option<u64>) -> JsValue {
    let value = vm.new_buffer(length, max, vm.buffer_prototype).unwrap();
    while !vm.fill_buffer_chunk(oid(&value)).unwrap() {}
    value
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
    let callee = vm.builtin(name).unwrap();
    run(vm, callee, this, args, &mut JsEmptyHost)
}
fn construct_helper(vm: &mut JsRuntime) -> JsValue {
    if let Some(value) = vm.cached_helper("test:binaryConstruct") {
        return value;
    }
    vm.save_helper(
        "test:binaryConstruct".into(),
        vec![
            "constructor".into(),
            "first".into(),
            "second".into(),
            "third".into(),
        ],
        vec![
            I::GetName {
                dst: 0,
                name: "constructor".into(),
            },
            I::GetName {
                dst: 1,
                name: "first".into(),
            },
            I::GetName {
                dst: 2,
                name: "second".into(),
            },
            I::GetName {
                dst: 3,
                name: "third".into(),
            },
            I::Construct {
                dst: 4,
                callee: 0,
                args: vec![1, 2, 3],
            },
            I::Return { value: 4 },
        ],
        5,
    )
    .unwrap()
}
fn construct(vm: &mut JsRuntime, name: &str, args: Vec<JsValue>) -> Result<JsValue, JsError> {
    let helper = construct_helper(vm);
    let constructor = vm.get_global(name);
    let mut values = vec![constructor];
    values.extend(args);
    run(vm, helper, JsValue::Undefined, values, &mut JsEmptyHost)
}
#[test]
fn all_binary_helpers_verify_and_cache_without_changing_intrinsic_identity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    assert!(vm.deferred_fault.is_none());
    let mut names = vec!["ArrayBuffer".to_owned(), "DataView".to_owned()];
    names.extend(
        ["slice", "resize", "transfer", "transferToFixedLength"]
            .into_iter()
            .map(|name| format!("ArrayBuffer.prototype.{name}")),
    );
    for kind in TYPES {
        for operation in ["get", "set"] {
            names.push(format!("DataView.prototype.{operation}{kind}"));
        }
    }
    for name in names {
        let helper = vm.binary_helper(&name).unwrap();
        let programs = vm.programs.len();
        assert_eq!(vm.binary_helper(&name).unwrap(), helper);
        assert_eq!(vm.programs.len(), programs);
    }
    let buffer_constructor = vm.buffer_constructor;
    let view_constructor = vm.view_constructor;
    vm.define_global("ArrayBuffer", JsValue::Null);
    vm.define_global("DataView", JsValue::Null);
    vm.collect();
    assert!(vm.get_object(buffer_constructor).is_ok());
    assert!(vm.get_object(view_constructor).is_ok());
}
#[test]
fn sole_view_root_retains_backing_capacity_and_final_drop_reclaims_it() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.collect();
    let baseline = vm.stats.owned_heap_bytes;
    let backing = buffer(&mut vm, 8193, Some(16384));
    let backing_id = oid(&backing);
    vm.buffer_mut(backing_id).unwrap().data.as_mut().unwrap()[8192] = 42;
    let view = vm
        .object(
            ObjectKind::DataView(View {
                buffer: backing_id,
                offset: 8192,
                length: Some(1),
            }),
            Some(vm.view_prototype),
        )
        .unwrap();
    let root = vm.retain(view.clone());
    vm.collect();
    assert_eq!(
        vm.buffer(backing_id).unwrap().data.as_ref().unwrap()[8192],
        42
    );
    assert!(vm.stats.owned_heap_bytes >= baseline + 8193);
    vm.release(root);
    vm.collect();
    assert!(vm.get_object(backing_id).is_err());
    assert!(vm.get_object(oid(&view)).is_err());
    assert_eq!(vm.stats.owned_heap_bytes, baseline);
}
#[test]
fn fixed_and_auto_views_recover_after_resize_and_detach_releases_capacity_once() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let backing = buffer(&mut vm, 8, Some(16));
    let id = oid(&backing);
    vm.define_global("backing", backing.clone());
    let fixed = View {
        buffer: id,
        offset: 2,
        length: Some(4),
    };
    let auto = View {
        buffer: id,
        offset: 2,
        length: None,
    };
    vm.buffer_mut(id).unwrap().data.as_mut().unwrap()[0] = 42;
    call(
        &mut vm,
        "ArrayBuffer.prototype.resize",
        backing.clone(),
        vec![JsValue::Number(3.0)],
    )
    .unwrap();
    assert!(matches!(vm.view_length(fixed),Err(Fault::Native(e)) if e.name=="TypeError"));
    assert_eq!(vm.view_length(auto).unwrap(), 1);
    call(
        &mut vm,
        "ArrayBuffer.prototype.resize",
        backing.clone(),
        vec![JsValue::Number(8.0)],
    )
    .unwrap();
    assert_eq!(vm.view_length(fixed).unwrap(), 4);
    assert_eq!(vm.view_length(auto).unwrap(), 6);
    assert_eq!(
        vm.buffer(id).unwrap().data.as_ref().unwrap(),
        &[42, 0, 0, 0, 0, 0, 0, 0]
    );
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    let capacity = vm.buffer(id).unwrap().data.as_ref().unwrap().capacity();
    vm.detach_buffer(id).unwrap();
    assert_eq!(vm.stats.owned_heap_bytes, before - capacity);
    vm.detach_buffer(id).unwrap();
    assert_eq!(vm.stats.owned_heap_bytes, before - capacity);
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, before - capacity);
    assert!(vm.view_length(auto).is_err());
    assert_eq!(vm.buffer(id).unwrap().max, Some(16));
}
#[test]
fn construction_and_byte_access_use_actual_view_aliases() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let backing = construct(&mut vm, "ArrayBuffer", vec![JsValue::Number(9.0)]).unwrap();
    vm.define_global("b", backing.clone());
    let view = construct(
        &mut vm,
        "DataView",
        vec![backing.clone(), JsValue::Number(1.0), JsValue::Number(8.0)],
    )
    .unwrap();
    vm.define_global("v", view.clone());
    for (kind, value) in [("Uint32", 16909060.0), ("Float16", 1.5), ("Float64", -0.0)] {
        assert_eq!(
            call(
                &mut vm,
                &format!("DataView.prototype.set{kind}"),
                view.clone(),
                vec![
                    JsValue::Number(0.0),
                    JsValue::Number(value),
                    JsValue::Boolean(true)
                ]
            )
            .unwrap(),
            JsValue::Undefined
        );
        let actual = call(
            &mut vm,
            &format!("DataView.prototype.get{kind}"),
            view.clone(),
            vec![JsValue::Number(0.0), JsValue::Boolean(true)],
        )
        .unwrap();
        assert!(same_value(&actual, &JsValue::Number(value)));
    }
    assert_eq!(
        vm.buffer(oid(&backing)).unwrap().data.as_ref().unwrap()[0],
        0
    );
}
#[test]
fn cancelled_chunked_growth_drops_only_unpublished_storage() {
    for name in [
        "ArrayBuffer.prototype.resize",
        "ArrayBuffer.prototype.transfer",
    ] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let original = buffer(&mut vm, 8, Some(4 * 1024 * 1024));
        let original_id = oid(&original);
        vm.buffer_mut(original_id).unwrap().data.as_mut().unwrap()[0] = 42;
        vm.define_global("original", original.clone());
        let method = vm.builtin(name).unwrap();
        vm.enqueue_call(
            method,
            original,
            vec![JsValue::Number((2 * 1024 * 1024) as f64)],
        )
        .unwrap();
        let mut scratch = None;
        for _ in 0..100 {
            assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
            scratch = vm.frames.iter().find_map(|frame| frame.binary_scratch);
            if scratch.is_some() {
                break;
            }
        }
        let scratch = scratch.expect("large initialization yielded with a live private owner");
        vm.collect();
        assert!(
            vm.buffer(scratch)
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .capacity()
                >= 2 * 1024 * 1024
        );
        let before = vm.stats.owned_heap_bytes;
        let capacity = vm
            .buffer(scratch)
            .unwrap()
            .data
            .as_ref()
            .unwrap()
            .capacity();
        vm.cancel();
        assert_eq!(vm.stats.owned_heap_bytes, before - capacity);
        assert!(vm.buffer(scratch).unwrap().data.is_none());
        assert_eq!(
            vm.buffer(original_id).unwrap().data.as_ref().unwrap(),
            &[42, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
        vm.collect();
        assert!(vm.get_object(scratch).is_err());
        assert!(vm.get_object(original_id).is_ok());
    }
}
#[test]
fn fuel_and_heap_growth_failures_preserve_the_old_backing() {
    for fuel_failure in [true, false] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let backing = buffer(&mut vm, 4, Some(4 * 1024 * 1024));
        let id = oid(&backing);
        vm.buffer_mut(id).unwrap().data.as_mut().unwrap()[3] = 42;
        vm.define_global("original", backing.clone());
        // Populate trusted helper caches before selecting a resource boundary.
        vm.binary_helper("ArrayBuffer.prototype.resize").unwrap();
        vm.primitive_function().unwrap();
        vm.collect();
        if fuel_failure {
            vm.limits.fuel = 30_000;
        } else {
            vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 256 * 1024;
        }
        let error = call(
            &mut vm,
            "ArrayBuffer.prototype.resize",
            backing,
            vec![JsValue::Number((1024 * 1024) as f64)],
        )
        .unwrap_err();
        assert!(
            matches!(error,JsError::Resource(ref reason) if reason.contains(if fuel_failure {"fuel"}else{"heap"})),
            "{error:?}"
        );
        assert_eq!(
            vm.buffer(id).unwrap().data.as_ref().unwrap(),
            &[0, 0, 0, 42]
        );
        assert_eq!(vm.buffer(id).unwrap().max, Some(4 * 1024 * 1024));
        assert!(vm.frames.is_empty());
        vm.collect();
        assert!(vm.stats.owned_heap_bytes < vm.limits.heap_bytes);
    }
}
#[test]
fn lazy_maximum_and_failed_admission_do_not_reserve_nominal_capacity() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let empty = buffer(&mut vm, 0, Some(i32::MAX as u64));
    let id = oid(&empty);
    vm.define_global("empty", empty);
    assert_eq!(vm.buffer(id).unwrap().data.as_ref().unwrap().capacity(), 0);
    vm.collect();
    let before = vm.stats.owned_heap_bytes;
    let result = vm.new_buffer(vm.limits.heap_bytes as u64, None, vm.buffer_prototype);
    assert!(matches!(result,Err(Fault::Fatal(JsError::Resource(ref s))) if s.contains("heap")));
    // Only the tiny owner may remain until collection; no rejected byte block.
    assert!(vm.stats.owned_heap_bytes - before < 1024);
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, before);
    assert!(
        matches!(vm.new_buffer(i32::MAX as u64+1,None,vm.buffer_prototype),Err(Fault::Native(e)) if e.name=="RangeError")
    );
}
#[test]
fn prototype_get_precedes_allocation_feasibility_but_not_length_max_validation() {
    struct Host {
        calls: u32,
        prototype: JsValue,
    }
    impl JsHost for Host {
        fn call(
            &mut self,
            name: &str,
            _this: &JsValue,
            _args: &[JsValue],
        ) -> Result<JsValue, JsException> {
            assert_eq!(name, "prototype");
            self.calls += 1;
            Ok(self.prototype.clone())
        }
    }
    let mut vm = JsRuntime::new(JsLimits::default());
    let new_target = vm.builtin("ArrayBuffer").unwrap();
    vm.define_accessor(
        oid(&new_target),
        pkey("prototype"),
        Some(JsValue::HostFunction("prototype".into())),
        None,
    )
    .unwrap();
    vm.define_global("target", new_target.clone());
    let helper = construct_helper(&mut vm);
    let prototype = vm.ordinary().unwrap();
    vm.define_global("chosen", prototype.clone());
    let mut host = Host {
        calls: 0,
        prototype: prototype.clone(),
    };
    let value = run(
        &mut vm,
        helper.clone(),
        JsValue::Undefined,
        vec![new_target.clone(), JsValue::Number(1.0)],
        &mut host,
    )
    .unwrap();
    assert_eq!(
        vm.get_object(oid(&value)).unwrap().prototype,
        Some(oid(&prototype))
    );
    assert_eq!(host.calls, 1);
    let error = run(
        &mut vm,
        helper.clone(),
        JsValue::Undefined,
        vec![new_target.clone(), JsValue::Number(i32::MAX as f64 + 1.0)],
        &mut host,
    )
    .unwrap_err();
    assert!(vm.describe_error(&error).contains("RangeError"));
    assert_eq!(host.calls, 2);
    // Reinstall a retained helper after an uncaught exception cancels handles.
    vm.retain(helper.clone());
    let options = vm.ordinary().unwrap();
    vm.own_set(oid(&options), key("maxByteLength"), JsValue::Number(0.0))
        .unwrap();
    let error = run(
        &mut vm,
        helper,
        JsValue::Undefined,
        vec![new_target, JsValue::Number(1.0), options],
        &mut host,
    )
    .unwrap_err();
    assert!(vm.describe_error(&error).contains("RangeError"));
    assert_eq!(host.calls, 2);
}
#[test]
fn trusted_detacher_metadata_key_validation_and_repeated_detach_are_real() {
    let mut vm = JsRuntime::new(JsLimits::default());
    assert_eq!(vm.get_global("detachArrayBuffer"), JsValue::Undefined);
    let detacher = vm.create_array_buffer_detacher().unwrap();
    let id = oid(&detacher);
    assert_eq!(
        vm.own_descriptor(id, &pkey("name")).unwrap().unwrap().value,
        JsValue::string("detachArrayBuffer")
    );
    assert_eq!(
        vm.own_descriptor(id, &pkey("length"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::Number(1.0)
    );
    assert!(!builtin_metadata::is_constructor(
        "test262.detachArrayBuffer"
    ));
    let backing = buffer(&mut vm, 4, None);
    let backing_id = oid(&backing);
    vm.define_global("b", backing.clone());
    vm.define_global("detach", detacher.clone());
    let error = run(
        &mut vm,
        detacher.clone(),
        JsValue::Undefined,
        vec![backing.clone(), JsValue::Null],
        &mut JsEmptyHost,
    )
    .unwrap_err();
    assert!(vm.describe_error(&error).contains("TypeError"));
    assert!(vm.buffer(backing_id).unwrap().data.is_some());
    for _ in 0..2 {
        assert_eq!(
            run(
                &mut vm,
                detacher.clone(),
                JsValue::Undefined,
                vec![backing.clone()],
                &mut JsEmptyHost
            )
            .unwrap(),
            JsValue::Undefined
        );
    }
    assert!(vm.buffer(backing_id).unwrap().data.is_none());
}
#[test]
fn malformed_private_copy_and_view_operations_fail_without_native_panics() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = buffer(&mut vm, 2, None);
    let id = oid(&value);
    assert!(vm.copy_buffer_chunk(id, id, u64::MAX, 1, 1).is_err());
    assert!(vm.copy_buffer_chunk(id, id, 0, 1, 2).is_err());
    assert!(
        vm.binary_operation(vec![
            JsValue::string("viewLength"),
            value,
            JsValue::Number(2.0),
            JsValue::Undefined,
            JsValue::Number(1.0)
        ])
        .is_err()
    );
}

#[test]
fn expando_spare_property_capacity_remains_accounted_after_gc() {
    for is_view in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let backing = buffer(&mut vm, 16, None);
        let target = if is_view {
            vm.object(
                ObjectKind::DataView(View {
                    buffer: oid(&backing),
                    offset: 0,
                    length: Some(16),
                }),
                Some(vm.view_prototype),
            )
            .unwrap()
        } else {
            backing
        };
        let id = oid(&target);
        vm.define_global("target", target);
        vm.collect();
        let before = vm.stats.owned_heap_bytes;
        for index in 0..5 {
            vm.own_set(id, key(&format!("p{index}")), JsValue::Number(index as f64))
                .unwrap();
        }
        let object = vm.get_object(id).unwrap();
        assert!(object.properties.capacity() > object.properties.len());
        let actual_property_buffer = object.properties.capacity() * std::mem::size_of::<Property>();
        vm.collect();
        assert!(
            vm.stats.owned_heap_bytes >= before + actual_property_buffer,
            "live reserved property storage was lost during GC recount"
        );
        for index in 0..5 {
            assert_eq!(
                vm.own_descriptor(id, &pkey(&format!("p{index}")))
                    .unwrap()
                    .unwrap()
                    .value,
                JsValue::Number(index as f64)
            );
        }
    }
}
