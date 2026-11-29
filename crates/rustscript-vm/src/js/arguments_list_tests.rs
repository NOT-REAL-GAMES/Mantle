use super::*;
use JsInstruction as I;

fn program(code: Vec<I>, register_count: u16) -> JsProgram {
    JsProgram {
        module: None,
        source: None,
        source_url: "fixture:argument-storage.js".into(),
        entry: 0,
        functions: vec![JsFunction {
            name: "<script>".into(),
            params: Vec::new(),
            parameter_plan: None,
            locals: Vec::new(),
            lexicals: Vec::new(),
            arrow: false,
            generator: false,
            async_function: false,
            strict: false,
            locations: Vec::new(),
            register_count,
            code,
        }],
    }
}

#[test]
fn every_dynamic_argument_operand_is_verified() {
    let bad = [
        I::ArgumentsNew { dst: 1 },
        I::ArgumentsAppend { list: 1, value: 0 },
        I::ArgumentsAppend { list: 0, value: 1 },
        I::ArgumentsDrop { list: 1 },
        I::CallArguments {
            dst: 1,
            callee: 0,
            this: 0,
            list: 0,
        },
        I::CallArguments {
            dst: 0,
            callee: 1,
            this: 0,
            list: 0,
        },
        I::CallArguments {
            dst: 0,
            callee: 0,
            this: 1,
            list: 0,
        },
        I::CallArguments {
            dst: 0,
            callee: 0,
            this: 0,
            list: 1,
        },
        I::ConstructArguments {
            dst: 1,
            callee: 0,
            list: 0,
        },
        I::ConstructArguments {
            dst: 0,
            callee: 1,
            list: 0,
        },
        I::ConstructArguments {
            dst: 0,
            callee: 0,
            list: 1,
        },
        I::DirectEvalArguments {
            dst: 1,
            callee: 0,
            list: 0,
        },
        I::DirectEvalArguments {
            dst: 0,
            callee: 1,
            list: 0,
        },
        I::DirectEvalArguments {
            dst: 0,
            callee: 0,
            list: 1,
        },
        I::SuperCallArguments {
            dst: 1,
            callee: 0,
            list: 0,
        },
        I::SuperCallArguments {
            dst: 0,
            callee: 1,
            list: 0,
        },
        I::SuperCallArguments {
            dst: 0,
            callee: 0,
            list: 1,
        },
    ];
    for instruction in bad {
        assert!(
            matches!(
                verify_js(&program(vec![instruction.clone()], 1)),
                Err(JsError::Verification(_))
            ),
            "{instruction:?}"
        );
    }
}

#[test]
fn private_list_brand_and_single_consumption_are_enforced() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let ordinary = runtime.ordinary().unwrap();
    for wrong in [JsValue::Undefined, JsValue::HostObject(1), ordinary] {
        assert!(matches!(
            runtime.arguments_append(&wrong, JsValue::Null),
            Err(JsError::Verification(_))
        ));
        assert!(matches!(
            runtime.arguments_take(&wrong),
            Err(JsError::Verification(_))
        ));
        assert!(matches!(
            runtime.arguments_drop(&wrong),
            Err(JsError::Verification(_))
        ));
    }
    for drop_first in [false, true] {
        let list = runtime.arguments_new().unwrap();
        runtime
            .arguments_append(&list, JsValue::Number(42.0))
            .unwrap();
        if drop_first {
            runtime.arguments_drop(&list).unwrap();
        } else {
            assert_eq!(
                runtime.arguments_take(&list).unwrap(),
                vec![JsValue::Number(42.0)]
            );
        }
        let before = runtime.stats.owned_heap_bytes;
        assert!(matches!(
            runtime.arguments_append(&list, JsValue::Null),
            Err(JsError::Verification(_))
        ));
        assert!(matches!(
            runtime.arguments_take(&list),
            Err(JsError::Verification(_))
        ));
        assert!(matches!(
            runtime.arguments_drop(&list),
            Err(JsError::Verification(_))
        ));
        assert_eq!(runtime.stats.owned_heap_bytes, before);
    }
}

#[test]
fn list_traces_and_recounts_all_retained_payload_then_reclaims_on_drop() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let list = runtime.arguments_new().unwrap();
    let root = runtime.retain(list.clone());
    runtime.collect();
    let baseline = runtime.stats.owned_heap_bytes;
    let object = runtime.ordinary().unwrap();
    let JsValue::Object(object_id) = object else {
        unreachable!()
    };
    let values = [
        object,
        JsValue::utf16(vec![0xd800, 0, 0xdc00]),
        JsValue::HostFunction("native.retain".into()),
        JsValue::Symbol(JsWellKnownSymbol::Iterator.symbol()),
    ];
    for value in values {
        runtime.arguments_append(&list, value).unwrap();
    }
    let bytes =
        runtime.argument_list(&list).unwrap().heap_bytes() - std::mem::size_of::<ArgumentList>();
    runtime.collect();
    assert!(runtime.get_object(object_id).is_ok());
    assert!(runtime.stats.owned_heap_bytes >= baseline + bytes);
    let before_drop = runtime.stats.owned_heap_bytes;
    runtime.arguments_drop(&list).unwrap();
    assert_eq!(runtime.stats.owned_heap_bytes, before_drop - bytes);
    runtime.collect();
    assert!(runtime.get_object(object_id).is_err());
    assert_eq!(runtime.stats.owned_heap_bytes, baseline);
    runtime.release(root);
}

#[test]
fn consuming_moves_backing_storage_without_double_count_after_collection() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let list = runtime.arguments_new().unwrap();
    let list_root = runtime.retain(list.clone());
    runtime.collect();
    let baseline = runtime.stats.owned_heap_bytes;
    let object = runtime.ordinary().unwrap();
    let JsValue::Object(id) = object else {
        unreachable!()
    };
    runtime.arguments_append(&list, object).unwrap();
    runtime
        .arguments_append(&list, JsValue::string("transfer"))
        .unwrap();
    let pointer = runtime.argument_list(&list).unwrap().values.as_ptr();
    let before = runtime.stats.owned_heap_bytes;
    let moved = runtime.arguments_take(&list).unwrap();
    assert_eq!(moved.as_ptr(), pointer);
    assert_eq!(runtime.stats.owned_heap_bytes, before);
    let roots: Vec<_> = moved
        .iter()
        .cloned()
        .map(|value| runtime.retain(value))
        .collect();
    drop(moved);
    runtime.collect();
    assert!(runtime.get_object(id).is_ok());
    for root in roots {
        runtime.release(root);
    }
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline);
    runtime.release(list_root);
}

#[test]
fn list_growth_uses_checked_usize_without_a_register_count_ceiling() {
    assert_eq!(next_capacity(65_536).unwrap(), 131_072);
    assert_eq!(65_535usize.checked_add(3).unwrap(), 65_538);
    assert!(matches!(
        next_capacity(usize::MAX / 2 + 1),
        Err(JsError::Resource(_))
    ));
    let mut runtime = JsRuntime::new(JsLimits::default());
    let list = runtime.arguments_new().unwrap();
    runtime.limits.heap_bytes = runtime.stats.owned_heap_bytes + 1;
    assert!(matches!(
        runtime.arguments_append(&list, JsValue::Null),
        Err(JsError::Resource(_))
    ));
    let state = runtime.argument_list(&list).unwrap();
    assert!(state.values.is_empty());
    assert_eq!(state.values.capacity(), 0);
}

#[test]
fn same_frame_catch_cleanup_releases_scratch_before_continuing() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(program(
            vec![
                I::ArgumentsNew { dst: 0 },
                I::Constant {
                    dst: 1,
                    value: JsConstant::String(vec![65; 8192].into()),
                },
                I::ArgumentsAppend { list: 0, value: 1 },
                I::Constant {
                    dst: 1,
                    value: JsConstant::Undefined,
                },
                I::PushCatch {
                    target: 10,
                    register: 2,
                },
                I::PushFinally { target: 8 },
                I::Constant {
                    dst: 2,
                    value: JsConstant::Number(42.0),
                },
                I::Throw { value: 2 },
                I::ArgumentsDrop { list: 0 },
                I::EndFinally,
                I::Jump { target: 10 },
            ],
            3,
        ))
        .unwrap();
    assert_eq!(runtime.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    assert_eq!(runtime.frames.len(), 1);
    assert!(runtime.frames[0].handlers.is_empty());
    assert_eq!(runtime.frames[0].registers[2], JsValue::Number(42.0));
    let JsValue::Object(id) = runtime.frames[0].registers[0] else {
        unreachable!()
    };
    let ObjectKind::ArgumentList(state) = &runtime.get_object(id).unwrap().kind else {
        unreachable!()
    };
    assert!(state.consumed);
    assert_eq!(state.values.capacity(), 0);
    assert_eq!(state.payload_bytes, 0);
    runtime.collect();
    assert!(runtime.stats.peak_heap_bytes > runtime.stats.owned_heap_bytes + 8192);
}

#[test]
fn fresh_arguments_and_array_population_are_linear_and_bypass_inherited_setters() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .define_accessor(
            runtime.object_prototype,
            key("0"),
            None,
            Some(JsValue::HostFunction("must_not_run".into())),
        )
        .unwrap();
    let value = runtime
        .object(
            ObjectKind::Arguments {
                environment: runtime.global_env,
                mapped: BTreeMap::new(),
            },
            Some(runtime.object_prototype),
        )
        .unwrap();
    let JsValue::Object(id) = value else {
        unreachable!()
    };
    let values: Vec<_> = (0..6000)
        .map(|index| JsValue::Number(f64::from(index)))
        .collect();
    let before = runtime.stats.argument_charged_units;
    runtime.fresh_arguments_properties(id, &values).unwrap();
    assert_eq!(
        runtime.stats.argument_charged_units - before,
        48_001 + 22_890
    );
    let properties = &runtime.get_object(id).unwrap().properties;
    assert_eq!(properties.len(), 6000);
    assert_eq!(properties[5000].value, JsValue::Number(5000.0));
    assert!(properties.iter().all(|property| property.writable
        && property.enumerable
        && property.configurable
        && !property.accessor));
    let before = runtime.stats.argument_charged_units;
    let array = runtime
        .fresh_array_values(values.into_iter().map(Some))
        .unwrap();
    assert_eq!(runtime.stats.argument_charged_units - before, 6001 + 22_890);
    let JsValue::Object(id) = array else {
        unreachable!()
    };
    let object = runtime.get_object(id).unwrap();
    assert!(matches!(object.kind, ObjectKind::Array(6000)));
    assert_eq!(object.properties[1].value, JsValue::Number(0.0));
    assert_eq!(object.properties[6000].value, JsValue::Number(5999.0));
    let sparse = runtime
        .array(vec![None, Some(JsValue::Null), None])
        .unwrap();
    let JsValue::Object(id) = sparse else {
        unreachable!()
    };
    let object = runtime.get_object(id).unwrap();
    assert!(matches!(object.kind, ObjectKind::Array(3)));
    assert_eq!(object.properties.len(), 2);
    assert_eq!(object.properties[1].key, pkey("1"));
}

#[test]
fn bound_chains_pre_admit_one_combination_and_preserve_prefix_receiver_and_target() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let target = runtime.get_global("Object");
    let inner = runtime
        .object(
            ObjectKind::Bound {
                target: target.clone(),
                this: JsValue::Number(11.0),
                args: vec![JsValue::Number(1.0)],
            },
            Some(runtime.function_prototype),
        )
        .unwrap();
    let outer = runtime
        .object(
            ObjectKind::Bound {
                target: inner,
                this: JsValue::Number(22.0),
                args: vec![JsValue::Number(2.0)],
            },
            Some(runtime.function_prototype),
        )
        .unwrap();
    let (callee, this, args, new_target) = runtime
        .flatten_bound_arguments(
            outer.clone(),
            JsValue::Null,
            vec![JsValue::Number(3.0)],
            None,
        )
        .unwrap();
    assert_eq!(callee, target);
    assert_eq!(this, JsValue::Number(11.0));
    assert_eq!(
        args,
        vec![
            JsValue::Number(1.0),
            JsValue::Number(2.0),
            JsValue::Number(3.0)
        ]
    );
    assert!(new_target.is_none());
    let (_, this, _, new_target) = runtime
        .flatten_bound_arguments(
            outer.clone(),
            JsValue::Null,
            Vec::new(),
            Some(outer.clone()),
        )
        .unwrap();
    assert_eq!(this, JsValue::Null);
    assert_eq!(new_target, Some(target));
    runtime.limits.heap_bytes = runtime.stats.owned_heap_bytes + 1;
    let before = runtime.stats.argument_charged_units;
    assert!(matches!(
        runtime.flatten_bound_arguments(outer, JsValue::Undefined, vec![JsValue::Null], None),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert!(runtime.stats.argument_charged_units > before);
}

#[test]
fn mostly_holes_array_retains_storage_only_for_present_indices() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.collect();
    let before = runtime.stats.owned_heap_bytes;
    let mut items = vec![None; 8000];
    items[7999] = Some(JsValue::Boolean(true));
    let array = runtime.array(items).unwrap();
    let JsValue::Object(id) = array else {
        unreachable!()
    };
    let object = runtime.get_object(id).unwrap();
    assert!(matches!(object.kind, ObjectKind::Array(8000)));
    assert_eq!(object.properties.len(), 2);
    assert!(object.properties.capacity() <= 4);
    assert!(runtime.stats.owned_heap_bytes - before < 2048);
    let root = runtime.retain(array);
    runtime.collect();
    assert!(runtime.stats.owned_heap_bytes - before < 2048);
    runtime.release(root);
}

#[test]
fn snapshot_array_work_tracks_linear_population_instead_of_removed_property_searches() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let values = (0..6000)
        .map(|index| Some(JsValue::Number(f64::from(index))))
        .collect();
    let before = runtime.stats.charged_units;
    let value = runtime.content_array(values).unwrap();
    // Present-count scan, population scan, and decimal index generation.
    assert_eq!(runtime.stats.charged_units - before, 6000 + 6001 + 22_890);
    let JsValue::Object(id) = value else {
        unreachable!()
    };
    assert!(matches!(
        runtime.get_object(id).unwrap().kind,
        ObjectKind::Array(6000)
    ));
}

#[test]
fn repeated_fixed_string_arguments_do_not_leave_phantom_collection_debt() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let mut code = vec![
        I::Constant {
            dst: 0,
            value: JsConstant::String(vec![65; 8192].into()),
        },
        I::GetName {
            dst: 1,
            name: "Boolean".into(),
        },
        I::Constant {
            dst: 2,
            value: JsConstant::Undefined,
        },
    ];
    for _ in 0..128 {
        code.push(I::Call {
            dst: 3,
            callee: 1,
            this: 2,
            args: vec![0],
        });
    }
    code.push(I::Return { value: 3 });
    runtime.install(program(code, 4)).unwrap();
    runtime.collect();
    let collections = runtime.stats.collections;
    while runtime.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {
        assert!(runtime.argument_scratch.is_empty());
    }
    assert_eq!(runtime.last_result, JsValue::Boolean(true));
    assert!(runtime.argument_scratch.is_empty());
    assert_eq!(runtime.stats.collections, collections);
    assert!(runtime.bytes_since_collection < 64 * 1024);
    assert!(runtime.stats.peak_heap_bytes > runtime.stats.owned_heap_bytes + 8192);
    runtime.collect();
    assert!(runtime.deferred_fault.is_none());
}

#[test]
fn argument_scratch_admission_failure_and_repeated_cleanup_keep_exact_debt() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let initial = runtime.stats.owned_heap_bytes;
    let initial_debt = runtime.bytes_since_collection;
    runtime.limits.heap_bytes = initial + 1;
    assert!(matches!(
        runtime.begin_argument_scratch(1024),
        Err(JsError::Resource(_))
    ));
    assert!(runtime.argument_scratch.is_empty());
    assert_eq!(runtime.argument_scratch.capacity(), 0);
    assert_eq!(runtime.stats.owned_heap_bytes, initial);
    assert_eq!(runtime.bytes_since_collection, initial_debt);
    runtime.limits.heap_bytes = JsLimits::default().heap_bytes;
    runtime.begin_argument_scratch(1).unwrap();
    runtime.release_argument_scratch().unwrap();
    let owned = runtime.stats.owned_heap_bytes;
    let debt = runtime.bytes_since_collection;
    runtime.limits.heap_bytes = owned + 10;
    assert!(matches!(
        runtime.begin_argument_scratch(1024),
        Err(JsError::Resource(_))
    ));
    assert_eq!(runtime.stats.owned_heap_bytes, owned + 1024);
    assert!(runtime.stats.peak_heap_bytes >= owned + 1024);
    runtime.release_argument_scratch().unwrap();
    assert_eq!(runtime.stats.owned_heap_bytes, owned);
    assert_eq!(runtime.bytes_since_collection, debt);
    runtime.release_argument_scratch().unwrap();
    assert_eq!(runtime.stats.owned_heap_bytes, owned);
    assert_eq!(runtime.bytes_since_collection, debt);
    assert!(matches!(
        runtime.begin_argument_scratch(usize::MAX),
        Err(JsError::Resource(_))
    ));
    assert!(runtime.argument_scratch.is_empty());
    assert_eq!(runtime.stats.owned_heap_bytes, owned);
}

#[test]
fn scratch_cleanup_precedes_caught_and_fatal_host_errors() {
    struct Host {
        fatal: bool,
    }
    impl JsHost for Host {
        fn call(&mut self, _: &str, _: &JsValue, args: &[JsValue]) -> Result<JsValue, JsException> {
            assert!(matches!(&args[0], JsValue::String(text) if text.len() == 8192));
            Err(if self.fatal {
                JsException::resource("native quota")
            } else {
                JsException::type_error("native error")
            })
        }
    }
    for fatal in [false, true] {
        let mut runtime = JsRuntime::new(JsLimits::default());
        runtime.define_global("nativeFailure", JsValue::HostFunction("failure".into()));
        runtime
            .install(program(
                vec![
                    I::Constant {
                        dst: 0,
                        value: JsConstant::String(vec![65; 8192].into()),
                    },
                    I::GetName {
                        dst: 1,
                        name: "nativeFailure".into(),
                    },
                    I::Constant {
                        dst: 2,
                        value: JsConstant::Undefined,
                    },
                    I::PushCatch {
                        target: 6,
                        register: 3,
                    },
                    I::Call {
                        dst: 3,
                        callee: 1,
                        this: 2,
                        args: vec![0],
                    },
                    I::Return { value: 2 },
                    I::Constant {
                        dst: 3,
                        value: JsConstant::Boolean(true),
                    },
                    I::Return { value: 3 },
                ],
                4,
            ))
            .unwrap();
        let mut host = Host { fatal };
        let result = loop {
            match runtime.run(&mut host) {
                Ok(JsRunResult::Yielded) => assert!(runtime.argument_scratch.is_empty()),
                result => break result,
            }
        };
        if fatal {
            assert!(matches!(result, Err(JsError::Resource(_))));
        } else {
            assert_eq!(result.unwrap(), JsRunResult::Idle);
            assert_eq!(runtime.last_result, JsValue::Boolean(true));
        }
        assert!(runtime.argument_scratch.is_empty());
        runtime.collect();
        assert!(runtime.deferred_fault.is_none());
    }
}

#[test]
fn bound_incoming_promotion_retains_moved_string_symbol_and_object_payloads() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let mut forwarder = program(vec![I::ForwardSuper { dst: 0 }], 1);
    // Suppress the ordinary Arguments object: only incoming_arguments may keep
    // the trailing object/String/Symbol values alive across this collection.
    forwarder.functions[0].params.push("arguments".into());
    let id = runtime.add_program(forwarder).unwrap();
    let object = runtime.ordinary().unwrap();
    let JsValue::Object(object_id) = object else {
        unreachable!()
    };
    let symbol = JsValue::Symbol(JsSymbol::new(Some(Arc::from(vec![0xd800; 1024]))));
    let text = JsValue::utf16(vec![65; 8192]);
    let supplied = runtime
        .copy_arguments(&[object, symbol.clone(), text.clone()])
        .unwrap();
    let bound = runtime
        .object(
            ObjectKind::Bound {
                target: runtime.get_global("Object"),
                this: JsValue::Undefined,
                args: vec![JsValue::Number(17.0)],
            },
            Some(runtime.function_prototype),
        )
        .unwrap();
    let (_, _, incoming, _) = runtime
        .flatten_bound_arguments(bound.clone(), JsValue::Undefined, supplied, Some(bound))
        .unwrap();
    assert_eq!(runtime.argument_scratch.len(), 2);
    runtime
        .push_frame(
            id,
            0,
            runtime.global_env,
            JsValue::Undefined,
            incoming,
            None,
            None,
            FrameKind::Function,
        )
        .unwrap();
    assert_eq!(
        runtime
            .argument_scratch
            .iter()
            .filter(|entry| entry.bytes == 0)
            .count(),
        1
    );
    runtime.release_argument_scratch().unwrap();
    runtime.collect();
    assert!(runtime.deferred_fault.is_none());
    assert!(runtime.get_object(object_id).is_ok());
    let values = runtime.frames[0].incoming_arguments.as_ref().unwrap();
    assert_eq!(values[0], JsValue::Number(17.0));
    assert_eq!(values[2], symbol);
    assert_eq!(values[3], text);
    let retained = runtime.stats.owned_heap_bytes;
    runtime.frames.clear();
    runtime.collect();
    assert!(runtime.stats.owned_heap_bytes + 16_384 < retained);
}

#[test]
fn private_list_promotion_never_releases_an_unrelated_scratch_buffer() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let list = runtime.arguments_new().unwrap();
    runtime
        .arguments_append(&list, JsValue::string("private incoming"))
        .unwrap();
    let incoming = runtime.arguments_take(&list).unwrap();
    let unrelated = runtime
        .copy_arguments(&[JsValue::utf16(vec![65; 4096])])
        .unwrap();
    let charged = runtime.argument_scratch[0].bytes;
    let owned = runtime.stats.owned_heap_bytes;
    runtime.promote_argument_scratch(&incoming).unwrap();
    assert_eq!(runtime.argument_scratch[0].bytes, charged);
    assert_eq!(runtime.stats.owned_heap_bytes, owned);
    drop(unrelated);
    runtime.release_argument_scratch().unwrap();
    assert_eq!(runtime.stats.owned_heap_bytes, owned - charged);
    assert_eq!(incoming, vec![JsValue::string("private incoming")]);
}

#[test]
fn fixed_utf8_decoder_scratch_preserves_multibyte_validation_and_surrogates() {
    for name in ["decodeURI", "decodeURIComponent"] {
        for (source, expected) in [
            ("%C3%B0", vec![0x00f0]),
            ("%E6%9D%B1", vec![0x6771]),
            ("%F0%9F%98%80", vec![0xd83d, 0xde00]),
        ] {
            assert_eq!(uri_transform(&key(source), name).unwrap(), expected);
        }
        for source in [
            "%C3",
            "%E6%9D",
            "%F0%9F%98",
            "%F0%9Fz",
            "%C0%AF",
            "%ED%A0%80",
            "%F4%90%80%80",
            "%F0%00%80%80",
        ] {
            let error = uri_transform(&key(source), name).unwrap_err();
            assert_eq!(error.name, "URIError", "{name} {source}");
        }
        assert_eq!(
            uri_transform(&[0xd800, 37, 52, 49, 0xdc00], name).unwrap(),
            vec![0xd800, 65, 0xdc00]
        );
    }
    assert_eq!(
        uri_transform(&key("%2f%3F%23"), "decodeURI").unwrap(),
        key("%2f%3F%23")
    );
    assert!(uri_transform(&[0xd800], "encodeURI").is_err());
}
