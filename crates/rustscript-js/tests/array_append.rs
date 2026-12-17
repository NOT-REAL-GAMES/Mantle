//! Appending to an Array costs the same whatever its size: an index at or
//! past `length` is absent without a search, and a `length` that does not
//! shrink inspects no element.
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn run(source: &str) -> JsRuntime {
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(
        compile(
            "fixture:array-append.js",
            source,
            SourceTrust::UntrustedDocument,
        )
        .unwrap(),
    )
    .unwrap();
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}\n{source}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    vm
}

fn units(source: &str) -> u64 {
    run(source).stats().charged_units
}

#[test]
fn an_index_at_or_past_the_length_is_absent() {
    for case in [
        "var a=[]; a[5]=1; var result=a.length===6 && !(0 in a) && 5 in a && Object.keys(a).join()==='5';",
        "var a=[]; a[5]=1; a[2]=7; a[6]=8; var result=a.length===7 && Object.keys(a).join()==='2,5,6';",
        "var a=[1,2,3,4]; a.length=1; a[3]=9; var result=a.length===4 && !(1 in a) && Object.keys(a).join()==='0,3';",
        "var a=[1,2]; var result=!a.hasOwnProperty(2) && Object.getOwnPropertyDescriptor(a,5)===undefined && a[7]===undefined && !(9 in a);",
        "var a=[1,2,3]; delete a[2]; var result=a.length===3 && !(2 in a); a[2]=5; a[3]=6; result=result && a.join()==='1,2,5,6';",
        "var a=[1]; a.length=5; a[3]=3; var result=a.length===5 && Object.keys(a).join()==='0,3' && !(4 in a);",
        "var a=[]; a[4294967294]=1; var result=a.length===4294967295 && Object.keys(a).join()==='4294967294';",
        "var a=[]; a[4294967295]=1; a[-1]=2; a['01']=3; var result=a.length===0 && Object.keys(a).join()==='4294967295,-1,01';",
        "var a=[]; for(var i=9;i>=0;i--)a[i]=i; var result=a.length===10 && a.join('')==='0123456789';",
        "class A extends Array{} var a=new A(); a[3]=1; a.push(2); var result=a.length===5 && Object.keys(a).join()==='3,4';",
        "var a=[]; var result=Reflect.set({}, '3', 1, a) && a.length===4 && 3 in a;",
        "var a=new Array(5); a[2]=1; a[5]=2; a[9]=3; var result=a.length===10 && Object.keys(a).join()==='2,5,9';",
    ] {
        run(case);
    }
}

#[test]
fn an_append_still_honours_the_array_and_its_prototype() {
    for case in [
        "var a=Object.freeze([1]); a[1]=2; var result=a.length===1 && !(1 in a);",
        "var a=Object.freeze([1]); var result=false; try{ (function(){'use strict'; a[1]=2;})(); }catch(e){ result=e instanceof TypeError; }",
        "var a=Object.seal([1]); a[1]=2; a[0]=5; var result=a.length===1 && a[0]===5;",
        "var a=[1]; Object.defineProperty(a,'length',{writable:false}); a[1]=2; a[0]=4; var result=a.length===1 && a[0]===4 && !(1 in a);",
        "var a=[1]; Object.defineProperty(a,'length',{writable:false}); var result=!Reflect.defineProperty(a,'3',{value:2}) && !Reflect.set(a,'3',2) && Reflect.set(a,'0',9) && a.join()==='9';",
        "var log=[]; Object.defineProperty(Array.prototype,'3',{set:function(v){log.push(v)},configurable:true}); var a=[]; a[3]=1; delete Array.prototype[3]; var result=a.length===0 && log.join()==='1' && !(3 in a);",
        "Object.defineProperty(Array.prototype,'2',{value:7,writable:false,configurable:true}); var a=[]; a[2]=1; var result=a.length===0 && a[2]===7 && !a.hasOwnProperty(2); delete Array.prototype[2];",
        "Array.prototype[4]='p'; var a=[]; var result=a[4]==='p'; a[4]='own'; result=result && a[4]==='own' && a.length===5 && a.hasOwnProperty(4); delete Array.prototype[4]; result=result && a[4]==='own';",
        "var a=[]; Object.defineProperty(a,'2',{get:function(){return 9},configurable:true}); a[3]=1; var result=a.length===4 && a[2]===9 && Object.keys(a).join()==='3';",
        "var a=[1,2,3,4,5]; Object.defineProperty(a,'3',{value:1,configurable:false}); a.length=0; a[4]=2; a[6]=3; var result=a.length===7 && Object.keys(a).join()==='0,1,2,3,4,6';",
        "var a=[]; a.length=4294967295; a[4294967294]=1; var result=false; try{ a.push(1); }catch(e){ result=e instanceof RangeError && a.length===4294967295 && Object.keys(a).join()==='4294967294,4294967295'; }",
    ] {
        run(case);
    }
}

#[test]
fn the_cost_of_an_append_does_not_grow_with_the_array() {
    // Each of these exhausted the fuel of one job, or most of its active
    // time, while every append searched or was charged for all the elements.
    run(
        "var a=[]; for(var i=0;i<5000;i++)a.push(i); var result=a.length===5000 && a[4999]===4999;",
    );
    run(
        "var a=[]; for(var i=0;i<20000;i++)a[i]=i*2; var result=a.length===20000 && a[19999]===39998;",
    );
    run(
        "var a=[]; for(var i=0;i<5000;i++)a[a.length]=i; var result=a.length===5000 && a[4999]===4999;",
    );
    // The Test262 harness pattern: fill a chunk, use it, empty it, refill.
    run(
        "var a=[],n=0,s=0; for(var c=0;c<50000;c++){ a[n++]=c; if(n===1000){ s+=a.length; a.length=n=0; } } var result=s===50000 && a.length===0;",
    );
    // Appending the second thousand costs what the first thousand did.
    let fill = |count: u32| {
        units(&format!(
            "var a=[]; for(var i=0;i<{count};i++)a.push(i); var result=a.length==={count};"
        ))
    };
    let (one, two, three) = (fill(1000), fill(2000), fill(3000));
    assert_eq!(two - one, three - two, "{one} {two} {three}");
    // A length that does not shrink is not charged for the elements.
    let set = |length: &str| {
        units(&format!(
            "var a=[]; for(var i=0;i<2000;i++)a[i]=i; for(var k=0;k<100;k++)a.length={length}; var result=true;"
        ))
    };
    assert!(set("2000") + 100_000 < set("k%2?2000:1999"));
}
