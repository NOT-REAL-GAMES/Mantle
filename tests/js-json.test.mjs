import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['parse primitive inputs',`var result=JSON.parse(true)+':'+JSON.parse(1)+':'+JSON.parse(null)+':'+(1/JSON.parse('-0'));`],
 ['parse duplicate keys preserve insertion order',`var o=JSON.parse('{"b":1,"2":3,"a":4,"b":5,"1":6}');var result=Object.keys(o).join(',')+':'+o.b;`],
 ['parse proto is an ordinary own data property',`var o=JSON.parse('{"__proto__":{"x":1}}');var d=Object.getOwnPropertyDescriptor(o,'__proto__');var result=Object.getPrototypeOf(o)===Object.prototype && o.hasOwnProperty('__proto__') && d.enumerable && d.configurable && d.writable;`],
 ['parse UTF16 escapes and unpaired surrogates',`var o=JSON.parse('"\\ud800\\u0041\\udfff"');var result=o.length+':'+o.charCodeAt(0)+':'+o.charCodeAt(2);`],
 ['parse trailing syntax rejected',`var a=['nullx','true false','0x1','1e','1.','01','[1,]','{"x":1,}'],n=0;for(var i=0;i<a.length;i++)try{JSON.parse(a[i]);}catch(e){if(e.name==='SyntaxError')n++;}var result=n;`],
 ['parse input conversion can yield',`var source={toString:function(){for(var i=0;i<2000;i++){}return '[1,2]';}};var result=JSON.parse(source).join(',');`],
 ['parse ignores noncallable reviver',`var result=JSON.parse('{"x":1}',{}).x;`],
 ['reviver root replacement',`var result=JSON.parse('{"x":1}',function(k,v){return k===''?42:v;});`],
 ['reviver root deletion',`var result=typeof JSON.parse('1',function(){return undefined;});`],
 ['reviver postorder and argument count',`var log='';JSON.parse('{"a":[1,2]}',function(k,v){log+=k+':'+arguments.length+';';return v;});var result=log;`],
 ['reviver live reads and own key snapshot',`var log='',o=JSON.parse('{"a":1,"b":2}',function(k,v){log+=k+String(v);if(k==='a'){delete this.b;this.c=3;}return v;});var result=log+':'+Object.keys(o).join(',');`],
 ['reviver may freeze upcoming property',`var o=JSON.parse('{"a":1,"b":2}',function(k,v){if(k==='a')Object.defineProperty(this,'b',{value:5,configurable:false,writable:false});return k==='b'?9:v;});var result=o.b;`],
 ['reviver nonthrowing failed deletion',`var o=JSON.parse('{"a":1,"b":2}',function(k,v){if(k==='a')Object.defineProperty(this,'b',{configurable:false});if(k==='b')return undefined;return v;});var result=o.b;`],
 ['reviver deletion leaves array holes',`var a=JSON.parse('[1,2]',function(k,v){return k==='0'?undefined:v;});var result=a.length+':'+a.hasOwnProperty('0')+':'+a[1];`],
 ['reviver throwing identity',`var marker={},result;try{JSON.parse('[1]',function(){throw marker;});}catch(e){result=e===marker;}`],
 ['stringify primitive forms',`var result=JSON.stringify([null,true,false,-0,NaN,Infinity,-Infinity,String.fromCharCode(97,10,34,92)]);`],
 ['stringify omissions and holes',`var a=[];a.length=3;a[1]=function(){};var result=JSON.stringify({x:undefined,y:function(){},a:a});`],
 ['stringify own enumerable snapshot',`var o={get a(){delete this.b;this.c=3;return 1;},b:2};var result=JSON.stringify(o);`],
 ['stringify inherited replacement key',`var o=Object.create({x:1});o.y=2;var result=JSON.stringify(o,['x','y']);`],
 ['replacer list deduplicates eligible values',`var result=JSON.stringify({'1':'one',x:1,y:2},[new Number(1),'x','x',new String('y'),false,{}]);`],
 ['replacer list getter and coercion order',`var log='',key=new String('x');key.toString=function(){log+='s';return 'y';};var a=[key];Object.defineProperty(a,'1',{get:function(){log+='g';return 'x';},configurable:true});var text=JSON.stringify({x:1,y:2},a);var result=text+':'+log;`],
 ['replacer receives exact holder key and value',`var o={x:1},ok=true;var text=JSON.stringify(o,function(k,v){ok=ok && arguments.length===2 && (k===''?this['']===o:this===o);return typeof v==='number'?v+1:v;});var result=text+':'+ok;`],
 ['toJSON before replacer before number unbox',`var log='',n=new Number(1);n.valueOf=function(){log+='v';return 8;};var o={get toJSON(){log+='g';return function(k){log+='j'+k;return 3;};}};var text=JSON.stringify(o,function(k,v){log+='r'+v;return n;});var result=text+':'+log;`],
 ['boolean wrapper unboxing ignores overrides',`var o=new Boolean(false);o.valueOf=function(){throw 1;};var result=JSON.stringify(o);`],
 ['string wrapper conversion is observable',`var o=new String('x');o.toString=function(){return 'changed';};var result=JSON.stringify(o);`],
 ['array values ignore nonindexed properties',`var a=[1];a.x=2;var result=JSON.stringify(a,['x']);`],
 ['cycle detection permits repeated siblings',`var o={x:1},a=[o,o],n=0;o.self=o;try{JSON.stringify(a);}catch(e){if(e.name==='TypeError')n++;}delete o.self;var result=n+':'+JSON.stringify(a);`],
 ['replacer may remove a cycle',`var o={};o.self=o;var result=JSON.stringify(o,function(k,v){return k==='self'?undefined:v;});`],
 ['gap number clamps to ten spaces',`var result=JSON.stringify({x:[1]},null,100);`],
 ['gap string truncates by UTF16 units',`var result=JSON.stringify({x:1},null,'012345678😀');`],
 ['gap wrapper coercion runs after replacer list',`var log='',list=[new String('x')];list[0].toString=function(){log+='k';return 'x';};var gap=new Number(2);gap.valueOf=function(){log+='g';return 2;};var result=JSON.stringify({x:1},list,gap)+':'+log;`],
 ['nested stringify and parse callbacks',`var text=JSON.stringify({a:1,b:2},function(k,v){return k?JSON.parse(JSON.stringify(v+1)):v;});var result=JSON.parse(text,function(k,v){return k?v+1:v;}).b;`],
 ['lone surrogates serialize as escaped code units',`var result=JSON.stringify(String.fromCharCode(55296,65,57343));`],
 ['valid surrogate pairs remain intact',`var result=JSON.stringify('😀');`],
 ['date toJSON generic finite and nonfinite receivers',`var a={valueOf:function(){return 1;},toISOString:function(){return 'ok';}},b={valueOf:function(){return Infinity;},get toISOString(){throw 1;}};var result=Date.prototype.toJSON.call(a)+':'+Date.prototype.toJSON.call(b);`],
 ['date toJSON ignores provided key and passes no arguments',`var result=Date.prototype.toJSON.call({valueOf:function(){return 'text';},toISOString:function(){return arguments.length;}},'key');`],
 ['JSON intrinsic descriptors and nonconstructibility',`var n=0;try{new JSON.parse('1');}catch(e){if(e.name==='TypeError')n++;}try{new JSON.stringify(1);}catch(e){if(e.name==='TypeError')n++;}var result=JSON.parse.length+':'+JSON.stringify.length+':'+Date.prototype.toJSON.length+':'+JSON.propertyIsEnumerable('parse')+':'+n;`],
 ['namespace and wrapper brands',`var tag=Object.prototype.toString,m=Math,j=JSON;Math={};JSON={};var result=[tag.call(m),tag.call(j),tag.call(new String()),tag.call(new Number()),tag.call(new Boolean()),tag.call(/x/),tag.call(new Error()),(function(){return tag.call(arguments);})()].join(',');`],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){test(`JS JSON: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
});}
