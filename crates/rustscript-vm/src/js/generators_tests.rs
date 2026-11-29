use super::*;
use JsConstant as C;
use JsInstruction as I;

fn function(generator: bool, code: Vec<I>, registers: u16) -> JsFunction {
    JsFunction {
        name: "generator-storage".into(),
        params: vec![],
        parameter_plan: None,
        locals: vec![],
        lexicals: vec![],
        arrow: false,
        generator,
        async_function: false,
        code,
        register_count: registers,
        strict: true,
        locations: vec![],
    }
}
fn install(vm: &mut JsRuntime, definition: JsFunction, extra: Vec<JsFunction>) -> JsValue {
    let mut functions = vec![function(false, vec![I::Return { value: 0 }], 1), definition];
    functions.extend(extra);
    let program = vm
        .add_program(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:generator-storage.js".into(),
            functions,
            entry: 0,
        })
        .unwrap();
    vm.closure(program, 1, vm.global_env).unwrap()
}
fn run(vm: &mut JsRuntime, host: &mut impl JsHost) -> Result<(), JsError> {
    while vm.run(host)? == JsRunResult::Yielded {}
    Ok(())
}
fn call(
    vm: &mut JsRuntime,
    callee: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
    host: &mut impl JsHost,
) -> Result<JsValue, JsError> {
    vm.enqueue_call(callee, this, args).unwrap();
    run(vm, host)?;
    Ok(vm.last_result.clone())
}
fn method(vm: &JsRuntime, name: &str) -> JsValue {
    vm.descriptor(vm.generator_prototype, &pkey(name))
        .unwrap()
        .unwrap()
        .value
}
fn state<'a>(vm: &'a JsRuntime, value: &JsValue) -> &'a generators::Generator {
    let JsValue::Object(id) = value else {
        panic!("generator")
    };
    let ObjectKind::Generator(state) = &vm.get_object(*id).unwrap().kind else {
        panic!("generator brand")
    };
    state
}
fn field(vm: &JsRuntime, value: &JsValue, name: &str) -> JsValue {
    let JsValue::Object(id) = value else {
        panic!("result object")
    };
    vm.descriptor(*id, &pkey(name)).unwrap().unwrap().value
}
struct Factory {
    value: Option<JsValue>,
}
impl JsHost for Factory {
    fn roots(&self) -> Vec<JsValue> {
        self.value.iter().cloned().collect()
    }
    fn call(&mut self, name: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        assert_eq!(name, "factory");
        Ok(self.value.take().expect("factory called once"))
    }
}

#[test]
fn suspended_parameter_is_sole_object_root_and_completion_releases_frame_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let payload = vm.ordinary().unwrap();
    let JsValue::Object(payload_id) = payload else {
        panic!("object")
    };
    let text: Arc<[u16]> = vec![0xd800; 4096].into();
    let weak = Arc::downgrade(&text);
    vm.own_set(payload_id, key("text"), JsValue::String(text))
        .unwrap();
    let mut definition = function(
        true,
        vec![
            I::GeneratorStart,
            I::GetName {
                dst: 0,
                name: "p".into(),
            },
            I::Yield { dst: 1, value: 0 },
            I::Return { value: 1 },
        ],
        2,
    );
    definition.params = vec!["p".into()];
    let closure = install(&mut vm, definition, vec![]);
    let generator = call(
        &mut vm,
        closure,
        JsValue::Undefined,
        vec![payload],
        &mut JsEmptyHost,
    )
    .unwrap();
    let root = vm.retain(generator.clone());
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(vm.get_object(payload_id).is_ok());
    assert!(weak.upgrade().is_some());
    assert_eq!(state(&vm, &generator).frames.len(), 1);
    let next = method(&vm, "next");
    let result = call(&mut vm, next, generator.clone(), vec![], &mut JsEmptyHost).unwrap();
    assert_eq!(field(&vm, &result, "value"), JsValue::Object(payload_id));
    vm.last_result = JsValue::Undefined;
    vm.collect();
    let ret = method(&vm, "return");
    let result = call(
        &mut vm,
        ret,
        generator.clone(),
        vec![JsValue::Number(7.0)],
        &mut JsEmptyHost,
    )
    .unwrap();
    assert_eq!(field(&vm, &result, "done"), JsValue::Boolean(true));
    assert_eq!(state(&vm, &generator).state, generators::State::Completed);
    assert_eq!(
        state(&vm, &generator).frames.capacity(),
        0,
        "completed generator retains no resumable frame allocation"
    );
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(vm.get_object(payload_id).is_err());
    assert!(weak.upgrade().is_none());
    assert!(vm.deferred_fault.is_none());
    vm.release(root);
}

#[test]
fn suspended_finally_traces_pending_return_after_value_register_is_cleared() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let payload = vm.ordinary().unwrap();
    let JsValue::Object(id) = payload else {
        panic!("object")
    };
    vm.define_global("factory", JsValue::HostFunction("factory".into()));
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::PushFinally { target: 5 },
                I::GetName {
                    dst: 0,
                    name: "factory".into(),
                },
                I::Call {
                    dst: 1,
                    callee: 0,
                    this: 2,
                    args: vec![],
                },
                I::Return { value: 1 },
                I::Constant {
                    dst: 1,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 3,
                    value: C::Number(1.0),
                },
                I::Yield { dst: 2, value: 3 },
                I::EndFinally,
            ],
            4,
        ),
        vec![],
    );
    let mut host = Factory {
        value: Some(payload),
    };
    let generator = call(&mut vm, closure, JsValue::Undefined, vec![], &mut host).unwrap();
    let root = vm.retain(generator.clone());
    let next = method(&vm, "next");
    let first = call(&mut vm, next.clone(), generator.clone(), vec![], &mut host).unwrap();
    assert_eq!(field(&vm, &first, "done"), JsValue::Boolean(false));
    assert!(host.value.is_none());
    vm.last_result = JsValue::Undefined;
    vm.host_roots.clear();
    vm.collect();
    assert!(
        vm.get_object(id).is_ok(),
        "only suspended ActiveFinally retains return object"
    );
    let last = call(&mut vm, next, generator.clone(), vec![], &mut host).unwrap();
    assert_eq!(field(&vm, &last, "value"), JsValue::Object(id));
    assert_eq!(field(&vm, &last, "done"), JsValue::Boolean(true));
    assert_eq!(state(&vm, &generator).frames.capacity(), 0);
    vm.release(root);
}

#[test]
fn suspended_finally_is_the_sole_strong_symbol_trace_after_register_clear() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let symbol = JsSymbol::new(None);
    let identity = symbol.identity();
    vm.define_global("factory", JsValue::HostFunction("factory".into()));
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::PushFinally { target: 5 },
                I::GetName {
                    dst: 0,
                    name: "factory".into(),
                },
                I::Call {
                    dst: 1,
                    callee: 0,
                    this: 2,
                    args: vec![],
                },
                I::Return { value: 1 },
                I::Constant {
                    dst: 1,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 3,
                    value: C::Number(1.0),
                },
                I::Yield { dst: 2, value: 3 },
                I::EndFinally,
            ],
            4,
        ),
        vec![],
    );
    let mut host = Factory {
        value: Some(JsValue::Symbol(symbol)),
    };
    let generator = call(&mut vm, closure, JsValue::Undefined, vec![], &mut host).unwrap();
    let next = method(&vm, "next");
    let first = call(&mut vm, next.clone(), generator.clone(), vec![], &mut host).unwrap();
    assert_eq!(field(&vm, &first, "done"), JsValue::Boolean(false));
    assert!(host.value.is_none());
    vm.last_result = JsValue::Undefined;
    vm.host_roots.clear();
    let suspended = state(&vm, &generator);
    assert!(suspended.frames.iter().all(|frame| {
        frame
            .registers
            .iter()
            .all(|value| !matches!(value, JsValue::Symbol(symbol) if symbol.identity() == identity))
    }));
    let mut pending = GcTrace::with_symbols([identity].into_iter(), 1, 16).unwrap();
    suspended.trace(&mut pending);
    assert!(pending.symbol_is_marked(identity));
    let last = call(&mut vm, next, generator.clone(), vec![], &mut host).unwrap();
    assert!(
        matches!(field(&vm, &last, "value"), JsValue::Symbol(symbol) if symbol.identity() == identity)
    );
    assert_eq!(field(&vm, &last, "done"), JsValue::Boolean(true));
    let mut pending = GcTrace::with_symbols([identity].into_iter(), 1, 0).unwrap();
    state(&vm, &generator).trace(&mut pending);
    assert!(!pending.symbol_is_marked(identity));
    assert!(pending.pop().is_none());
}

#[test]
fn cancel_drops_active_payload_and_paused_vector_without_stealing_new_gc_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.define_global("factory", JsValue::HostFunction("factory".into()));
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::GetName {
                    dst: 0,
                    name: "factory".into(),
                },
                I::Call {
                    dst: 1,
                    callee: 0,
                    this: 2,
                    args: vec![],
                },
                I::Jump { target: 3 },
            ],
            3,
        ),
        vec![],
    );
    let text: Arc<[u16]> = vec![0xdc00; 4096].into();
    let weak = Arc::downgrade(&text);
    let mut host = Factory {
        value: Some(JsValue::String(text)),
    };
    let generator = call(&mut vm, closure, JsValue::Undefined, vec![], &mut host).unwrap();
    let root = vm.retain(generator.clone());
    let next = method(&vm, "next");
    vm.enqueue_call(next, generator.clone(), vec![]).unwrap();
    for _ in 0..64 {
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
        if host.value.is_none() {
            break;
        }
    }
    assert!(host.value.is_none());
    assert_eq!(state(&vm, &generator).state, generators::State::Executing);
    vm.host_roots.clear();
    vm.collect();
    let unrelated = vm.ordinary().unwrap();
    let unrelated_root = vm.retain(unrelated);
    let debt = vm.bytes_since_collection;
    vm.cancel();
    assert!(
        weak.upgrade().is_none(),
        "actual active-register payload must drop before GC"
    );
    assert_eq!(state(&vm, &generator).frames.capacity(), 0);
    assert_eq!(state(&vm, &generator).state, generators::State::Completed);
    assert!(
        vm.bytes_since_collection >= debt,
        "cancel must not subtract another allocation's epoch debt"
    );
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    vm.release(root);
    vm.release(unrelated_root);
}

#[test]
fn nested_resume_checks_active_frame_limit_before_mutating_inner_state() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let closure = install(
        &mut vm,
        function(true, vec![I::GeneratorStart, I::Return { value: 0 }], 1),
        vec![],
    );
    let inner = call(
        &mut vm,
        closure,
        JsValue::Undefined,
        vec![],
        &mut JsEmptyHost,
    )
    .unwrap();
    vm.define_global("inner", inner.clone());
    vm.define_global("resume", method(&vm, "next"));
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::GetName {
                    dst: 0,
                    name: "inner".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "resume".into(),
                },
                I::Call {
                    dst: 2,
                    callee: 1,
                    this: 0,
                    args: vec![],
                },
                I::Return { value: 2 },
            ],
            3,
        ),
        vec![],
    );
    let outer = call(
        &mut vm,
        closure,
        JsValue::Undefined,
        vec![],
        &mut JsEmptyHost,
    )
    .unwrap();
    let root = vm.retain(outer.clone());
    vm.limits.frames = 1;
    let next = method(&vm, "next");
    let error = call(&mut vm, next, outer.clone(), vec![], &mut JsEmptyHost).unwrap_err();
    assert!(matches!(error,JsError::Resource(message) if message.contains("frame")));
    assert_eq!(state(&vm, &inner).state, generators::State::Start);
    assert_eq!(state(&vm, &inner).frames.len(), 1);
    assert_eq!(state(&vm, &outer).state, generators::State::Completed);
    assert_eq!(state(&vm, &outer).frames.capacity(), 0);
    vm.release(root);
}

#[test]
fn authored_private_continuations_and_unrelated_callee_yields_are_rejected() {
    for opcode in [
        I::YieldResult {
            mode: 0,
            value: 1,
            result: 2,
        },
        I::GeneratorReturn { value: 0 },
    ] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let closure = install(
            &mut vm,
            function(
                true,
                vec![I::GeneratorStart, opcode, I::Return { value: 0 }],
                3,
            ),
            vec![],
        );
        let generator = call(
            &mut vm,
            closure,
            JsValue::Undefined,
            vec![],
            &mut JsEmptyHost,
        )
        .unwrap();
        let next = method(&vm, "next");
        assert!(
            matches!(call(&mut vm,next,generator,vec![],&mut JsEmptyHost),Err(JsError::Verification(message)) if message.contains("trusted helper"))
        );
    }
    let mut vm = JsRuntime::new(JsLimits::default());
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::Closure {
                    dst: 0,
                    function: 2,
                },
                I::Call {
                    dst: 2,
                    callee: 0,
                    this: 1,
                    args: vec![],
                },
                I::Return { value: 2 },
            ],
            3,
        ),
        vec![function(
            false,
            vec![I::Yield { dst: 0, value: 1 }, I::Return { value: 0 }],
            2,
        )],
    );
    let generator = call(
        &mut vm,
        closure,
        JsValue::Undefined,
        vec![],
        &mut JsEmptyHost,
    )
    .unwrap();
    let next = method(&vm, "next");
    assert!(
        matches!(call(&mut vm,next,generator,vec![],&mut JsEmptyHost),Err(JsError::Verification(message)) if message.contains("lexical context"))
    );
}

#[test]
fn paused_recount_is_stable_and_failed_resume_preserves_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::Yield { dst: 0, value: 1 },
                I::Return { value: 0 },
            ],
            2,
        ),
        vec![],
    );
    let generator = call(
        &mut vm,
        closure,
        JsValue::Undefined,
        vec![],
        &mut JsEmptyHost,
    )
    .unwrap();
    let root = vm.retain(generator.clone());
    vm.collect();
    let accounted = vm.stats.owned_heap_bytes;
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, accounted);
    let capacity = state(&vm, &generator).frames.capacity();
    assert!(capacity > 0);
    // Source remains paused if the sent argument cannot be admitted. This is a
    // distinct operation from cancellation of an already executing generator.
    let text: Arc<[u16]> = vec![0x61; 4096].into();
    let next = method(&vm, "next");
    vm.enqueue_call(next, generator.clone(), vec![JsValue::String(text)])
        .unwrap();
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 8;
    let error = run(&mut vm, &mut JsEmptyHost).unwrap_err();
    assert!(matches!(error,JsError::Resource(message) if message.contains("heap")));
    assert_eq!(state(&vm, &generator).state, generators::State::Start);
    assert_eq!(state(&vm, &generator).frames.capacity(), capacity);
    vm.release(root);
}

#[test]
fn bound_generator_return_global_getter_handles_immediate_normal_and_typeof_completion() {
    for type_of in [false, true] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let closure = install(
            &mut vm,
            function(
                true,
                vec![
                    I::GeneratorStart,
                    I::Yield { dst: 0, value: 1 },
                    I::Return { value: 0 },
                ],
                2,
            ),
            vec![],
        );
        let generator = call(
            &mut vm,
            closure,
            JsValue::Undefined,
            vec![],
            &mut JsEmptyHost,
        )
        .unwrap();
        let next = method(&vm, "next");
        call(&mut vm, next, generator.clone(), vec![], &mut JsEmptyHost).unwrap();
        let ret = method(&vm, "return");
        let bind = vm
            .descriptor(vm.function_prototype, &pkey("bind"))
            .unwrap()
            .unwrap()
            .value;
        let getter = call(
            &mut vm,
            bind,
            ret,
            vec![generator, JsValue::Number(7.0)],
            &mut JsEmptyHost,
        )
        .unwrap();
        vm.define_accessor(vm.global_object, key("x"), Some(getter), None)
            .unwrap();
        let read = if type_of {
            I::TypeOfName {
                dst: 0,
                name: "x".into(),
            }
        } else {
            I::GetName {
                dst: 0,
                name: "x".into(),
            }
        };
        vm.install(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:generator-getter.js".into(),
            functions: vec![function(false, vec![read, I::Return { value: 0 }], 1)],
            entry: 0,
        })
        .unwrap();
        run(&mut vm, &mut JsEmptyHost).unwrap();
        if type_of {
            assert_eq!(vm.last_result, JsValue::string("object"));
        } else {
            assert_eq!(field(&vm, &vm.last_result, "value"), JsValue::Number(7.0));
            assert_eq!(field(&vm, &vm.last_result, "done"), JsValue::Boolean(true));
        }
    }
}

#[test]
fn bound_generator_throw_global_getter_preserves_caller_catch_continuation() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let closure = install(
        &mut vm,
        function(
            true,
            vec![
                I::GeneratorStart,
                I::Yield { dst: 0, value: 1 },
                I::Return { value: 0 },
            ],
            2,
        ),
        vec![],
    );
    let generator = call(
        &mut vm,
        closure,
        JsValue::Undefined,
        vec![],
        &mut JsEmptyHost,
    )
    .unwrap();
    let next = method(&vm, "next");
    call(&mut vm, next, generator.clone(), vec![], &mut JsEmptyHost).unwrap();
    let throw = method(&vm, "throw");
    let bind = vm
        .descriptor(vm.function_prototype, &pkey("bind"))
        .unwrap()
        .unwrap()
        .value;
    let getter = call(
        &mut vm,
        bind,
        throw,
        vec![generator, JsValue::Number(17.0)],
        &mut JsEmptyHost,
    )
    .unwrap();
    vm.define_accessor(vm.global_object, key("x"), Some(getter), None)
        .unwrap();
    vm.install(JsProgram {
        module: None,
        source: None,
        source_url: "fixture:generator-getter-throw.js".into(),
        functions: vec![function(
            false,
            vec![
                I::PushCatch {
                    target: 3,
                    register: 0,
                },
                I::TypeOfName {
                    dst: 1,
                    name: "x".into(),
                },
                I::Return { value: 1 },
                I::Return { value: 0 },
            ],
            2,
        )],
        entry: 0,
    })
    .unwrap();
    run(&mut vm, &mut JsEmptyHost).unwrap();
    assert_eq!(vm.last_result, JsValue::Number(17.0));
}

#[test]
fn function_poison_accessors_are_shared_inherited_and_configurable() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let closure = install(
        &mut vm,
        function(true, vec![I::GeneratorStart, I::Return { value: 0 }], 1),
        vec![],
    );
    let JsValue::Object(id) = closure else {
        panic!("closure")
    };
    for name in ["caller", "arguments"] {
        assert!(
            vm.get_object(id)
                .unwrap()
                .properties
                .iter()
                .all(|property| property.key != key(name))
        );
        let property = vm
            .descriptor(vm.function_prototype, &pkey(name))
            .unwrap()
            .unwrap();
        assert!(property.accessor);
        assert!(!property.enumerable);
        assert!(property.configurable);
        assert_eq!(property.getter, property.setter);
        assert_eq!(property.getter, vm.restricted_thrower.map(JsValue::Object));
        let error = call(
            &mut vm,
            property.getter.unwrap(),
            JsValue::Object(id),
            vec![],
            &mut JsEmptyHost,
        )
        .unwrap_err();
        assert!(
            matches!(error,JsError::Exception {ref value,..} if field(&vm,value,"name")==JsValue::string("TypeError"))
        );
    }
}

#[test]
fn legacy_undefined_properties_are_limited_to_ordinary_sloppy_functions() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut ordinary = function(false, vec![I::Return { value: 0 }], 1);
    ordinary.strict = false;
    let sloppy = install(&mut vm, ordinary.clone(), vec![]);
    vm.retain(sloppy.clone());
    let JsValue::Object(sloppy_id) = sloppy else {
        panic!("function")
    };
    for name in ["caller", "arguments"] {
        let property = vm
            .get_object(sloppy_id)
            .unwrap()
            .properties
            .iter()
            .find(|p| p.key == key(name))
            .unwrap();
        assert!(!property.accessor);
        assert_eq!(property.value, JsValue::Undefined);
        assert!(!property.writable && !property.enumerable && !property.configurable);
    }
    let strict = install(
        &mut vm,
        function(false, vec![I::Return { value: 0 }], 1),
        vec![],
    );
    vm.retain(strict.clone());
    let mut arrow = ordinary.clone();
    arrow.arrow = true;
    let arrow = install(&mut vm, arrow, vec![]);
    vm.retain(arrow.clone());
    let mut generator = function(true, vec![I::GeneratorStart, I::Return { value: 0 }], 1);
    generator.strict = false;
    let generator = install(&mut vm, generator, vec![]);
    vm.retain(generator.clone());
    let method = install(&mut vm, ordinary, vec![]);
    let home = vm.ordinary().unwrap();
    vm.make_method(method.clone(), home).unwrap();
    vm.retain(method.clone());
    let bind = vm
        .descriptor(vm.function_prototype, &pkey("bind"))
        .unwrap()
        .unwrap()
        .value;
    let bound = call(&mut vm, bind, sloppy, vec![JsValue::Null], &mut JsEmptyHost).unwrap();
    vm.retain(bound.clone());
    vm.install(JsProgram {
        module: None,
        source: None,
        source_url: "fixture:class-restricted.js".into(),
        entry: 0,
        functions: vec![
            function(
                false,
                vec![
                    I::Class {
                        dst: 0,
                        constructor: 1,
                        name: "C".into(),
                        superclass: None,
                    },
                    I::Return { value: 0 },
                ],
                1,
            ),
            function(false, vec![I::Return { value: 0 }], 1),
        ],
    })
    .unwrap();
    run(&mut vm, &mut JsEmptyHost).unwrap();
    let class = vm.last_result.clone();
    for value in [
        strict,
        arrow,
        generator,
        method,
        bound,
        class,
        JsValue::Object(vm.array_constructor),
    ] {
        let JsValue::Object(id) = value else {
            panic!("function object")
        };
        for name in ["caller", "arguments"] {
            assert!(
                vm.get_object(id)
                    .unwrap()
                    .properties
                    .iter()
                    .all(|p| p.key != key(name)),
                "modern function has own {name}"
            );
            let inherited = vm.descriptor(id, &pkey(name)).unwrap().unwrap();
            assert!(inherited.accessor);
            assert_eq!(inherited.getter, vm.restricted_thrower.map(JsValue::Object));
        }
    }
}

#[test]
fn active_sloppy_function_legacy_properties_never_expose_strict_caller_or_arguments() {
    for property in ["caller", "arguments"] {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut sloppy = function(
            false,
            vec![
                I::GetName {
                    dst: 0,
                    name: "self".into(),
                },
                I::Constant {
                    dst: 1,
                    value: C::String(key(property).into()),
                },
                I::GetProperty {
                    dst: 2,
                    object: 0,
                    key: 1,
                },
                I::Return { value: 2 },
            ],
            3,
        );
        sloppy.strict = false;
        let sloppy = install(&mut vm, sloppy, vec![]);
        vm.define_global("self", sloppy);
        let strict = install(
            &mut vm,
            function(
                false,
                vec![
                    I::GetName {
                        dst: 0,
                        name: "self".into(),
                    },
                    I::Call {
                        dst: 2,
                        callee: 0,
                        this: 1,
                        args: vec![],
                    },
                    I::Return { value: 2 },
                ],
                3,
            ),
            vec![],
        );
        assert_eq!(
            call(
                &mut vm,
                strict,
                JsValue::Undefined,
                vec![JsValue::Number(99.0)],
                &mut JsEmptyHost
            )
            .unwrap(),
            JsValue::Undefined
        );
    }
}
