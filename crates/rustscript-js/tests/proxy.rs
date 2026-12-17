use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) {
    let program = compile("fixture:proxy.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
}

#[test]
fn proxy_creation_validates_operands_and_revocation_disables_every_operation() {
    check(
        r#"
var result=Proxy.length===2 && Proxy.name==='Proxy' && !('prototype' in Proxy) &&
 Proxy.revocable.length===2 && typeof new Proxy({}, {})==='object' &&
 typeof new Proxy(function(){}, {})==='function' && typeof new Proxy(class {}, {})==='function';
function throwsType(f){ try { f(); return false; } catch (e) { return e instanceof TypeError; } }
var bad=[undefined,null,1,'s',true,Symbol()];
for (var i=0;i<bad.length;i++) {
 result=result && throwsType(function(){ new Proxy(bad[i], {}); }) &&
  throwsType(function(){ new Proxy({}, bad[i]); });
}
result=result && throwsType(function(){ Proxy({}, {}); });
var handle=Proxy.revocable({a:1}, {});
var revoke=handle.revoke;
result=result && handle.proxy.a===1 && revoke.length===0 && revoke.name==='' &&
 Reflect.ownKeys(revoke).join()==='length,name' && !('prototype' in revoke) &&
 throwsType(function(){ new revoke(); }) && revoke()===undefined && revoke()===undefined;
var proxy=handle.proxy;
result=result && typeof proxy==='object' &&
 throwsType(function(){ proxy.a; }) && throwsType(function(){ proxy.a=1; }) &&
 throwsType(function(){ 'a' in proxy; }) && throwsType(function(){ delete proxy.a; }) &&
 throwsType(function(){ Object.keys(proxy); }) && throwsType(function(){ Object.getPrototypeOf(proxy); }) &&
 throwsType(function(){ Object.isExtensible(proxy); }) && throwsType(function(){ Array.isArray(proxy); }) &&
 throwsType(function(){ Object.defineProperty(proxy,'a',{}); }) &&
 throwsType(function(){ for (var k in proxy) {} });
// A revoked Proxy is still an object and may be a new target or handler.
result=result && typeof new Proxy(proxy, {})==='object' && typeof new Proxy({}, proxy)==='object';
var callable=Proxy.revocable(function(){}, {});
callable.revoke();
result=result && typeof callable.proxy==='function' &&
 throwsType(function(){ callable.proxy(); }) && throwsType(function(){ new callable.proxy(); });
"#,
    );
}

#[test]
fn every_trap_receives_its_arguments_and_missing_traps_forward_to_the_target() {
    check(
        r#"
var log=[];
var target=function(a,b){ return new.target ? {sum:a+b} : a+b+(this&&this.bias||0); };
target.own=1;
var handler={};
['getPrototypeOf','setPrototypeOf','isExtensible','preventExtensions','getOwnPropertyDescriptor',
 'defineProperty','has','get','set','deleteProperty','ownKeys','apply','construct'].forEach(function(name){
 handler[name]=function(){
  log.push(name+':'+(this===handler)+':'+(arguments[0]===target)+':'+(arguments.length));
  return Reflect[name].apply(null, arguments);
 };
});
var proxy=new Proxy(target, handler);
var proto={};
var result=Object.getPrototypeOf(proxy)===Function.prototype &&
 Object.setPrototypeOf(proxy, proto)===proxy && Object.getPrototypeOf(target)===proto &&
 Object.isExtensible(proxy)===true &&
 Object.getOwnPropertyDescriptor(proxy,'own').value===1 &&
 Object.defineProperty(proxy,'made',{value:2,configurable:true,writable:true,enumerable:true})===proxy &&
 ('made' in proxy) && proxy.made===2 && (proxy.made=3)===3 && target.made===3 &&
 delete proxy.made && !('made' in target) &&
 Reflect.ownKeys(proxy).indexOf('own')>=0 &&
 proxy.call===undefined &&
 Reflect.apply(proxy,{bias:10},[1,2])===13 && proxy(1,2)===3 &&
 new proxy(2,3).sum===5 && Reflect.construct(proxy,[4,5],function(){}).sum===9 &&
 Object.preventExtensions(proxy)===proxy && !Object.isExtensible(target);
// An ordinary [[Set]] on the target defines through the Proxy receiver, and
// constructing with the Proxy as newTarget reads its "prototype".
var expected=['getPrototypeOf:true:true:1','setPrototypeOf:true:true:2',
 'isExtensible:true:true:1','getOwnPropertyDescriptor:true:true:2','defineProperty:true:true:3',
 'has:true:true:2','get:true:true:3','set:true:true:4','getOwnPropertyDescriptor:true:true:2',
 'defineProperty:true:true:3','deleteProperty:true:true:2','ownKeys:true:true:1','get:true:true:3',
 'apply:true:true:3','apply:true:true:3','construct:true:true:3','get:true:true:3',
 'construct:true:true:3','preventExtensions:true:true:1'];
result=result && log.join('|')===expected.join('|');
// No traps at all: a transparent wrapper, including nested proxies.
var plain={a:1};
var nested=new Proxy(new Proxy(plain, {}), {});
nested.b=2;
result=result && nested.a===1 && plain.b===2 && ('b' in nested) && delete nested.a && !('a' in plain) &&
 Object.keys(nested).join()==='b' && Object.getPrototypeOf(nested)===Object.prototype &&
 JSON.stringify(Object.getOwnPropertyDescriptor(nested,'b'))==='{"value":2,"writable":true,"enumerable":true,"configurable":true}';
var ArrayProxy=new Proxy(new Proxy(Array, {}), {});
var made=new ArrayProxy(1,2,3);
result=result && Array.isArray(made) && made.join()==='1,2,3';
"#,
    );
}

#[test]
fn trap_results_that_break_target_invariants_throw_type_errors() {
    check(
        r#"
function throwsType(f){ try { f(); return false; } catch (e) { return e instanceof TypeError; } }
var frozen=Object.freeze({fixed:1});
var sealedAccessor={};
Object.defineProperty(sealedAccessor,'acc',{set:undefined,get:undefined,configurable:false});
var result=
 throwsType(function(){ new Proxy(frozen,{get(){ return 2; }}).fixed; }) &&
 new Proxy(frozen,{get(){ return 1; }}).fixed===1 &&
 throwsType(function(){ new Proxy(sealedAccessor,{get(){ return 1; }}).acc; }) &&
 throwsType(function(){ 'use strict'; new Proxy(frozen,{set(){ return true; }}).fixed=2; }) &&
 throwsType(function(){ new Proxy(sealedAccessor,{set(){ return true; }}).acc=1; }) &&
 throwsType(function(){ 'fixed' in new Proxy(frozen,{has(){ return false; }}); }) &&
 throwsType(function(){ delete new Proxy(frozen,{deleteProperty(){ return true; }}).fixed; }) &&
 throwsType(function(){ Object.keys(new Proxy(frozen,{ownKeys(){ return []; }})); }) &&
 throwsType(function(){ Object.keys(new Proxy(frozen,{ownKeys(){ return ['fixed','extra']; }})); }) &&
 throwsType(function(){ Object.keys(new Proxy({},{ownKeys(){ return ['a','a']; }})); }) &&
 throwsType(function(){ Object.keys(new Proxy({},{ownKeys(){ return [1]; }})); }) &&
 throwsType(function(){ Object.keys(new Proxy({},{ownKeys(){ return 1; }})); }) &&
 throwsType(function(){ Object.getPrototypeOf(new Proxy({},{getPrototypeOf(){ return 1; }})); }) &&
 throwsType(function(){ Object.getPrototypeOf(new Proxy(frozen,{getPrototypeOf(){ return {}; }})); }) &&
 throwsType(function(){ Object.setPrototypeOf(new Proxy(frozen,{setPrototypeOf(){ return true; }}), {}); }) &&
 throwsType(function(){ Object.setPrototypeOf(new Proxy({},{setPrototypeOf(){ return false; }}), {}); }) &&
 Reflect.setPrototypeOf(new Proxy({},{setPrototypeOf(){ return false; }}), {})===false &&
 throwsType(function(){ Object.isExtensible(new Proxy({},{isExtensible(){ return false; }})); }) &&
 throwsType(function(){ Object.preventExtensions(new Proxy({},{preventExtensions(){ return true; }})); }) &&
 throwsType(function(){ Object.getOwnPropertyDescriptor(new Proxy(frozen,{getOwnPropertyDescriptor(){ return undefined; }}),'fixed'); }) &&
 throwsType(function(){ Object.getOwnPropertyDescriptor(new Proxy({},{getOwnPropertyDescriptor(){ return 1; }}),'x'); }) &&
 throwsType(function(){ Object.getOwnPropertyDescriptor(new Proxy({},{getOwnPropertyDescriptor(){ return {value:1,configurable:false}; }}),'x'); }) &&
 throwsType(function(){ Object.defineProperty(new Proxy({},{defineProperty(){ return true; }}),'x',{value:1,configurable:false}); }) &&
 throwsType(function(){ Object.defineProperty(new Proxy(frozen,{defineProperty(){ return true; }}),'y',{value:1}); }) &&
 throwsType(function(){ Object.defineProperty(new Proxy({},{defineProperty(){ return false; }}),'x',{value:1}); }) &&
 Reflect.defineProperty(new Proxy({},{defineProperty(){ return false; }}),'x',{value:1})===false &&
 throwsType(function(){ new (new Proxy(function(){},{construct(){ return 1; }}))(); }) &&
 throwsType(function(){ new Proxy({},{get:1}).x; }) &&
 !throwsType(function(){ new (new Proxy(function(){}.bind(), {}))(); }) &&
 throwsType(function(){ new (new Proxy(() => 1, {}))(); }) &&
 throwsType(function(){ new Proxy({}, {})(); });
"#,
    );
}

#[test]
fn proxies_on_the_prototype_chain_and_as_receivers_use_their_traps() {
    check(
        r#"
var log=[];
var base={inherited:1};
var proxy=new Proxy(base,{
 get(t,k,r){ log.push('get:'+String(k)+':'+(r===child)); return Reflect.get(t,k,r); },
 set(t,k,v,r){ log.push('set:'+String(k)+':'+(r===child)); return Reflect.set(t,k,v,r); },
 has(t,k){ log.push('has:'+String(k)); return Reflect.has(t,k); },
 getPrototypeOf(t){ log.push('getPrototypeOf'); return Reflect.getPrototypeOf(t); },
 ownKeys(t){ log.push('ownKeys'); return Reflect.ownKeys(t); },
 getOwnPropertyDescriptor(t,k){ log.push('gopd:'+String(k)); return Reflect.getOwnPropertyDescriptor(t,k); }
});
var child=Object.create(proxy);
child.own=2;
var keys=[];
for (var k in child) keys.push(k);
var result=keys.join()==='own,inherited' &&
 log.join('|')==='set:own:true|ownKeys|gopd:inherited|getPrototypeOf';
log.length=0;
result=result && child.inherited===1 && child.own===2 && ('inherited' in child) && ('own' in child) &&
 !('missing' in child) && (child instanceof Object) &&
 Object.prototype.isPrototypeOf.call(base, child)===false &&
 Object.prototype.isPrototypeOf.call(proxy, child)===true &&
 log.join('|')==='get:inherited:true|has:inherited|has:missing|getPrototypeOf|getPrototypeOf';
// A Proxy receiver of an ordinary [[Set]] defines the property through its traps.
var seen=[];
var receiver=new Proxy({},{
 getOwnPropertyDescriptor(t,k){ seen.push('gopd:'+k); return Reflect.getOwnPropertyDescriptor(t,k); },
 defineProperty(t,k,d){ seen.push('define:'+k+':'+Object.keys(d).join('+')); return Reflect.defineProperty(t,k,d); }
});
result=result && Reflect.set({}, 'p', 1, receiver)===true && Reflect.set({}, 'p', 2, receiver)===true &&
 receiver.p===2 && seen.join('|')==='gopd:p|define:p:value+writable+enumerable+configurable|gopd:p|define:p:value';
// super property access and class heritage through a Proxy.
var P=new Proxy(class A { constructor(){ this.x=1; } m(){ return 2; } static s(){ return 5; } }, {});
class B extends P { n(){ return super.m()+1; } }
var b=new B();
result=result && b.x===1 && b.n()===3 && B.s()===5 && (b instanceof P) && (b instanceof B);
"#,
    );
}

#[test]
fn object_array_and_json_builtins_run_proxy_traps() {
    check(
        r#"
var log=[];
function logging(target){
 return new Proxy(target,{
  ownKeys(t){ log.push('ownKeys'); return Reflect.ownKeys(t); },
  getOwnPropertyDescriptor(t,k){ log.push('gopd:'+String(k)); return Reflect.getOwnPropertyDescriptor(t,k); },
  get(t,k,r){ log.push('get:'+String(k)); return Reflect.get(t,k,r); },
  defineProperty(t,k,d){ log.push('define:'+String(k)); return Reflect.defineProperty(t,k,d); },
  deleteProperty(t,k){ log.push('delete:'+String(k)); return Reflect.deleteProperty(t,k); },
  preventExtensions(t){ log.push('preventExtensions'); return Reflect.preventExtensions(t); },
  isExtensible(t){ log.push('isExtensible'); return Reflect.isExtensible(t); }
 });
}
var symbol=Symbol('s');
var source={a:1,b:2};
source[symbol]=3;
Object.defineProperty(source,'hidden',{value:4,enumerable:false,configurable:true});
var proxy=logging(source);
var result=Object.keys(proxy).join()==='a,b' &&
 log.join('|')==='ownKeys|gopd:a|gopd:b|gopd:hidden';
log.length=0;
result=result && JSON.stringify(Object.entries(proxy))==='[["a",1],["b",2]]' && Object.values(proxy).join()==='1,2' &&
 Object.getOwnPropertyNames(proxy).join()==='a,b,hidden' && Object.getOwnPropertySymbols(proxy)[0]===symbol &&
 Reflect.ownKeys(proxy).length===4 && Object.hasOwn(proxy,'hidden') &&
 Object.prototype.propertyIsEnumerable.call(proxy,'hidden')===false &&
 Object.getOwnPropertyDescriptors(proxy).hidden.value===4;
log.length=0;
var copy=Object.assign({}, proxy);
var spread={...proxy};
var {a, ...rest}=proxy;
result=result && copy.a===1 && copy.b===2 && copy[symbol]===3 && !('hidden' in copy) &&
 spread.b===2 && spread[symbol]===3 && a===1 && Object.keys(rest).join()==='b' &&
 JSON.stringify(proxy)==='{"a":1,"b":2}' && JSON.stringify(new Proxy([1,[2]], {}))==='[1,[2]]' &&
 JSON.stringify({a:1,b:2}, new Proxy(['b'], {}))==='{"b":2}' &&
 Object.prototype.toString.call(new Proxy([], {}))==='[object Array]' &&
 Object.prototype.toString.call(new Proxy(function(){}, {}))==='[object Function]' &&
 Array.isArray(new Proxy(new Proxy([], {}), {})) && !Array.isArray(new Proxy({}, {}));
log.length=0;
result=result && Object.freeze(proxy)===proxy && Object.isFrozen(source) && Object.isFrozen(proxy) && Object.isSealed(proxy) &&
 log.slice(0,3).join('|')==='preventExtensions|ownKeys|gopd:a';
var list=new Proxy([3,1,2], {});
result=result && list.length===3 && list.slice().sort().join()==='1,2,3' && list.map(function(x){ return x*2; }).join()==='6,2,4' &&
 [].concat(list).length===3 && [...list].join()==='3,1,2' && list.flat().length===3 && Array.from(list).join()==='3,1,2' &&
 list.indexOf(1)===1 && list.includes(2) && (list.push(9), list[3]===9) && (list.copyWithin(0,3), list[0]===9);
var revived=JSON.parse('{"a":1,"b":[1,2],"c":{"d":3}}', function(k,v){
 if (k==='a') { this.b=new Proxy([7,8], {}); this.c=new Proxy({e:5,f:6}, {}); }
 return k==='f' ? undefined : v;
});
result=result && JSON.stringify(revived)==='{"a":1,"b":[7,8],"c":{"e":5}}';
var getter={get x(){ return 1; }};
result=result && typeof new Proxy(getter, {}).__lookupGetter__('x')==='function' &&
 Object.create(new Proxy(getter, {})).__lookupSetter__('x')===undefined &&
 new Proxy({}, {}).__proto__===Object.prototype;
class Base { constructor(o){ return o; } }
class Field extends Base { f=3; }
var defined=[];
var fieldTarget=new Proxy({}, {defineProperty(t,k,d){ defined.push(k); return Reflect.defineProperty(t,k,d); }});
new Field(fieldTarget);
result=result && defined.join()==='f' && fieldTarget.f===3;
"#,
    );
}
