//! Reference/key ordering follows the frozen ECMA-262 edition 16 (ES2025):
//! 6.2.5.5 GetValue, 6.2.5.6 PutValue, 13.3.3 computed references,
//! 13.3.7 super references, and 13.5.1.2 delete evaluation.
//! In particular, `base[key] = rhs` delays ToPropertyKey until after rhs.
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsClassMethodKind, JsEmptyHost, JsError, JsInstruction as I, JsLimits, JsProgram, JsRunResult,
    JsRuntime, JsValue, JsWellKnownSymbol, verify_js,
};

fn program(source: &str) -> JsProgram {
    compile(
        "fixture:property-keys.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap_or_else(|error| panic!("compilation failed for {source}: {error:?}"))
}

fn run(source: &str) -> JsRuntime {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.install(program(source)).unwrap();
    loop {
        match runtime.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => return runtime,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}\nsource: {source}", runtime.describe_error(&error)),
        }
    }
}

fn check(source: &str, expected: &str) {
    assert_eq!(
        run(source).get_global("result"),
        JsValue::string(expected),
        "{source}"
    );
}

#[test]
fn assignment_converts_the_key_after_rhs_but_preserves_the_reference_base() {
    check(
        r#"
        var trace = '';
        var original = {set x(v){trace+='S'+v;}};
        var current = original;
        var key = {toString:function(){trace+='K';return 'x';}};
        function base(){trace+='B';return current;}
        function name(){trace+='E';return key;}
        function rhs(){trace+='R';current={};return 42;}
        base()[name()] = rhs();
        var result = trace;
        "#,
        "BERKS42",
    );
}

#[test]
fn compound_assignment_caches_exactly_one_converted_key_before_rhs() {
    check(
        r#"
        var trace='', calls=0;
        var target={get x(){trace+='G';return 40;},set x(v){trace+='S'+v;}};
        var key={toString:function(){trace+='K';calls++;return calls===1?'x':'wrong';}};
        function rhs(){trace+='R';return 2;}
        target[key] += rhs();
        var result=trace+':'+calls+':'+target.hasOwnProperty('wrong');
        "#,
        "KGRS42:1:false",
    );
}

#[test]
fn prefix_and_postfix_updates_convert_once_per_reference() {
    check(
        r#"
        var calls=0, target={x:2};
        var key={toString:function(){calls++;return 'x';}};
        var before=target[key]++;
        var after=++target[key];
        var result=before+':'+after+':'+target.x+':'+calls;
        "#,
        "2:4:4:2",
    );
}

#[test]
fn member_call_converts_and_gets_before_arguments_and_keeps_its_receiver() {
    check(
        r#"
        var trace='', correct=false;
        var target={get method(){trace+='G';return function(n){trace+='C';correct=this===target;return n;};}};
        var key={toString:function(){trace+='K';return 'method';}};
        function name(){trace+='E';return key;}
        function argument(){trace+='A';return 42;}
        var answer=target[name()](argument());
        var result=trace+':'+correct+':'+answer;
        "#,
        "EKGAC:true:42",
    );
}

#[test]
fn nullish_bases_fail_before_key_coercion_at_get_put_and_delete() {
    check(
        r#"
        var trace='';
        var key={toString:function(){trace+='K';throw 'wrong';}};
        function name(){trace+='E';return key;}
        function rhs(){trace+='R';return 42;}
        try { null[name()]; } catch(e) { trace+=e.name+';'; }
        try { undefined[name()]=rhs(); } catch(e) { trace+=e.name+';'; }
        try { null[name()]+=rhs(); } catch(e) { trace+=e.name+';'; }
        try { delete undefined[name()]; } catch(e) { trace+=e.name+';'; }
        var result=trace;
        "#,
        "ETypeError;ERTypeError;ETypeError;ETypeError;",
    );
}

#[test]
fn key_throws_skip_the_correct_later_work_and_preserve_exception_identity() {
    check(
        r#"
        var marker={},trace='',caught=0;
        var key={toString:function(){trace+='K';throw marker;}};
        function rhs(){trace+='R';return 1;}
        try { ({})[key]=rhs(); } catch(e) { if(e===marker)caught++; }
        try { ({})[key]+=rhs(); } catch(e) { if(e===marker)caught++; }
        try { var literal = {[key]:rhs()}; } catch(e) { if(e===marker)caught++; }
        var result=trace+':'+caught;
        "#,
        "RKKK:3",
    );
}

#[test]
fn literal_data_method_and_accessor_names_convert_in_source_order() {
    check(
        r#"
        var trace='';
        function name(n){return {toString:function(){trace+=n;return n;}};}
        function value(){trace+='v';return 42;}
        var target={
            [name('a')]:value(),
            [name('b')](){return this.a;},
            get [name('c')](){return this.a;},
            set [name('d')](n){this.a=n;}
        };
        target.d=43;
        var result=trace+':'+target.b()+':'+target.c;
        "#,
        "avbcd:43:43",
    );
}

#[test]
fn delete_converts_once_and_uses_the_original_object() {
    check(
        r#"
        var target={x:1}, original=target,calls=0;
        var key={toString:function(){calls++;target={x:2};return 'x';}};
        var deleted=delete target[key];
        var result=deleted+':'+calls+':'+original.hasOwnProperty('x')+':'+target.x;
        "#,
        "true:1:false:2",
    );
}

#[test]
fn primitive_bases_and_ordinary_string_hint_fallback_keep_their_order() {
    check(
        r#"
        var trace='';
        var key={toString:function(){trace+='S';return {};},valueOf:function(){trace+='V';return 1;}};
        var answer='abc'[key];
        var result=trace+':'+answer;
        "#,
        "SV:b",
    );
}

#[test]
fn super_get_snapshots_base_after_key_expression_but_before_key_conversion() {
    check(
        r#"
        var trace='';
        class A {}
        A.prototype.x=1;
        class B extends A {
            read(key){return super[(trace+='E',Object.setPrototypeOf(B.prototype,{x:2}),key)];}
        }
        var key={toString:function(){trace+='K';Object.setPrototypeOf(B.prototype,{x:3});return 'x';}};
        var answer=new B().read(key);
        var result=trace+':'+answer;
        "#,
        "EK:2",
    );
}

#[test]
fn super_assignment_delays_conversion_and_compound_assignment_reuses_the_key() {
    check(
        r#"
        var trace='',calls=0;
        class A {
            get x(){trace+='G';return 40;}
            set x(n){trace+='S'+n;}
        }
        class B extends A {
            write(key){super[key]=(trace+='R',2);}
            add(key){super[key]+=(trace+='R',2);}
        }
        var key={toString:function(){trace+='K';calls++;return 'x';}};
        var target=new B();
        target.write(key);trace+=';';target.add(key);
        var result=trace+':'+calls;
        "#,
        "RKS2;KGRS42:2",
    );
}

#[test]
fn null_super_base_rejects_before_coercion_and_delete_super_never_coerces() {
    check(
        r#"
        var trace='';
        class A {}
        class B extends A {
            read(key){return super[(trace+='E',key)];}
            remove(key){return delete super[(trace+='D',key)];}
        }
        var target=new B();
        Object.setPrototypeOf(B.prototype,null);
        var key={toString:function(){trace+='K';return 'x';}};
        try { target.read(key); } catch(e) { trace+=e.name+';'; }
        try { target.remove(key); } catch(e) { trace+=e.name+';'; }
        var result=trace;
        "#,
        "ETypeError;DReferenceError;",
    );
}

#[test]
fn uninitialized_derived_this_rejects_before_the_computed_key_expression() {
    check(
        r#"
        var trace='';
        class A {}
        class B extends A {
            constructor(){
                try { super[(trace+='E','x')]; } catch(e) { trace+=e.name; }
                super();
            }
        }
        new B();
        var result=trace;
        "#,
        "ReferenceError",
    );
}

#[test]
fn computed_class_names_convert_once_before_the_next_name() {
    check(
        r#"
        var trace='';
        function name(n){trace+='E'+n;return {toString:function(){trace+='K'+n;return n;}};}
        class Example {
            [name('a')](){return 40;}
            static [name('b')](){return 2;}
            get [name('c')](){return 42;}
        }
        var target=new Example();
        var result=trace+':'+(target.a()+Example.b())+':'+target.c;
        "#,
        "EaKaEbKbEcKc:42:42",
    );
}

#[test]
fn symbol_keys_preserve_identity_in_literals_assignments_updates_and_delete() {
    check(
        r#"
        var first=Symbol('same'), second=Symbol('same');
        var target={[first]:40,[second]:7,'Symbol(same)':99};
        target[first]+=1;
        var previous=target[first]++;
        var final=target[first];
        var removed=delete target[second];
        var result=previous+':'+final+':'+removed+':'+(second in target)+':'+target['Symbol(same)'];
        "#,
        "41:42:true:false:99",
    );
}

#[test]
fn to_primitive_receives_string_hint_and_its_symbol_result_is_not_stringified() {
    check(
        r#"
        var trace='', identity=Symbol('answer');
        var key={
            [Symbol.toPrimitive](hint){trace+=hint+';';return identity;},
            toString:function(){throw 'must not stringify';}
        };
        var target={[key]:40};
        target[key]+=2;
        var result=trace+':'+target[identity]+':'+Object.getOwnPropertySymbols(target).length;
        "#,
        "string;string;:42:1",
    );
}

#[test]
fn symbol_named_literal_and_class_methods_accessors_and_super_keep_identity() {
    check(
        r#"
        var method=Symbol('method'), value=Symbol('value'), written=0;
        var literal={[method](){return this[value];},get [value](){return 40;}};
        class A {
            [method](){return this[value];}
            get [value](){return written;}
            set [value](n){written=n;}
            static [method](){return 2;}
        }
        class B extends A {
            write(n){super[value]=n;return super[method]();}
        }
        var target=new B();
        var result=literal[method]()+':'+target.write(42)+':'+B[method]()+':'+Object.getOwnPropertyNames(A.prototype).join(',');
        "#,
        "40:42:2:constructor",
    );
}

#[test]
fn symbol_key_getter_and_coercion_can_yield_without_repeating_or_losing_the_reference() {
    let runtime = run(r#"
        var calls=0,getters=0,identity=Symbol('retained');
        var key={get [Symbol.toPrimitive](){
            getters++;
            for(var j=0;j<1400;j++){}
            return function(hint){
                calls++;
                for(var i=0;i<4000;i++){var garbage={value:i};}
                if(hint!=='string')throw 'wrong hint';
                return identity;
            };
        }};
        var target={};
        target[key]=42;
        var result=calls+':'+getters+':'+target[identity];
        "#);
    assert_eq!(runtime.get_global("result"), JsValue::string("1:1:42"));
    assert!(
        runtime.stats().yields > 0,
        "conversion must cross native yields"
    );
    assert!(
        runtime.stats().collections > 1,
        "conversion must survive heap collection"
    );
}

#[test]
fn property_key_intrinsic_does_not_use_reassigned_string_or_symbol_globals() {
    check(
        r#"
        var identity=Symbol('x'), original=Symbol;
        var key={[Symbol.toPrimitive]:function(hint){return identity;}};
        String=function(){throw 'global String';};
        Symbol=function(){throw 'global Symbol';};
        var target={[key]:42};
        var result=target[identity]+':'+(typeof identity)+':'+(original.toPrimitive===original.toPrimitive);
        "#,
        "42:symbol:true",
    );
}

#[test]
fn assignment_and_compound_bytecode_place_conversion_on_the_correct_side_of_rhs() {
    for (source, before_rhs) in [
        ("target[key] = rhs();", false),
        ("target[key] += rhs();", true),
    ] {
        let compiled = program(source);
        let code = &compiled.functions[compiled.entry as usize].code;
        let conversions: Vec<_> = code
            .iter()
            .enumerate()
            .filter_map(|(index, op)| matches!(op, I::ToPropertyKey { .. }).then_some(index))
            .collect();
        assert_eq!(conversions.len(), 1, "{source}");
        let call = code
            .iter()
            .position(|op| matches!(op, I::Call { .. }))
            .unwrap();
        assert_eq!(conversions[0] < call, before_rhs, "{source}");
        assert!(matches!(
            code[conversions[0] - 1],
            I::RequireObjectCoercible { .. }
        ));
        let I::ToPropertyKey { dst, value } = &code[conversions[0]] else {
            unreachable!()
        };
        assert_eq!(dst, value, "cache converted name in its reference register");
        assert!(
            code.iter()
                .any(|op| matches!(op, I::SetProperty { key, .. } if key == dst))
        );
    }
}

#[test]
fn delete_super_emits_an_intrinsic_reference_error_without_key_conversion() {
    let compiled = program("class A { remove(key){return delete super[key];} }");
    let code = &compiled
        .functions
        .iter()
        .find(|function| {
            function
                .code
                .iter()
                .any(|op| matches!(op, I::ThrowReferenceError { .. }))
        })
        .unwrap()
        .code;
    assert!(
        code.iter()
            .any(|op| matches!(op, I::ThrowReferenceError { .. }))
    );
    assert!(!code.iter().any(|op| matches!(
        op,
        I::ToPropertyKey { .. } | I::RequireObjectCoercible { .. }
    )));
}

#[test]
fn new_property_key_instructions_verify_registers_and_intrinsic_message_bounds() {
    let mut compiled = program("var result=42;");
    let entry = compiled.entry as usize;
    compiled.functions[entry].locations.clear();
    let outside = compiled.functions[entry].register_count;
    for instruction in [
        I::ToPropertyKey {
            dst: outside,
            value: 0,
        },
        I::ToPropertyKey {
            dst: 0,
            value: outside,
        },
        I::PrimitiveToPropertyKey {
            dst: outside,
            value: 0,
        },
        I::PrimitiveToPropertyKey {
            dst: 0,
            value: outside,
        },
        I::RequireObjectCoercible { value: outside },
        I::WellKnownSymbol {
            dst: outside,
            symbol: JsWellKnownSymbol::ToPrimitive,
        },
        I::SetFunctionName {
            function: outside,
            key: 0,
            kind: JsClassMethodKind::Method,
        },
        I::SetFunctionName {
            function: 0,
            key: outside,
            kind: JsClassMethodKind::Getter,
        },
    ] {
        compiled.functions[entry].code.push(instruction);
        assert!(matches!(
            verify_js(&compiled),
            Err(JsError::Verification(_))
        ));
        compiled.functions[entry].code.pop();
    }
    for instruction in [
        I::ThrowReferenceError {
            message: "x".repeat(4097),
        },
        I::ThrowTypeError {
            message: "x".repeat(4097),
        },
    ] {
        compiled.functions[entry].code.push(instruction);
        assert!(matches!(
            verify_js(&compiled),
            Err(JsError::Verification(_))
        ));
        compiled.functions[entry].code.pop();
    }
    compiled.functions[entry].code.push(I::ThrowReferenceError {
        message: "x".repeat(4096),
    });
    verify_js(&compiled).unwrap();
}

#[test]
fn anonymous_symbol_property_initializers_distinguish_absent_and_empty_descriptions() {
    check(
        r#"
        var absent=Symbol(), empty=Symbol(''), named=Symbol('slot');
        var target={
            [absent](){},
            [empty]:function(){},
            [named]:()=>42
        };
        var result=target[absent].name+':'+target[empty].name+':'+target[named].name;
        "#,
        ":[]:[slot]",
    );
}

#[test]
fn symbol_accessors_use_get_and_set_prefixes_including_absent_descriptions() {
    check(
        r#"
        var absent=Symbol(), empty=Symbol(''), named=Symbol('slot');
        var target={
            get [absent](){return 1;},set [absent](v){},
            get [empty](){return 2;},set [empty](v){},
            get [named](){return 3;},set [named](v){}
        };
        var a=Object.getOwnPropertyDescriptor(target,absent);
        var b=Object.getOwnPropertyDescriptor(target,empty);
        var c=Object.getOwnPropertyDescriptor(target,named);
        var result=a.get.name+':'+a.set.name+':'+b.get.name+':'+b.set.name+':'+c.get.name+':'+c.set.name;
        "#,
        "get :set :get []:set []:get [slot]:set [slot]",
    );
}

#[test]
fn literal_function_names_are_contextual_and_do_not_rename_existing_values() {
    check(
        r#"
        var existing=function original(){};
        var target={
            reference:existing,
            explicit:function retained(){},
            anonymous:function(){},
            arrow:()=>42,
            method(){},
            nested:class {},
            parenthesized:(function(){}),
            conditional:true?function(){}:function(){}
        };
        var result=target.reference.name+':'+target.explicit.name+':'+target.anonymous.name+':'+
            target.arrow.name+':'+target.method.name+':'+target.nested.name+':'+
            target.parenthesized.name+':'+target.conditional.name;
        "#,
        "original:retained:anonymous:arrow:method:nested:parenthesized:",
    );
}

#[test]
fn ordinary_literal_accessor_names_and_function_name_descriptors_are_correct() {
    check(
        r#"
        var target={get answer(){return 42;},set answer(v){},'quoted':function(){},7:()=>42};
        var accessor=Object.getOwnPropertyDescriptor(target,'answer');
        var descriptor=Object.getOwnPropertyDescriptor(target.quoted,'name');
        var result=accessor.get.name+':'+accessor.set.name+':'+target.quoted.name+':'+target[7].name+':'+
            descriptor.writable+':'+descriptor.enumerable+':'+descriptor.configurable;
        "#,
        "get answer:set answer:quoted:7:false:false:true",
    );
}

#[test]
fn inferred_symbol_name_reuses_the_converted_key_and_preserves_lone_surrogates() {
    check(
        r#"
        var calls=0, identity=Symbol('\ud800');
        var key={[Symbol.toPrimitive]:function(hint){calls++;return identity;}};
        var target={[key]:function(){}};
        var name=target[identity].name;
        var result=calls+':'+name.length+':'+name.charCodeAt(0)+':'+name.charCodeAt(1)+':'+name.charCodeAt(2);
        "#,
        "1:3:91:55296:93",
    );
}

#[test]
fn function_name_instruction_is_only_emitted_for_literal_anonymous_definitions() {
    let compiled = program(
        "var previous=function saved(){}; var obj={[key]:previous, explicit:function named(){}, anonymous:function(){}, arrow:()=>0, method(){}, get x(){return 1;}, set x(v){}};",
    );
    let code = &compiled.functions[compiled.entry as usize].code;
    let names: Vec<_> = code
        .iter()
        .filter_map(|instruction| {
            if let I::SetFunctionName { kind, .. } = instruction {
                Some(*kind)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        names,
        vec![
            JsClassMethodKind::Method,
            JsClassMethodKind::Method,
            JsClassMethodKind::Method,
            JsClassMethodKind::Getter,
            JsClassMethodKind::Setter,
        ]
    );
    assert_eq!(
        code.iter()
            .filter(|op| matches!(op, I::ToPropertyKey { .. }))
            .count(),
        1
    );
}
