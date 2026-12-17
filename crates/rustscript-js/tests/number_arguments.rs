//! Builtins that convert leading arguments with ToNumber run a guest
//! `Symbol.toPrimitive`, `valueOf` or `toString` in specification order.
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        match vm.run(&mut JsEmptyHost)? {
            JsRunResult::Idle => return Ok(()),
            JsRunResult::Yielded => {}
        }
    }
}
fn check(source: &str) {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(
        compile(
            "fixture:number-arguments.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    if let Err(error) = finish(&mut vm) {
        panic!("{}", vm.describe_error(&error));
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
}

#[test]
fn is_nan_and_is_finite_convert_one_argument_with_the_number_hint() {
    check(
        r#"
var log=[];
function exotic(value){var o={};o[Symbol.toPrimitive]=function(hint){log.push(hint);return value;};return o;}
function ordinary(value){return {valueOf:function(){log.push('valueOf');return {};},toString:function(){log.push('toString');return value;}};}
var unused={valueOf:function(){throw new Error('unused');}};
var result=isNaN(exotic('x'),unused)===true && isNaN(exotic('7'),unused)===false
  && isFinite(exotic(Infinity),unused)===false && isFinite(exotic(1),unused)===true
  && isNaN(ordinary('a'))===true && isFinite(ordinary('12'))===true
  && log.join()==='number,number,number,number,valueOf,toString,valueOf,toString';
"#,
    );
}

#[test]
fn conversion_errors_are_the_guest_errors() {
    check(
        r#"
function thrown(run){try{run();}catch(error){return error;}return 'none';}
var marker={};
var getter=Object.defineProperty({},Symbol.toPrimitive,{get:function(){throw marker;}});
var call={};call[Symbol.toPrimitive]=function(){throw marker;};
var notCallable={};notCallable[Symbol.toPrimitive]=1;
var object={};object[Symbol.toPrimitive]=function(){return {};};
var symbol={};symbol[Symbol.toPrimitive]=function(){return Symbol();};
var result=[isNaN,isFinite].every(function(f){
  return thrown(function(){f(getter);})===marker && thrown(function(){f(call);})===marker
    && thrown(function(){f(notCallable);}) instanceof TypeError
    && thrown(function(){f(object);}) instanceof TypeError
    && thrown(function(){f(symbol);}) instanceof TypeError
    && thrown(function(){f({valueOf:function(){throw marker;}});})===marker;
});
"#,
    );
}

#[test]
fn date_utc_converts_seven_arguments_in_order_and_stops_at_an_error() {
    check(
        r#"
var log=[];
function part(name,value){return {valueOf:function(){log.push(name);return value;}};}
var time=Date.UTC(part('y',2020),part('mo',1),part('d',3),part('h',4),part('mi',5),part('s',6),part('ms',7),part('extra',8));
var ordered=time===Date.UTC(2020,1,3,4,5,6,7) && log.join()==='y,mo,d,h,mi,s,ms';
log=[];
var marker={},caught;
try{Date.UTC(part('y',2020),{valueOf:function(){log.push('mo');throw marker;}},part('d',1));}catch(error){caught=error;}
var result=ordered && caught===marker && log.join()==='y,mo' && Date.UTC(part('only',70))===0;
"#,
    );
}

#[test]
fn string_code_unit_and_code_point_arguments_convert_in_order() {
    check(
        r#"
var log=[];
function unit(name,value){return {valueOf:function(){log.push(name);return value;}};}
var text=String.fromCharCode(unit('a',65),66,unit('c',65536+67));
var points=String.fromCodePoint(unit('d',0x1F600),unit('e','97'));
var ordered=text==='ABC' && points==='😀a' && log.join()==='a,c,d,e';
log=[];
var caught;
try{String.fromCodePoint(unit('ok',65),unit('bad',-1),unit('never',66));}catch(error){caught=error;}
var result=ordered && caught instanceof RangeError && log.join()==='ok,bad';
"#,
    );
}

#[test]
fn number_methods_check_the_receiver_before_converting_the_argument() {
    check(
        r#"
var log=[];
function digits(value){return {valueOf:function(){log.push(value);return value;}};}
var values=(255).toString(digits(16))==='ff' && (1.005).toFixed(digits(2))===(1.005).toFixed(2)
  && (123.456).toExponential(digits(1))==='1.2e+2' && (123.456).toPrecision(digits(4))==='123.5'
  && new Number(8).toString(digits(2))==='1000' && log.join()==='16,2,1,4,2';
log=[];
var brand=['toString','toFixed','toExponential','toPrecision'].every(function(name){
  try{Number.prototype[name].call({},digits(2));}catch(error){return error instanceof TypeError;}
  return false;
});
var caught;
try{(1).toPrecision(digits(101));}catch(error){caught=error;}
var result=values && brand && caught instanceof RangeError && log.join()==='101'
  && NaN.toPrecision(digits(1000))==='NaN';
"#,
    );
}

#[test]
fn array_length_assignment_converts_an_object_through_guest_code() {
    check(
        r#"
var log=[];
var array=[1,2,3,4];
array.length={valueOf:function(){log.push('valueOf');return 2;}};
var shortened=array.length===2 && array.join()==='1,2' && log.join()==='valueOf,valueOf';
var exotic={};exotic[Symbol.toPrimitive]=function(hint){log.push(hint);return '1';};
array.length=exotic;
var caught;
try{array.length={valueOf:function(){return 1.5;}};}catch(error){caught=error;}
var marker={};
var thrown;
try{array.length={valueOf:function(){throw marker;}};}catch(error){thrown=error;}
var result=shortened && array.length===1 && log.slice(2).join()==='number,number'
  && caught instanceof RangeError && thrown===marker && array.length===1;
"#,
    );
}

#[test]
fn own_property_names_of_a_string_primitive_include_length() {
    check(
        r#"
var result=Object.getOwnPropertyNames('').join()==='length'
  && Object.getOwnPropertyNames('ab').join()==='0,1,length'
  && Object.keys('ab').join()==='0,1'
  && Object.getOwnPropertyNames(1).length===0 && Object.getOwnPropertyNames(true).length===0
  && Object.getOwnPropertyNames(Symbol()).length===0;
"#,
    );
}

#[test]
fn a_bigint_radix_is_a_type_error() {
    check(
        r#"
var caught=[];
[function(){parseInt('1',1n);},function(){Number.parseInt('1',2n**70n);}].forEach(function(run){
  try{run();}catch(error){caught.push(error instanceof TypeError);}
});
var result=caught.join()==='true,true';
"#,
    );
}
