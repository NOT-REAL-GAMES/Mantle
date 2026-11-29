use super::*;

#[test]
fn compatibility_profile_keeps_measured_global_bounds() {
    let limits = JsRuntime::new(JsLimits::default()).limits().clone();
    assert_eq!(limits.fuel, 10_000_000);
    assert_eq!(limits.active_time, std::time::Duration::from_secs(2));
    assert_eq!(limits.heap_bytes, 16 * 1024 * 1024);
    assert_eq!(limits.programs, 256);
    assert_eq!(limits.regexp, JsRegExpLimits::default());
}

#[test]
fn conformance_profile_is_the_ceiling_an_embedding_may_ask_for() {
    let conformance = JsLimits::conformance();
    assert_eq!(conformance.fuel, 400_000_000);
    assert_eq!(conformance.active_time, std::time::Duration::from_secs(40));
    assert_eq!(conformance.heap_bytes, 128 * 1024 * 1024);
    assert_eq!(conformance.programs, 131_072);
    assert_eq!(conformance.regexp, JsRegExpLimits::conformance());
    assert_ne!(conformance.regexp, JsRegExpLimits::default());
    // Everything else is the page profile.
    let page = JsLimits::default();
    assert_eq!(
        (
            conformance.frames,
            conformance.registers,
            conformance.pending_jobs
        ),
        (page.frames, page.registers, page.pending_jobs)
    );
    let runtime = JsRuntime::new(conformance.clone());
    assert_eq!(runtime.limits().fuel, conformance.fuel);
    assert_eq!(runtime.limits().active_time, conformance.active_time);
    assert_eq!(runtime.limits().heap_bytes, conformance.heap_bytes);
    assert_eq!(runtime.limits().programs, conformance.programs);
    assert_eq!(runtime.limits().regexp, conformance.regexp);
    // A request beyond the profile is clamped to it, and a page realm's
    // limits do not move.
    let greedy = JsRuntime::new(JsLimits {
        fuel: u64::MAX,
        active_time: std::time::Duration::from_secs(3600),
        heap_bytes: usize::MAX,
        programs: usize::MAX,
        regexp: JsRegExpLimits {
            groups: usize::MAX,
            terms: usize::MAX,
            nesting: usize::MAX,
            states: usize::MAX,
        },
        ..JsLimits::default()
    });
    assert_eq!(greedy.limits().fuel, conformance.fuel);
    assert_eq!(greedy.limits().active_time, conformance.active_time);
    assert_eq!(greedy.limits().heap_bytes, conformance.heap_bytes);
    assert_eq!(greedy.limits().programs, conformance.programs);
    assert_eq!(greedy.limits().regexp, conformance.regexp);
}

fn program(code: Vec<JsInstruction>, registers: u16) -> JsProgram {
    JsProgram {
        module: None,
        source: None,
        source_url: "test.js".into(),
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
            code,
            register_count: registers,
            strict: false,
            locations: Vec::new(),
        }],
    }
}
#[test]
fn arithmetic_runs_verified_bytecode() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(program(
            vec![
                JsInstruction::Constant {
                    dst: 0,
                    value: JsConstant::Number(4.0),
                },
                JsInstruction::Constant {
                    dst: 1,
                    value: JsConstant::Number(7.0),
                },
                JsInstruction::Binary {
                    dst: 2,
                    op: JsBinaryOp::Multiply,
                    left: 0,
                    right: 1,
                },
                JsInstruction::Return { value: 2 },
            ],
            3,
        ))
        .unwrap();
    while runtime.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    assert_eq!(runtime.last_result(), &JsValue::Number(28.0));
}
#[test]
fn invalid_register_rejected() {
    assert!(verify_js(&program(vec![JsInstruction::Return { value: 1 }], 1)).is_err());
}
#[test]
fn fuel_cannot_be_caught() {
    let mut runtime = JsRuntime::new(JsLimits {
        fuel: 10,
        ..JsLimits::default()
    });
    runtime
        .install(program(
            vec![
                JsInstruction::PushCatch {
                    target: 2,
                    register: 0,
                },
                JsInstruction::Jump { target: 1 },
                JsInstruction::Return { value: 0 },
            ],
            1,
        ))
        .unwrap();
    assert!(matches!(
        runtime.run(&mut JsEmptyHost),
        Err(JsError::Resource(_))
    ));
}
#[test]
fn strings_keep_lone_surrogates() {
    let value = JsValue::utf16(vec![0xd800]);
    assert_eq!(value.as_string().unwrap(), "�");
    assert_eq!(value, JsValue::utf16(vec![0xd800]));
}

fn call(runtime: &mut JsRuntime, function: JsValue, this: JsValue, args: Vec<JsValue>) -> JsValue {
    runtime.enqueue_call(function, this, args).unwrap();
    while runtime.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    runtime.last_result().clone()
}

#[test]
fn regular_expression_captures_and_last_index_are_real() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let constructor = runtime.get_global("RegExp");
    let regex = call(
        &mut runtime,
        constructor,
        JsValue::Undefined,
        vec![JsValue::string("([a-z]+)([0-9])"), JsValue::string("gi")],
    );
    let keep = runtime.retain(regex.clone());
    let exec = runtime
        .read_property(&regex, "exec", &mut JsEmptyHost)
        .unwrap();
    let matched = call(
        &mut runtime,
        exec.clone(),
        regex.clone(),
        vec![JsValue::string("AbC2!")],
    );
    assert_eq!(
        runtime
            .read_property(&matched, "1", &mut JsEmptyHost)
            .unwrap(),
        JsValue::string("AbC")
    );
    assert_eq!(
        runtime
            .read_property(&regex, "lastIndex", &mut JsEmptyHost)
            .unwrap(),
        JsValue::Number(4.0)
    );
    assert_eq!(
        call(
            &mut runtime,
            exec,
            regex.clone(),
            vec![JsValue::string("AbC2!")]
        ),
        JsValue::Null
    );
    assert_eq!(
        runtime
            .read_property(&regex, "lastIndex", &mut JsEmptyHost)
            .unwrap(),
        JsValue::Number(0.0)
    );
    runtime.release(keep);
}

#[test]
fn uri_encoding_rejects_lone_surrogates_without_replacing_them() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let function = runtime.get_global("encodeURIComponent");
    assert_eq!(
        call(
            &mut runtime,
            function.clone(),
            JsValue::Undefined,
            vec![JsValue::string("東京 😀")]
        ),
        JsValue::string("%E6%9D%B1%E4%BA%AC%20%F0%9F%98%80")
    );
    runtime
        .enqueue_call(
            function,
            JsValue::Undefined,
            vec![JsValue::utf16(vec![0xd800])],
        )
        .unwrap();
    assert!(matches!(
        runtime.run(&mut JsEmptyHost),
        Err(JsError::Exception { .. })
    ));
}

#[test]
fn native_resource_termination_is_not_a_guest_error() {
    struct Host;
    impl JsHost for Host {
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            Err(JsException::resource("host work exhausted"))
        }
    }
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.define_global("host", JsValue::HostFunction("bounded".into()));
    runtime
        .install(program(
            vec![
                JsInstruction::PushCatch {
                    target: 5,
                    register: 0,
                },
                JsInstruction::GetName {
                    dst: 0,
                    name: "host".into(),
                },
                JsInstruction::Constant {
                    dst: 1,
                    value: JsConstant::Undefined,
                },
                JsInstruction::Call {
                    dst: 2,
                    callee: 0,
                    this: 1,
                    args: vec![],
                },
                JsInstruction::Return { value: 2 },
                JsInstruction::Return { value: 0 },
            ],
            3,
        ))
        .unwrap();
    assert!(
        matches!(runtime.run(&mut Host), Err(JsError::Resource(message)) if message.starts_with("host work exhausted at test.js:"))
    );
}

#[test]
fn foreign_realm_objects_cannot_be_dereferenced() {
    let mut first = JsRuntime::new(JsLimits::default());
    let object = first.create_object().unwrap();
    let mut second = JsRuntime::new(JsLimits::default());
    assert!(matches!(
        second.read_property(&object, "anything", &mut JsEmptyHost),
        Err(JsError::Internal(_))
    ));
}

#[test]
fn regex_backtracking_is_charged_and_bounded() {
    let mut runtime = JsRuntime::new(JsLimits {
        fuel: 500,
        ..JsLimits::default()
    });
    let constructor = runtime.get_global("RegExp");
    let regex = call(
        &mut runtime,
        constructor,
        JsValue::Undefined,
        vec![JsValue::string("(a+)+$")],
    );
    let keep = runtime.retain(regex.clone());
    let method = runtime
        .read_property(&regex, "test", &mut JsEmptyHost)
        .unwrap();
    runtime
        .enqueue_call(method, regex, vec![JsValue::string("aaaaaaaaaaaaaaaa!")])
        .unwrap();
    assert!(matches!(
        runtime.run(&mut JsEmptyHost),
        Err(JsError::Resource(_))
    ));
    runtime.release(keep);
}

#[test]
fn host_work_is_drained_even_when_the_host_operation_fails() {
    struct CostHost {
        pending: u64,
    }
    impl JsHost for CostHost {
        fn take_charged_units(&mut self) -> u64 {
            std::mem::take(&mut self.pending)
        }
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            self.pending = 100;
            Err(JsException::new("Error", "ordinary catchable host failure"))
        }
    }
    let mut runtime = JsRuntime::new(JsLimits {
        fuel: 64,
        ..JsLimits::default()
    });
    runtime
        .enqueue_call(
            JsValue::HostFunction("work".into()),
            JsValue::Undefined,
            Vec::new(),
        )
        .unwrap();
    let mut host = CostHost { pending: 0 };
    assert!(matches!(runtime.run(&mut host), Err(JsError::Resource(_))));
    assert_eq!(host.pending, 0);
    assert!(runtime.stats().max_job_charged_units >= 132);
}

#[test]
fn compiler_worker_cpu_is_included_in_the_calling_job_budget() {
    struct WorkerHost {
        elapsed: std::time::Duration,
    }
    impl JsHost for WorkerHost {
        fn take_external_active_time(&mut self) -> std::time::Duration {
            std::mem::take(&mut self.elapsed)
        }
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            self.elapsed = std::time::Duration::from_millis(500);
            Ok(JsValue::Undefined)
        }
    }
    let mut runtime = JsRuntime::new(JsLimits {
        active_time: std::time::Duration::from_millis(250),
        ..JsLimits::default()
    });
    runtime
        .enqueue_call(
            JsValue::HostFunction("compiler".into()),
            JsValue::Undefined,
            Vec::new(),
        )
        .unwrap();
    let mut host = WorkerHost {
        elapsed: std::time::Duration::ZERO,
    };
    assert!(matches!(runtime.run(&mut host), Err(JsError::Resource(_))));
    assert_eq!(runtime.stats().external_active_micros, 500_000);
    assert!(runtime.stats().max_job_active_micros >= 500_000);
}

#[test]
fn bytecode_constant_storage_is_charged_before_execution() {
    let mut runtime = JsRuntime::new(JsLimits {
        heap_bytes: 1024 * 1024,
        ..JsLimits::default()
    });
    let result = runtime.install(program(
        vec![
            JsInstruction::Constant {
                dst: 0,
                value: JsConstant::String(vec![65; 600_000].into()),
            },
            JsInstruction::Return { value: 0 },
        ],
        1,
    ));
    assert!(matches!(result, Err(JsError::Resource(_))));
    assert_eq!(runtime.stats().instructions, 0);
}

#[test]
fn immutable_utf16_arguments_share_storage_without_copy_charges() {
    let mut runtime = JsRuntime::new(JsLimits {
        fuel: 100,
        ..JsLimits::default()
    });
    let original = JsValue::utf16(vec![0xd800; 100_000]);
    let constructor = runtime.get_global("String");
    let result = call(
        &mut runtime,
        constructor,
        JsValue::Undefined,
        vec![original.clone()],
    );
    let (JsValue::String(before), JsValue::String(after)) = (original, result) else {
        panic!("expected strings")
    };
    assert!(std::sync::Arc::ptr_eq(&before, &after));
    assert!(runtime.stats().charged_units < 100);
    assert_eq!(after[0], 0xd800);
}
#[test]
fn regular_expression_result_shares_original_input_storage() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let constructor = runtime.get_global("RegExp");
    let regex = call(
        &mut runtime,
        constructor,
        JsValue::Undefined,
        vec![JsValue::string("x")],
    );
    let exec = runtime
        .read_property(&regex, "exec", &mut JsEmptyHost)
        .unwrap();
    let original = JsValue::string("x repeated input");
    let result = call(&mut runtime, exec, regex, vec![original.clone()]);
    let input = runtime
        .read_property(&result, "input", &mut JsEmptyHost)
        .unwrap();
    let (JsValue::String(before), JsValue::String(after)) = (original, input) else {
        panic!("expected strings")
    };
    assert!(std::sync::Arc::ptr_eq(&before, &after));
}

#[test]
fn substring_search_is_linear_for_overlapping_prefixes() {
    let mut runtime = JsRuntime::new(JsLimits {
        fuel: 50_000,
        ..JsLimits::default()
    });
    let text = JsValue::utf16(vec![97; 10_000]);
    let mut pattern = vec![97; 500];
    pattern.push(98);
    let method = runtime
        .read_property(&text, "indexOf", &mut JsEmptyHost)
        .unwrap();
    assert_eq!(
        call(&mut runtime, method, text, vec![JsValue::utf16(pattern)]),
        JsValue::Number(-1.0)
    );
    assert!(runtime.stats().string_charged_units < 35_000);
}
#[test]
fn reverse_substring_search_keeps_overlaps_and_start_bound() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let text = JsValue::string("ababa");
    let method = runtime
        .read_property(&text, "lastIndexOf", &mut JsEmptyHost)
        .unwrap();
    assert_eq!(
        call(
            &mut runtime,
            method.clone(),
            text.clone(),
            vec![JsValue::string("aba")]
        ),
        JsValue::Number(2.0)
    );
    assert_eq!(
        call(
            &mut runtime,
            method.clone(),
            text.clone(),
            vec![JsValue::string("aba"), JsValue::Number(1.0)]
        ),
        JsValue::Number(0.0)
    );
    assert_eq!(
        call(
            &mut runtime,
            method,
            text,
            vec![JsValue::string(""), JsValue::Number(3.0)]
        ),
        JsValue::Number(3.0)
    );
}

fn eval_program(strict: bool, argument: JsConstant) -> JsProgram {
    let mut code = program(
        vec![
            JsInstruction::GetName {
                dst: 0,
                name: "eval".into(),
            },
            JsInstruction::Constant {
                dst: 1,
                value: argument,
            },
            JsInstruction::DirectEval {
                dst: 2,
                callee: 0,
                args: vec![1],
            },
            JsInstruction::Return { value: 2 },
        ],
        3,
    );
    code.functions[0].strict = strict;
    code
}
#[test]
fn strict_direct_eval_forwards_inherited_context_and_keeps_declarations_local() {
    struct Compiler {
        called: bool,
    }
    impl JsHost for Compiler {
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            unreachable!()
        }
        fn compile(&mut self, _: &[u16], _: &str) -> Result<JsProgram, JsException> {
            panic!("strict direct eval must use the contextual compiler callback")
        }
        fn compile_eval(
            &mut self,
            source: &[u16],
            url: &str,
            inherited_strict: bool,
        ) -> Result<JsProgram, JsException> {
            assert!(inherited_strict);
            assert_eq!(source, "var secret=1".encode_utf16().collect::<Vec<_>>());
            assert_eq!(url, "<eval>");
            self.called = true;
            let mut result = program(
                vec![
                    JsInstruction::Constant {
                        dst: 0,
                        value: JsConstant::Number(1.0),
                    },
                    JsInstruction::SetName {
                        name: "secret".into(),
                        src: 0,
                    },
                    JsInstruction::Return { value: 0 },
                ],
                1,
            );
            result.functions[0].strict = true;
            result.functions[0].locals.push("secret".into());
            Ok(result)
        }
    }
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.define_global("secret", JsValue::Number(7.0));
    runtime
        .install(eval_program(
            true,
            JsConstant::String("var secret=1".encode_utf16().collect::<Vec<_>>().into()),
        ))
        .unwrap();
    let mut compiler = Compiler { called: false };
    while runtime.run(&mut compiler).unwrap() == JsRunResult::Yielded {}
    assert!(compiler.called);
    assert_eq!(runtime.last_result(), &JsValue::Number(1.0));
    assert_eq!(runtime.get_global("secret"), JsValue::Number(7.0));
}
#[test]
fn strict_direct_eval_preserves_nonstring_and_shadowed_calls() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(eval_program(true, JsConstant::Number(42.0)))
        .unwrap();
    while runtime.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    assert_eq!(runtime.last_result(), &JsValue::Number(42.0));
    struct Shadow;
    impl JsHost for Shadow {
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            Ok(JsValue::Number(17.0))
        }
    }
    runtime.define_global("eval", JsValue::HostFunction("shadow".into()));
    runtime
        .install(eval_program(
            true,
            JsConstant::String(
                "ignored by shadow"
                    .encode_utf16()
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ))
        .unwrap();
    while runtime.run(&mut Shadow).unwrap() == JsRunResult::Yielded {}
    assert_eq!(runtime.last_result(), &JsValue::Number(17.0));
}
#[test]
fn eval_source_with_own_strict_directive_is_isolated_for_direct_and_indirect_calls() {
    struct Compiler;
    impl JsHost for Compiler {
        fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
            unreachable!()
        }
        fn compile(&mut self, _: &[u16], _: &str) -> Result<JsProgram, JsException> {
            let mut result = program(
                vec![
                    JsInstruction::Constant {
                        dst: 0,
                        value: JsConstant::Number(99.0),
                    },
                    JsInstruction::SetName {
                        name: "leaked".into(),
                        src: 0,
                    },
                    JsInstruction::Return { value: 0 },
                ],
                1,
            );
            result.functions[0].strict = true;
            result.functions[0].locals.push("leaked".into());
            Ok(result)
        }
    }
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(eval_program(
            false,
            JsConstant::String(
                "'use strict'; var leaked=99"
                    .encode_utf16()
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ))
        .unwrap();
    while runtime.run(&mut Compiler).unwrap() == JsRunResult::Yielded {}
    assert_eq!(runtime.last_result(), &JsValue::Number(99.0));
    assert_eq!(runtime.get_global("leaked"), JsValue::Undefined);
    let indirect = runtime.get_global("eval");
    runtime
        .enqueue_call(
            indirect,
            JsValue::Undefined,
            vec![JsValue::string("'use strict'")],
        )
        .unwrap();
    while runtime.run(&mut Compiler).unwrap() == JsRunResult::Yielded {}
    assert_eq!(runtime.last_result(), &JsValue::Number(99.0));
    assert_eq!(runtime.get_global("leaked"), JsValue::Undefined);
}

#[test]
fn pending_finally_return_remains_a_gc_root_after_register_overwrite() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(program(
            vec![
                JsInstruction::PushFinally { target: 6 },
                JsInstruction::Object { dst: 0 },
                JsInstruction::Constant {
                    dst: 1,
                    value: JsConstant::String("answer".encode_utf16().collect::<Vec<_>>().into()),
                },
                JsInstruction::Constant {
                    dst: 2,
                    value: JsConstant::Number(42.0),
                },
                JsInstruction::SetProperty {
                    object: 0,
                    key: 1,
                    value: 2,
                },
                JsInstruction::Return { value: 0 },
                JsInstruction::Constant {
                    dst: 0,
                    value: JsConstant::Undefined,
                },
                JsInstruction::Constant {
                    dst: 3,
                    value: JsConstant::Number(0.0),
                },
                JsInstruction::Constant {
                    dst: 4,
                    value: JsConstant::Number(5000.0),
                },
                JsInstruction::Constant {
                    dst: 5,
                    value: JsConstant::Number(1.0),
                },
                JsInstruction::Object { dst: 6 },
                JsInstruction::Binary {
                    dst: 3,
                    op: JsBinaryOp::Add,
                    left: 3,
                    right: 5,
                },
                JsInstruction::Binary {
                    dst: 7,
                    op: JsBinaryOp::Less,
                    left: 3,
                    right: 4,
                },
                JsInstruction::JumpIfFalse {
                    condition: 7,
                    target: 15,
                },
                JsInstruction::Jump { target: 10 },
                JsInstruction::EndFinally,
                JsInstruction::Return { value: 0 },
            ],
            8,
        ))
        .unwrap();
    while runtime.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    assert!(runtime.stats().collections > 0);
    let returned = runtime.last_result().clone();
    assert_eq!(
        runtime
            .read_property(&returned, "answer", &mut JsEmptyHost)
            .unwrap(),
        JsValue::Number(42.0)
    );
}

#[test]
fn rethrown_pending_completion_preserves_original_throw_location() {
    let mut code = program(
        vec![
            JsInstruction::PushFinally { target: 3 },
            JsInstruction::Constant {
                dst: 0,
                value: JsConstant::String("original".encode_utf16().collect::<Vec<_>>().into()),
            },
            JsInstruction::Throw { value: 0 },
            JsInstruction::Constant {
                dst: 0,
                value: JsConstant::Undefined,
            },
            JsInstruction::EndFinally,
            JsInstruction::Return { value: 0 },
        ],
        1,
    );
    code.source_url = "fixture:original.js".into();
    code.functions[0].locations = vec![
        JsLocation {
            line: 99,
            column: 1
        };
        6
    ];
    code.functions[0].locations[2] = JsLocation { line: 9, column: 7 };
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.install(code).unwrap();
    let error = runtime.run(&mut JsEmptyHost).unwrap_err();
    assert_eq!(
        error,
        JsError::Exception {
            value: JsValue::string("original"),
            source_url: "fixture:original.js".into(),
            location: JsLocation { line: 9, column: 7 },
        }
    );
}

#[test]
fn malformed_finally_control_flow_is_an_uncatchable_verification_error() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime
        .install(program(
            vec![
                JsInstruction::PushCatch {
                    target: 2,
                    register: 0,
                },
                JsInstruction::EndFinally,
                JsInstruction::Return { value: 0 },
            ],
            1,
        ))
        .unwrap();
    assert!(matches!(
        runtime.run(&mut JsEmptyHost),
        Err(JsError::Verification(_))
    ));
    assert!(
        verify_js(&program(
            vec![JsInstruction::AbruptJump {
                target: 0,
                handler_depth: 257,
                scope_depth: 0,
            }],
            1
        ))
        .is_err()
    );
}

#[test]
fn class_instructions_verify_references_and_strict_function_kind() {
    let mut candidate = program(
        vec![
            JsInstruction::Class {
                dst: 0,
                constructor: 0,
                name: "C".into(),
                superclass: None,
            },
            JsInstruction::Return { value: 0 },
        ],
        1,
    );
    assert!(verify_js(&candidate).is_err());
    candidate.functions[0].strict = true;
    assert!(verify_js(&candidate).is_ok());
    candidate.functions[0].arrow = true;
    assert!(verify_js(&candidate).is_err());
    candidate.functions[0].arrow = false;
    candidate.functions[0].code[0] = JsInstruction::ClassMethod {
        class: 0,
        key: 0,
        function: 2,
        kind: JsClassMethodKind::Method,
        is_static: false,
    };
    assert!(verify_js(&candidate).is_err());
    candidate.functions[0].code[0] = JsInstruction::SuperReference {
        base: 0,
        receiver: 1,
    };
    assert!(verify_js(&candidate).is_err());
    candidate.functions[0].code[0] = JsInstruction::SuperCall {
        dst: 0,
        callee: 1,
        args: vec![],
    };
    assert!(verify_js(&candidate).is_err());
}

#[test]
fn intrinsic_to_string_checks_both_registers() {
    for (dst, value) in [(1, 0), (0, 1)] {
        assert!(
            verify_js(&program(
                vec![
                    JsInstruction::ToString { dst, value },
                    JsInstruction::Return { value: 0 }
                ],
                1
            ))
            .is_err()
        );
    }
    assert!(
        verify_js(&program(
            vec![
                JsInstruction::ToString { dst: 0, value: 0 },
                JsInstruction::Return { value: 0 }
            ],
            1
        ))
        .is_ok()
    );
}

#[test]
fn intrinsic_to_string_preserves_primitives_without_global_lookup() {
    for (input, expected) in [
        (JsConstant::Undefined, JsValue::string("undefined")),
        (JsConstant::Null, JsValue::string("null")),
        (JsConstant::Boolean(false), JsValue::string("false")),
        (JsConstant::Number(-0.0), JsValue::string("0")),
        (JsConstant::Number(f64::NAN), JsValue::string("NaN")),
        (
            JsConstant::String(vec![0xd800, 0, 0xdc00].into()),
            JsValue::utf16(vec![0xd800, 0, 0xdc00]),
        ),
    ] {
        let mut runtime = JsRuntime::new(JsLimits::default());
        runtime.define_global("String", JsValue::Undefined);
        runtime
            .install(program(
                vec![
                    JsInstruction::Constant {
                        dst: 0,
                        value: input,
                    },
                    JsInstruction::ToString { dst: 0, value: 0 },
                    JsInstruction::Return { value: 0 },
                ],
                1,
            ))
            .unwrap();
        while runtime.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
        assert_eq!(runtime.last_result(), &expected);
    }
}
