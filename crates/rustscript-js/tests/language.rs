use rustscript_js::{CompileLimits, SourceTrust, compile, compile_with_limits};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue, verify_js};

fn run(source: &str) -> JsRuntime {
    let program = compile("fixture:test.js", source, SourceTrust::TrustedFixture).unwrap();
    verify_js(&program).unwrap();
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    vm
}
fn number(source: &str, expected: f64) {
    assert_eq!(run(source).get_global("result"), JsValue::Number(expected));
}

#[test]
fn closures_hoisting_and_mutable_captures() {
    number(
        "var result=f(3);function f(n){var count=n;return function(){count++;return count;}();}",
        4.0,
    );
    number(
        "var f=(function(){var n=0;return function(){return ++n;};})();f();var result=f();",
        2.0,
    );
}
#[test]
fn methods_constructors_and_arguments() {
    number(
        "function C(x){this.x=x;}C.prototype.get=function(){return this.x;};var c=new C(42);var result=c.get();",
        42.0,
    );
    number(
        "function f(){return arguments[0]+arguments.length;}var result=f(40,9);",
        42.0,
    );
}
#[test]
fn loops_switch_and_short_circuit() {
    number(
        "var result=0;for(var i=0;i<8;i++){if(i===1)continue;if(i===5)break;result+=i;}switch(result){case 9:result=42;break;default:result=-1;}",
        42.0,
    );
    number(
        "var result=0;var x=false&&(result=9);var y=true||(result=10);var z=0?99:42;result+=z;",
        42.0,
    );
}
#[test]
fn lexical_catch_binding_and_exception_dispatch() {
    number(
        "var e=40;var result=0;try{throw 2;}catch(e){result=e;}result+=e;",
        42.0,
    );
    number("var result=0;try{throw 1;}catch(e){result=42;}", 42.0);
}

#[test]
fn finally_handles_returns_nested_handlers_and_hoisted_variables() {
    number(
        "function f(){try{return 1;}finally{return 42;}}var result=f();",
        42.0,
    );
    number(
        "function f(){try{return 42;}finally{try{throw 1;}catch(e){}}}var result=f();",
        42.0,
    );
    number(
        "function f(){try{return 42;}finally{while(true){break;}}}var result=f();",
        42.0,
    );
    number(
        "function f(){try{if(typeof x!=='undefined')throw 0;}finally{var x=42;}return x;}var result=f();",
        42.0,
    );
}

#[test]
fn fatal_resources_and_explicit_cancellation_bypass_finally() {
    let program = compile(
        "fixture:finally-resource.js",
        "var result=0;try{while(true){}}finally{result=42;}",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut limited = JsRuntime::new(JsLimits {
        fuel: 200,
        ..JsLimits::default()
    });
    limited.install(program.clone()).unwrap();
    let failure = loop {
        match limited.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Yielded) => {}
            Ok(JsRunResult::Idle) => panic!("infinite loop completed"),
            Err(error) => break error,
        }
    };
    assert!(matches!(failure, rustscript_vm::js::JsError::Resource(_)));
    assert_eq!(limited.get_global("result"), JsValue::Number(0.0));

    let mut cancelled = JsRuntime::new(JsLimits::default());
    cancelled.install(program).unwrap();
    assert_eq!(
        cancelled.run(&mut JsEmptyHost).unwrap(),
        JsRunResult::Yielded
    );
    cancelled.cancel();
    assert_eq!(cancelled.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(cancelled.get_global("result"), JsValue::Number(0.0));
}
#[test]
fn assignment_order_and_numeric_post_increment() {
    number(
        "var i=0;var a=[10,20];a[i++]+=5;var result=a[0]+a[1]+i+6;",
        42.0,
    );
    number("var x='40';var old=x++;var result=old+2;", 42.0);
}
#[test]
fn utf16_strings_and_lone_surrogates() {
    number("var result='😀'.length;", 2.0);
    let vm = run("var result='\\ud800';");
    assert_eq!(
        vm.get_global("result"),
        JsValue::String(vec![0xd800].into())
    );
    let vm = run("var result='\\ud800�';");
    assert_eq!(
        vm.get_global("result"),
        JsValue::String(vec![0xd800, 0xfffd].into())
    );
}
#[test]
fn source_locations_count_utf16_columns_and_javascript_line_terminators() {
    let program = compile(
        "fixture:locations.js",
        "var a='😀'; missing;\r\nmissing;\rmissing;\u{2028}missing;\u{2029}missing;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let entry = &program.functions[program.entry as usize];
    let locations: Vec<_> = entry.code.iter().zip(&entry.locations).filter_map(|(instruction, location)| {
        matches!(instruction, rustscript_vm::js::JsInstruction::GetName { name, .. } if name == "missing")
            .then_some((location.line, location.column))
    }).collect();
    assert_eq!(locations, [(1, 13), (2, 1), (3, 1), (4, 1), (5, 1)]);
}
#[test]
fn named_expression_recursion_and_no_binding_leak() {
    number(
        "var f=function rec(n){return n?rec(n-1)+1:0;};var result=f(42);",
        42.0,
    );
    assert_eq!(
        run("var f=function hidden(){};var result=typeof hidden;").get_global("result"),
        JsValue::string("undefined")
    );
}
#[test]
fn regular_expression_literals_use_intrinsics_and_validate_before_execution() {
    let program = compile(
        "fixture:regex.js",
        "var r=/a+/gi;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    verify_js(&program).unwrap();
    assert_eq!(
        run("RegExp=function(){return 42;};var result=/a/.test('a');").get_global("result"),
        JsValue::Boolean(true)
    );
    let invalid = compile(
        "fixture:regex.js",
        "var mutated=1;var r=/(/;",
        SourceTrust::UntrustedDocument,
    )
    .unwrap_err();
    assert_eq!(invalid.kind, rustscript_js::DiagnosticKind::Syntax);
    let excessive = format!("var r=/{}/;", "a".repeat(5000));
    let error = compile(
        "fixture:regex.js",
        &excessive,
        SourceTrust::UntrustedDocument,
    )
    .unwrap_err();
    assert_eq!(error.kind, rustscript_js::DiagnosticKind::Resource);
}
#[test]
fn scope_and_syntax_errors_reject_while_async_generators_execute() {
    assert!(
        compile(
            "fixture:bad.js",
            "function f( {",
            SourceTrust::TrustedFixture
        )
        .is_err()
    );
    assert!(
        compile(
            "fixture:bad.js",
            "'use strict';function f(a,a){}",
            SourceTrust::TrustedFixture
        )
        .is_err()
    );
    number(
        "var result=0;async function* f(){yield 42;}f().next().then(function(step){if(!step.done)result=step.value;});",
        42.0,
    );
}
#[test]
fn live_sources_use_the_same_guards_as_trusted_fixtures() {
    compile(
        "https://example.com/a.js",
        "var result=42;",
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let source = format!("{}0;", "!".repeat(5000));
    let error = compile(
        "https://example.com/deep.js",
        &source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap_err();
    assert_eq!(error.kind, rustscript_js::DiagnosticKind::Resource);
}

#[test]
fn explicit_source_and_generated_code_quotas() {
    let limits = CompileLimits {
        source_bytes: 8,
        ..CompileLimits::default()
    };
    assert!(
        compile_with_limits(
            "fixture:large.js",
            "var result=42;",
            SourceTrust::TrustedFixture,
            limits
        )
        .unwrap_err()
        .message
        .contains("source byte")
    );
    let limits = CompileLimits {
        instructions: 2,
        ..CompileLimits::default()
    };
    assert!(
        compile_with_limits(
            "fixture:large.js",
            "var result=42;",
            SourceTrust::TrustedFixture,
            limits
        )
        .unwrap_err()
        .message
        .contains("instruction limit")
    );
}

#[test]
fn hostile_recursion_and_left_deep_trees_fail_before_stack_exhaustion() {
    let inputs = [
        format!("{}0{};", "(".repeat(5000), ")".repeat(5000)),
        format!("{}0;", "!".repeat(5000)),
        format!("{}0;", "a=".repeat(5000)),
        format!("{}0{}", "{".repeat(5000), "}".repeat(5000)),
        format!("var x=0{};", "+1".repeat(5000)),
        format!("/*#__PURE__*/ a{};", ".member".repeat(5000)),
    ];
    for source in inputs {
        let error = compile("fixture:deep.js", &source, SourceTrust::TrustedFixture).unwrap_err();
        assert!(error.message.contains("limit exceeded"), "{error}");
    }
    // A quota unwind must restore the parser guard's thread-local state.
    compile(
        "fixture:after.js",
        "var result=42;",
        SourceTrust::TrustedFixture,
    )
    .unwrap();
}
#[test]
fn arena_and_token_guards_fail_during_parsing() {
    for limits in [
        CompileLimits {
            arena_bytes: 8,
            ..CompileLimits::default()
        },
        CompileLimits {
            tokens: 2,
            ..CompileLimits::default()
        },
    ] {
        let error = compile_with_limits(
            "fixture:quota.js",
            "var first=1;var second=2;",
            SourceTrust::TrustedFixture,
            limits,
        )
        .unwrap_err();
        assert!(error.message.contains("limit exceeded"), "{error}");
    }
}

#[test]
fn compiler_worker_reports_active_time_for_success_and_rejected_input() {
    for source in ["var result=42;", "function f( {"] {
        let (_, active) = rustscript_js::compile_measured(
            "fixture:clock.js",
            source,
            SourceTrust::UntrustedDocument,
        );
        assert!(!active.is_zero());
    }
}

#[test]
fn literal_prototype_entries_set_the_prototype_without_defining_a_property() {
    number(
        "var p={x:42},a={__proto__:p},b={'__proto__':null},c={__proto__:7,y:1};\
         var result=Object.getPrototypeOf(a)===p&&Object.getPrototypeOf(b)===null&&\
         Object.getPrototypeOf(c)===Object.prototype&&Object.keys(a).length===0&&\
         Object.keys(c).join()==='y'&&({__proto__:function(){}}).__proto__.name===''?a.x:0;",
        42.0,
    );
    let error = compile(
        "fixture:duplicate-proto.js",
        "var o={__proto__:null,'__proto__':null};",
        SourceTrust::UntrustedDocument,
    )
    .unwrap_err();
    assert_eq!(error.kind, rustscript_js::DiagnosticKind::Syntax);
    // Computed keys and shorthand use ordinary data-property semantics.
    number("var __proto__=42;var result=({__proto__}).__proto__;", 42.0);
    number("var result=({['__proto__']:42}).__proto__;", 42.0);
}

#[test]
fn classic_lexicals_persist_without_becoming_window_properties() {
    let mut vm = run("let captured=41; const getter=()=>captured; var result=getter();");
    assert_eq!(vm.inspect_global_property("captured"), JsValue::Undefined);
    assert_eq!(vm.get_global("captured"), JsValue::Number(41.0));
    vm.install(
        compile(
            "second.js",
            "captured++;result=getter();",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    vm.install(compile("conflict.js", "var captured;", SourceTrust::TrustedFixture).unwrap())
        .unwrap();
    let error = vm.run(&mut JsEmptyHost).unwrap_err();
    assert!(vm.describe_error(&error).contains("SyntaxError"));
}

#[test]
fn lexical_instantiation_rejects_cross_script_redeclarations_before_body() {
    for initial in ["let same=1;", "const same=1;", "var same=1;"] {
        let mut vm = run(initial);
        vm.install(
            compile(
                "conflict.js",
                "globalThis.executed=true;let same=2;",
                SourceTrust::TrustedFixture,
            )
            .unwrap(),
        )
        .unwrap();
        let error = vm.run(&mut JsEmptyHost).unwrap_err();
        assert!(vm.describe_error(&error).contains("SyntaxError"));
        assert_eq!(vm.inspect_global_property("executed"), JsValue::Undefined);
    }
}

#[test]
fn modules_have_strict_local_bindings_and_lexical_this() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let module = rustscript_js::compile_module("module.js", "let hidden=41;var own=7;globalThis.callback=()=>++hidden;globalThis.moduleThis=this;globalThis.arrowThis=(()=>this)();", SourceTrust::TrustedFixture).unwrap();
    vm.install_module(module).unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("hidden"), JsValue::Undefined);
    assert_eq!(vm.get_global("own"), JsValue::Undefined);
    assert_eq!(vm.inspect_global_property("moduleThis"), JsValue::Undefined);
    assert_eq!(vm.inspect_global_property("arrowThis"), JsValue::Undefined);
    vm.enqueue_call(
        vm.get_global("callback"),
        JsValue::Number(999.0),
        Vec::new(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.last_result(), &JsValue::Number(42.0));
}

#[test]
fn lexical_syntax_redeclarations_fail_before_execution() {
    for source in [
        "let x;let x;",
        "const x=1;var x;",
        "function f(x){let x;}",
        "{let x;var x;}",
        "const x;",
    ] {
        assert!(
            compile("bad-lexical.js", source, SourceTrust::TrustedFixture).is_err(),
            "{source}"
        );
    }
}

#[test]
fn collection_keeps_lexical_cells_and_arrow_this_alive() {
    let vm = run(
        "var saved;{let object={answer:42};saved=()=>object.answer;} (function(){globalThis.receiver=()=>this.answer;}).call({answer:7});for(var i=0;i<5000;i++){var garbage={value:i};}var result=saved()+receiver();",
    );
    assert_eq!(vm.get_global("result"), JsValue::Number(49.0));
    assert!(vm.stats().collections > 0);
}

#[test]
fn resource_management_declarations_reject_instead_of_becoming_const() {
    for source in [
        "{using resource=null;}",
        "function f(){using resource=null;}",
        "var f=()=>{using resource=null;};",
        "switch(1){case 1:{using resource=null;}}",
    ] {
        let error = compile("using.js", source, SourceTrust::UntrustedDocument).unwrap_err();
        assert_eq!(
            error.kind,
            rustscript_js::DiagnosticKind::Unsupported,
            "{source}: {error}"
        );
        assert!(error.message.contains("using"), "{error}");
    }
    let error = rustscript_js::compile_module(
        "await-using.js",
        "await using resource=null;",
        SourceTrust::UntrustedDocument,
    )
    .unwrap_err();
    assert_eq!(
        error.kind,
        rustscript_js::DiagnosticKind::Unsupported,
        "await using resource=null;: {error}"
    );
    assert!(error.message.contains("await using"), "{error}");
}

#[test]
fn rejected_global_declarations_leave_no_lexical_or_var_bindings() {
    let mut vm = run("let occupied=1;");
    vm.install(
        compile(
            "conflict.js",
            "let leaked;var early;var occupied;globalThis.executed=true;",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    let error = vm.run(&mut JsEmptyHost).unwrap_err();
    assert!(vm.describe_error(&error).contains("SyntaxError"));
    assert_eq!(vm.inspect_global_property("executed"), JsValue::Undefined);
    vm.install(
        compile(
            "after-rejection.js",
            "let leaked=40;let early=2;globalThis.result=leaked+early;",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
}

#[test]
fn configurable_global_var_properties_can_be_shadowed_by_later_lexicals() {
    // Current GlobalDeclarationInstantiation checks restricted (nonconfigurable)
    // properties, not a persistent VarDeclaredNames registry. Node's contextified
    // sandbox differs from its actual global realm for this case.
    // https://tc39.es/ecma262/multipage/ecmascript-language-scripts-and-modules.html#sec-globaldeclarationinstantiation
    for delete_property in [false, true] {
        let mut vm = run("globalThis.configurableName=7;");
        vm.install(
            compile(
                "var.js",
                "var configurableName;",
                SourceTrust::TrustedFixture,
            )
            .unwrap(),
        )
        .unwrap();
        while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
        if delete_property {
            vm.install(
                compile(
                    "delete.js",
                    "delete globalThis.configurableName;",
                    SourceTrust::TrustedFixture,
                )
                .unwrap(),
            )
            .unwrap();
            while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
        }
        vm.install(
            compile(
                "lexical.js",
                "let configurableName=42;globalThis.result=configurableName;",
                SourceTrust::TrustedFixture,
            )
            .unwrap(),
        )
        .unwrap();
        while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
        assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
        assert_eq!(
            vm.inspect_global_property("configurableName"),
            if delete_property {
                JsValue::Undefined
            } else {
                JsValue::Number(7.0)
            },
        );
    }
}

#[test]
fn ordinary_classes_construct_inherit_and_capture_super_context() {
    number(
        "class A{constructor(n){this.n=n;}get x(){return this.n;}}class B extends A{constructor(n){const read=()=>this.x;super(n);this.read=read;}answer(){return super.x;}}var b=new B(42);var result=b.read()+b.answer()-42;",
        42.0,
    );
    number(
        "class A{constructor(){this.target=new.target;}}class B extends A{}var result=new B().target===B?42:0;",
        42.0,
    );
    let mut vm = run(
        "class A{constructor(n){this.n=n;}get x(){return this.n;}}class B extends A{constructor(){const read=()=>super.x;super(42);this.read=read;}}var b=new B();for(let i=0;i<4000;i++){({a:i,b:'allocate'});}var result=b.read();",
    );
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
    assert!(vm.stats().collections > 1);
    // A later job must keep both the method home object and arrow receiver alive.
    vm.install(
        compile(
            "fixture:next.js",
            "var result=b.read();",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() != JsRunResult::Idle {}
    assert_eq!(vm.get_global("result"), JsValue::Number(42.0));
}

#[test]
fn class_elements_initialize_through_the_existing_vm() {
    number(
        "class C{x=1;#x=2;static{this.n=3;}read(){return this.x+this.#x+C.n;}}var result=new C().read();",
        6.0,
    );
}

#[test]
fn class_reference_and_finally_order_follow_ecma_not_old_v8_shortcuts() {
    // ECMA-262 13.3.7.3 and 13.15.2 capture Reference.[[Base]] before RHS.
    // https://tc39.es/ecma262/#sec-makesuperpropertyreference
    // Node 18 disagrees; current macOS JavaScriptCore agrees with these checks.
    assert_eq!(run("class A{}Object.defineProperty(A.prototype,'x',{value:1,writable:false});class B extends A{m(){super.x=(Object.setPrototypeOf(B.prototype,{}),42);}}var result;try{new B().m();}catch(e){result=e.name;}").get_global("result"),JsValue::string("TypeError"));
    // Construct reads the this binding after body evaluation, including finally.
    // https://tc39.es/ecma262/#sec-ecmascript-function-objects-construct-argumentslist-newtarget
    number(
        "class A{constructor(){this.n=42;}}class B extends A{constructor(){try{return;}finally{super();}}}var result=new B().n;",
        42.0,
    );
}

#[test]
fn block_functions_pass_untrusted_source_guards() {
    for source in [
        "if(false){function hidden(){}}",
        "'use strict';{function hidden(){}}",
        "try{throw 42;}catch(e){function f(){return e;}}",
    ] {
        compile(
            "fixture:block-function.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap();
    }
}

#[test]
fn nullish_coalescing_selects_only_undefined_and_null() {
    number("var result=(null??40)+(undefined??2);", 42.0);
    number("var result=(0??7)+(''??7).length+(false??7?1:42);", 42.0);
    number(
        "var calls=0;function f(){calls++;return 1;}var a=5??f();var b=null??f();var result=a*8+b+calls;",
        42.0,
    );
}
#[test]
fn logical_assignment_short_circuits_before_evaluating_and_storing() {
    number(
        "var a=1,b=0,c=null;a&&=40;b||=2;c??=0;var result=a+b+c;",
        42.0,
    );
    number(
        "var sets=0;var o={get x(){return 42;},set x(v){sets++;}};o.x||=1;o.x??=1;var result=o.x+sets;",
        42.0,
    );
    number(
        "var o={x:0,y:1,z:undefined};o.x&&=9;o.y||=9;o.z??=41;var result=o.x+o.y+o.z;",
        42.0,
    );
    number(
        "'use strict';var o=Object.freeze({x:42});o.x||=1;o.x??=1;var result=0;try{o.x&&=1;}catch(e){result=e instanceof TypeError?42:-1;}",
        42.0,
    );
}
#[test]
fn assignment_names_anonymous_functions_for_plain_identifiers_only() {
    number(
        "var a,b,c,d,e;a=function(){};b=()=>{};c??=function(){};d||=class{};(e)=function(){};\
         var result=(a.name==='a')+(b.name==='b')+(c.name==='c')+(d.name==='d')+(e.name==='')+37;",
        42.0,
    );
}
#[test]
fn optional_chains_short_circuit_the_whole_chain() {
    number(
        "var n=null,calls=0;function f(){calls++;return 1;}\
         var a=n?.x.y.z;var b=n?.[f()];var c=n?.(f());var d=n?.x(f());\
         var result=(a===undefined)+(b===undefined)+(c===undefined)+(d===undefined)+calls+38;",
        42.0,
    );
    number(
        "var o={v:40,m(){return this.v;},n:null};\
         var result=o?.m()+(o.m?.()===40)+((o?.m)()===40)+(o.n?.()===undefined?0:9)+(o?.['v']===40?0:9);",
        42.0,
    );
    number(
        "var o={x:1};var a=delete o?.x;var n;var b=delete n?.x;var result=(a===true)+(b===true)+('x' in o?9:40);",
        42.0,
    );
    number(
        "var result=0;try{(void 0)?.x.y;result=40;(null?.x).y;}catch(e){result+=e instanceof TypeError?2:0;}",
        42.0,
    );
}
#[test]
fn annex_b_for_in_var_initializer_runs_before_the_object_expression() {
    number(
        "var log='';for(var x=(log+='i',40) in (log+='o',{}));var result=log==='io'?x+2:-1;",
        42.0,
    );
    number(
        "var seen='';for(var key='unused' in {a:1,b:2})seen+=key;var result=seen==='ab'&&key==='b'?42:-1;",
        42.0,
    );
    assert!(
        compile(
            "fixture:test.js",
            "'use strict';for(var x=1 in {});",
            SourceTrust::TrustedFixture
        )
        .is_err()
    );
}
#[test]
fn strict_assignment_keeps_an_unresolvable_reference_unresolvable() {
    // PutValue throws although the right operand created the property.
    number(
        "'use strict';var result=0;try{undeclared=(this.undeclared=5);}catch(error){result=error instanceof ReferenceError&&this.undeclared===5?42:-1;}",
        42.0,
    );
    number(
        "'use strict';var result=0;function make(){globalThis.later=1;return 2;}(function(){try{later=make();}catch(error){result=error instanceof ReferenceError&&later===1?42:-1;}})();",
        42.0,
    );
    // Resolvable targets assign as before, and the sloppy form creates the global.
    number(
        "'use strict';var outer=0;let lexical=0;globalThis.property=0;function v(){return 14;}(function(){var local;local=v();outer=v();lexical=v();property=v();outer+=local;})();var result=outer+lexical;",
        42.0,
    );
    number("created=(this.created=5,42);var result=created;", 42.0);
    // Only a strict assignment whose target and operand could differ pays the probe.
    use rustscript_vm::js::JsInstruction as I;
    let probes = |source: &str| {
        compile("fixture:test.js", source, SourceTrust::TrustedFixture)
            .unwrap()
            .functions
            .iter()
            .flat_map(|function| &function.code)
            .filter(|op| matches!(op, I::ProbeUnresolvableName { .. }))
            .count()
    };
    assert_eq!(
        probes(
            "'use strict';var a;function f(p){var b;let c;a=1;a=p;a=function(){};b=f();c=f();p=f();a=f();}"
        ),
        1
    );
    assert_eq!(probes("var a;function f(){a=f();}"), 0);
}
