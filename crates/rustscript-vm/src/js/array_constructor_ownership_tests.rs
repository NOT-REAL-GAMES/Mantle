use super::*;

fn oid(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object")
    };
    *id
}
fn begin(vm: &mut JsRuntime, throws: bool) -> (u64, std::sync::Weak<[u16]>) {
    let getter = vm
        .save_helper(
            if throws {
                "test:ArrayProtoThrow"
            } else {
                "test:ArrayProtoLoop"
            }
            .into(),
            vec![],
            if throws {
                vec![
                    I::Constant {
                        dst: 0,
                        value: C::Number(42.0),
                    },
                    I::Throw { value: 0 },
                ]
            } else {
                vec![I::Jump { target: 0 }]
            },
            1,
        )
        .unwrap();
    let constructor = vm.get_global("Object");
    let target = vm
        .object(
            ObjectKind::Bound {
                target: constructor,
                this: JsValue::Undefined,
                args: vec![],
            },
            Some(vm.function_prototype),
        )
        .unwrap();
    vm.define_accessor(oid(&target), pkey("prototype"), Some(getter), None)
        .unwrap();
    let text: Arc<[u16]> = Arc::from(vec![0xD800; 4096]);
    let weak = Arc::downgrade(&text);
    let args = vm.copy_arguments(&[JsValue::String(text)]).unwrap();
    assert!(matches!(
        vm.construct_array_target(target, args, None, &mut JsEmptyHost)
            .unwrap(),
        InvocationResult::Frame
    ));
    let id = vm.frames.last().unwrap().typed_list.expect("owned List");
    let ObjectKind::ArgumentList(list) = &vm.get_object(id).unwrap().kind else {
        panic!("List")
    };
    // arguments_list owns these details; observable storage size plus sole Arc
    // liveness prove actual backing retention, not an accounting-only claim.
    assert!(list.heap_bytes() > 8192);
    vm.release_argument_scratch().unwrap();
    // This low-level setup directly installed the production continuation to
    // isolate its sole List ownership. Supply the active-job state normally
    // established by queue dispatch; frames alone do not make run() non-idle.
    vm.job_active = true;
    vm.job_fuel = 0;
    vm.job_time = Duration::ZERO;
    assert!(!vm.is_idle());
    (id, weak)
}
fn released(vm: &mut JsRuntime, id: u64, weak: std::sync::Weak<[u16]>) {
    let ObjectKind::ArgumentList(list) = &vm.get_object(id).unwrap().kind else {
        panic!("List")
    };
    assert_eq!(
        list.heap_bytes(),
        std::mem::size_of::<arguments_list::ArgumentList>()
    );
    assert!(weak.upgrade().is_none());
    assert!(vm.argument_scratch.is_empty());
}
#[test]
fn alternate_array_prototype_cancel_releases_owned_backing_and_payload() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (id, weak) = begin(&mut vm, false);
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
    vm.cancel();
    released(&mut vm, id, weak);
}
#[test]
fn alternate_array_prototype_throw_releases_owned_backing_and_payload() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (id, weak) = begin(&mut vm, true);
    let result = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            result => break result,
        }
    };
    assert!(matches!(result, Err(JsError::Exception { .. })));
    released(&mut vm, id, weak);
}
#[test]
fn alternate_array_prototype_fatal_fuel_releases_owned_backing_and_payload() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let (id, weak) = begin(&mut vm, false);
    vm.limits.fuel = vm.job_fuel + 4096;
    let result = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            result => break result,
        }
    };
    assert!(matches!(result, Err(JsError::Resource(_))));
    released(&mut vm, id, weak);
}
