use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let program = compile(
        "fixture:missing-builtins.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    vm
}

#[test]
fn string_additions_convert_the_receiver_and_keep_lone_surrogates() {
    check(
        r#"
var order='';
var receiver={toString(){order+='r';return 'abc';}};
var index={valueOf(){order+='i';return -1;}};
var result=
 'abc'.at(0)==='a' && 'abc'.at(-1)==='c' && 'abc'.at(3)===undefined && 'abc'.at(-4)===undefined &&
 'abc'.at(NaN)==='a' && 'abc'.at(1.9)==='b' && String.prototype.at.call(receiver,index)==='c' && order==='ri' &&
 'a\uD83D'.isWellFormed()===false && 'a😀'.isWellFormed()===true && ''.isWellFormed() &&
 'a\uD83Db\uDE00'.toWellFormed()==='a�b�' && '😀'.toWellFormed()==='😀' &&
 String.prototype.isWellFormed.call(12)===true &&
 'Iİ'.toLocaleLowerCase()==='ii̇' && 'straße'.toLocaleUpperCase()==='STRASSE' &&
 'AΣ'.toLowerCase()==='aς' && 'AΣB'.toLowerCase()==='aσb' &&
 'Σ'.toLowerCase()==='σ' && 'A\uD800Σ'.toLowerCase()==='a\uD800σ' &&
 'a'.localeCompare('b')===-1 && 'b'.localeCompare('a')===1 && 'a'.localeCompare('a')===0 &&
 'undefined'.localeCompare()===0 && 'a'.localeCompare({toString(){return 'a';}})===0 &&
 String.prototype.trimLeft===String.prototype.trimStart && String.prototype.trimRight===String.prototype.trimEnd &&
 String.prototype.trimLeft.name==='trimStart' &&
 'ab'.repeat(NaN)==='' && 'ab'.repeat(-0.5)==='' && 'ab'.repeat(2.9)==='abab' && ''.repeat(2147483648)==='' &&
 String.prototype.at.length===1 && String.prototype.localeCompare.length===1 &&
 String.prototype.isWellFormed.length===0;
try { 'a'.repeat(Infinity); result=false; } catch (e) { result=result && e instanceof RangeError; }
try { String.prototype.at.call(null,0); result=false; } catch (e) { result=result && e instanceof TypeError; }
"#,
    );
}

#[test]
fn regexp_escape_follows_the_specified_classes() {
    check(
        r#"
var result=
 RegExp.escape('abc')==='\\x61bc' && RegExp.escape('1+1')==='\\x31\\+1' && RegExp.escape('_a')==='_a' &&
 RegExp.escape('.*/')==='\\.\\*\\/' && RegExp.escape('\t\n\v\f\r')==='\\t\\n\\v\\f\\r' &&
 RegExp.escape(' a-b')==='\\x20a\\x2db' && RegExp.escape(' ﻿')==='\\u2028\\ufeff' &&
 RegExp.escape('\uD800')==='\\ud800' && RegExp.escape('😀')==='😀' &&
 RegExp.escape('')==='' && RegExp.escape.length===1 && RegExp.escape.name==='escape' &&
 new RegExp(RegExp.escape('a.b*c')).test('a.b*c') && !new RegExp(RegExp.escape('a.b')).test('axb');
try { RegExp.escape(1); result=false; } catch (e) { result=result && e instanceof TypeError; }
"#,
    );
}

#[test]
fn object_group_by_converts_keys_and_closes_the_iterator() {
    check(
        r#"
var seen=[];
var groups=Object.groupBy([1,2,3,4,5],function(value,index){seen.push(index);return value%2?'odd':'even';});
var symbol=Symbol('s');
var mixed=Object.groupBy('aab',function(ch){return ch==='a'?symbol:{toString(){return 'other';}};});
var closed=0;
var iterable={[Symbol.iterator](){return {next(){return {done:false,value:1};},return(){closed++;return {};}};}};
var thrown=false;
try { Object.groupBy(iterable,function(){throw new RangeError('stop');}); } catch (e) { thrown=e instanceof RangeError; }
var keyThrown=false;
try { Object.groupBy(iterable,function(){return {toString(){throw new EvalError('key');}};}); }
catch (e) { keyThrown=e instanceof EvalError; }
var result=Object.getPrototypeOf(groups)===null && Object.keys(groups).join()==='odd,even' &&
 groups.odd.join()==='1,3,5' && groups.even.join()==='2,4' && seen.join()==='0,1,2,3,4' &&
 mixed[symbol].join()==='a,a' && mixed.other.join()==='b' && Array.isArray(groups.odd) &&
 thrown && keyThrown && closed===2 && Object.groupBy.length===2;
try { Object.groupBy(null,function(){}); result=false; } catch (e) { result=result && e instanceof TypeError; }
try { Object.groupBy([],1); result=false; } catch (e) { result=result && e instanceof TypeError; }
"#,
    );
}

#[test]
fn legacy_accessor_methods_define_and_look_up_through_the_chain() {
    check(
        r#"
var order='';
var key={toString(){order+='k';return 'x';}};
var object={};
object.__defineGetter__(key,function(){return 7;});
object.__defineSetter__('y',function(value){this.stored=value;});
object.y=3;
var descriptor=Object.getOwnPropertyDescriptor(object,'x');
var child=Object.create(object);
child.own=1;
var polluted=false;
Object.prototype.value=1;
try { ({}).__defineGetter__('z',function(){}); } catch (e) { polluted=true; }
delete Object.prototype.value;
var result=object.x===7 && object.stored===3 && order==='k' && descriptor.enumerable && descriptor.configurable &&
 descriptor.set===undefined && child.__lookupGetter__('x')===descriptor.get &&
 child.__lookupSetter__('x')===undefined && child.__lookupGetter__('own')===undefined &&
 child.__lookupGetter__('missing')===undefined && typeof child.__lookupSetter__('y')==='function' &&
 !polluted && Object.prototype.__defineGetter__.length===2 && Object.prototype.__lookupSetter__.length===1;
try { object.__defineGetter__('q',1); result=false; } catch (e) { result=result && e instanceof TypeError; }
try { Object.prototype.__lookupGetter__.call(undefined,'q'); result=false; }
catch (e) { result=result && e instanceof TypeError; }
var frozen=Object.freeze({});
try { frozen.__defineSetter__('q',function(){}); result=false; } catch (e) { result=result && e instanceof TypeError; }
"#,
    );
}

#[test]
fn instanceof_runs_has_instance_hooks_and_prototype_getters() {
    check(
        r#"
function F(){}
var calls=[];
var custom={[Symbol.hasInstance](value){calls.push(value);return 'yes';}};
var G=()=>{};
Object.defineProperty(G,'prototype',{get(){calls.push('proto');return F.prototype;}});
var bound=F.bind(null);
var descriptor=Object.getOwnPropertyDescriptor(Function.prototype,Symbol.hasInstance);
function H(){}
H.prototype=1;
var result=new F() instanceof F && !({} instanceof F) && (1 instanceof custom)===true && calls[0]===1 &&
 new F() instanceof G && calls[1]==='proto' && new F() instanceof bound && !(1 instanceof bound) &&
 !descriptor.writable && !descriptor.enumerable && !descriptor.configurable &&
 descriptor.value.name==='[Symbol.hasInstance]' && descriptor.value.length===1 &&
 Function.prototype[Symbol.hasInstance].call(F,new F())===true &&
 Function.prototype[Symbol.hasInstance].call({},new F())===false &&
 Function.prototype[Symbol.hasInstance].call(bound,new F())===true && (0 instanceof H)===false;
try { ({}) instanceof {}; result=false; } catch (e) { result=result && e instanceof TypeError; }
try { ({}) instanceof 1; result=false; } catch (e) { result=result && e instanceof TypeError; }
try { ({}) instanceof H; result=false; } catch (e) { result=result && e instanceof TypeError; }
try { ({}) instanceof {[Symbol.hasInstance]:1}; result=false; } catch (e) { result=result && e instanceof TypeError; }
Object.defineProperty(F,Symbol.hasInstance,{value:function(){return false;}});
result=result && !(new F() instanceof F);
"#,
    );
}

#[test]
fn date_strings_use_the_specified_local_forms_and_round_trip() {
    check(
        r#"
var date=new Date(2020,0,2,3,4,5);
var text=date.toString();
var full=/^(Sun|Mon|Tue|Wed|Thu|Fri|Sat) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [0-9]{2} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2} GMT[+-][0-9]{4}$/;
var invalid=new Date(NaN);
var result=full.test(text) && text.indexOf('Thu Jan 02 2020 03:04:05 GMT')===0 &&
 date.toDateString()==='Thu Jan 02 2020' && date.toTimeString().indexOf('03:04:05 GMT')===0 &&
 text===date.toDateString()+' '+date.toTimeString() && Date.parse(text)===date.getTime() &&
 Date.parse(new Date(0).toString())===0 && date.toLocaleString()===text &&
 date.toLocaleDateString()===date.toDateString() && date.toLocaleTimeString()===date.toTimeString() &&
 invalid.toString()==='Invalid Date' && invalid.toDateString()==='Invalid Date' &&
 invalid.toTimeString()==='Invalid Date' && full.test(Date()) && typeof Date(1,2,3)==='string' &&
 new Date('-000012-07-01T12:00Z').toDateString().split(' ')[3]==='-0012' &&
 Date.prototype.toDateString.length===0 && Date.prototype.toLocaleTimeString.name==='toLocaleTimeString';
try { Date.prototype.toDateString.call({}); result=false; } catch (e) { result=result && e instanceof TypeError; }
"#,
    );
}
