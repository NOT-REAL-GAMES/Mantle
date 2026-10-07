import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['literal length descriptor',`var a=[1,,3],d=Object.getOwnPropertyDescriptor(a,'length');var result=d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+a.propertyIsEnumerable('length');`],
 ['constructor and prototype descriptors',`var result=[new Array(5),Array(),Array.prototype].every(function(a){var d=Object.getOwnPropertyDescriptor(a,'length');return d.value===a.length && d.writable && !d.enumerable && !d.configurable;});`],
 ['own names contain length once and sorted indices',`var a=[];a.z=1;a[4]=4;a[1]=1;var result=Object.getOwnPropertyNames(a).join(',')+':'+Object.keys(a).join(',');`],
 ['noncanonical indices do not grow length',`var a=[];a['01']=1;a['-0']=2;a['1.0']=3;a[4294967295]=4;var result=a.length+':'+Object.keys(a).join(',');`],
 ['highest array index grows to u32 maximum',`var a=[];a[4294967294]=42;var result=a.length+':'+Object.getOwnPropertyDescriptor(a,'length').value;`],
 ['length assignment truncates sparse maximum',`var a=[];a[4294967294]=42;a[4294967295]=9;a.length=0;var result=a.length+':'+(4294967294 in a)+':'+a[4294967295];`],
 ['defineProperty index grows length',`var a=[];Object.defineProperty(a,'4',{value:42});var result=a.length+':'+Object.getOwnPropertyDescriptor(a,'length').value+':'+Object.keys(a).length;`],
 ['defineProperty accessor index grows length',`var a=[];Object.defineProperty(a,'7',{get:function(){return 42;}});var result=a.length+':'+a[7];`],
 ['failed index descriptor preserves length',`var a=[];try{Object.defineProperty(a,'8',{get:42});}catch(e){}var result=a.length+':'+a.hasOwnProperty('8');`],
 ['invalid lengths are RangeError and preserve array',`var values=[-1,1.5,NaN,Infinity,4294967296,undefined],n=0;for(var i=0;i<values.length;i++){var a=[1,2];try{a.length=values[i];}catch(e){if(e.name==='RangeError' && a.length===2 && a[1]===2)n++;}}var result=n;`],
 ['define length primitive coercion',`var a=[1,2,3];Object.defineProperty(a,'length',{value:'2'});var x=a.length;Object.defineProperty(a,'length',{value:true});var y=a.length;Object.defineProperty(a,'length',{value:null});var result=x+':'+y+':'+a.length;`],
 ['negative zero canonicalizes positive',`var a=[];Object.defineProperty(a,'length',{value:-0});var result=1/a.length;`],
 ['read-only length sloppy assignment ignores even invalid input',`var a=[1];Object.defineProperty(a,'length',{writable:false});a.length=-1;a.length=1;var result=a.length;`],
 ['read-only length strict same-value assignment throws',`'use strict';var a=[1];Object.defineProperty(a,'length',{writable:false});var result;try{a.length=1;}catch(e){result=e.name+':'+a.length;}`],
 ['read-only length same-value descriptor allowed',`var a=[1];Object.defineProperty(a,'length',{writable:false});Object.defineProperty(a,'length',{value:'1'});var result=a.length+':'+Object.getOwnPropertyDescriptor(a,'length').writable;`],
 ['read-only length invalid descriptor still RangeError',`var a=[1];Object.defineProperty(a,'length',{writable:false});var result;try{Object.defineProperty(a,'length',{value:-1});}catch(e){result=e.name;}`],
 ['read-only length incompatible descriptor rejects',`var a=[1];Object.defineProperty(a,'length',{writable:false});var n=0;try{Object.defineProperty(a,'length',{writable:true});}catch(e){if(e.name==='TypeError')n++;}try{Object.defineProperty(a,'length',{value:0});}catch(e){if(e.name==='TypeError')n++;}var result=n+':'+a.length;`],
 ['read-only length permits below-range creation',`var a=new Array(3);Object.defineProperty(a,'length',{writable:false});a[1]=42;a[3]=8;var result=a[1]+':'+a.length+':'+a.hasOwnProperty('3');`],
 ['read-only length strict index growth throws',`'use strict';var a=[];Object.defineProperty(a,'length',{writable:false});var result;try{a[0]=42;}catch(e){result=e.name+':'+a.length+':'+a.hasOwnProperty('0');}`],
 ['read-only length define index growth throws',`var a=[];Object.defineProperty(a,'length',{writable:false});var result;try{Object.defineProperty(a,'1',{value:42});}catch(e){result=e.name+':'+a.length+':'+a.hasOwnProperty('1');}`],
 ['length cannot be deleted',`var a=[];var result=delete a.length;`],
 ['strict length delete throws',`'use strict';var a=[];var result;try{delete a.length;}catch(e){result=e.name;}`],
 ['length descriptor invariants',`var a=[1],n=0;var ds=[{enumerable:true},{configurable:true},{get:function(){return 1;}}];for(var i=0;i<ds.length;i++){try{Object.defineProperty(a,'length',ds[i]);}catch(e){if(e.name==='TypeError')n++;}}var result=n+':'+a.length;`],
 ['nonextensible array can grow length but cannot add index',`var a=Object.preventExtensions([1]);a.length=5;a[3]=42;var result=a.length+':'+a.hasOwnProperty('3');`],
 ['sealed sparse array can shrink past holes',`var a=[1];a.length=4;Object.seal(a);a.length=1;var result=a.length+':'+Object.isSealed(a)+':'+Object.getOwnPropertyDescriptor(a,'length').writable;`],
 ['sloppy shrink rollback preserves lower entries',`var a=[0,1,2,3,4,5];Object.defineProperty(a,'2',{configurable:false});Object.defineProperty(a,'4',{configurable:false});a.length=1;var result=a.length+':'+(5 in a)+':'+(4 in a)+':'+(3 in a)+':'+(2 in a);`],
 ['strict shrink rollback throws after deletion',`'use strict';var a=[0,1,2];Object.defineProperty(a,'1',{configurable:false});var result;try{a.length=0;}catch(e){result=e.name+':'+a.length+':'+(2 in a)+':'+a[1];}`],
 ['define shrink rollback keeps pending readonly',`var a=[0,1,2,3];Object.defineProperty(a,'1',{configurable:false});var result;try{Object.defineProperty(a,'length',{value:0,writable:false});}catch(e){result=e.name+':'+a.length+':'+(3 in a)+':'+(2 in a)+':'+Object.getOwnPropertyDescriptor(a,'length').writable;}`],
 ['invalid flags do not truncate before rejection',`var a=[1,2,3];var result;try{Object.defineProperty(a,'length',{value:0,enumerable:true});}catch(e){result=e.name+':'+a.length+':'+a[2];}`],
 ['freeze includes length even for empty array',`var a=Object.freeze([]);a.length=5;var d=Object.getOwnPropertyDescriptor(a,'length');var result=a.length+':'+d.writable+':'+Object.isFrozen(a);`],
 ['frozen push throws in sloppy caller',`var a=Object.freeze([1]),result;try{a.push(2);}catch(e){result=e.name+':'+a.length+':'+a[0];}`],
 ['frozen pop throws before length mutation',`var a=Object.freeze([1]),result;try{a.pop();}catch(e){result=e.name+':'+a.length+':'+a[0];}`],
 ['frozen empty pop and zero-argument push throw',`var a=Object.freeze([]),n=0;try{a.pop();}catch(e){if(e.name==='TypeError')n++;}try{a.push();}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
 ['pop cannot delete protected tail',`var a=[1,2];Object.defineProperty(a,'1',{configurable:false});var result;try{a.pop();}catch(e){result=e.name+':'+a.length+':'+a[1];}`],
 ['frozen reverse throws',`var a=Object.freeze([1,2]),result;try{a.reverse();}catch(e){result=e.name+':'+a.join(',');}`],
 ['super length uses rollback',`class Base{}class Writer extends Base{put(k,v){super[k]=v;}}var a=[1,2,3];Object.defineProperty(a,'1',{configurable:false});var result;try{Writer.prototype.put.call(a,'length',0);}catch(e){result=e.name+':'+a.length+':'+(2 in a);}`],
 ['super index respects receiver length readonly',`class Base{}class Writer extends Base{put(k,v){super[k]=v;}}var a=[];Object.defineProperty(a,'length',{writable:false});var result;try{Writer.prototype.put.call(a,'0',42);}catch(e){result=e.name+':'+a.length+':'+a.hasOwnProperty('0');}`],
 ['inherited numeric setter does not grow readonly array',`var seen=0,p=Object.create(Array.prototype);Object.defineProperty(p,'0',{set:function(v){seen=v;}});var a=[];Object.setPrototypeOf(a,p);Object.defineProperty(a,'length',{writable:false});a[0]=42;var result=seen+':'+a.length+':'+a.hasOwnProperty('0');`],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){test(`JS array descriptor: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
});}
