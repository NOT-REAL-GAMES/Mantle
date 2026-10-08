use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn runtime_at(url: &str, source: &str, limits: JsLimits) -> JsRuntime {
    let program = compile(url, source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("{error:?}\n{source}"));
    let mut vm = JsRuntime::new(limits);
    vm.install(program).unwrap();
    vm
}
fn runtime(source: &str, limits: JsLimits) -> JsRuntime {
    runtime_at("fixture:binary-data.js", source, limits)
}
fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) -> JsRuntime {
    let mut vm = runtime(source, JsLimits::default());
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
    vm
}

#[test]
fn constructors_zero_fill_alias_views_and_preserve_internal_slots() {
    check(
        r#"
var a=new ArrayBuffer(8),b=new ArrayBuffer(8),v=new DataView(a),w=new DataView(a,2,4),other=new DataView(b);
v.setUint32(2,0x01020304);Object.defineProperty(a,'byteLength',{value:999});Object.defineProperty(w,'buffer',{value:null});
Object.defineProperty(w,'byteLength',{value:999});Object.defineProperty(w,'byteOffset',{value:999});
var bg=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'byteLength').get,vg=Object.getOwnPropertyDescriptor(DataView.prototype,'buffer').get;
var result=v.getUint8(0)===0 && w.getUint32(0)===0x01020304 && other.getUint32(2)===0 && bg.call(a)===8 && vg.call(w)===a;
"#,
    );
}

#[test]
fn constructors_require_new_before_converting_arguments() {
    check(
        r#"
var hits=0,o={valueOf:function(){hits++;throw 'convert';}},caught=0;
try{ArrayBuffer(o);}catch(e){if(e instanceof TypeError)caught++;}try{DataView(o,o,o);}catch(e){if(e instanceof TypeError)caught++;}
var result=ArrayBuffer.name==='ArrayBuffer' && ArrayBuffer.length===1 && DataView.name==='DataView' && DataView.length===1 && caught===2 && hits===0;
"#,
    );
}

#[test]
fn brands_is_view_tags_and_accessor_metadata_are_truthful() {
    check(
        r#"
var a=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'byteLength'),d=Object.getOwnPropertyDescriptor(DataView.prototype,'buffer'),
 b=new ArrayBuffer(0),v=new DataView(b),fake=Object.create(DataView.prototype),caught=0;
try{a.get.call(ArrayBuffer.prototype);}catch(e){if(e instanceof TypeError)caught++;}try{d.get.call(fake);}catch(e){if(e instanceof TypeError)caught++;}
var result=a.get.name==='get byteLength' && a.get.length===0 && a.set===undefined && !a.enumerable && a.configurable &&
 d.get.name==='get buffer' && !d.enumerable && d.configurable && caught===2 && ArrayBuffer.isView(v) && !ArrayBuffer.isView(b) && !ArrayBuffer.isView(fake) && !ArrayBuffer.isView(null) &&
 Object.prototype.toString.call(b)==='[object ArrayBuffer]' && Object.prototype.toString.call(v)==='[object DataView]' && ArrayBuffer.isView.length===1 && ArrayBuffer.prototype.slice.length===2;
"#,
    );
}

#[test]
fn number_methods_have_standard_metadata_and_are_not_constructors() {
    for (kind, width) in [
        ("Int8", 1),
        ("Uint8", 1),
        ("Int16", 2),
        ("Uint16", 2),
        ("Int32", 4),
        ("Uint32", 4),
        ("Float16", 2),
        ("Float32", 4),
        ("Float64", 8),
    ] {
        check(&format!(
            r#"
var p=DataView.prototype,g=p.get{kind},s=p.set{kind},gd=Object.getOwnPropertyDescriptor(p,'get{kind}'),sd=Object.getOwnPropertyDescriptor(p,'set{kind}'),v=new DataView(new ArrayBuffer({width})),caught=0;
try{{new (g.bind(v,0))();}}catch(e){{if(e instanceof TypeError)caught++;}}try{{new (s.bind(v,0,1))();}}catch(e){{if(e instanceof TypeError)caught++;}}
var result=g.name==='get{kind}' && g.length===1 && s.name==='set{kind}' && s.length===2 && gd.writable && !gd.enumerable && gd.configurable && sd.writable && !sd.enumerable && sd.configurable && caught===2;
"#
        ));
    }
}

#[test]
fn to_index_truncates_before_range_validation_and_rejects_invalid_values() {
    for (source, expected) in [
        ("undefined", 0),
        ("null", 0),
        ("NaN", 0),
        ("-0", 0),
        ("-0.9", 0),
        ("0.9", 0),
        ("1.9", 1),
        ("'3'", 3),
        ("true", 1),
    ] {
        check(&format!(
            "var b=new ArrayBuffer({source}),v=new DataView(new ArrayBuffer(8),{source});var result=b.byteLength==={expected} && v.byteOffset==={expected} && v.byteLength===8-{expected};"
        ));
    }
    for value in [
        "-1",
        "Infinity",
        "-Infinity",
        "9007199254740992",
        "Symbol()",
    ] {
        let expected = if value == "Symbol()" {
            "TypeError"
        } else {
            "RangeError"
        };
        check(&format!(
            "var a=false,b=false,v=new DataView(new ArrayBuffer(8));try{{new ArrayBuffer({value});}}catch(e){{a=e instanceof {expected};}}try{{v.getUint8({value});}}catch(e){{b=e instanceof {expected};}}var result=a && b;"
        ));
    }
}

#[test]
fn buffer_length_options_get_and_max_conversion_have_spec_order() {
    check(
        r#"
var log='',b=new ArrayBuffer({valueOf:function(){log+='L';return 2;}},{get maxByteLength(){log+='M';return {[Symbol.toPrimitive]:function(h){log+='V'+h;return 8;}};}});
var result=log==='LMVnumber' && b.byteLength===2 && b.maxByteLength===8 && b.resizable && !b.detached;
"#,
    );
    check(
        r#"
var log='',caught=false;try{new ArrayBuffer({valueOf:function(){log+='L';return 3;}},{get maxByteLength(){log+='M';return {valueOf:function(){log+='V';return 2;}};}});}catch(e){caught=e instanceof RangeError;}
var values=[undefined,null,true,42,'x',Symbol()],ok=true;for(var i=0;i<values.length;i++){var b=new ArrayBuffer(1,values[i]);ok=ok && !b.resizable && b.maxByteLength===1;}
var result=caught && log==='LMV' && ok;
"#,
    );
}

#[test]
fn portable_backend_maximum_is_lazy_and_distinct_from_fatal_heap_quota() {
    // ES2025 AllocateArrayBuffer permits implementation-dependent allocation
    // feasibility rejection. Mantle's declared wasm32-compatible storage domain
    // is i32::MAX bytes, independent of ToIndex's MAX_SAFE_INTEGER domain.
    let vm = check(
        r#"
var b=new ArrayBuffer(0,{maxByteLength:2147483647}),caught=0;
try{new ArrayBuffer(0,{maxByteLength:2147483648});}catch(e){if(e instanceof RangeError)caught++;}
try{new ArrayBuffer(2147483648);}catch(e){if(e instanceof RangeError)caught++;}
var result=b.byteLength===0 && b.maxByteLength===2147483647 && b.resizable && caught===2;
"#,
    );
    assert!(
        vm.stats().peak_heap_bytes < 2 * 1024 * 1024,
        "maximum must not reserve 2 GiB: {:?}",
        vm.stats()
    );
}

#[test]
fn data_view_constructor_brand_offset_length_order_and_undefined_length() {
    check(
        r#"
var log='',caught=0,x={valueOf:function(){log+='X';return 0;}},b=new ArrayBuffer(8);
try{new DataView({},x,x);}catch(e){if(e instanceof TypeError)caught++;}try{new DataView(b,9,x);}catch(e){if(e instanceof RangeError)caught++;}
var v=new DataView(b,{[Symbol.toPrimitive]:function(h){log+='O'+h;return 1.9;}},{[Symbol.toPrimitive]:function(h){log+='L'+h;return 3.9;}});
var result=caught===2 && log==='OnumberLnumber' && v.byteOffset===1 && v.byteLength===3 && new DataView(b,1,undefined).byteLength===7 && new DataView(b,1,0).byteLength===0;
"#,
    );
}

#[test]
fn setters_convert_offset_then_value_before_checking_access_bounds() {
    check(
        r#"
var log='',v=new DataView(new ArrayBuffer(2)),caught=0,marker={};
try{v.setUint16({valueOf:function(){log+='O';return 9;}},{[Symbol.toPrimitive]:function(h){log+='V'+h;return 42;}});}catch(e){if(e instanceof RangeError)caught++;}
try{v.setUint16(-1,{valueOf:function(){log+='wrong';return 42;}});}catch(e){if(e instanceof RangeError)caught++;}
try{v.setUint16(99,{valueOf:function(){throw marker;}});}catch(e){if(e===marker)caught++;}
try{DataView.prototype.setUint16.call({}, {valueOf:function(){log+='brand';return 0;}},1);}catch(e){if(e instanceof TypeError)caught++;}
var result=caught===4 && log==='OVnumber';
"#,
    );
}

#[test]
fn endian_to_boolean_does_not_convert_and_unaligned_access_aliases_bytes() {
    check(
        r#"
var v=new DataView(new ArrayBuffer(8)),flag={get [Symbol.toPrimitive](){throw 'read';},valueOf:function(){throw 'convert';}},returned=v.setUint32(1,0x01020304,flag);
var result=returned===undefined && v.getUint8(0)===0 && v.getUint8(1)===4 && v.getUint8(4)===1 && v.getUint32(1,true)===0x01020304 && v.getUint32(1)===0x04030201;
"#,
    );
}

#[test]
fn integer_conversions_wrap_modulo_and_float_fields_preserve_signed_zero() {
    check(
        r#"
var v=new DataView(new ArrayBuffer(16));v.setInt8(0,255);v.setUint8(1,-1.9);v.setInt16(2,65535);v.setUint32(4,4294967297);v.setFloat32(8,-0);v.setFloat32(12,Infinity);
var ok=v.getInt8(0)===-1 && v.getUint8(1)===255 && v.getInt16(2)===-1 && v.getUint32(4)===1 && Object.is(v.getFloat32(8),-0) && v.getFloat32(12)===Infinity;
v.setFloat64(1,-0,true);ok=ok && Object.is(v.getFloat64(1,true),-0);v.setFloat64(1,NaN);var result=ok && Number.isNaN(v.getFloat64(1));
"#,
    );
}

#[test]
fn float16_ties_subnormals_overflow_and_endianness_are_exact() {
    for (value, bits) in [
        ("1", 0x3c00),
        ("1+Math.pow(2,-11)", 0x3c00),
        ("1+3*Math.pow(2,-11)", 0x3c02),
        ("-1-Math.pow(2,-11)", 0xbc00),
        ("Math.pow(2,-24)", 1),
        ("Math.pow(2,-25)", 0),
        ("3*Math.pow(2,-25)", 2),
        ("-Math.pow(2,-25)", 0x8000),
        ("Math.pow(2,-14)", 0x0400),
        ("65504", 0x7bff),
        ("65519", 0x7bff),
        ("65520", 0x7c00),
        ("-65520", 0xfc00),
    ] {
        check(&format!(
            "var v=new DataView(new ArrayBuffer(2));v.setFloat16(0,{value});var result=v.getUint16(0)==={bits};"
        ));
    }
    check(
        r#"
var v=new DataView(new ArrayBuffer(8));v.setFloat16(0,-0);v.setFloat16(2,Infinity);v.setFloat16(4,-Infinity);v.setFloat16(6,NaN);var bits=v.getUint16(6);
var ok=Object.is(v.getFloat16(0),-0) && v.getUint16(0)===0x8000 && v.getFloat16(2)===Infinity && v.getFloat16(4)===-Infinity && Number.isNaN(v.getFloat16(6)) && (bits&0x7c00)===0x7c00 && (bits&0x3ff)!==0;
v.setFloat16(0,1.5,true);var result=ok && v.getUint8(0)===0 && v.getUint8(1)===0x3e && v.getFloat16(0,true)===1.5;
"#,
    );
}

#[test]
fn slice_converts_bounds_then_gets_species_and_constructs_exact_count() {
    check(
        r#"
var b=new ArrayBuffer(4),log='',holder={};new DataView(b).setUint8(1,42);
Object.defineProperty(b,'constructor',{get:function(){log+='C';return holder;}});Object.defineProperty(holder,Symbol.species,{get:function(){log+='S';return function(n){log+='N'+n+':'+arguments.length;return new ArrayBuffer(n);};}});
var c=b.slice({valueOf:function(){log+='A';return 1;}},{valueOf:function(){log+='B';return 3;}}),v=new DataView(c);new DataView(b).setUint8(1,99);
var result=log==='ABCSN2:1' && c.byteLength===2 && v.getUint8(0)===42;
"#,
    );
}

#[test]
fn slice_validates_result_brand_size_identity_and_preserves_extra_bytes() {
    check(
        r#"
var b=new ArrayBuffer(2),caught=0,values=[b,new ArrayBuffer(1),{}];
for(var i=0;i<values.length;i++){var out=values[i];b.constructor={[Symbol.species]:function(){return out;}};try{b.slice();}catch(e){if(e instanceof TypeError)caught++;}}
var target=new ArrayBuffer(4),v=new DataView(target);v.setUint32(0,0x09090909);new DataView(b).setUint16(0,0x0102);b.constructor={[Symbol.species]:function(){return target;}};
var r=b.slice(),result=caught===3 && r===target && v.getUint16(0)===0x0102 && v.getUint16(2)===0x0909;
"#,
    );
}

#[test]
fn subclasses_bound_super_and_species_use_correct_new_target_prototype() {
    check(
        r#"
class B extends ArrayBuffer{}var b=new B(4),c=b.slice(1);class V extends DataView{}var Bound=V.bind(null,c,1),v=new Bound(2);
class P extends ArrayBuffer{}Object.setPrototypeOf(P,ArrayBuffer.bind(null,5));var p=new P();
var result=Object.getPrototypeOf(b)===B.prototype && Object.getPrototypeOf(c)===B.prototype && Object.getPrototypeOf(v)===V.prototype && v.buffer===c && v.byteOffset===1 && v.byteLength===2 && Object.getPrototypeOf(p)===P.prototype && p.byteLength===5;
"#,
    );
}

#[test]
fn species_accessor_and_intrinsic_default_ignore_mutable_globals() {
    check(
        r#"
var AB=ArrayBuffer,DV=DataView,g=Object.getOwnPropertyDescriptor(AB,Symbol.species).get,o={},b=new AB(2);new DV(b).setUint8(0,42);b.constructor={[Symbol.species]:null};var c;
try{ArrayBuffer=function(){throw 'global AB';};DataView=function(){throw 'global DV';};c=b.slice();}finally{ArrayBuffer=AB;DataView=DV;}
var result=g.name==='get [Symbol.species]' && g.length===0 && g.call(o)===o && g.call(null)===null && c.byteLength===2 && new DV(c).getUint8(0)===42;
"#,
    );
}

#[test]
fn resize_preserves_current_bytes_and_zeroes_discarded_range_on_regrowth() {
    check(
        r#"
var b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b);v.setUint32(0,0x01020304);var r=b.resize(6),ok=v.byteLength===6 && v.getUint32(0)===0x01020304 && v.getUint16(4)===0;
b.resize(2);b.resize(4);ok=ok && v.getUint16(0)===0x0102 && v.getUint16(2)===0;
b.resize({valueOf:function(){b.resize(1);return 6;}});var result=r===undefined && ok && b.byteLength===6 && v.getUint8(0)===1 && v.getUint8(1)===0;
"#,
    );
}

#[test]
fn resize_fixed_brand_and_maximum_errors_have_correct_coercion_order() {
    check(
        r#"
var hits=0,caught=0,b=new ArrayBuffer(2,{maxByteLength:4}),v=new DataView(b);v.setUint8(0,42);
try{new ArrayBuffer(2).resize({valueOf:function(){hits++;return 1;}});}catch(e){if(e instanceof TypeError)caught++;}
try{b.resize(5);}catch(e){if(e instanceof RangeError)caught++;}var result=caught===2 && hits===0 && b.byteLength===2 && v.getUint8(0)===42;
"#,
    );
}

#[test]
fn resizable_view_oob_recovery_and_fixed_vs_auto_length_are_live() {
    check(
        r#"
var b=new ArrayBuffer(6,{maxByteLength:8}),fixed=new DataView(b,2,3),auto=new DataView(b,2),zero=new DataView(b,2,0),caught=0;b.resize(3);
try{fixed.byteLength;}catch(e){if(e instanceof TypeError)caught++;}try{fixed.byteOffset;}catch(e){if(e instanceof TypeError)caught++;}try{fixed.getUint8(0);}catch(e){if(e instanceof TypeError)caught++;}
var ok=auto.byteLength===1 && zero.byteLength===0;b.resize(1);try{auto.byteLength;}catch(e){if(e instanceof TypeError)caught++;}b.resize(6);
var result=caught===4 && ok && fixed.byteLength===3 && fixed.byteOffset===2 && auto.byteLength===4 && zero.byteLength===0 && fixed.buffer===b && ArrayBuffer.isView(fixed);
"#,
    );
}

#[test]
fn view_constructor_uses_captured_length_then_post_creation_current_length() {
    check(
        r#"
var b=new ArrayBuffer(4,{maxByteLength:8}),caught=0;
try{new DataView(b,2,{valueOf:function(){b.resize(8);return 4;}});}catch(e){if(e instanceof RangeError)caught++;}
var x=new ArrayBuffer(4,{maxByteLength:8});try{new DataView(x,2,{valueOf:function(){x.resize(1);return 0;}});}catch(e){if(e instanceof RangeError)caught++;}
var result=caught===2 && b.byteLength===8 && x.byteLength===1;
"#,
    );
}

#[test]
fn view_offset_and_value_callbacks_can_restore_or_grow_bounds() {
    check(
        r#"
var b=new ArrayBuffer(4,{maxByteLength:8}),fixed=new DataView(b,2,2),auto=new DataView(b);b.resize(1);
var first=fixed.getUint16({valueOf:function(){b.resize(4);return 0;}});auto.setUint32(1,{valueOf:function(){b.resize(5);return 0x01020304;}});
var result=first===0 && fixed.byteLength===2 && auto.byteLength===5 && auto.getUint32(1)===0x01020304;
"#,
    );
}

#[test]
fn transfer_copy_detach_and_resize_policy_are_separate_from_species() {
    check(
        r#"
class B extends ArrayBuffer{}var b=new B(2,{maxByteLength:8}),old=new DataView(b);old.setUint16(0,0x1234);
Object.defineProperty(b,'constructor',{get:function(){throw 'species';}});var c=b.transfer(4),v=new DataView(c),caught=0;
try{old.byteLength;}catch(e){if(e instanceof TypeError)caught++;}try{old.getUint8(0);}catch(e){if(e instanceof TypeError)caught++;}
var ok=b.detached && b.byteLength===0 && b.maxByteLength===0 && b.resizable && old.buffer===b && ArrayBuffer.isView(old) && caught===2 && Object.getPrototypeOf(c)===ArrayBuffer.prototype && c.resizable && c.maxByteLength===8 && v.getUint16(0)===0x1234 && v.getUint16(2)===0;
var d=c.transferToFixedLength(10);var result=ok && c.detached && !d.resizable && d.byteLength===10 && d.maxByteLength===10 && new DataView(d).getUint16(0)===0x1234;
"#,
    );
}

#[test]
fn transfer_conversion_observes_live_source_and_failed_allocation_keeps_attachment() {
    check(
        r#"
var b=new ArrayBuffer(2,{maxByteLength:4}),v=new DataView(b);v.setUint8(0,42);var caught=false;try{b.transfer(5);}catch(e){caught=e instanceof RangeError;}
var intact=!b.detached && b.byteLength===2 && v.getUint8(0)===42;
var c=b.transfer({valueOf:function(){b.resize(4);v.setUint8(2,7);return 4;}}),w=new DataView(c),x=new ArrayBuffer(1),inner,nested=false;
try{x.transfer({valueOf:function(){inner=x.transfer();return 0;}});}catch(e){nested=e instanceof TypeError;}
var result=caught && intact && b.detached && w.getUint8(0)===42 && w.getUint8(2)===7 && nested && x.detached && inner.byteLength===1;
"#,
    );
}

#[test]
fn detached_operations_still_follow_conversion_before_detachment_check() {
    check(
        r#"
var b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b),log='',caught=0;b.transfer();
try{b.transfer({valueOf:function(){log+='T';throw 'marker';}});}catch(e){if(e==='marker')caught++;}
try{b.resize({valueOf:function(){log+='R';return 0;}});}catch(e){if(e instanceof TypeError)caught++;}
try{v.getUint8({valueOf:function(){log+='G';return 0;}});}catch(e){if(e instanceof TypeError)caught++;}
try{v.setUint8({valueOf:function(){log+='O';return 0;}},{valueOf:function(){log+='V';return 1;}});}catch(e){if(e instanceof TypeError)caught++;}
var result=caught===4 && log==='TRGOV' && b.resizable && b.maxByteLength===0 && v.buffer===b;
"#,
    );
}

#[test]
fn index_conversion_detachment_does_not_skip_setter_value_conversion() {
    check(
        r#"
var b=new ArrayBuffer(4),v=new DataView(b),log='',caught=false;
try{v.setUint16({valueOf:function(){log+='O';b.transfer();return 0;}},{valueOf:function(){log+='V';return 42;}});}catch(e){caught=e instanceof TypeError;}
var c=new ArrayBuffer(4),length=false,constructor=false;try{new DataView(c,{valueOf:function(){c.transfer();return 0;}},{valueOf:function(){length=true;return 1;}});}catch(e){constructor=e instanceof TypeError;}
var result=caught && log==='OV' && constructor && !length;
"#,
    );
}

#[test]
fn slice_revalidates_after_coercion_and_species_without_overwriting_uncopied_tail() {
    check(
        r#"
var b=new ArrayBuffer(4,{maxByteLength:8}),out=new ArrayBuffer(4),v=new DataView(out);new DataView(b).setUint32(0,0x01020304);v.setUint32(0,0x09090909);
b.constructor={[Symbol.species]:function(n){b.resize(2);return out;}};var c=b.slice();var ok=c===out && v.getUint16(0)===0x0102 && v.getUint16(2)===0x0909;
var x=new ArrayBuffer(2),log='',caught=false;x.constructor={get [Symbol.species](){log+='S';return function(n){log+='N'+n;return new ArrayBuffer(n);};}};
try{x.slice({valueOf:function(){log+='A';x.transfer();return 0;}});}catch(e){caught=e instanceof TypeError;}
var result=ok && caught && log==='ASN2';
"#,
    );
}

#[test]
fn trusted_embedder_detach_is_not_an_ordinary_global_and_invalidates_all_views() {
    let mut vm = runtime(
        r#"
var absent=typeof detachArrayBuffer==='undefined',b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b),hits=0;
var r=detach(b),s=detach(b),caught=0;try{v.byteLength;}catch(e){if(e instanceof TypeError)caught++;}try{new DataView(b);}catch(e){if(e instanceof TypeError)caught++;}
try{detach(new ArrayBuffer(1),{valueOf:function(){hits++;return undefined;}});}catch(e){if(e instanceof TypeError)caught++;}
var result=absent && r===undefined && s===undefined && b.detached && b.resizable && v.buffer===b && ArrayBuffer.isView(v) && caught===3 && hits===0;
"#,
        JsLimits::default(),
    );
    let detacher = vm.create_array_buffer_detacher().unwrap();
    vm.define_global("detach", detacher);
    finish(&mut vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn yielding_reentry_and_gc_preserve_buffers_views_and_species_result() {
    let mut vm = runtime(
        r#"
var b=new ArrayBuffer(8,{get maxByteLength(){for(var i=0;i<1500;i++){}return 16;}}),v=new DataView(b);
v.setUint16({valueOf:function(){for(var i=0;i<1500;i++){}v.setUint8(0,7);return 2;}},{valueOf:function(){for(var i=0;i<1500;i++){}return v.getUint8(0)+35;}});
b.constructor={[Symbol.species]:function(n){for(var i=0;i<1500;i++){}var r=new ArrayBuffer(n);new DataView(r).setUint8(0,99);return r;}};
var c=b.slice(2,4),w=new DataView(c),result=v.getUint16(2)===42 && w.getUint16(0)===42;
"#,
        JsLimits::default(),
    );
    let initial = vm.stats().collections;
    let mut yields = 0;
    loop {
        match vm
            .run(&mut JsEmptyHost)
            .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)))
        {
            JsRunResult::Idle => break,
            JsRunResult::Yielded => {
                yields += 1;
                let temporary = vm.create_object().unwrap();
                vm.define_property(&temporary, "pressure", JsValue::string("x".repeat(132_000)))
                    .unwrap();
            }
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(yields > 0);
    assert!(vm.stats().collections > initial);
    assert_eq!(vm.unsupported_operations(), 0);
}

#[test]
fn buffer_reachable_only_through_view_survives_collection() {
    let mut vm = runtime(
        "var v=(function(){return new DataView(new ArrayBuffer(8));})();v.setUint32(0,42);for(var i=0;i<3000;i++){}var result=v.getUint32(0)===42 && v.buffer.byteLength===8;",
        JsLimits::default(),
    );
    let initial = vm.stats().collections;
    let mut yields = 0;
    loop {
        match vm
            .run(&mut JsEmptyHost)
            .unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)))
        {
            JsRunResult::Idle => break,
            JsRunResult::Yielded => {
                yields += 1;
                let temporary = vm.create_object().unwrap();
                vm.define_property(&temporary, "pressure", JsValue::string("x".repeat(132_000)))
                    .unwrap();
            }
        }
    }
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(yields > 0);
    assert!(vm.stats().collections > initial);
}

#[test]
fn authored_conversion_exceptions_keep_original_url_and_throw_line() {
    for expression in [
        "new ArrayBuffer(poison)",
        "new ArrayBuffer(1,{get maxByteLength(){return poison.valueOf();}})",
        "new DataView(new ArrayBuffer(4),poison)",
        "new DataView(new ArrayBuffer(4)).setUint16(0,poison)",
        "new ArrayBuffer(1,{maxByteLength:4}).resize(poison)",
        "new ArrayBuffer(1).transfer(poison)",
        "new ArrayBuffer(1).slice(poison)",
    ] {
        let source = format!(
            "var marker={{}};\nvar poison={{valueOf:function(){{\nthrow marker;\n}}}};\n{expression};"
        );
        for url in ["fixture:binary-origin.js", "rustscript:builtin"] {
            let mut vm = runtime_at(url, &source, JsLimits::default());
            match finish(&mut vm).unwrap_err() {
                JsError::Exception {
                    value,
                    source_url,
                    location,
                } => {
                    assert_eq!(value, vm.get_global("marker"));
                    assert_eq!(source_url, url);
                    assert_eq!(location.line, 3);
                }
                error => panic!("unexpected {error:?}"),
            }
        }
    }
}

#[test]
fn fatal_conversion_work_never_enters_guest_catch_or_finally() {
    for expression in [
        "new ArrayBuffer(poison)",
        "new ArrayBuffer(1,{get maxByteLength(){return poison.valueOf();}})",
        "new DataView(new ArrayBuffer(4)).setUint16(0,poison)",
        "new ArrayBuffer(1,{maxByteLength:4}).resize(poison)",
        "new ArrayBuffer(1).transfer(poison)",
    ] {
        let source = format!(
            "var entered=false,caught=false,finalized=false,poison={{valueOf:function(){{entered=true;while(true){{}}}}}};try{{{expression};}}catch(e){{caught=true;}}finally{{finalized=true;}}"
        );
        let mut vm = runtime(
            &source,
            JsLimits {
                fuel: 30_000,
                ..JsLimits::default()
            },
        );
        assert!(
            matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("fuel"))
        );
        assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
        assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
        assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    }
}

#[test]
fn committed_storage_exhaustion_is_fatal_not_catchable_allocation_range_error() {
    let mut vm = runtime(
        "var caught=false,finalized=false;try{new ArrayBuffer(2*1024*1024);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            heap_bytes: 1024 * 1024,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("heap")));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert!(vm.stats().owned_heap_bytes <= 1024 * 1024);
}

#[test]
fn cancellation_during_value_coercion_does_not_resume_or_execute_guest_cleanup() {
    let mut vm = runtime(
        "var entered=false,caught=false,finalized=false,v=new DataView(new ArrayBuffer(2));v.setUint16(0,42);try{v.setUint16(0,{valueOf:function(){entered=true;while(true){}}});}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits::default(),
    );
    for _ in 0..100 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        if vm.get_global("entered") == JsValue::Boolean(true) {
            break;
        }
    }
    assert_eq!(vm.get_global("entered"), JsValue::Boolean(true));
    let instructions = vm.stats().instructions;
    vm.cancel();
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
    assert_eq!(vm.stats().instructions, instructions);
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
}

#[test]
fn chunked_zeroing_and_copy_complete_with_exact_tail_bytes() {
    let vm = check(
        r#"
var b=new ArrayBuffer(262144,{maxByteLength:524288}),v=new DataView(b);v.setUint8(0,7);v.setUint8(262143,42);b.resize(524288);
var ok=v.getUint8(0)===7 && v.getUint8(262143)===42 && v.getUint8(524287)===0,c=b.transferToFixedLength(262144),d=c.slice(),w=new DataView(d);
var result=ok && b.detached && !c.detached && !d.resizable && c.byteLength===262144 && d.byteLength===262144 && w.getUint8(0)===7 && w.getUint8(262143)===42;
"#,
    );
    assert!(vm.stats().yields > 0);
}

#[test]
fn byte_initialization_work_respects_fuel_without_guest_recovery() {
    let mut vm = runtime(
        "var caught=false,finalized=false;try{new ArrayBuffer(524288);}catch(e){caught=true;}finally{finalized=true;}",
        JsLimits {
            fuel: 30_000,
            ..JsLimits::default()
        },
    );
    assert!(matches!(finish(&mut vm),Err(JsError::Resource(reason)) if reason.contains("fuel")));
    assert_eq!(vm.get_global("caught"), JsValue::Boolean(false));
    assert_eq!(vm.get_global("finalized"), JsValue::Boolean(false));
    assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Idle);
}
