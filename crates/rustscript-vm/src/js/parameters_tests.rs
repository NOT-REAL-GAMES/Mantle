use super::*;
use JsInstruction as I;

fn definition() -> JsFunction {
    JsFunction {
        name: "parameters".into(),
        params: Vec::new(),
        parameter_plan: Some(JsParameterPlan {
            has_expressions: false,
            expected_length: 0,
            body_functions: Vec::new(),
        }),
        locals: Vec::new(),
        lexicals: Vec::new(),
        arrow: true,
        generator: false,
        async_function: false,
        strict: false,
        code: vec![
            I::RestArguments { dst: 0, start: 0 },
            I::EnterFunctionBody,
            I::Return { value: 0 },
        ],
        register_count: 2,
        locations: Vec::new(),
    }
}
fn frame(vm: &mut JsRuntime, function: JsFunction, args: Vec<JsValue>) {
    let mut script = definition();
    script.parameter_plan = None;
    script.arrow = false;
    script.code = vec![I::Return { value: 0 }];
    let program = vm
        .add_program(JsProgram {
            module: None,
            source: None,
            source_url: "fixture:parameter-storage.js".into(),
            functions: vec![script, function],
            entry: 0,
        })
        .unwrap();
    let args = vm.copy_arguments(&args).unwrap();
    vm.push_frame(
        program,
        1,
        vm.global_env,
        JsValue::Undefined,
        args,
        None,
        None,
        FrameKind::Arrow,
    )
    .unwrap();
    vm.release_argument_scratch().unwrap();
}
fn roots(vm: &JsRuntime) -> Vec<u64> {
    let mut pending = GcTrace::default();
    vm.frames
        .last()
        .unwrap()
        .parameters
        .as_ref()
        .unwrap()
        .trace(&mut pending);
    let mut roots = Vec::new();
    while let Some(edge) = pending.pop() {
        let gc_heap::TraceKey::Object(id) = edge else {
            panic!("parameter ownership contains only object identities");
        };
        roots.push(id);
    }
    roots
}
fn list(vm: &JsRuntime) -> u64 {
    roots(vm)
        .into_iter()
        .find(|id| {
            matches!(
                vm.get_object(*id).map(|o| &o.kind),
                Ok(ObjectKind::ArgumentList(_))
            )
        })
        .unwrap()
}
#[test]
fn parameter_source_and_partial_rest_survive_gc_then_cancel_releases_storage() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let object = vm.ordinary().unwrap();
    let JsValue::Object(payload) = object else {
        panic!("object")
    };
    let mut args = vec![JsValue::Number(1.0); 600];
    args[599] = JsValue::Object(payload);
    frame(&mut vm, definition(), args);
    let source = list(&vm);
    vm.collect();
    assert!(vm.get_object(payload).is_ok());
    assert_eq!(vm.arguments_length(&JsValue::Object(source)).unwrap(), 600);
    // Simulate dispatch's already-advanced PC for one native chunk.
    vm.frames.last_mut().unwrap().pc = 1;
    vm.parameter_rest(0, 0).unwrap();
    let target = roots(&vm)
        .into_iter()
        .find(|id| {
            matches!(
                vm.get_object(*id).map(|o| &o.kind),
                Ok(ObjectKind::Array(_))
            )
        })
        .unwrap();
    assert_eq!(
        vm.get_object(target)
            .unwrap()
            .properties
            .iter()
            .filter(|p| property_index(&p.key).is_some())
            .count(),
        256
    );
    assert_eq!(vm.frames.last().unwrap().pc, 0);
    vm.collect();
    assert!(vm.get_object(payload).is_ok());
    assert_eq!(
        vm.get_object(target)
            .unwrap()
            .properties
            .iter()
            .filter(|p| property_index(&p.key).is_some())
            .count(),
        256
    );
    vm.cancel();
    let ObjectKind::ArgumentList(state) = &vm.get_object(source).unwrap().kind else {
        panic!("list")
    };
    assert_eq!(
        state.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert_eq!(vm.get_object(target).unwrap().properties.capacity(), 0);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
    assert!(vm.get_object(payload).is_err());
    assert!(vm.get_object(target).is_err());
}
#[test]
fn body_transition_copies_own_parameters_and_delays_body_bindings() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut function = definition();
    function.params = vec!["a".into(), "b".into()];
    function.locals = vec!["a".into(), "b".into(), "other".into()];
    function.lexicals = vec![JsLexicalBinding {
        name: "later".into(),
        mutable: true,
    }];
    function.parameter_plan.as_mut().unwrap().has_expressions = true;
    function.parameter_plan.as_mut().unwrap().body_functions = vec!["b".into()];
    frame(&mut vm, function, Vec::new());
    let parameter_environment = vm.frames.last().unwrap().environment;
    assert!(vm.lexical_binding(parameter_environment, "later").is_none());
    vm.initialize_name(parameter_environment, "a".into(), JsValue::Number(7.0))
        .unwrap();
    vm.initialize_name(parameter_environment, "b".into(), JsValue::Number(8.0))
        .unwrap();
    let source = list(&vm);
    vm.enter_function_body().unwrap();
    let current = vm.frames.last().unwrap();
    let body = current.environment;
    let variable = current.variable_environment;
    assert!(current.parameters.is_none());
    assert_ne!(body, variable);
    assert_ne!(variable, parameter_environment);
    assert_eq!(vm.name(body, "a"), Some(JsValue::Number(7.0)));
    assert_eq!(vm.name(body, "b"), Some(JsValue::Undefined));
    assert_eq!(vm.name(body, "other"), Some(JsValue::Undefined));
    assert!(vm.lexical_binding(body, "later").unwrap().1.value.is_none());
    vm.set_name(body, "a".into(), JsValue::Number(9.0)).unwrap();
    assert_eq!(
        vm.name(parameter_environment, "a"),
        Some(JsValue::Number(7.0))
    );
    assert!(vm.arguments_length(&JsValue::Object(source)).is_err());
    assert!(matches!(
        vm.parameter_argument(0, 0),
        Err(JsError::Verification(_))
    ));
    assert!(matches!(
        vm.parameter_rest(0, 0),
        Err(JsError::Verification(_))
    ));
    assert!(matches!(
        vm.enter_function_body(),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
}
#[test]
fn body_transition_rejects_uninitialized_parameter_and_pending_rest() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let mut function = definition();
    function.params.push("x".into());
    frame(&mut vm, function, vec![JsValue::Number(1.0); 600]);
    assert!(matches!(
        vm.enter_function_body(),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    let env = vm.frames.last().unwrap().environment;
    vm.initialize_name(env, "x".into(), JsValue::Undefined)
        .unwrap();
    vm.frames.last_mut().unwrap().pc = 1;
    vm.parameter_rest(0, 0).unwrap();
    assert!(matches!(
        vm.enter_function_body(),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
    vm.cancel();
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}
#[test]
fn rest_fuel_failure_cancels_partial_array_and_original_list() {
    let mut vm = JsRuntime::new(JsLimits::default());
    frame(&mut vm, definition(), vec![JsValue::Number(1.0); 600]);
    let source = list(&vm);
    vm.frames.last_mut().unwrap().pc = 1;
    vm.parameter_rest(0, 0).unwrap();
    let target = roots(&vm)
        .into_iter()
        .find(|id| {
            matches!(
                vm.get_object(*id).map(|o| &o.kind),
                Ok(ObjectKind::Array(_))
            )
        })
        .unwrap();
    vm.job_active = true;
    vm.job_fuel = vm.limits.fuel;
    assert!(matches!(
        vm.run(&mut JsEmptyHost),
        Err(JsError::Resource(_))
    ));
    assert!(vm.frames.is_empty());
    assert_eq!(vm.get_object(target).unwrap().properties.capacity(), 0);
    assert!(vm.arguments_length(&JsValue::Object(source)).is_err());
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}

#[test]
fn resumed_rest_after_gc_releases_only_current_epoch_allocation_debt() {
    let mut vm = JsRuntime::new(JsLimits::default());
    frame(&mut vm, definition(), vec![JsValue::Number(1.0); 900]);
    vm.frames.last_mut().unwrap().pc = 1;
    vm.parameter_rest(0, 0).unwrap();
    vm.collect();
    assert_eq!(vm.bytes_since_collection, 0);
    vm.frames.last_mut().unwrap().pc = 1;
    vm.parameter_rest(0, 0).unwrap();
    let before = vm.bytes_since_collection;
    vm.ordinary().unwrap();
    let unrelated = vm.bytes_since_collection - before;
    vm.cancel();
    assert!(vm.deferred_fault.is_none());
    assert!(vm.bytes_since_collection >= unrelated);
    vm.collect();
    assert!(vm.deferred_fault.is_none());
}
