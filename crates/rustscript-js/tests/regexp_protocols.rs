//! The RegExp symbol protocols: `RegExp.prototype[@@match]`, `[@@matchAll]`,
//! `[@@replace]`, `[@@search]`, `[@@split]`, the RegExp String Iterator and the
//! String methods that dispatch to them (ECMA-262 2025 §22.1.3 and §22.2.6).
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn install(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:regexp-protocols.js",
        source,
        SourceTrust::UntrustedDocument,
    )
    .unwrap();
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    vm
}

fn passes(source: &str) {
    let mut vm = install(source);
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn protocol_methods_species_getter_and_iterator_prototype_have_specified_shapes() {
    passes(
        r#"
        var names=['match','matchAll','replace','search','split'],lengths=[1,1,2,1,2],result=true;
        for(var i=0;i<names.length;i++){
            var d=Object.getOwnPropertyDescriptor(RegExp.prototype,Symbol[names[i]]);
            result=result && typeof d.value==='function' && d.writable && !d.enumerable && d.configurable &&
                d.value.name==='[Symbol.'+names[i]+']' && d.value.length===lengths[i];
        }
        var species=Object.getOwnPropertyDescriptor(RegExp,Symbol.species);
        var iterator=/a/[Symbol.matchAll]('a'),proto=Object.getPrototypeOf(iterator);
        var tag=Object.getOwnPropertyDescriptor(proto,Symbol.toStringTag);
        result=result && species.get.name==='get [Symbol.species]' && species.set===undefined &&
            !species.enumerable && species.configurable && RegExp[Symbol.species]===RegExp &&
            species.get.call(Array)===Array &&
            Object.getPrototypeOf(proto)===Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]())) &&
            tag.value==='RegExp String Iterator' && !tag.writable && !tag.enumerable && tag.configurable &&
            proto.next.name==='next' && proto.next.length===0 && !proto.hasOwnProperty(Symbol.iterator) &&
            String.prototype.matchAll.length===1 && String.prototype.matchAll.name==='matchAll' &&
            Object.getOwnPropertyNames(proto).join()==='next';
    "#,
    );
}

#[test]
fn every_protocol_matches_through_an_observable_exec_and_validates_its_result() {
    passes(
        r#"
        var log=[],re=/b/g;
        re.exec=function(text){log.push('exec:'+text+':'+this.lastIndex);return null;};
        var result=re.test('abc')===false && 'abc'.match(re)===null && 'abc'.replace(re,'x')==='abc' &&
            'abc'.search(re)===-1 && 'abc'.split(re).join()==='a,c' &&
            log.join()==='exec:abc:0,exec:abc:0,exec:abc:0,exec:abc:0';
        var bad=/a/,rejected=0;bad.exec=function(){return 1;};
        var calls=[function(){bad.test('a');},function(){'a'.match(bad);},function(){'a'.replace(bad,'b');},
            function(){'a'.search(bad);},function(){bad[Symbol.split]('a');}];
        for(var i=0;i<calls.length;i++){try{calls[i]();}catch(e){if(e instanceof TypeError)rejected++;}}
        var plain={exec:function(text){return {0:text,index:3,length:1};},flags:''};
        result=result && rejected===4 && RegExp.prototype.test.call(plain,'x')===true &&
            RegExp.prototype[Symbol.search].call(plain,'x')===3 &&
            RegExp.prototype[Symbol.match].call(plain,'x')[0]==='x' &&
            RegExp.prototype[Symbol.replace].call(plain,'abcdef','[$&]')==='abc[abcdef]';
        var thrown=0;
        [Symbol.match,Symbol.matchAll,Symbol.replace,Symbol.search,Symbol.split].forEach(function(symbol){
            try{RegExp.prototype[symbol].call('a','a');}catch(e){if(e instanceof TypeError)thrown++;}
        });
        try{RegExp.prototype.exec.call({},'a');}catch(e){if(e instanceof TypeError)thrown++;}
        try{RegExp.prototype.test.call(1,'a');}catch(e){if(e instanceof TypeError)thrown++;}
        result=result && thrown===7;
    "#,
    );
}

#[test]
fn last_index_is_read_converted_and_written_as_an_ordinary_strict_property() {
    passes(
        r#"
        var log=[],re=/a/g;
        re.lastIndex={valueOf:function(){log.push('valueOf');return 1;}};
        var first=re.exec('aaa');
        var result=first.index===1 && re.lastIndex===2 && log.join()==='valueOf';
        var sticky=/a/y;sticky.lastIndex=1;
        result=result && sticky.test('ba') && sticky.lastIndex===2 && !sticky.test('ba') && sticky.lastIndex===0;
        var frozen=/a/g,rejected=0;Object.defineProperty(frozen,'lastIndex',{writable:false});
        try{frozen.exec('a');}catch(e){if(e instanceof TypeError)rejected++;}
        try{'a'.match(frozen);}catch(e){if(e instanceof TypeError)rejected++;}
        try{'a'.replace(frozen,'b');}catch(e){if(e instanceof TypeError)rejected++;}
        var plain=/a/;Object.defineProperty(plain,'lastIndex',{writable:false,value:0});
        var search=/b/;search.lastIndex=7;
        result=result && rejected===3 && plain.exec('a')[0]==='a' && plain.test('a') &&
            'ab'.search(search)===1 && search.lastIndex===7 &&
            'a😀b'.match(/(?:)/gu).length===4 && 'a😀b'.match(/(?:)/g).length===5 &&
            'ab'.replace(/(?:)/g,'-')==='-a-b-';
        var past=/a/g;past.lastIndex=9;
        result=result && past.exec('a')===null && past.lastIndex===0;
    "#,
    );
}

#[test]
fn split_constructs_a_sticky_species_matcher_and_honors_limit_and_captures() {
    passes(
        r#"
        var log=[];
        class Splitter extends RegExp {
            static get [Symbol.species]() { return Recorder; }
        }
        class Recorder extends RegExp {
            constructor(pattern, flags) { log.push('new:' + (pattern instanceof Splitter) + ':' + flags); super(pattern, flags); }
            exec(text) { var match = super.exec(text); log.push('exec:' + this.lastIndex); return match; }
        }
        var parts='a1b2c'.split(new Splitter('(\\d)','i'));
        var result=parts.join()==='a,1,b,2,c' && log[0]==='new:true:iy' && log.length===6 &&
            'a1b2c'.split(/\d/,2).join()==='a,b' && 'abc'.split(/(?:)/).join()==='a,b,c' &&
            ''.split(/a/).length===1 && ''.split(/(?:)/).length===0 && 'ab'.split(/a/,0).length===0 &&
            'a,b'.split(/,/,{valueOf:function(){log.push('limit');return 1;}}).join()==='a' &&
            'A<B>x</B>'.split(/<(\/)?([^<>]+)>/).join('|')==='A||B|x|/|B|' &&
            /b/y[Symbol.split]('abc').join()==='a,c';
        var custom=/x/;custom.constructor={};custom.constructor[Symbol.species]=function(pattern,flags){
            return {exec:function(){return null;},lastIndex:0,flags:flags};
        };
        result=result && custom[Symbol.split]('axb').join()==='axb';
        var invalid=/x/,rejected=0;invalid.constructor=1;
        try{invalid[Symbol.split]('a');}catch(e){if(e instanceof TypeError)rejected++;}
        invalid.constructor={};invalid.constructor[Symbol.species]=1;
        try{invalid[Symbol.split]('a');}catch(e){if(e instanceof TypeError)rejected++;}
        invalid.constructor[Symbol.species]=null;
        result=result && rejected===2 && invalid[Symbol.split]('axb').join()==='a,b';
    "#,
    );
}

#[test]
fn replace_expands_templates_and_calls_replacers_from_generic_match_results() {
    passes(
        r#"
        var seen=[];
        var result='2024-05'.replace(/(?<year>\d+)-(?<month>\d+)/,'$<month>/$<year> $1 $2 $& $` $\' $$ $3 $<none>')==='05/2024 2024 05 2024-05   $ $3 ' &&
            'abc'.replace(/(b)/,'[$01$10$2]')==='a[bb0$2]c' && 'abc'.replace(/b/,'$<x>')==='a$<x>c' &&
            'aXbX'.replace(/x/gi,function(match,index,text){seen.push(arguments.length+':'+index+':'+text);return index;})==='a1b3' &&
            seen.join()==='3:1:aXbX,3:3:aXbX' &&
            'ab'.replace(/(?<first>a)(z)?/,function(){
                var groups=arguments[arguments.length-1];
                return arguments.length+':'+arguments[2]+':'+groups.first+':'+Object.getPrototypeOf(groups);
            })==='6:undefined:a:nullb' &&
            'abc'.replace(/b/,{toString:function(){return '$&$&';}})==='abbc' &&
            'aaa'.replace(/a/g,function(){return {toString:function(){return 'b';}};})==='bbb';
        var fake={flags:'g',lastIndex:0,calls:0,exec:function(text){
            this.calls++;
            if(this.calls===1)return {0:'b',index:'1',length:{valueOf:function(){return 2;}},1:7,groups:{toString:null}};
            if(this.calls===2)return {0:'c',index:-5,length:1};
            if(this.calls===3)return {0:'',index:99,length:1};
            return null;
        }};
        result=result && RegExp.prototype[Symbol.replace].call(fake,'abcd','<$1>')==='a<7>cd<$1>' && fake.lastIndex===1;
        var rejected=0,nullGroups={flags:'',exec:function(){return {0:'a',index:0,length:1,groups:null};}};
        try{RegExp.prototype[Symbol.replace].call(nullGroups,'a','$<x>');}catch(e){if(e instanceof TypeError)rejected++;}
        var named={flags:'',exec:function(){return {0:'a',index:0,length:1,groups:{x:{toString:function(){return 'X';}}}};}};
        result=result && rejected===1 && RegExp.prototype[Symbol.replace].call(named,'a','[$<x>$<y>]')==='[X]';
    "#,
    );
}

#[test]
fn match_all_iterates_a_species_copy_and_finishes_on_abrupt_exec() {
    passes(
        r#"
        var re=/(?<digit>\d)/g;re.lastIndex=2;
        var iterator='a1b2c3'.matchAll(re),found=[];
        for(var match of iterator)found.push(match[0]+'@'+match.index+':'+match.groups.digit);
        var result=found.join()==='2@3:2,3@5:3' && re.lastIndex===2 && iterator.next().done===true &&
            iterator[Symbol.iterator]()===iterator;
        var single=/b/[Symbol.matchAll]('abcb'),first=single.next(),second=single.next();
        result=result && first.value.index===1 && first.done===false && second.done===true &&
            second.value===undefined && single.next().done===true &&
            Array.from('aa'.matchAll(/(?:)/g)).length===3 && Array.from('ab'.matchAll('.')).length===2 &&
            Array.from('a.b'.matchAll('.'))[0].index===0 &&
            Array.from(String.prototype.matchAll.call(12,/\d/g)).length===2;
        var log=[],rejected=0;
        class Matcher extends RegExp {
            static get [Symbol.species]() { log.push('species'); return RegExp; }
            get flags() { log.push('flags'); return super.flags; }
        }
        var custom=new Matcher('a','g');custom.lastIndex={valueOf:function(){log.push('lastIndex');return 1;}};
        result=result && Array.from('aaa'.matchAll(custom)).length===2 &&
            log.join()==='flags,species,flags,lastIndex';
        try{'a'.matchAll(/a/);}catch(e){if(e instanceof TypeError)rejected++;}
        try{Object.getPrototypeOf(single).next.call({});}catch(e){if(e instanceof TypeError)rejected++;}
        try{String.prototype.matchAll.call(null,/a/g);}catch(e){if(e instanceof TypeError)rejected++;}
        var throwing=/a/g[Symbol.matchAll]('aa'),thrown=false;
        var original=RegExp.prototype.exec;
        RegExp.prototype.exec=function(){throw 'exec';};
        try{throwing.next();}catch(e){thrown=e==='exec';}
        RegExp.prototype.exec=original;
        result=result && thrown && throwing.next().done===true;
        result=result && rejected===3 && 'x'.matchAll({[Symbol.matchAll]:function(text){return text+'!';}})==='x!';
    "#,
    );
}

#[test]
fn string_methods_observe_prototype_and_instance_overrides_and_recover_the_fast_path() {
    passes(
        r#"
        var log=[],original=RegExp.prototype.exec;
        var before='a1'.replace(/\d/,'x')+'|'+'a1'.match(/\d/)[0]+'|'+'a1'.search(/\d/)+'|'+'a1'.split(/\d/).length;
        RegExp.prototype.exec=function(text){log.push('exec');return original.call(this,text);};
        var after='a1'.replace(/\d/,'x')+'|'+'a1'.match(/\d/)[0]+'|'+'a1'.search(/\d/)+'|'+'a1'.split(/\d/).length+'|'+/\d/.test('1')+'|'+'a1'.match('1')[0];
        var result=before==='ax|1|1|2' && after==='ax|1|1|2|true|1' && log.length===7;
        RegExp.prototype.exec=original;
        var flags=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags'),reads=0;
        Object.defineProperty(RegExp.prototype,'flags',{get:function(){reads++;return flags.get.call(this);},configurable:true});
        result=result && 'a1b2'.replace(/\d/g,'x')==='axbx' && 'a1'.match(/\d/)[0]==='1' && reads===2;
        Object.defineProperty(RegExp.prototype,'flags',flags);
        var replace=RegExp.prototype[Symbol.replace];
        RegExp.prototype[Symbol.replace]=function(text,value){return 'hooked:'+text+':'+value;};
        result=result && 'a'.replace(/a/,'b')==='hooked:a:b' && 'a'.replaceAll(/a/g,'b')==='hooked:a:b';
        RegExp.prototype[Symbol.replace]=replace;
        var own=/a/;own[Symbol.replace]=function(){return 'own';};
        var expando=/a/g;expando.extra=1;
        result=result && 'a'.replace(own,'b')==='own' && 'aa'.replace(expando,'b')==='bb' && 'a'.replace(/a/,'b')==='b';
    "#,
    );
}

#[test]
fn a_guest_exec_that_never_finishes_is_stopped_by_the_job_limits() {
    let mut vm = install(
        "var endless=/a/g;endless.exec=function(){return {0:'',index:0};};'a'.match(endless);",
    );
    let error = loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => panic!("endless match finished"),
            Ok(JsRunResult::Yielded) => {}
            Err(error) => break error,
        }
    };
    assert!(matches!(error, JsError::Resource(_)), "{error:?}");
}
