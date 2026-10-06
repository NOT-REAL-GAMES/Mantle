use rustscript_compiler::{CompileLimits, compile, compile_with_hosts, compile_with_limits};
use rustscript_vm::{
    Limits, StandardHost,
    bytecode::{Type, standard_hosts},
    run,
};

fn output(source: &str) -> Vec<String> {
    let program = compile(source).unwrap_or_else(|error| panic!("{error}\n{source}"));
    let mut host = StandardHost::new();
    run(&program, &mut host, Limits::default()).unwrap();
    host.output().to_vec()
}
fn rejects(source: &str, fragment: &str) {
    let error = compile(source).expect_err(source);
    assert!(
        error.message.contains(fragment),
        "expected {fragment:?}, got {error}"
    );
    assert!(error.span.start <= error.span.end && error.span.end <= source.len());
}

#[test]
fn lexical_scopes_loops_and_numeric_precedence() {
    assert_eq!(
        output(
            r#"
        let total=0;
        for(let i=0; i<4; i++) { total+=i; }
        { let total=7; console.log(total); }
        while(total<10) { total=total+1; }
        console.log(total + 2*3 - 4/2 + 5%2);
    "#
        ),
        ["7", "15"]
    );
}

#[test]
fn snapshots_preserve_left_to_right_evaluation() {
    assert_eq!(
        output(
            r#"
        function add(a:number,b:number):number {return a+b;}
        let x=1;
        console.log(x+(x=2));
        console.log(add(x,x=3));
        const a=[1,2]; let i=0;
        a[i++]=i;
        console.log(a[0]);
        a[0]+=(a[0]=5);
        console.log(a[0]);
    "#
        ),
        ["3", "5", "1", "6"]
    );
}

#[test]
fn record_layout_is_structural_but_initializers_keep_source_order() {
    assert_eq!(
        output(
            r#"
        function sum(p:{a:number;b:number}):number {return p.a*10+p.b;}
        let x=1;
        const p={b:x++,a:x++};
        console.log(sum(p));
        const q:{b:number;a:number}={a:2,b:1};
        console.log(sum(q));
    "#
        ),
        ["21", "21"]
    );
}

#[test]
fn const_prevents_rebinding_but_permits_contents_to_change() {
    assert_eq!(
        output("const xs=[1]; xs[0]=3; const point={x:1}; point.x=4; console.log(xs[0]+point.x);"),
        ["7"]
    );
    rejects("const xs=[1]; xs=[2];", "cannot reassign const");
    rejects("const p={x:1}; p={x:2};", "cannot reassign const");
    rejects("const n=1; n++;", "cannot reassign const");
}

#[test]
fn short_circuit_operators_do_not_evaluate_skipped_operands() {
    assert_eq!(
        output(
            "let x=0; false && ((x=1)==1); true || ((x=2)==2); true && ((x=3)==3); false || ((x=4)==4); console.log(x);"
        ),
        ["4"]
    );
    rejects("1 && true;", "expected Boolean");
}

#[test]
fn closed_records_homogeneous_arrays_and_contextual_empty_arrays() {
    assert_eq!(
        output(
            "const a:number[]=[]; console.log(a.length); const p:{xs:number[]}={xs:[]}; console.log(p.xs.length);"
        ),
        ["0", "0"]
    );
    rejects("const a=[];", "empty array requires");
    rejects("const a=[1,true];", "type mismatch");
    rejects("const p:{x:number}={x:1,y:2};", "type mismatch");
    rejects("const p={x:1}; p.y=2;", "unknown record property");
    rejects("const a=[1]; a.length=3;", "closed record");
    rejects("const p={x:1,x:2};", "duplicate record property");
}

#[test]
fn recursion_forward_calls_and_inferred_results() {
    assert_eq!(
        output(
            r#"
        function factorial(n:number):number {if(n<=1){return 1;} return n*factorial(n-1);}
        function before():number {return after();}
        function after():number {return 2;}
        function inferred(x:number) {return x+1;}
        console.log(factorial(5)+before()+inferred(2));
    "#
        ),
        ["125"]
    );
    rejects(
        "function f(n:number){return f(n);}",
        "explicit return annotation",
    );
    rejects(
        "function f(){return g();} function g(){return 1;}",
        "explicit return annotation",
    );
    rejects(
        "function f(n:number):number {if(n>1){return n;}}",
        "not all paths return",
    );
    rejects(
        "function f(n:number) {if(n>1){return n;}return false;}",
        "type mismatch",
    );
}

#[test]
fn async_functions_suspend_and_return_typed_results() {
    assert_eq!(
        output(
            r#"
        async function delayed(value:number):Task<number> {await sleep(0);return value;}
        const a=delayed(20);const b=delayed(22);
        console.log(await a + await b);
    "#
        ),
        ["42"]
    );
    rejects("async function f():number{return 1;}", "Task<T>");
    rejects("function f():void{await sleep(0);}", "async function");
    rejects("await 1;", "requires Task<T>");
    rejects(
        "async function f():Task<number>{return false;}",
        "type mismatch",
    );
}

#[test]
fn lexical_temporal_dead_zone_and_no_ambient_capture() {
    rejects(
        "let x=1; {console.log(x); let x=2;}",
        "before initialization",
    );
    rejects("let x=1; {let x=x;}", "before initialization");
    rejects("x=1; let x=2;", "before initialization");
    rejects("let x=1; let x=2;", "duplicate binding");
    rejects(
        "function f(x:number):number {let x=2;return x;}",
        "duplicate binding",
    );
    rejects(
        "const x=1; function f():number {return x;}",
        "do not capture",
    );
    rejects("let n:number;", "expected '='");
    rejects("if(true){let x=1;}console.log(x);", "unknown binding");
}

#[test]
fn unreachable_statements_are_checked_without_invalid_fallthrough() {
    assert_eq!(
        output("function f():number {return 1; const unused=2;} console.log(f());"),
        ["1"]
    );
    assert_eq!(
        output(
            "function f():number {if(true){return 2;}else{return 3;} while(true){} } console.log(f());"
        ),
        ["2"]
    );
    rejects(
        "function f():number {return 1;const unused:boolean=2;}",
        "type mismatch",
    );
}

#[test]
fn strings_booleans_comments_and_source_spans() {
    assert_eq!(
        output(
            "/* hi */ const s='λ\\ntext'; if(s==='λ\\ntext' && !false){console.write(s);} // end"
        ),
        ["λ\ntext"]
    );
    rejects("const x=\"1\"+2;", "expected Number");
    rejects("const x=1; if(x){}", "expected Boolean");
    rejects("const x=1==true;", "type mismatch");
    let error = compile("const x = @;").unwrap_err();
    assert_eq!((error.span.start, error.span.end), (10, 11));
    let escaped_unicode = r#"const x="\λ";"#;
    let error = compile(escaped_unicode).unwrap_err();
    assert!(
        escaped_unicode
            .get(error.span.start..error.span.end)
            .is_some()
    );
    assert!(compile("const x='unterminated").is_err());
    assert!(compile("/*unterminated").is_err());
}

#[test]
fn unsupported_features_and_void_values_are_rejected() {
    for source in [
        "class C {}",
        "let x:any=1;",
        "let x=null;",
        "let x=undefined;",
        "const f=(x)=>x;",
        "function outer(){function inner(){}}",
        "let x:void=console.log(1);",
        "const a=[console.log(1)];",
    ] {
        assert!(compile(source).is_err(), "accepted {source}");
    }
    rejects("const console={log:1}; console.log(1);", "not callable");
    rejects("sleep();", "expected 1 arguments");
    rejects("missing();", "unknown function");
}

#[test]
fn host_signatures_control_available_functions_and_types() {
    let p = compile_with_hosts("console.log(1);", standard_hosts()).unwrap();
    assert_eq!(p.functions[p.entry].result, Type::Void);
    assert!(compile_with_hosts("sleep(0);", vec![]).is_err());
    let mut hosts = standard_hosts();
    hosts[0].params = vec![Type::String];
    assert!(compile_with_hosts("console.log(1);", hosts).is_err());
}

#[test]
fn compiler_resource_limits_fail_with_diagnostics() {
    let source = "let x=1;";
    for limits in [
        CompileLimits {
            max_source_bytes: 2,
            ..Default::default()
        },
        CompileLimits {
            max_tokens: 2,
            ..Default::default()
        },
        CompileLimits {
            max_registers: 1,
            ..Default::default()
        },
        CompileLimits {
            max_instructions: 1,
            ..Default::default()
        },
    ] {
        assert!(
            compile_with_limits(source, standard_hosts(), limits)
                .unwrap_err()
                .message
                .contains("limit")
        );
    }
    let deeply_nested = format!("{}1{};", "(".repeat(200), ")".repeat(200));
    assert!(
        compile(&deeply_nested)
            .unwrap_err()
            .message
            .contains("nesting")
    );
    let left_nested = format!("{}1;", "1+".repeat(200));
    assert!(
        compile(&left_nested)
            .unwrap_err()
            .message
            .contains("nesting")
    );
    let mut expanding = "let a0={x:1,y:2};".to_owned();
    for n in 1..20 {
        expanding.push_str(&format!("let a{n}={{x:a{},y:a{}}};", n - 1, n - 1));
    }
    assert!(
        compile(&expanding)
            .unwrap_err()
            .message
            .contains("complexity")
    );
}

#[test]
fn repeated_record_reads_cannot_multiply_unbounded_type_metadata() {
    // A compact source can request many copies of a wide structural type;
    // source length, token count, and per-type depth alone do not bound this.
    let fields = (0..512)
        .map(|index| format!("p{index}:0"))
        .collect::<Vec<_>>()
        .join(",");
    let mut source = format!("const record={{{fields}}};");
    source.push_str(&"record;".repeat(210));
    assert!(source.len() < 10_000);
    let error = compile(&source).unwrap_err();
    assert!(error.message.contains("total type complexity"), "{error}");
}

#[test]
fn nested_embedding_host_types_are_rejected_before_recursive_validation() {
    let mut ty = Type::Number;
    for _ in 0..256 {
        ty = Type::Array(Box::new(ty));
    }
    let mut hosts = standard_hosts();
    hosts[0].params = vec![ty];
    let error = compile_with_hosts("", hosts).unwrap_err();
    assert!(
        error
            .message
            .contains("host signatures support only scalar")
    );
}

#[test]
fn embedding_closed_record_results_are_typed_and_metadata_is_bounded() {
    use rustscript_vm::bytecode::HostSignature;
    let event = Type::Record(vec![
        ("key".into(), Type::String),
        ("kind".into(), Type::String),
        ("target".into(), Type::Number),
        ("value".into(), Type::String),
    ]);
    let signature = HostSignature {
        name: "ui.nextEvent".into(),
        params: vec![],
        result: event.clone(),
        is_async: true,
    };
    let mut hosts = standard_hosts();
    hosts.push(signature.clone());
    compile_with_hosts("const event = await ui.nextEvent(); console.log(event.target); console.write(event.value);", hosts.clone()).unwrap();
    assert!(
        compile_with_hosts(
            "const event = await ui.nextEvent(); console.log(event.missing);",
            hosts.clone()
        )
        .is_err()
    );
    assert!(
        compile_with_hosts(
            "const event = await ui.nextEvent(); console.log(event.value);",
            hosts
        )
        .is_err()
    );

    let mut nested = Type::Number;
    for _ in 0..66 {
        nested = Type::Record(vec![("child".into(), nested)]);
    }
    for result in [
        nested,
        Type::Record(vec![("items".into(), Type::Array(Box::new(Type::Number)))]),
        Type::Record(vec![("task".into(), Type::Task(Box::new(Type::Number)))]),
        Type::Record(vec![("b".into(), Type::Number), ("a".into(), Type::Number)]),
        Type::Record(vec![
            ("same".into(), Type::Number),
            ("same".into(), Type::Number),
        ]),
        Type::Record(vec![("invalid".into(), Type::Void)]),
    ] {
        let host = HostSignature {
            result,
            ..signature.clone()
        };
        assert!(compile_with_hosts("", vec![host]).is_err());
    }
    let huge = Type::Record(
        (0..100_001)
            .map(|n| (format!("field{n:06}"), Type::Number))
            .collect(),
    );
    assert!(
        compile_with_hosts(
            "",
            vec![HostSignature {
                result: huge,
                ..signature
            }]
        )
        .unwrap_err()
        .message
        .contains("complexity")
    );
}
