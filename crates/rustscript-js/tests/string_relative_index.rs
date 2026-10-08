use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsLimits, JsRunResult, JsRuntime, JsValue};

fn result(source: &str, expected: JsValue) {
    let program = compile(
        "fixture:relative-index.js",
        source,
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    loop {
        match vm.run(&mut JsEmptyHost) {
            Ok(JsRunResult::Idle) => break,
            Ok(JsRunResult::Yielded) => {}
            Err(error) => panic!("{}", vm.describe_error(&error)),
        }
    }
    assert_eq!(vm.get_global("result"), expected);
}

#[test]
fn negative_fractional_string_positions_truncate_before_relative_offset() {
    result(
        "var result='a'.substr(-0.5,1)==='a' && 'abc'.substr(-0.999,1)==='a' && 'abc'.slice(-0.5)==='abc' && 'abc'.slice(0,-0.5)==='' && 'abc'.substr(-1.5,1)==='c' && 'abc'.slice(-1.5)==='c';",
        JsValue::Boolean(true),
    );
}

#[test]
fn zeros_nan_infinities_and_large_relative_indices_keep_their_boundaries() {
    result(
        "var s='abc';var result=s.slice(-0)==='abc' && s.slice(NaN)==='abc' && s.slice(-Infinity)==='abc' && s.slice(Infinity)==='' && s.slice(-1e100)==='abc' && s.slice(1e100)==='' && s.substr(-0,1)==='a' && s.substr(NaN,1)==='a' && s.substr(-Infinity,1)==='a' && s.substr(Infinity,1)==='' && s.substr(0,Infinity)==='abc' && s.substr(0,-Infinity)==='';",
        JsValue::Boolean(true),
    );
}

#[test]
fn fractional_array_slice_positions_preserve_holes_and_inherited_values() {
    result(
        "var a=[1,,3],b=a.slice(-0.5),c=a.slice(0,-0.5);var p=Object.create(Array.prototype);p[1]=2;Object.setPrototypeOf(a,p);var d=a.slice(-0.5);var result=b.length===3 && !b.hasOwnProperty(1) && c.length===0 && d.join(',')==='1,2,3' && d.hasOwnProperty(1);",
        JsValue::Boolean(true),
    );
}

#[test]
fn fractional_splice_start_and_includes_from_index_begin_at_zero() {
    result(
        "var a=[1,2,3],removed=a.splice(-0.5,1,9);var b=[1,2,3],tail=b.splice(-1.5,1);var result=removed.join(',')==='1' && a.join(',')==='9,2,3' && tail.join(',')==='3' && b.join(',')==='1,2' && [1,2].includes(1,-0.5) && [1,2].includes(1,-Number.MIN_VALUE) && ![1,2].includes(1,-1.5) && [1,2].includes(1,-Infinity) && ![1,2].includes(1,Infinity);",
        JsValue::Boolean(true),
    );
}

#[test]
fn relative_string_indices_remain_utf16_units_after_rounding() {
    result(
        r#"var s='\uD83D\uDE00x',a=s.slice(-0.5,1.9),b=s.substr(-0.5,1.9),c=s.slice(-1.5);var result=a.length===1 && a.charCodeAt(0)===55357 && b===a && c==='x';"#,
        JsValue::Boolean(true),
    );
}
