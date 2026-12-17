use super::*;
use JsConstant as C;
use JsInstruction as I;
use std::sync::Weak;

fn program(text: Arc<[u16]>) -> JsProgram {
    JsProgram {
        module: None,
        source: None,
        source_url: "fixture:shared-constant.js".into(),
        functions: vec![JsFunction {
            name: "<script>".into(),
            params: vec![],
            parameter_plan: None,
            locals: vec![],
            lexicals: vec![],
            arrow: false,
            generator: false,
            async_function: false,
            code: vec![
                I::Constant {
                    dst: 0,
                    value: C::String(text),
                },
                I::Return { value: 0 },
            ],
            register_count: 1,
            strict: true,
            locations: vec![],
        }],
        entry: 0,
    }
}
fn operand(program: &JsProgram) -> &Arc<[u16]> {
    match &program.functions[0].code[0] {
        I::Constant {
            value: C::String(text),
            ..
        } => text,
        _ => panic!("string constant required"),
    }
}
struct IdentityHost {
    expected: Weak<[u16]>,
    calls: usize,
}
impl JsHost for IdentityHost {
    fn call(&mut self, name: &str, _: &JsValue, args: &[JsValue]) -> Result<JsValue, JsException> {
        assert_eq!(name, "observe");
        let Some(JsValue::String(actual)) = args.first() else {
            panic!("string argument required")
        };
        let expected = self
            .expected
            .upgrade()
            .expect("installed operand retains its payload");
        assert!(
            Arc::ptr_eq(actual, &expected),
            "dispatch rebuilt the immutable operand"
        );
        assert_eq!(&actual[..5], &[0x61, 0xd800, 0, 0xdc00, 0xffff]);
        self.calls += 1;
        Ok(JsValue::Undefined)
    }
}

#[test]
fn repeated_execution_shares_utf16_operand_across_yields_and_collection() {
    let mut units = vec![0x61, 0xd800, 0, 0xdc00, 0xffff];
    units.resize(257, 0xd800);
    let payload: Arc<[u16]> = units.into();
    let weak = Arc::downgrade(&payload);
    let mut script = program(payload);
    // Re-execute the exact same Constant instruction, observing its actual
    // native backing identity rather than merely comparing equal string values.
    script.functions[0].register_count = 8;
    let constant = script.functions[0].code.remove(0);
    script.functions[0].code = vec![
        I::Constant {
            dst: 1,
            value: C::Number(0.0),
        },
        I::Constant {
            dst: 2,
            value: C::Number(1.0),
        },
        I::Constant {
            dst: 3,
            value: C::Number(2000.0),
        },
        I::GetName {
            dst: 4,
            name: "observe".into(),
        },
        I::Constant {
            dst: 5,
            value: C::Undefined,
        },
        constant,
        I::Call {
            dst: 6,
            callee: 4,
            this: 5,
            args: vec![0],
        },
        I::Binary {
            dst: 1,
            op: JsBinaryOp::Add,
            left: 1,
            right: 2,
        },
        I::Binary {
            dst: 7,
            op: JsBinaryOp::Less,
            left: 1,
            right: 3,
        },
        I::JumpIfFalse {
            condition: 7,
            target: 11,
        },
        I::Jump { target: 5 },
        I::Return { value: 0 },
    ];
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.define_global("observe", JsValue::HostFunction("observe".into()));
    vm.install(script).unwrap();
    let mut host = IdentityHost {
        expected: weak.clone(),
        calls: 0,
    };
    let collections = vm.stats.collections;
    let mut yields = 0;
    while vm.run(&mut host).unwrap() == JsRunResult::Yielded {
        yields += 1;
        vm.collect();
        assert!(weak.upgrade().is_some());
    }
    assert_eq!(host.calls, 2000);
    assert!(yields > 0);
    assert!(vm.stats.collections > collections);
    let JsValue::String(value) = vm.last_result() else {
        panic!("returned string required")
    };
    assert!(Arc::ptr_eq(value, &weak.upgrade().unwrap()));
    assert_eq!(value.len(), 257);
    assert!(value[5..].iter().all(|unit| *unit == 0xd800));
    // Removing the returned value does not invalidate immutable installed code.
    vm.last_result = JsValue::Undefined;
    vm.collect();
    assert!(weak.upgrade().is_some());
    drop(vm);
    assert!(weak.upgrade().is_none());
}

#[test]
fn cloned_programs_share_payload_but_each_retains_conservative_admission() {
    let payload: Arc<[u16]> = vec![0xd800; 4097].into();
    let weak = Arc::downgrade(&payload);
    let first = program(payload);
    let second = first.clone();
    assert!(Arc::ptr_eq(operand(&first), operand(&second)));
    let first_bytes = program_bytes(&first);
    let second_bytes = program_bytes(&second);
    let mut vm = JsRuntime::new(JsLimits::default());
    let baseline = vm.stats.owned_heap_bytes;
    let cached = vm.program_owned_bytes;
    vm.limits.heap_bytes = baseline + first_bytes + second_bytes;
    vm.add_program(first).unwrap();
    vm.add_program(second).unwrap();
    assert_eq!(vm.program_owned_bytes, cached + first_bytes + second_bytes);
    for _ in 0..3 {
        vm.collect();
        assert_eq!(
            vm.stats.owned_heap_bytes,
            baseline + first_bytes + second_bytes
        );
        assert!(weak.upgrade().is_some());
    }
    drop(vm);
    assert!(weak.upgrade().is_none());
}

#[test]
fn rejected_program_releases_shared_constant_and_preserves_cached_total() {
    let payload: Arc<[u16]> = vec![0xdc00; 32_769].into();
    let weak = Arc::downgrade(&payload);
    let script = program(payload);
    let bytes = program_bytes(&script);
    let mut vm = JsRuntime::new(JsLimits::default());
    let baseline = vm.stats.owned_heap_bytes;
    let cached = vm.program_owned_bytes;
    let count = vm.programs.len();
    vm.limits.heap_bytes = baseline + bytes - 1;
    assert!(
        matches!(vm.add_program(script), Err(JsError::Resource(reason)) if reason.contains("heap"))
    );
    assert!(weak.upgrade().is_none());
    assert_eq!(vm.programs.len(), count);
    assert_eq!(vm.program_owned_bytes, cached);
    assert_eq!(vm.stats.instructions, 0);
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, baseline);
}

#[test]
fn consumed_vec_spare_capacity_is_not_retained_in_constant_slice() {
    let mut source = Vec::with_capacity(65_536);
    source.extend_from_slice(&[0xd800, 0, 0xdc00]);
    let previous_reserve = source.capacity() * std::mem::size_of::<u16>();
    let script = program(source.into());
    assert_eq!(operand(&script).as_ref(), &[0xd800, 0, 0xdc00]);
    let bytes = program_bytes(&script);
    assert!(
        bytes < previous_reserve / 8,
        "consumed Vec reserve remained in admission"
    );
    let mut vm = JsRuntime::new(JsLimits::default());
    let baseline = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = baseline + bytes;
    vm.add_program(script).unwrap();
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, baseline + bytes);
}

#[test]
fn non_string_program_buffers_keep_capacity_sensitive_admission() {
    let mut script = program(Arc::from([0xd800, 0, 0xdc00]));
    let mut code = Vec::with_capacity(128);
    code.extend(std::mem::take(&mut script.functions[0].code));
    script.functions[0].code = code;
    let mut functions = Vec::with_capacity(16);
    functions.extend(std::mem::take(&mut script.functions));
    script.functions = functions;
    let retained_arrays = script.functions.capacity() * std::mem::size_of::<JsFunction>()
        + script.functions[0].code.capacity() * std::mem::size_of::<I>();
    let bytes = program_bytes(&script);
    assert!(bytes >= retained_arrays);
    let mut vm = JsRuntime::new(JsLimits::default());
    let baseline = vm.stats.owned_heap_bytes;
    vm.limits.heap_bytes = baseline + bytes;
    vm.add_program(script).unwrap();
    vm.collect();
    assert_eq!(vm.stats.owned_heap_bytes, baseline + bytes);
}

#[test]
fn shared_constant_snapshots_cannot_be_mutated_by_the_caller() {
    let mut caller: Arc<[u16]> = vec![0xd800, 0, 0xdc00].into();
    let script = program(caller.clone());
    Arc::make_mut(&mut caller)[0] = 0x61;
    assert_eq!(operand(&script).as_ref(), &[0xd800, 0, 0xdc00]);
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(script).unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    assert_eq!(vm.last_result(), &JsValue::utf16(vec![0xd800, 0, 0xdc00]));
}
