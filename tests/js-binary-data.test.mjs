import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
// Pinned ECMA-262 edition16 §§25.1,25.3,7.1.22. Same ordinary Script source
// goes to both engines. Fixed APIs use Node18/24 differentials. Predeclared
// modern cases require their spec result on Mantle and a differential on Node24+;
// Node18's missing APIs are recorded as observations, never skipped or polyfilled.
// No Proxy/Reflect.construct/TypedArray/BigInt/SharedArrayBuffer prerequisite is
// fabricated locally; the upstream inventory retains those unresolved cases.
const fixed = [
  ['isView and slice standard metadata and valid bound nonconstruction', `var a=ArrayBuffer.isView,s=ArrayBuffer.prototype.slice,ad=Object.getOwnPropertyDescriptor(ArrayBuffer,'isView'),sd=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'slice'),b=new ArrayBuffer(2),caught=0;try{new (a.bind(null,b))();}catch(e){if(e instanceof TypeError)caught++;}try{new (s.bind(b,0,1))();}catch(e){if(e instanceof TypeError)caught++;}var result=a.name+':'+a.length+':'+s.name+':'+s.length+':'+ad.writable+':'+ad.enumerable+':'+ad.configurable+':'+sd.writable+':'+sd.enumerable+':'+sd.configurable+':'+caught;`],
  ['constructor metadata and callable rejection precede coercion', `var hits=0,x={valueOf:function(){hits++;throw 'coerce';}},caught=0;try{ArrayBuffer(x);}catch(e){if(e instanceof TypeError)caught++;}try{DataView(x,x,x);}catch(e){if(e instanceof TypeError)caught++;}var result=ArrayBuffer.length+':'+ArrayBuffer.name+':'+DataView.length+':'+DataView.name+':'+caught+':'+hits;`],
  ['zero-filled independent buffers with aliasing views and offsets', `var a=new ArrayBuffer(8),b=new ArrayBuffer(8),x=new DataView(a),y=new DataView(a,2,4),z=new DataView(b);x.setUint32(2,0x01020304);var result=x.getUint8(0)+':'+y.getUint32(0)+':'+z.getUint32(2)+':'+(y.buffer===a)+':'+y.byteOffset+':'+y.byteLength;`],
  ['internal slots survive public property shadowing', `var b=new ArrayBuffer(4),v=new DataView(b);Object.defineProperty(b,'byteLength',{value:999});Object.defineProperty(v,'buffer',{value:null});Object.defineProperty(v,'byteLength',{value:999});Object.defineProperty(v,'byteOffset',{value:999});v.setUint32(0,42);var a=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'byteLength').get,d=Object.getOwnPropertyDescriptor(DataView.prototype,'buffer').get;var result=a.call(b)+':'+(d.call(v)===b)+':'+v.getUint32(0);`],
  ['buffer and view getters require real brands even on prototypes', `var caught=0,targets=[{},ArrayBuffer.prototype,DataView.prototype];for(var i=0;i<targets.length;i++){try{Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'byteLength').get.call(targets[i]);}catch(e){if(e instanceof TypeError)caught++;}try{Object.getOwnPropertyDescriptor(DataView.prototype,'byteLength').get.call(targets[i]);}catch(e){if(e instanceof TypeError)caught++;}}var result=caught;`],
  ['isView tests internal view slot without conversions or prototype guessing', `var b=new ArrayBuffer(0),v=new DataView(b),fake=Object.create(DataView.prototype),o={get buffer(){throw 'read';},valueOf:function(){throw 'convert';}};var result=ArrayBuffer.isView(v)+':'+ArrayBuffer.isView(b)+':'+ArrayBuffer.isView(fake)+':'+ArrayBuffer.isView(o)+':'+ArrayBuffer.isView(null)+':'+ArrayBuffer.isView();`],
  ['buffer and view getter descriptors and string tags', `var a=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'byteLength'),d=Object.getOwnPropertyDescriptor(DataView.prototype,'buffer'),at=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,Symbol.toStringTag),dt=Object.getOwnPropertyDescriptor(DataView.prototype,Symbol.toStringTag);var result=a.get.name+':'+a.get.length+':'+a.enumerable+':'+a.configurable+':'+(a.set===undefined)+':'+d.get.name+':'+d.get.length+':'+d.enumerable+':'+d.configurable+':'+at.value+':'+at.writable+':'+dt.value+':'+Object.prototype.toString.call(new ArrayBuffer(0))+':'+Object.prototype.toString.call(new DataView(new ArrayBuffer(0)));`],
  ['DataView validates buffer before offset and offset before length', `var log='',x={valueOf:function(){log+='O';throw 'offset';}},l={valueOf:function(){log+='L';throw 'length';}},out='';try{new DataView({},x,l);}catch(e){out+=e.name;}try{new DataView(new ArrayBuffer(2),3,l);}catch(e){out+=':'+e.name;}try{new DataView(new ArrayBuffer(2),x,l);}catch(e){out+=':'+e;}var result=out+':'+log;`],
  ['DataView offset and length use number-hint conversion in order', `var log='',b=new ArrayBuffer(8),o={[Symbol.toPrimitive]:function(h){log+='O'+h;return 1.9;}},l={[Symbol.toPrimitive]:function(h){log+='L'+h;return 3.9;}},v=new DataView(b,o,l);var result=log+':'+v.byteOffset+':'+v.byteLength;`],
  ['omitted undefined and explicit zero DataView lengths differ', `var b=new ArrayBuffer(4),a=new DataView(b,1),c=new DataView(b,1,undefined),d=new DataView(b,1,0),e=new DataView(b,4);var result=a.byteLength+':'+c.byteLength+':'+d.byteLength+':'+e.byteOffset+':'+e.byteLength;`],
  ['DataView setter converts offset then value before range check', `var log='',v=new DataView(new ArrayBuffer(2)),o={valueOf:function(){log+='O';return 9;}},x={[Symbol.toPrimitive]:function(h){log+='V'+h;return 1;}},out='';try{v.setUint16(o,x);}catch(e){out=e.name;}var result=log+':'+out;`],
  ['DataView wrong brand rejects before any offset or value conversion', `var log='',x={valueOf:function(){log+='X';throw 'convert';}},caught=0;try{DataView.prototype.getUint8.call({},x);}catch(e){if(e instanceof TypeError)caught++;}try{DataView.prototype.setUint8.call({},x,x);}catch(e){if(e instanceof TypeError)caught++;}var result=caught+':'+log;`],
  ['negative offset conversion rejects before setter value conversion', `var log='',v=new DataView(new ArrayBuffer(4)),x={valueOf:function(){log+='V';return 1;}},caught=false;try{v.setUint16(-1,x);}catch(e){caught=e instanceof RangeError;}var result=caught+':'+log;`],
  ['value conversion exception wins over out-of-range setter access', `var marker={},v=new DataView(new ArrayBuffer(0)),caught=false;try{v.setFloat64(99,{valueOf:function(){throw marker;}});}catch(e){caught=e===marker;}var result=caught;`],
  ['endianness uses ToBoolean without invoking object conversion', `var flag={get [Symbol.toPrimitive](){throw 'primitive';},valueOf:function(){throw 'value';}},v=new DataView(new ArrayBuffer(4));v.setUint16(0,0x1234,flag);var result=v.getUint8(0)+':'+v.getUint8(1)+':'+v.getUint16(0,flag)+':'+v.getUint16(0);`],
  ['setter returns undefined and allows unaligned integer fields', `var v=new DataView(new ArrayBuffer(8)),r=v.setUint32(1,0x12345678);var result=(r===undefined)+':'+v.getUint32(1)+':'+v.getUint8(0)+':'+v.getUint8(5);`],
  ['fixed slice copies bytes without aliasing and converts bounds first', `var b=new ArrayBuffer(5),v=new DataView(b),log='';for(var i=0;i<5;i++)v.setUint8(i,i+1);var c=b.slice({valueOf:function(){log+='S';return -4;}},{valueOf:function(){log+='E';return -1;}}),w=new DataView(c);v.setUint8(1,99);var result=log+':'+c.byteLength+':'+w.getUint8(0)+':'+w.getUint8(2);`],
  ['slice species getter and constructor observe converted byte count once', `var b=new ArrayBuffer(4),log='',holder={};new DataView(b).setUint8(1,42);Object.defineProperty(b,'constructor',{get:function(){log+='C';return holder;}});Object.defineProperty(holder,Symbol.species,{get:function(){log+='S';return function(n){log+='N'+n+':'+arguments.length;return new ArrayBuffer(n);};}});var c=b.slice({valueOf:function(){log+='A';return 1;}},{valueOf:function(){log+='B';return 3;}});var result=log+':'+c.byteLength+':'+new DataView(c).getUint8(0);`],
  ['slice rejects same buffer undersized result and ordinary species objects', `var b=new ArrayBuffer(4),caught=0,results=[b,new ArrayBuffer(1),{}];for(var i=0;i<results.length;i++){var out=results[i];b.constructor={[Symbol.species]:function(){return out;}};try{b.slice(0,2);}catch(e){if(e instanceof TypeError)caught++;}}var result=caught;`],
  ['slice accepts larger result and preserves its uncopied existing bytes', `var b=new ArrayBuffer(2),out=new ArrayBuffer(4),v=new DataView(b),w=new DataView(out);v.setUint8(0,20);v.setUint8(1,22);w.setUint8(2,7);b.constructor={[Symbol.species]:function(n){return out;}};var r=b.slice();var result=(r===out)+':'+w.getUint8(0)+':'+w.getUint8(1)+':'+w.getUint8(2)+':'+r.byteLength;`],
  ['slice null species defaults but null constructor rejects', `var b=new ArrayBuffer(1);b.constructor={[Symbol.species]:null};var ok=b.slice().byteLength===1,caught=false;b.constructor=null;try{b.slice();}catch(e){caught=e instanceof TypeError;}var result=ok+':'+caught;`],
  ['ArrayBuffer subclasses keep real brand and default species prototype', `class Buffer extends ArrayBuffer{}var b=new Buffer(4),c=b.slice(1);var v=new DataView(c);v.setUint8(0,42);var result=(Object.getPrototypeOf(b)===Buffer.prototype)+':'+(Object.getPrototypeOf(c)===Buffer.prototype)+':'+c.byteLength+':'+v.getUint8(0);`],
  ['DataView subclasses and bound constructors retain buffer identity', `class View extends DataView{}var b=new ArrayBuffer(8),v=new View(b,2,4),Bound=View.bind(null,b,1),w=new Bound(3);var result=(Object.getPrototypeOf(v)===View.prototype)+':'+(Object.getPrototypeOf(w)===View.prototype)+':'+(v.buffer===b)+':'+w.byteOffset+':'+w.byteLength+':'+ArrayBuffer.isView(w);`],
  ['ArrayBuffer species getter returns arbitrary receiver without coercion', `var g=Object.getOwnPropertyDescriptor(ArrayBuffer,Symbol.species).get,o={},s=Symbol();var result=g.name+':'+g.length+':'+(g.call(o)===o)+':'+(g.call(s)===s)+':'+(g.call(null)===null)+':'+(g.call(undefined)===undefined);`],
  ['yielding offset and value conversion can reenter independent view operations', `var b=new ArrayBuffer(8),v=new DataView(b),log='',offset={valueOf:function(){for(var i=0;i<1500;i++){}v.setUint8(0,7);log+='O';return 2;}},value={valueOf:function(){for(var i=0;i<1500;i++){}log+='V';return v.getUint8(0)+35;}};v.setUint16(offset,value);var result=log+':'+v.getUint16(2)+':'+v.getUint8(0);`],
  ['constructor and slice use intrinsics despite mutable global replacements', `var AB=ArrayBuffer,DV=DataView,b=new AB(2),v=new DV(b),r;v.setUint8(0,42);try{ArrayBuffer=function(){throw 'AB';};DataView=function(){throw 'DV';};r=b.slice();}finally{ArrayBuffer=AB;DataView=DV;}var result=r.byteLength+':'+new DV(r).getUint8(0);`],
];
const numberMethods = [['Int8',1],['Uint8',1],['Int16',2],['Uint16',2],['Int32',4],['Uint32',4],['Float32',4],['Float64',8]];
for (const [type,width] of numberMethods) {
  fixed.push([`${type} methods metadata and valid bound nonconstruction`, `var p=DataView.prototype,get=p.get${type},set=p.set${type},g=Object.getOwnPropertyDescriptor(p,'get${type}'),s=Object.getOwnPropertyDescriptor(p,'set${type}'),v=new DataView(new ArrayBuffer(8)),caught=0;try{new (get.bind(v,0))();}catch(e){if(e instanceof TypeError)caught++;}try{new (set.bind(v,0,1))();}catch(e){if(e instanceof TypeError)caught++;}var result=get.name+':'+get.length+':'+set.name+':'+set.length+':'+g.writable+':'+g.enumerable+':'+g.configurable+':'+s.writable+':'+s.enumerable+':'+s.configurable+':'+caught;`]);
  fixed.push([`${type} roundtrip conversions and last valid offset`, `var v=new DataView(new ArrayBuffer(16)),log='',values=[-257,257,65537,-1.75,'42',undefined,NaN,Infinity,-Infinity,-0];for(var i=0;i<values.length;i++){v.set${type}(16-${width},values[i],true);var x=v.get${type}(16-${width},true);log+=(Number.isNaN(x)?'nan':Object.is(x,-0)?'-0':x)+';';}var result=log;`]);
  fixed.push([`${type} one-byte overflow RangeError after setter value conversion`, `var v=new DataView(new ArrayBuffer(8)),log='',caught=0,x={valueOf:function(){log+='V';return 42;}};try{v.set${type}(9-${width},x);}catch(e){if(e instanceof RangeError)caught++;}try{v.get${type}(9-${width});}catch(e){if(e instanceof RangeError)caught++;}var result=caught+':'+log;`]);
}
for (const value of ['undefined','null','NaN','-0','-0.9','0.9','1.9',"'3'",'true']) {
  fixed.push([`ArrayBuffer and DataView ToIndex ${value}`, `var b=new ArrayBuffer(${value}),v=new DataView(new ArrayBuffer(8),${value});var result=b.byteLength+':'+v.byteOffset+':'+v.byteLength;`]);
}
for (const value of ['-1','Infinity','-Infinity','9007199254740992',"Symbol('index')"]) {
  fixed.push([`invalid ToIndex ${value} rejects before allocation`, `var caught='',v=new DataView(new ArrayBuffer(8));try{new ArrayBuffer(${value});}catch(e){caught+=e.name;}try{v.getUint8(${value});}catch(e){caught+=':'+e.name;}var result=caught;`]);
}

// Every modern guest is required to produce true, independently of a reference.
// Node24+ is additionally required to agree; Node18 absence stays visible.
const modern = [
  ['resizable and fixed metadata accessors are factual', `var a=new ArrayBuffer(2),b=new ArrayBuffer(2,{maxByteLength:8});var result=a.byteLength===2 && a.maxByteLength===2 && !a.resizable && !a.detached && b.byteLength===2 && b.maxByteLength===8 && b.resizable && !b.detached;`],
  ['constructor length then options Get then max conversion', `var log='',b=new ArrayBuffer({valueOf:function(){log+='L';return 2;}},{get maxByteLength(){log+='M';return {[Symbol.toPrimitive]:function(h){log+='V'+h;return 8;}};}});var result=log==='LMVnumber' && b.byteLength===2 && b.maxByteLength===8;`],
  ['primitive options ignored and undefined max selects fixed', `var values=[undefined,null,true,1,'x',Symbol()],ok=true;for(var i=0;i<values.length;i++){var b=new ArrayBuffer(1,values[i]);ok=ok && !b.resizable && b.maxByteLength===1;}var c=new ArrayBuffer(1,{maxByteLength:undefined});var result=ok && !c.resizable;`],
  ['constructor max smaller than initial rejects after both conversions', `var log='',caught=false;try{new ArrayBuffer({valueOf:function(){log+='L';return 3;}},{get maxByteLength(){log+='M';return {valueOf:function(){log+='V';return 2;}};}});}catch(e){caught=e instanceof RangeError;}var result=caught && log==='LMV';`],
  ['grow keeps bytes and shrink then regrow zeroes discarded bytes', `var b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b);v.setUint32(0,0x01020304);var returned=b.resize(6),ok=v.byteLength===6 && v.getUint32(0)===0x01020304 && v.getUint16(4)===0;b.resize(2);b.resize(4);var result=returned===undefined && ok && v.getUint16(0)===0x0102 && v.getUint16(2)===0;`],
  ['fixed and automatic views become out of bounds then recover', `var b=new ArrayBuffer(6,{maxByteLength:8}),fixed=new DataView(b,2,3),auto=new DataView(b,2),caught=0;b.resize(3);try{fixed.byteLength;}catch(e){if(e instanceof TypeError)caught++;}try{fixed.byteOffset;}catch(e){if(e instanceof TypeError)caught++;}try{fixed.getUint8(0);}catch(e){if(e instanceof TypeError)caught++;}var ok=auto.byteLength===1;b.resize(1);try{auto.byteLength;}catch(e){if(e instanceof TypeError)caught++;}b.resize(6);var result=caught===4 && ok && fixed.byteLength===3 && fixed.byteOffset===2 && auto.byteLength===4 && fixed.buffer===b && ArrayBuffer.isView(fixed);`],
  ['zero length auto view at end is valid but access is RangeError', `var b=new ArrayBuffer(2,{maxByteLength:4}),v=new DataView(b,2),caught=false;try{v.getUint8(0);}catch(e){caught=e instanceof RangeError;}var ok=v.byteLength===0 && v.byteOffset===2;b.resize(3);var result=caught && ok && v.byteLength===1 && v.getUint8(0)===0;`],
  ['undefined view length tracks growth but explicit zero stays fixed', `var b=new ArrayBuffer(2,{maxByteLength:8}),a=new DataView(b,1),c=new DataView(b,1,undefined),d=new DataView(b,1,0);b.resize(4);var result=a.byteLength===3 && c.byteLength===3 && d.byteLength===0;`],
  ['resize fixed receiver rejects before length coercion', `var hits=0,caught=false;try{new ArrayBuffer(2).resize({valueOf:function(){hits++;return 1;}});}catch(e){caught=e instanceof TypeError;}var result=caught && hits===0;`],
  ['resize length conversion may resize same buffer before final mutation', `var b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b);v.setUint8(0,42);b.resize({valueOf:function(){b.resize(1);return 6;}});var result=b.byteLength===6 && v.getUint8(0)===42 && v.getUint8(1)===0;`],
  ['resize beyond maximum leaves old bytes intact', `var b=new ArrayBuffer(2,{maxByteLength:4}),v=new DataView(b),caught=false;v.setUint16(0,42);try{b.resize(5);}catch(e){caught=e instanceof RangeError;}var result=caught && b.byteLength===2 && v.getUint16(0)===42;`],
  ['transfer copies grows and detaches every old view', `var b=new ArrayBuffer(2),v=new DataView(b);v.setUint16(0,0x1234);var c=b.transfer(4),w=new DataView(c),caught=0;try{v.byteLength;}catch(e){if(e instanceof TypeError)caught++;}try{v.getUint8(0);}catch(e){if(e instanceof TypeError)caught++;}var result=b.detached && b.byteLength===0 && b.maxByteLength===0 && !b.resizable && c.byteLength===4 && !c.detached && !c.resizable && w.getUint16(0)===0x1234 && w.getUint16(2)===0 && v.buffer===b && ArrayBuffer.isView(v) && caught===2;`],
  ['transfer preserves resizability while fixed transfer discards maximum', `var b=new ArrayBuffer(3,{maxByteLength:8}),c=b.transfer(),d=c.transferToFixedLength(10);var result=b.detached && b.resizable && b.maxByteLength===0 && c.detached && c.resizable && d.byteLength===10 && d.maxByteLength===10 && !d.resizable;`],
  ['preserving transfer rejects beyond max without detaching source', `var b=new ArrayBuffer(2,{maxByteLength:4}),v=new DataView(b),caught=false;v.setUint8(0,42);try{b.transfer(5);}catch(e){caught=e instanceof RangeError;}var result=caught && !b.detached && b.byteLength===2 && v.getUint8(0)===42;`],
  ['transfer ignores public constructor and species overrides', `class B extends ArrayBuffer{}var b=new B(2);Object.defineProperty(b,'constructor',{get:function(){throw 'constructor';}});var c=b.transfer();var result=Object.getPrototypeOf(c)===ArrayBuffer.prototype && c.byteLength===2 && b.detached;`],
  ['transfer conversion sees current length and detachment callback wins', `var b=new ArrayBuffer(2,{maxByteLength:8}),v=new DataView(b);v.setUint8(0,42);var c=b.transfer({valueOf:function(){b.resize(4);new DataView(b).setUint8(2,7);return 4;}}),w=new DataView(c),x=new ArrayBuffer(2),inner,caught=false;try{x.transfer({valueOf:function(){inner=x.transfer();return 1;}});}catch(e){caught=e instanceof TypeError;}var result=b.detached && w.getUint8(0)===42 && w.getUint8(2)===7 && caught && x.detached && inner.byteLength===2;`],
  ['detached transfer still performs explicit length conversion first', `var b=new ArrayBuffer(1);b.transfer();var log='',caught=false;try{b.transfer({valueOf:function(){log+='L';throw 'marker';}});}catch(e){caught=e==='marker';}var result=caught && log==='L';`],
  ['DataView constructor rechecks detachment after offset conversion', `var b=new ArrayBuffer(4),log='',caught=false;try{new DataView(b,{valueOf:function(){log+='O';b.transfer();return 0;}},{valueOf:function(){log+='L';return 1;}});}catch(e){caught=e instanceof TypeError;}var result=caught && log==='O' && b.detached;`],
  ['DataView length conversion range uses earlier length before post-create recheck', `var b=new ArrayBuffer(4,{maxByteLength:8}),grown=false,caught=false;try{new DataView(b,2,{valueOf:function(){b.resize(8);grown=true;return 4;}});}catch(e){caught=e instanceof RangeError;}var x=new ArrayBuffer(4,{maxByteLength:8}),shrink=false;try{new DataView(x,2,{valueOf:function(){x.resize(1);return 0;}});}catch(e){shrink=e instanceof RangeError;}var result=grown && caught && b.byteLength===8 && shrink && x.byteLength===1;`],
  ['setter value conversion can grow auto view before bounds check', `var b=new ArrayBuffer(2,{maxByteLength:8}),v=new DataView(b);v.setUint32(1,{valueOf:function(){b.resize(5);return 0x01020304;}});var result=v.byteLength===5 && v.getUint32(1)===0x01020304;`],
  ['setter converts value after index detaches before failing', `var b=new ArrayBuffer(4),v=new DataView(b),log='',caught=false;try{v.setUint16({valueOf:function(){log+='O';b.transfer();return 0;}},{valueOf:function(){log+='V';return 42;}});}catch(e){caught=e instanceof TypeError;}var result=caught && log==='OV' && b.detached;`],
  ['out of bounds fixed view can recover during request index conversion', `var b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b,2,2);b.resize(1);var x=v.getUint16({valueOf:function(){b.resize(4);return 0;}});var result=x===0 && v.byteLength===2;`],
  ['detached DataView still converts offset and setter value before brand-valid bounds failure', `var b=new ArrayBuffer(4),v=new DataView(b),log='',caught=0;b.transfer();try{v.getUint8({valueOf:function(){log+='G';return 0;}});}catch(e){if(e instanceof TypeError)caught++;}try{v.setUint8({valueOf:function(){log+='O';return 0;}},{valueOf:function(){log+='V';return 1;}});}catch(e){if(e instanceof TypeError)caught++;}var result=caught===2 && log==='GOV';`],
  ['slice captures original count but copies only surviving bytes after shrink', `var b=new ArrayBuffer(4,{maxByteLength:8}),v=new DataView(b);v.setUint32(0,0x01020304);var c=b.slice({valueOf:function(){b.resize(2);return 0;}}),w=new DataView(c);var result=c.byteLength===4 && !c.resizable && w.getUint16(0)===0x0102 && w.getUint16(2)===0;`],
  ['slice species can mutate source but cannot return a detached result', `var b=new ArrayBuffer(4,{maxByteLength:8}),out=new ArrayBuffer(4),v=new DataView(out);v.setUint32(0,0x09090909);new DataView(b).setUint32(0,0x01020304);b.constructor={[Symbol.species]:function(n){b.resize(2);return out;}};var c=b.slice(),ok=c===out && v.getUint16(0)===0x0102 && v.getUint16(2)===0x0909;var d=new ArrayBuffer(1);d.transfer();b.constructor={[Symbol.species]:function(){return d;}};var caught=false;try{b.slice(0,1);}catch(e){caught=e instanceof TypeError;}var result=ok && caught;`],
  ['slice conversion detachment still consults species before final detached check', `var b=new ArrayBuffer(2),log='',caught=false;b.constructor={get [Symbol.species](){log+='S';return function(n){log+='N'+n;return new ArrayBuffer(n);};}};try{b.slice({valueOf:function(){log+='A';b.transfer();return 0;}});}catch(e){caught=e instanceof TypeError;}var result=caught && log==='ASN2';`],
  ['resize detached resizable buffer still performs length conversion', `var b=new ArrayBuffer(1,{maxByteLength:4}),log='',caught=false;b.transfer();try{b.resize({valueOf:function(){log+='L';return 0;}});}catch(e){caught=e instanceof TypeError;}var result=caught && log==='L' && b.resizable;`],
  ['Float16 preserves signed zero infinity and classifies NaN without prescribing payload', `var v=new DataView(new ArrayBuffer(8));v.setFloat16(0,-0);v.setFloat16(2,Infinity);v.setFloat16(4,-Infinity);v.setFloat16(6,NaN);var bits=v.getUint16(6);var result=Object.is(v.getFloat16(0),-0) && v.getUint16(0)===0x8000 && v.getFloat16(2)===Infinity && v.getFloat16(4)===-Infinity && Number.isNaN(v.getFloat16(6)) && (bits&0x7c00)===0x7c00 && (bits&0x3ff)!==0;`],
  ['Float16 little endian aliases Uint8 storage', `var v=new DataView(new ArrayBuffer(2));v.setFloat16(0,1.5,true);var result=v.getUint8(0)===0 && v.getUint8(1)===0x3e && v.getFloat16(0,true)===1.5 && v.getUint16(0)===0x003e;`],
];
for (const [value,bits] of [['1',0x3c00],['1+Math.pow(2,-11)',0x3c00],['1+3*Math.pow(2,-11)',0x3c02],['-1-Math.pow(2,-11)',0xbc00],['Math.pow(2,-24)',1],['Math.pow(2,-25)',0],['3*Math.pow(2,-25)',2],['-Math.pow(2,-25)',0x8000],['Math.pow(2,-14)',0x0400],['65504',0x7bff],['65519',0x7bff],['65520',0x7c00],['-65520',0xfc00]]) {
  modern.push([`Float16 ties and boundary ${value}`, `var v=new DataView(new ArrayBuffer(2));v.setFloat16(0,${value});var result=v.getUint16(0)===${bits};`]);
}
for (const [name,length] of [['resize',1],['transfer',0],['transferToFixedLength',0]]) {
  modern.push([`${name} metadata and valid receiver bound nonconstruction`, `var f=ArrayBuffer.prototype.${name},d=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'${name}'),l=Object.getOwnPropertyDescriptor(f,'length'),b=new ArrayBuffer(1,{maxByteLength:4}),caught=false;try{new (f.bind(b,1))();}catch(e){caught=e instanceof TypeError;}var result=f.name==='${name}' && f.length===${length} && d.writable && !d.enumerable && d.configurable && !l.writable && !l.enumerable && l.configurable && caught && !b.detached && b.byteLength===1;`]);
}
for (const name of ['maxByteLength','resizable','detached']) {
  modern.push([`${name} accessor metadata and receiver brands`, `var d=Object.getOwnPropertyDescriptor(ArrayBuffer.prototype,'${name}'),g=d.get,caught=0;try{g.call(ArrayBuffer.prototype);}catch(e){if(e instanceof TypeError)caught++;}try{new (g.bind(new ArrayBuffer(0)))();}catch(e){if(e instanceof TypeError)caught++;}var result=d.set===undefined && !d.enumerable && d.configurable && g.name==='get ${name}' && g.length===0 && caught===2;`]);
}
for (const [name,length] of [['getFloat16',1],['setFloat16',2]]) {
  modern.push([`${name} standard metadata and valid bound nonconstruction`, `var f=DataView.prototype.${name},d=Object.getOwnPropertyDescriptor(DataView.prototype,'${name}'),l=Object.getOwnPropertyDescriptor(f,'length'),v=new DataView(new ArrayBuffer(2)),caught=false;try{new (f.bind(v,0,1))();}catch(e){caught=e instanceof TypeError;}var result=f.name==='${name}' && f.length===${length} && d.writable && !d.enumerable && d.configurable && !l.writable && !l.enumerable && l.configurable && caught && v.getUint16(0)===0;`]);
}
function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length:value.length}, (_,i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type:'number', value:value === 0 ? 0 : value, negativeZero:Object.is(value,-0)} : {type:'number', special:String(value)};
  if (typeof value === 'boolean') return {type:'boolean', value};
  return {type:typeof value};
}
function canonicalNumberTransport(value) {
  return value.type === 'number' && value.value === 0 ? {...value, value:0} : value;
}
function tapSafeName(name) {
  return name.replace(/[^\x20-\x7e]/g, unit => `\\u${unit.charCodeAt(0).toString(16).padStart(4,'0')}`);
}
function referenceResult(source) {
  const child = spawnSync(referenceBinary, ['-e', `
    (function(){
      const source = require('node:fs').readFileSync(0,'utf8');
      let evidence;
      try {new (require('node:vm').Script)(source).runInThisContext({timeout:2000}); evidence={result:(${normalized.toString()})(globalThis.result)};}
      catch(error) {evidence={error:{name:error.name,message:error.message}};}
      process.stdout.write(JSON.stringify({version:process.version,...evidence}));
    })();
  `], {input:source, encoding:'utf8', timeout:10000, maxBuffer:65536});
  assert.equal(child.error,undefined);
  assert.equal(child.status,0,child.stdout+child.stderr);
  return JSON.parse(child.stdout);
}
function mantleResult(source) {
  const child = spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
  assert.equal(child.error,undefined);
  assert.equal(child.status,0,child.stdout+child.stderr);
  return canonicalNumberTransport(JSON.parse(child.stdout));
}
for (const [name,source] of fixed) {
  test(`JS binary data [fixed API differential]: ${tapSafeName(name)}`, {skip:!existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference=referenceResult(source);
    assert.equal(reference.error,undefined,JSON.stringify(reference));
    assert.deepEqual(mantleResult(source),canonicalNumberTransport(reference.result));
  });
}
for (const [name,source] of modern) {
  test(`JS binary data [ES2025 modern API]: ${tapSafeName(name)}`, {skip:!existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
    const reference=referenceResult(source);
    const major=Number(reference.version.split('.')[0].slice(1));
    assert.ok(major===18 || major>=24,`Reference policy is explicitly Node18 or Node24+, received ${reference.version}`);
    t.diagnostic(`Reference ${JSON.stringify(reference)}; ${major===18 ? 'Node18 predates these APIs; pinned ES2025 expected true, no capability skip' : 'Node24+ ordinary differential plus pinned ES2025 expected true'}`);
    const actual=mantleResult(source);
    assert.deepEqual(actual,normalized(true));
    if (major>=24) {
      assert.equal(reference.error,undefined,JSON.stringify(reference));
      assert.deepEqual(actual,canonicalNumberTransport(reference.result));
    }
  });
}
