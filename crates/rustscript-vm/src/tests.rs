use crate::bytecode::*;
use crate::*;
use std::time::Duration;

fn instructions(ops: Vec<Op>) -> Vec<Instruction> {
    ops.into_iter()
        .enumerate()
        .map(|(index, op)| Instruction {
            op,
            span: Span {
                start: index,
                end: index + 1,
            },
        })
        .collect()
}
fn function(registers: Vec<Type>, ops: Vec<Op>) -> Function {
    Function {
        name: "entry".into(),
        params: 0,
        result: Type::Void,
        is_async: true,
        registers,
        code: instructions(ops),
    }
}
fn program(function: Function) -> Program {
    Program {
        functions: vec![function],
        entry: 0,
        hosts: standard_hosts(),
    }
}
fn number(dst: usize, number: f64) -> Op {
    Op::Constant {
        dst,
        value: Constant::Number(number),
    }
}
fn void(dst: usize) -> Op {
    Op::Constant {
        dst,
        value: Constant::Void,
    }
}
fn execute(program: &Program, limits: Limits) -> Result<RunResult, RuntimeError> {
    run(program, &mut StandardHost::new(), limits)
}

#[test]
fn verifier_checks_control_flow_initialization() {
    let mut p = program(function(
        vec![Type::Boolean, Type::Number, Type::Void],
        vec![
            Op::Constant {
                dst: 0,
                value: Constant::Boolean(true),
            },
            Op::JumpIfFalse {
                condition: 0,
                target: 3,
            },
            number(1, 42.0),
            Op::HostCall {
                dst: 2,
                host: 0,
                args: vec![1],
            },
            Op::Return { src: 2 },
        ],
    ));
    assert!(verify(&p).unwrap_err().message.contains("uninitialized"));
    p.functions[0].code[1].op = Op::JumpIfFalse {
        condition: 0,
        target: 2,
    };
    verify(&p).unwrap();
    let mut host = StandardHost::new();
    run(&p, &mut host, Limits::default()).unwrap();
    assert_eq!(host.output(), ["42"]);
}

#[test]
fn verifier_rejects_bad_registers_branches_and_signatures() {
    for ops in [
        vec![Op::Move { dst: 0, src: 9 }, Op::Return { src: 0 }],
        vec![void(0), Op::Jump { target: 10 }],
        vec![
            Op::HostCall {
                dst: 0,
                host: 99,
                args: vec![],
            },
            Op::Return { src: 0 },
        ],
        vec![
            Op::Call {
                dst: 0,
                function: 0,
                args: vec![0],
            },
            Op::Return { src: 0 },
        ],
        vec![
            Op::Constant {
                dst: 0,
                value: Constant::Boolean(false),
            },
            Op::Return { src: 0 },
        ],
        vec![void(0)],
    ] {
        assert!(verify(&program(function(vec![Type::Void], ops))).is_err());
    }
}

#[test]
fn verifier_checks_unreachable_instruction_shapes_but_not_initialization() {
    let p = program(function(
        vec![Type::Void],
        vec![void(0), Op::Return { src: 0 }, Op::Return { src: 0 }],
    ));
    verify(&p).unwrap();
    let mut p = p;
    p.functions[0].code[2].op = Op::Move { dst: 99, src: 0 };
    assert!(verify(&p).is_err());
}

#[test]
fn verifier_caps_type_and_analysis_complexity() {
    let mut ty = Type::Number;
    for _ in 0..130 {
        ty = Type::Array(Box::new(ty));
    }
    let p = program(function(vec![ty], vec![Op::Jump { target: 0 }]));
    assert!(verify(&p).unwrap_err().message.contains("type complexity"));
    let p = program(function(
        vec![Type::Number; 10_000],
        (0..1000).map(|_| Op::Jump { target: 0 }).collect(),
    ));
    assert!(verify(&p).unwrap_err().message.contains("state limit"));
}

#[test]
fn fuel_and_frames_bound_infinite_work() {
    let p = program(function(vec![], vec![Op::Jump { target: 0 }]));
    let failure = execute(
        &p,
        Limits {
            fuel: 11,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert_eq!(failure.span, Span { start: 0, end: 1 });
    assert!(failure.message.contains("fuel"));
    let mut p = program(function(
        vec![Type::Void],
        vec![
            Op::Call {
                dst: 0,
                function: 1,
                args: vec![],
            },
            Op::Return { src: 0 },
        ],
    ));
    let mut recursive = p.functions[0].clone();
    recursive.is_async = false;
    p.functions.push(recursive);
    assert!(
        execute(
            &p,
            Limits {
                max_frames: 8,
                ..Limits::default()
            }
        )
        .unwrap_err()
        .message
        .contains("frame limit")
    );
    assert!(
        execute(
            &p,
            Limits {
                max_registers: 2,
                ..Limits::default()
            }
        )
        .unwrap_err()
        .message
        .contains("register limit")
    );
}

#[test]
fn array_and_record_mutation_and_bounds() {
    let record = Type::Record(vec![("value".into(), Type::Number)]);
    let mut p = program(function(
        vec![
            Type::Number,
            Type::Number,
            Type::Array(Box::new(Type::Number)),
            record,
            Type::Void,
        ],
        vec![
            number(0, 1.0),
            number(1, 0.0),
            Op::Array {
                dst: 2,
                items: vec![0],
            },
            number(0, 42.0),
            Op::SetIndex {
                array: 2,
                index: 1,
                src: 0,
            },
            Op::GetIndex {
                dst: 0,
                array: 2,
                index: 1,
            },
            Op::Record {
                dst: 3,
                fields: vec![0],
            },
            number(0, 7.0),
            Op::SetField {
                object: 3,
                field: 0,
                src: 0,
            },
            Op::GetField {
                dst: 0,
                object: 3,
                field: 0,
            },
            Op::HostCall {
                dst: 4,
                host: 0,
                args: vec![0],
            },
            Op::Return { src: 4 },
        ],
    ));
    let mut host = StandardHost::new();
    run(&p, &mut host, Limits::default()).unwrap();
    assert_eq!(host.output(), ["7"]);
    for invalid in [1.0, -1.0, 0.5, f64::NAN, f64::INFINITY] {
        p.functions[0].code[1].op = number(1, invalid);
        assert!(
            execute(&p, Limits::default())
                .unwrap_err()
                .message
                .contains("index")
        );
    }
}

#[test]
fn heap_and_console_limits_fail_predictably() {
    let p = program(function(
        vec![Type::String, Type::Void],
        vec![
            Op::Constant {
                dst: 0,
                value: Constant::String("hello".into()),
            },
            Op::HostCall {
                dst: 1,
                host: 1,
                args: vec![0],
            },
            Op::Return { src: 1 },
        ],
    ));
    assert!(
        execute(
            &p,
            Limits {
                max_heap_bytes: 4,
                ..Limits::default()
            }
        )
        .unwrap_err()
        .message
        .contains("heap")
    );
    let mut host = StandardHost::new();
    host.set_max_output_bytes(3);
    assert!(
        run(&p, &mut host, Limits::default())
            .unwrap_err()
            .message
            .contains("console output")
    );
}

#[test]
fn diagnostic_is_denied_by_default_and_wraps_when_explicitly_allowed() {
    let p = program(function(
        vec![Type::Number, Type::Number, Type::Number, Type::Void],
        vec![
            number(0, f64::from(i32::MAX)),
            number(1, 1.0),
            Op::HostCall {
                dst: 2,
                host: 3,
                args: vec![0, 1],
            },
            Op::HostCall {
                dst: 3,
                host: 0,
                args: vec![2],
            },
            Op::Return { src: 3 },
        ],
    ));
    assert!(
        execute(&p, Limits::default())
            .unwrap_err()
            .message
            .contains("denied")
    );
    let mut host = StandardHost::new();
    host.allow_diagnostics(true);
    run(&p, &mut host, Limits::default()).unwrap();
    assert_eq!(host.output(), ["-2147483648"]);
}

struct ManualHost {
    issued: Vec<CompletionId>,
    canceled: Vec<CompletionId>,
}
impl ManualHost {
    fn new() -> Self {
        Self {
            issued: Vec::new(),
            canceled: Vec::new(),
        }
    }
}
impl Host for ManualHost {
    fn signatures(&self) -> Vec<HostSignature> {
        standard_hosts()
    }
    fn call(
        &mut self,
        _: &HostSignature,
        _: &[HostValue],
        id: CompletionId,
    ) -> Result<HostResult, String> {
        self.issued.push(id);
        Ok(HostResult::Pending)
    }
    fn cancel(&mut self, id: CompletionId) {
        self.canceled.push(id);
    }
}
fn pending_program() -> Program {
    program(function(
        vec![
            Type::Number,
            Type::Task(Box::new(Type::Void)),
            Type::Task(Box::new(Type::Void)),
            Type::Void,
        ],
        vec![
            number(0, 1.0),
            Op::HostCall {
                dst: 1,
                host: 2,
                args: vec![0],
            },
            Op::HostCall {
                dst: 2,
                host: 2,
                args: vec![0],
            },
            Op::Await { dst: 3, task: 1 },
            Op::Await { dst: 3, task: 2 },
            Op::Return { src: 3 },
        ],
    ))
}

#[test]
fn cancellation_and_cross_invocation_completion_are_rejected() {
    let p = pending_program();
    let mut host = ManualHost::new();
    let mut vm = Vm::new(&p, Limits::default()).unwrap();
    vm.step(&mut host).unwrap();
    let old = host.issued[0];
    vm.cancel(&mut host);
    assert_eq!(host.canceled.len(), 2);
    assert!(vm.complete(old, Ok(HostValue::Void)).is_err());
    let mut vm = Vm::new(&p, Limits::default()).unwrap();
    vm.step(&mut host).unwrap();
    assert!(vm.complete(old, Ok(HostValue::Void)).is_err());
    let first = host.issued[2];
    let second = host.issued[3];
    vm.complete(first, Ok(HostValue::Void)).unwrap();
    assert!(vm.complete(first, Ok(HostValue::Void)).is_err());
    vm.complete(second, Ok(HostValue::Void)).unwrap();
    while !matches!(vm.step(&mut host).unwrap(), Step::Finished(_)) {}
}

#[test]
fn invalid_completion_stops_vm_and_cancels_remaining_work() {
    for result in [Ok(HostValue::Number(1.0)), Err("native failure".into())] {
        let p = pending_program();
        let mut host = ManualHost::new();
        let mut vm = Vm::new(&p, Limits::default()).unwrap();
        vm.step(&mut host).unwrap();
        let first = host.issued[0];
        let second = host.issued[1];
        let failure = vm.complete(first, result).unwrap_err();
        assert!(vm.complete(second, Ok(HostValue::Void)).is_err());
        assert_eq!(vm.step(&mut host).unwrap_err(), failure);
        assert_eq!(host.canceled, [second]);
    }
}

#[test]
fn never_completing_host_has_a_deadline_and_is_canceled() {
    let mut host = ManualHost::new();
    let failure = run(
        &pending_program(),
        &mut host,
        Limits {
            max_wall_time: Duration::from_millis(10),
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert!(failure.message.contains("wall time"));
    assert_eq!(host.canceled.len(), 2);
}

#[test]
fn asynchronous_tasks_are_scheduled_fairly() {
    let mut p = program(function(
        vec![
            Type::Task(Box::new(Type::Void)),
            Type::Task(Box::new(Type::Void)),
            Type::Void,
        ],
        vec![
            Op::Call {
                dst: 0,
                function: 1,
                args: vec![],
            },
            Op::Call {
                dst: 1,
                function: 2,
                args: vec![],
            },
            Op::Await { dst: 2, task: 0 },
            Op::Await { dst: 2, task: 1 },
            Op::Return { src: 2 },
        ],
    ));
    for n in [1.0, 2.0] {
        let mut ops = vec![number(0, n)];
        for _ in 0..8 {
            ops.push(Op::HostCall {
                dst: 1,
                host: 0,
                args: vec![0],
            });
        }
        ops.push(Op::Return { src: 1 });
        p.functions
            .push(function(vec![Type::Number, Type::Void], ops));
    }
    let mut host = StandardHost::new();
    run(
        &p,
        &mut host,
        Limits {
            quantum: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(host.output().iter().filter(|s| *s == "1").count(), 8);
    assert_eq!(host.output().iter().filter(|s| *s == "2").count(), 8);
    assert!(
        host.output().iter().position(|s| s == "2").unwrap()
            < host.output().iter().rposition(|s| s == "1").unwrap()
    );
    assert!(
        execute(
            &p,
            Limits {
                max_tasks: 2,
                ..Limits::default()
            }
        )
        .unwrap_err()
        .message
        .contains("task creation")
    );
}

#[test]
fn standard_timers_validate_durations_and_finish() {
    let mut p = pending_program();
    for ms in [0.0, 1.0] {
        p.functions[0].code[0].op = number(0, ms);
        execute(&p, Limits::default()).unwrap();
    }
    for ms in [f64::NAN, f64::INFINITY, -1.0, 30_001.0] {
        p.functions[0].code[0].op = number(0, ms);
        assert!(
            execute(&p, Limits::default())
                .unwrap_err()
                .message
                .contains("sleep duration")
        );
    }
}

#[test]
fn registration_and_sync_pending_are_rejected() {
    let mut p = pending_program();
    p.hosts[2].result = Type::Number;
    p.functions[0].registers[1] = Type::Task(Box::new(Type::Number));
    p.functions[0].registers[2] = Type::Task(Box::new(Type::Number));
    p.functions[0].registers.push(Type::Number);
    p.functions[0].code[3].op = Op::Await { dst: 4, task: 1 };
    p.functions[0].code[4].op = void(3);
    assert!(
        execute(&p, Limits::default())
            .unwrap_err()
            .message
            .contains("registration")
    );
    let p = program(function(
        vec![Type::Number, Type::Void],
        vec![
            number(0, 1.0),
            Op::HostCall {
                dst: 1,
                host: 0,
                args: vec![0],
            },
            Op::Return { src: 1 },
        ],
    ));
    let mut host = ManualHost::new();
    assert!(
        run(&p, &mut host, Limits::default())
            .unwrap_err()
            .message
            .contains("synchronous")
    );
    assert_eq!(host.canceled.len(), 1);
}

#[test]
fn collection_preserves_suspended_task_registers() {
    let mut p = program(function(
        vec![Type::String, Type::Task(Box::new(Type::Void)), Type::Void],
        vec![
            Op::Constant {
                dst: 0,
                value: Constant::String("root held during await".into()),
            },
            Op::Call {
                dst: 1,
                function: 1,
                args: vec![],
            },
            Op::Await { dst: 2, task: 1 },
            Op::HostCall {
                dst: 2,
                host: 1,
                args: vec![0],
            },
            Op::Return { src: 2 },
        ],
    ));
    p.functions.push(function(
        vec![
            Type::Number,
            Type::Number,
            Type::Number,
            Type::Boolean,
            Type::String,
            Type::Void,
        ],
        vec![
            number(0, 0.0),
            number(1, 1.0),
            number(2, 80.0),
            Op::Constant {
                dst: 4,
                value: Constant::String("temporary allocation".into()),
            },
            Op::Binary {
                dst: 0,
                op: Binary::Add,
                left: 0,
                right: 1,
            },
            Op::Binary {
                dst: 3,
                op: Binary::Lt,
                left: 0,
                right: 2,
            },
            Op::JumpIfFalse {
                condition: 3,
                target: 8,
            },
            Op::Jump { target: 3 },
            void(5),
            Op::Return { src: 5 },
        ],
    ));
    let mut host = StandardHost::new();
    let result = run(
        &p,
        &mut host,
        Limits {
            max_heap_bytes: 400,
            quantum: 4,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(result.collections > 5);
    assert!(result.peak_heap_bytes <= 400);
    assert_eq!(host.output(), ["root held during await"]);
}
