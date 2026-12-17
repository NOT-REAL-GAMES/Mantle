use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn run(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:symbol-protocol-guards.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => return vm,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
}

#[test]
fn custom_string_hooks_receive_the_receiver_and_arguments() {
    let vm = run(r#"
        var symbols=[Symbol.match,Symbol.search,Symbol.replace,Symbol.split,Symbol.matchAll];
        var methods=['match','search','replace','split','matchAll'],seen=[];
        for(var i=0;i<symbols.length;i++){
            var value={};
            value[symbols[i]]=function(text,extra){
                seen.push(this===value && text==='text' && arguments.length);return i;
            };
            if('text'[methods[i]](value,'replacement')!==i)seen.push('wrong result');
        }
        var result=seen.join()==='1,1,2,2,1';
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn inherited_accessor_hooks_run_once_and_propagate_their_completion() {
    let vm = run(r#"
        var n=0,parent={};Object.defineProperty(parent,Symbol.replace,{get:function(){n++;throw 'getter';}});
        var result=false;
        try{'text'.replace(Object.create(parent),'x');}catch(e){result=e==='getter' && n===1;}
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn nullish_getmethod_values_and_ordinary_inputs_keep_existing_behavior() {
    let vm = run(r#"
        var value=Object('a');
        value[Symbol.replace]=null;value[Symbol.search]=undefined;
        Object.defineProperty(value,Symbol.split,{set:function(){throw 'unused';}});
        var result='a'.replace(value,'b')==='b' && 'a'.search(value)===0 &&
            'a-a'.split(value).length===3 && [1].concat([2])[1]===2 &&
            [1].map(function(x){return x+1;})[0]===2;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn custom_instanceof_runs_before_callable_rejection() {
    let vm = run(r#"
        var rhs={},called=false,value={};
        rhs[Symbol.hasInstance]=function(v){called=this===rhs && v===value;return 1;};
        var result=(value instanceof rhs)===true && called;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn nonobject_concat_inputs_do_not_consult_prototype_spreadability() {
    let vm = run(r#"
        Object.defineProperty(Number.prototype,Symbol.isConcatSpreadable,{get:function(){throw 'wrong';},configurable:true});
        var result=[].concat(1)[0]===1;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn concat_spreadability_reads_each_operand_hook_and_spreads_its_live_values() {
    let vm = run(r#"
        var later={0:'x',length:1},first=[0],called=0,receiver=false;
        Object.defineProperty(later,Symbol.isConcatSpreadable,{get:function(){called++;receiver=this===later;return true;}});
        var output=first.concat(later);
        var result=output.length===2 && output[0]===0 && output[1]==='x' && called===1 && receiver;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn array_species_construction_only_applies_to_actual_array_results() {
    let vm = run(r#"
        var marker={},called=0,constructor={};constructor[Symbol.species]=function(){called++;throw marker;};
        var generic={0:1,length:1,constructor:constructor};
        var a=[1];a.constructor=constructor;var result=true,n=0;
        var methods=['map','filter','slice','splice','concat'];
        for(var i=0;i<methods.length;i++){
            try{if(i<2)a[methods[i]](function(x){return x;});else a[methods[i]]();}
            catch(e){if(e===marker)n++;}
        }
        result=n===5 && Array.prototype.map.call(generic,function(x){return x+1;})[0]===2 &&
            a.every(function(x){return x===1;}) && a.some(function(x){return x===1;}) && called===5;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn regexp_classification_follows_symbol_match_in_the_constructor_and_string_methods() {
    let vm = run(r#"
        var pattern=/a/,result=true,rejected=0;pattern[Symbol.match]=false;
        var copy=RegExp(pattern);
        result=copy!==pattern && copy.source==='a' && copy.flags==='' && copy.test('a') &&
            '/a/b'.startsWith(pattern) && 'b/a/'.endsWith(pattern) && 'x/a/x'.includes(pattern) &&
            'aa'.replaceAll(pattern,'b')==='ba';
        var fake={toString:function(){return 'a';}};fake[Symbol.match]=true;
        try{'a'.includes(fake);}catch(e){if(e instanceof TypeError)rejected++;}
        try{'a'.replaceAll(/a/,'b');}catch(e){if(e instanceof TypeError)rejected++;}
        try{'a'.matchAll(/a/);}catch(e){if(e instanceof TypeError)rejected++;}
        result=result && rejected===3;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn object_operands_of_replace_and_split_convert_in_specification_order() {
    let vm = run(r#"var log=[];
        function named(name,text){return {toString:function(){log.push(name);return text;}};}
        var search=named('search','a');search[Symbol.replace]=null;
        var result=named('receiver','a-a').toString.call===Function.prototype.call &&
            String.prototype.replace.call(named('receiver','a-a'),search,named('value','b'))==='b-a' &&
            String.prototype.split.call(named('receiver','a-a'),named('separator','-'),
                {valueOf:function(){log.push('limit');return 1;}}).join()==='a' &&
            log.join()==='receiver,search,value,receiver,limit,separator';"#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn synchronous_ordinary_conversion_reads_data_tags_without_invoking_guest_code() {
    let vm = run(r#"
        var parent={},value=Object.create(parent),calls=0;
        parent[Symbol.toStringTag]='A\uD800Z';
        var tagged=String.prototype.trim.call(value);
        var pattern=new RegExp(Math,'g');
        var result=tagged==='[object A\uD800Z]' &&
            String.prototype.trim.call(Math)==='[object Math]' &&
            String.prototype.substring.call(Math,Math.PI,-10)==='[ob' &&
            pattern.source==='[object Math]' && pattern.global===true;
        value[Symbol.toStringTag]='';
        result=result && String.prototype.trim.call(value)==='[object ]';
        value[Symbol.toStringTag]={toString:function(){calls++;throw 'tag coercion';}};
        result=result && String.prototype.trim.call(value)==='[object Object]';
        value[Symbol.toStringTag]=Symbol('ignored');
        result=result && String.prototype.trim.call(value)==='[object Object]';
        Object.defineProperty(value,Symbol.toStringTag,{
            set:function(){calls++;throw 'setter';},configurable:true
        });
        result=result && String.prototype.trim.call(value)==='[object Object]' && calls===0;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn yielding_string_conversion_and_is_nan_both_call_tag_getters() {
    let vm = run(r#"
        var parent={},own={},inherited=Object.create(parent),calls=0;
        var receivers=[],marker={},throwTag=false;
        function tag(){calls++;receivers.push(this);if(throwTag)throw marker;return 'Tagged';}
        Object.defineProperty(own,Symbol.toStringTag,{get:tag});
        Object.defineProperty(parent,Symbol.toStringTag,{get:tag});
        var inputs=[own,inherited],result=true,thrown=0;
        for(var i=0;i<inputs.length;i++){
            result=result && String.prototype.trim.call(inputs[i])==='[object Tagged]';
        }
        throwTag=true;
        for(var i=0;i<inputs.length;i++){
            try{String.prototype.trim.call(inputs[i]);}
            catch(e){if(e===marker)thrown++;}
        }
        // ToNumber reaches Object.prototype.toString, which reads the tag.
        for(var i=0;i<inputs.length;i++){
            try{isNaN(inputs[i]);}
            catch(e){if(e===marker)thrown++;}
        }
        result=result && thrown===4 && calls===6 &&
            receivers[0]===own && receivers[1]===inherited &&
            receivers[2]===own && receivers[3]===inherited &&
            receivers[4]===own && receivers[5]===inherited;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn yielding_function_strings_preserve_intrinsics_and_is_nan_runs_guest_hooks() {
    let vm = run(r#"
        var bound=(function guest(){}).bind(null),calls=0,receiver=false;
        var sourceBoundary=false,marker={},hookThrown=false;
        var result=isNaN(parseInt) && isNaN(isNaN) && isNaN(bound) &&
            String.prototype.trim.call(parseInt)===Function.prototype.toString.call(parseInt) &&
            String.prototype.trim.call(bound)===Function.prototype.toString.call(bound);
        sourceBoundary=String.prototype.trim.call(function guest(){})==='function guest(){}';
        bound.toString=function(){calls++;receiver=this===bound;return ' 42 ';};
        result=result && String.prototype.trim.call(bound)==='42' && receiver && calls===1;
        // ToNumber calls the guest toString and reads the guest getter.
        result=result && isNaN(bound)===false && calls===2;
        Object.defineProperty(parseInt,Symbol.toPrimitive,{
            get:function(){calls++;throw marker;},configurable:true
        });
        var numberThrown=false;
        try{isNaN(parseInt);}catch(e){numberThrown=e===marker;}
        result=result && numberThrown && calls===3;
        try{String.prototype.trim.call(parseInt);}catch(e){hookThrown=e===marker;}
        result=result && sourceBoundary && hookThrown && calls===4;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn primitive_brand_methods_do_not_invoke_custom_conversion_hooks() {
    let vm = run(r#"var n=Object(2),b=Object(true),s=Object('x'),called=0;
        var hook=function(){called++;throw 'wrong';};
        n[Symbol.toPrimitive]=hook;b[Symbol.toPrimitive]=hook;s[Symbol.toPrimitive]=hook;
        var result=n.valueOf()===2 && n.toString()==='2' && n.toFixed(1)==='2.0' &&
            b.valueOf()===true && b.toString()==='true' && s.valueOf()==='x' && s.toString()==='x' && called===0;
        var failures=0;
        try{Number.prototype.valueOf.call(Symbol());}catch(e){if(e instanceof TypeError)failures++;}
        try{Boolean.prototype.valueOf.call(Symbol());}catch(e){if(e instanceof TypeError)failures++;}
        result=result && failures===2;
    "#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn nested_array_yielding_conversion_invokes_symbol_hook_once() {
    // ES2025 parseInt ToString -> Array.toString -> join -> element ToString.
    // The resumable join now invokes the actual hook instead of a sync guard.
    let vm = run(r#"var inner=[1],calls=0,hint='',receiver=false;
        inner[Symbol.toPrimitive]=function(value){
            calls++;hint=value;receiver=this===inner;return '42';
        };
        var result=parseInt([inner])===42 && calls===1 && hint==='string' && receiver;"#);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn nested_array_trim_and_is_nan_both_run_hooks() {
    let vm = run(
        r#"var inner=[1],calls=0,hint='',receiver=false,marker={},throwValue=false;
        inner[Symbol.toPrimitive]=function(value){
            calls++;hint=value;receiver=this===inner;if(throwValue)throw marker;return ' 42 ';
        };
        var result=String.prototype.trim.call([inner])==='42' && calls===1 && hint==='string' && receiver;
        throwValue=true;
        var thrown=false,numberThrown=false;
        try{String.prototype.trim.call([inner]);}catch(e){thrown=e===marker;}
        try{isNaN([inner]);}catch(e){numberThrown=e===marker;}
        result=result && thrown && numberThrown && calls===3 && hint==='string' && receiver;
        throwValue=false;
        result=result && isNaN([inner])===false && calls===4;"#,
    );
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}
