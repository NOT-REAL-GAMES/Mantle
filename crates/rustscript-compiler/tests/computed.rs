use rustscript_compiler::{COMPUTED_RESULT_HOST, CompileLimits, compile_computed_with_limits};
use rustscript_vm::bytecode::{HostSignature, Type};
use rustscript_vm::{CompletionId, Host, HostResult, HostValue, Limits, run};

#[test]
fn embedding_defaults_are_typed_ast_arguments_with_ordinary_budgets() {
    use rustscript_compiler::compile_computed_with_defaults;
    use rustscript_vm::bytecode::{Constant, Op};
    let hosts = vec![HostSignature {
        name: "relative".into(),
        params: vec![Type::String],
        result: Type::Number,
        is_async: false,
    }];
    let defaults = vec![("relative".into(), vec![Constant::String(String::new())])];
    for source in [
        "return relative();",
        "return relative('target');",
        "let text = 'relative()'; /* relative() */ return relative();",
    ] {
        let program = compile_computed_with_defaults(
            source,
            hosts.clone(),
            CompileLimits::default(),
            &defaults,
        )
        .unwrap();
        assert!(
            program
                .functions
                .iter()
                .flat_map(|f| &f.code)
                .any(|i| matches!(&i.op,Op::HostCall {host:0,args,..} if args.len()==1))
        );
        rustscript_vm::verify(&program).unwrap();
    }
    for source in [
        "return relative(1);",
        "return relative('a','b');",
        "let relative=3; return relative();",
    ] {
        assert!(
            compile_computed_with_defaults(
                source,
                hosts.clone(),
                CompileLimits::default(),
                &defaults
            )
            .is_err()
        );
    }
    assert!(
        compile_computed_with_defaults(
            "return relative();",
            hosts.clone(),
            CompileLimits::default(),
            &[("relative".into(), vec![Constant::Number(4.0)])]
        )
        .is_err()
    );
    assert!(
        compile_computed_with_defaults(
            "return relative();",
            hosts,
            CompileLimits {
                max_registers: 3,
                ..Default::default()
            },
            &defaults
        )
        .is_err()
    );
}

#[test]
fn repeated_large_host_defaults_cannot_expand_unbounded_before_lowering() {
    use rustscript_compiler::compile_computed_with_defaults;
    use rustscript_vm::bytecode::Constant;
    let hosts = vec![HostSignature {
        name: "relative".into(),
        params: vec![Type::String],
        result: Type::Number,
        is_async: false,
    }];
    let error = compile_computed_with_defaults(
        "let n=relative(); return relative();",
        hosts,
        CompileLimits {
            max_source_bytes: 4096,
            ..Default::default()
        },
        &[("relative".into(), vec![Constant::String("x".repeat(3000))])],
    )
    .unwrap_err();
    assert!(error.message.contains("expanded host defaults"));
}

struct Capture {
    hosts: Vec<HostSignature>,
    result: Option<HostValue>,
}
impl Host for Capture {
    fn signatures(&self) -> Vec<HostSignature> {
        self.hosts.clone()
    }
    fn call(
        &mut self,
        signature: &HostSignature,
        args: &[HostValue],
        _: CompletionId,
    ) -> Result<HostResult, String> {
        assert_eq!(signature.name, COMPUTED_RESULT_HOST);
        assert!(self.result.is_none());
        self.result = Some(args[0].clone());
        Ok(HostResult::Ready(HostValue::Void))
    }
}
fn execute(source: &str) -> HostValue {
    let program = compile_computed_with_limits(source, vec![], CompileLimits::default()).unwrap();
    let mut host = Capture {
        hosts: program.hosts.clone(),
        result: None,
    };
    run(&program, &mut host, Limits::default()).unwrap();
    host.result.unwrap()
}

#[test]
fn computed_top_level_return_and_functions_share_existing_type_inference() {
    assert_eq!(
        execute(
            "function twice(n:number):number { return n * 2; } let n=0; while(n < 21) { n++; } return twice(n);"
        ),
        HostValue::Number(42.0)
    );
    assert_eq!(
        execute(
            "function sum(n:number):number { if(n < 1) { return 0; } return n + sum(n - 1); } return sum(10);"
        ),
        HostValue::Number(55.0)
    );
    assert_eq!(
        execute("return {px: 12, percent: 0.5};"),
        HostValue::Record(vec![
            ("percent".into(), HostValue::Number(0.5)),
            ("px".into(), HostValue::Number(12.0))
        ])
    );
}

#[test]
fn computed_body_diagnostics_keep_original_source_spans() {
    let source = "let n = 1; return missing;";
    let error = compile_computed_with_limits(source, vec![], CompileLimits::default()).unwrap_err();
    assert_eq!(&source[error.span.start..error.span.end], "missing");
    for invalid in [
        "let n = 1;",
        "return [1, 2];",
        "if (true) { return 1; } return false;",
    ] {
        assert!(compile_computed_with_limits(invalid, vec![], CompileLimits::default()).is_err());
    }
}

#[test]
fn computed_private_capture_and_async_are_not_source_capabilities() {
    let capture = HostSignature {
        name: COMPUTED_RESULT_HOST.into(),
        params: vec![Type::Number],
        result: Type::Void,
        is_async: false,
    };
    assert!(
        compile_computed_with_limits("return 1;", vec![capture], CompileLimits::default()).is_err()
    );
    let async_host = HostSignature {
        name: "wait".into(),
        params: vec![],
        result: Type::Number,
        is_async: true,
    };
    assert!(
        compile_computed_with_limits("return 1;", vec![async_host], CompileLimits::default())
            .is_err()
    );
    assert!(
        compile_computed_with_limits(
            "async function f():Task<number> {return 2;} return 1;",
            vec![],
            CompileLimits::default()
        )
        .is_err()
    );
    assert!(
        compile_computed_with_limits(
            "<computed-result>(1); return 2;",
            vec![],
            CompileLimits::default()
        )
        .is_err()
    );
}

#[test]
fn computed_wrapper_reserves_its_own_compiler_budgets() {
    for limits in [
        CompileLimits {
            max_functions: 1,
            ..Default::default()
        },
        CompileLimits {
            max_registers: 2,
            ..Default::default()
        },
        CompileLimits {
            max_instructions: 3,
            ..Default::default()
        },
        CompileLimits {
            max_source_bytes: 2,
            ..Default::default()
        },
    ] {
        assert!(compile_computed_with_limits("return 1;", vec![], limits).is_err());
    }
}
