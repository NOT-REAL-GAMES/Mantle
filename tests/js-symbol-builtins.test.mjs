import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['unique primitive identities','var a=Symbol("same"),b=Symbol("same");var result=typeof a+":"+(a===b)+":"+(a===a)+":"+Boolean(a);'],
 ['undefined and empty descriptions','var result=[Symbol().description===undefined,Symbol(undefined).description===undefined,Symbol("").description==="",Symbol(null).description==="null",Symbol(7).description==="7"].join(":");'],
 ['UTF16 description and descriptive strings',String.raw`var a=Symbol('\uD800'),b=Symbol('\uD801');var result=a.description+':'+a.toString()+':'+b.description+':'+b.toString();`],
 ['registry exact identity and key','var a=Symbol.for("key"),b=Symbol.for("key"),c=Symbol("key");var result=(a===b)+":"+(a===c)+":"+Symbol.keyFor(a)+":"+(Symbol.keyFor(c)===undefined);'],
 ['UTF16 registry keys',String.raw`var a=Symbol.for('\uD800'),b=Symbol.for('\uD801'),c=Symbol.for('\uFFFD');var result=(a!==b && b!==c && a!==c)+':'+Symbol.keyFor(a)+':'+Symbol.keyFor(b)+':'+Symbol.keyFor(c);`],
 ['undefined registry argument','var result=Symbol.for()===Symbol.for("undefined") && Symbol.keyFor(Symbol.for())==="undefined";'],
 ['keyFor never coerces argument','var n=0,bad={toString:function(){n++;return "x";},valueOf:function(){n++;return Symbol();}},result=false;try{Symbol.keyFor(bad);}catch(e){result=e instanceof TypeError && n===0;}'],
 ['boxed symbol keyFor rejected','var result=false;try{Symbol.keyFor(Object(Symbol.for("x")));}catch(e){result=e instanceof TypeError;}'],
 ['constructor rejected before coercion','var called=false,result=false;try{new Symbol({toString:function(){called=true;return "x";}});}catch(e){result=e instanceof TypeError && !called;}'],
 ['Symbol is a valid class extends value','class Derived extends Symbol {} var result=Object.getPrototypeOf(Derived)===Symbol;try{new Derived();result=false;}catch(e){result=result && e instanceof TypeError;}'],
 ['Symbol constructor metadata','var d=Object.getOwnPropertyDescriptor(Symbol,"prototype"),l=Object.getOwnPropertyDescriptor(Symbol,"length"),n=Object.getOwnPropertyDescriptor(Symbol,"name");var result=[Symbol.name,Symbol.length,d.value===Symbol.prototype,d.writable,d.enumerable,d.configurable,l.writable,l.enumerable,l.configurable,n.writable,n.enumerable,n.configurable].join(":");'],
 ['prototype is ordinary and not a Symbol wrapper','var n=0,methods=[Symbol.prototype.toString,Symbol.prototype.valueOf,Object.getOwnPropertyDescriptor(Symbol.prototype,"description").get,Symbol.prototype[Symbol.toPrimitive]];for(var i=0;i<methods.length;i++){try{methods[i].call(Symbol.prototype);}catch(e){if(e instanceof TypeError)n++;}}var result=n;'],
 ['description getter descriptor','var d=Object.getOwnPropertyDescriptor(Symbol.prototype,"description");var result=[d.get.name,d.get.length,d.set===undefined,d.enumerable,d.configurable,d.get.hasOwnProperty("prototype")].join(":");'],
 ['prototype toPrimitive descriptor','var d=Object.getOwnPropertyDescriptor(Symbol.prototype,Symbol.toPrimitive);var result=[d.value.name,d.value.length,d.writable,d.enumerable,d.configurable,d.value.hasOwnProperty("prototype")].join(":");'],
 ['prototype toStringTag descriptor','var d=Object.getOwnPropertyDescriptor(Symbol.prototype,Symbol.toStringTag);var result=[d.value,d.writable,d.enumerable,d.configurable].join(":");'],
 ['all well-known symbol descriptors','var names=["asyncIterator","hasInstance","isConcatSpreadable","iterator","match","matchAll","replace","search","species","split","toPrimitive","toStringTag","unscopables"],result="";for(var i=0;i<names.length;i++){var n=names[i],s=Symbol[n],d=Object.getOwnPropertyDescriptor(Symbol,n);result+=n+":"+s.description+":"+d.writable+":"+d.enumerable+":"+d.configurable+":"+(Symbol.keyFor(s)===undefined)+";";}'],
 ['all methods nonconstructible','var d=Object.getOwnPropertyDescriptor(Symbol.prototype,"description"),methods=[Symbol.for,Symbol.keyFor,Symbol.prototype.toString,Symbol.prototype.valueOf,d.get,Symbol.prototype[Symbol.toPrimitive]],result=0;for(var i=0;i<methods.length;i++){try{new methods[i]();}catch(e){if(e instanceof TypeError)result++;}}'],
 ['boxed symbol methods recover identity','var s=Symbol("x"),b=Object(s),get=Object.getOwnPropertyDescriptor(Symbol.prototype,"description").get;var result=Object(b)===b && Object.getPrototypeOf(b)===Symbol.prototype && Symbol.prototype.valueOf.call(b)===s && get.call(b)==="x" && Symbol.prototype.toString.call(b)==="Symbol(x)";'],
 ['toPrimitive ignores nonstring hint','var s=Symbol("x"),hint={toString:function(){throw "coerced hint";}};var result=Symbol.prototype[Symbol.toPrimitive].call(s,hint)===s && Symbol.prototype[Symbol.toPrimitive].call(Object(s),hint)===s;'],
 ['wrong receiver brands','var values=[null,undefined,0,false,"x",{},Object.create(Symbol.prototype)],methods=[Symbol.prototype.toString,Symbol.prototype.valueOf,Object.getOwnPropertyDescriptor(Symbol.prototype,"description").get,Symbol.prototype[Symbol.toPrimitive]],result=0;for(var i=0;i<values.length;i++)for(var j=0;j<methods.length;j++){try{methods[j].call(values[i]);}catch(e){if(e instanceof TypeError)result++;}}'],
 ['string-hint description conversion','var log="",o={get toString(){log+="g";return function(){log+="t";return {};};},get valueOf(){log+="v";return function(){log+="c";return "x";};}};var s=Symbol(o);var result=s.description+":"+log;'],
 ['yielding registry conversion','var n=0,o={toString:function(){for(var i=0;i<3000;i++)n++;return "yielded";}};var s=Symbol.for(o);var result=Symbol.keyFor(s)+":"+n;'],
 ['mutable global String ignored','String=function(){throw "global String";};var result=Symbol({toString:function(){return "x";}}).description+":"+Symbol.keyFor(Symbol.for({toString:function(){return "y";}}));'],
 ['conversion getter exception identity','var marker={},result=0,o={get toString(){throw marker;}};try{Symbol(o);}catch(e){if(e===marker)result++;}try{Symbol.for(o);}catch(e){if(e===marker)result++;}'],
 ['object-only conversion failure','var o={toString:function(){return {};},valueOf:function(){return {};}},result=0;try{Symbol(o);}catch(e){if(e instanceof TypeError)result++;}try{Symbol.for(o);}catch(e){if(e instanceof TypeError)result++;}'],
 ['Symbol arguments reject implicit ToString','var s=Symbol("x"),result=0;try{Symbol(s);}catch(e){if(e instanceof TypeError)result++;}try{Symbol.for(s);}catch(e){if(e instanceof TypeError)result++;}'],
 ['nested Symbol conversion is independent','var first=Symbol.for("first"),s=Symbol({toString:function(){return Symbol.keyFor(first)+Symbol("second").description;}});var result=s.description;'],
 ['description getter does not use public toString','var s=Symbol("actual");Symbol.prototype.toString=function(){return "wrong";};var result=s.description;'],
 ['wrapper getter does not consult overridden valueOf','var s=Symbol("actual"),b=Object(s);b.valueOf=function(){throw "wrong";};var result=Object.getOwnPropertyDescriptor(Symbol.prototype,"description").get.call(b);'],
 ['registry resists public description spoofing','var s=Symbol.for("actual");Object.defineProperty(Symbol.prototype,"description",{get:function(){return "wrong";}});var result=Symbol.keyFor(s);'],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){
 test('JS Symbol builtins: '+name,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
  const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
  const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
  assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
  assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
 });
}
