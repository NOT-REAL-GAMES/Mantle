import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['method metadata and descriptor', `var d=Object.getOwnPropertyDescriptor(Array,'from'),l=Object.getOwnPropertyDescriptor(Array.from,'length'),n=Object.getOwnPropertyDescriptor(Array.from,'name');var result=Array.from.name==='from' && Array.from.length===1 && d.writable && !d.enumerable && d.configurable && !l.writable && !l.enumerable && l.configurable && !n.writable && !n.enumerable && n.configurable && !Array.from.hasOwnProperty('prototype');`],
  ['method is not a constructor', `var result;try{new Array.from([]);}catch(e){result=e.name;}`],
  ['iterable copies values without aliasing', `var a=[1,2,3],b=Array.from(a);b[0]=42;var result=(a!==b)+':'+a[0]+':'+b.join(',');`],
  ['sparse iterable creates own undefined values', `var a=Array.from(new Array(3));var result=a.length+':'+Object.keys(a).join(',')+':'+typeof a[1];`],
  ['array-like holes become own data properties', `var a=Array.from({1:42,length:3});var d=Object.getOwnPropertyDescriptor(a,'0');var result=a.length+':'+Object.keys(a).join(',')+':'+a[1]+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['string iterator combines pairs and preserves lone surrogates', `var a=Array.from(String.fromCharCode(55296,65,55357,56832,56320));var result=a.length+':'+a[0].charCodeAt(0)+':'+a[1]+':'+a[2].length+':'+a[3].charCodeAt(0);`],
  ['array-like string fallback uses UTF16 units', `String.prototype[Symbol.iterator]=undefined;var a=Array.from('😀');var result=a.length+':'+a[0].charCodeAt(0)+':'+a[1].charCodeAt(0);`],
  ['number boolean and symbol inputs box to empty array-likes', `var result=Array.from(7).length+':'+Array.from(false).length+':'+Array.from(Symbol()).length;`],
  ['nullish input throws', `var n=0;try{Array.from(null);}catch(e){if(e.name==='TypeError')n++;}try{Array.from(undefined);}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
  ['invalid mapper precedes input iterator lookup', `var log='',o={get [Symbol.iterator](){log+='I';throw 'iterator';}},result;try{Array.from(o,{});}catch(e){result=log+':'+e.name;}`],
  ['mapper undefined disables mapping', `var a=Array.from({0:42,length:1},undefined,{get x(){throw 'unused';}});var result=a[0];`],
  ['mapper strict receiver and two exact arguments', `var receiver={},good=true,a=Array.from([10,20],function(v,k){'use strict';good=good && this===receiver && arguments.length===2;return v+k;},receiver);var result=good+':'+a.join(',');`],
  ['mapper sloppy receiver uses global for null', `var good=true,a=Array.from([1,2],function(v,k){good=good && this===globalThis;return v;},null);var result=good && a.length===2;`],
  ['mapper bound receiver and poisoned call member', `var receiver={v:40};function map(v,k){return this.v+v+k;}var f=map.bind(receiver);f.call=function(){throw 'call';};var result=Array.from([2],f,{v:0})[0];`],
  ['array-like mapper sees every index and live mutations', `var o={0:1,1:2,length:3},log='';var a=Array.from(o,function(v,k){log+=k+':'+v+';';if(k===0){delete o[1];o[2]=42;o.length=10;}return v;});var result=a.length+':'+log;`],
  ['iterable mapper observes live length', `var a=[1,2],b=Array.from(a,function(v,k){if(k===0)a.push(3);return v+k;});var result=b.join(',');`],
  ['iterator method precedes constructor and is captured once', `var log='',i=0,o={get [Symbol.iterator](){log+='G';return function(){log+='I';return {next:function(){log+='N';return {done:i===1,value:++i};}};};}};function C(){log+='C'+arguments.length;Object.defineProperty(o,Symbol.iterator,{value:function(){throw 'replacement';}});}var a=Array.from.call(C,o);var result=log+':'+a[0]+':'+a.length+':'+(a instanceof C);`],
  ['array-like length conversion precedes one-argument construction', `var log='',o={0:42,get length(){log+='L';return {valueOf:function(){log+='V';return 1.9;}};}};function C(n){log+='C'+arguments.length+':'+n;o[0]=43;}var a=Array.from.call(C,o);var result=log+':'+a[0]+':'+a.length;`],
  ['length snapshot ignores constructor mutation', `var o={0:1,1:2,length:2};function C(n){o.length=0;}var a=Array.from.call(C,o);var result=a.length+':'+a[0]+':'+a[1];`],
  ['iterable branch never reads input length', `var o={get length(){throw 'length';}};o[Symbol.iterator]=function(){return {next:function(){return {done:true};}};};var result=Array.from(o).length;`],
  ['iterator null chooses array-like branch', `var o={0:42,length:1};o[Symbol.iterator]=null;var result=Array.from(o)[0];`],
  ['noncallable iterator rejects before construction', `var calls=0,o={};o[Symbol.iterator]=1;function C(){calls++;}var result;try{Array.from.call(C,o);}catch(e){result=e.name+':'+calls;}`],
  ['iterator getter throw preserves identity before construction', `var marker={},calls=0,o={get [Symbol.iterator](){throw marker;}};function C(){calls++;}var result;try{Array.from.call(C,o);}catch(e){result=(e===marker)+':'+calls;}`],
  ['constructor failure does not call iterator', `var marker={},calls=0,o={};o[Symbol.iterator]=function(){calls++;throw 'iterator';};function C(){throw marker;}var result;try{Array.from.call(C,o);}catch(e){result=(e===marker)+':'+calls;}`],
  ['iterator call uses original primitive receiver', `var good=false;Number.prototype[Symbol.iterator]=function(){'use strict';good=this===7 && arguments.length===0;return {next:function(){return {done:true};}};};var a=Array.from(7);var result=good && a.length===0;`],
  ['iterator next is cached after constructor and acquisition', `var log='',k=0,i={get next(){log+='G';return function(){log+='N';Object.defineProperty(i,'next',{value:function(){throw 'replacement';}});return {done:k===2,value:++k};};}};var o={};o[Symbol.iterator]=function(){return i;};var result=Array.from(o).join(',')+':'+log;`],
  ['iterator done truthiness prevents reading value', `var reads=0,o={};o[Symbol.iterator]=function(){return {next:function(){return {done:{},get value(){reads++;throw 'value';}};}};};var result=Array.from(o).length+':'+reads;`],
  ['fallback creation ignores mutable global Array', `var from=Array.from;Array=function(){throw 'replacement';};var a=from.call({},[42]);var result=a.length+':'+a[0];`],
  ['nonconstructor callable receiver uses intrinsic Array', `var f=()=>{throw 'called';};var a=Array.from.call(f,{0:42,length:1});var result=Array.isArray(a)+':'+a[0];`],
  ['bound constructor preserves bound arguments', `function C(prefix,n){this.prefix=prefix;this.seen=n;this.count=arguments.length;}var B=C.bind(null,'bound'),a=Array.from.call(B,{0:42,length:1});var result=(a instanceof C)+':'+a.prefix+':'+a.seen+':'+a.count+':'+a[0];`],
  ['class constructor receives branch-specific arguments', `class C {constructor(n){this.n=n;this.count=arguments.length;}}var a=Array.from.call(C,[42]),b=Array.from.call(C,{0:7,length:1});var result=a.count+':'+typeof a.n+':'+b.count+':'+b.n+':'+a[0]+':'+b[0];`],
  ['constructor return object becomes destination', `var target={};function C(){return target;}var a=Array.from.call(C,[42]);var result=(a===target)+':'+a[0]+':'+a.length;`],
  ['mapped Arguments result updates parameter aliases', `var result=(function(a){var target=arguments;function C(){return target;}var v=Array.from.call(C,[42]);var d=Object.getOwnPropertyDescriptor(target,'0');return (v===target)+':'+a+':'+d.writable+':'+d.enumerable+':'+d.configurable;})(1);`],
  ['frozen Array length closes before extension', `var closed=0,target=[],o={};Object.defineProperty(target,'length',{writable:false});function C(){return target;}o[Symbol.iterator]=function(){return {next:function(){return {done:false,value:42};},return:function(){closed++;return {};}};};var result;try{Array.from.call(C,o);}catch(e){result=e.name+':'+closed+':'+target.length;}`],
  ['boxed String result rejects replacing virtual index', `var closed=0,target=new String('x'),o={};function C(){return target;}o[Symbol.iterator]=function(){return {next:function(){return {done:false,value:42};},return:function(){closed++;return {};}};};var result;try{Array.from.call(C,o);}catch(e){result=e.name+':'+closed+':'+target[0];}`],
  ['own definitions bypass inherited setter and readonly property', `var calls=0,p={};Object.defineProperty(p,'0',{set:function(){calls++;},configurable:true});Object.defineProperty(p,'1',{value:99,writable:false,configurable:true});function C(){}C.prototype=p;var a=Array.from.call(C,[1,2]);var result=a[0]+':'+a[1]+':'+calls+':'+a.hasOwnProperty('0')+':'+a.hasOwnProperty('1');`],
  ['configurable own accessor becomes data property', `var calls=0,target={};Object.defineProperty(target,'0',{get:function(){throw 'getter';},set:function(){calls++;},configurable:true});function C(){return target;}var a=Array.from.call(C,[42]),d=Object.getOwnPropertyDescriptor(a,'0');var result=a[0]+':'+calls+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['final length uses strict Set and inherited setter', `var log='',target=Object.create({set length(v){log+='L'+v;}});function C(){return target;}var a=Array.from.call(C,[1,2]);var result=log+':'+a.hasOwnProperty('length')+':'+a[0]+':'+a[1];`],
  ['final length setter sees completed own data properties', `var target={set length(v){this.answer=v+this[0]+this[1];}};function C(){return target;}var result=Array.from.call(C,{0:20,1:22,length:2}).answer;`],
  ['final length error does not close exhausted iterator', `var log='',marker={},target={set length(v){throw marker;}},o={};o[Symbol.iterator]=function(){return {next:function(){return {done:true};},return:function(){log+='R';return {};}};};function C(){return target;}var result;try{Array.from.call(C,o);}catch(e){result=(e===marker)+':'+log;}`],
  ['readonly final length fails even in sloppy caller', `var target={};Object.defineProperty(target,'length',{value:0});function C(){return target;}var result;try{Array.from.call(C,[]);}catch(e){result=e.name;}`],
  ['array-like mapper throw preserves original identity', `var marker={},result;try{Array.from({0:42,length:1},function(){throw marker;});}catch(e){result=e===marker;}`],
  ['array-like source getter error prevents mapper', `var marker={},calls=0,o={length:1,get 0(){throw marker;}},result;try{Array.from(o,function(){calls++;});}catch(e){result=(e===marker)+':'+calls;}`],
  ['length uses intrinsic number hint ignoring mutable Number', `var log='',o={0:42,length:{[Symbol.toPrimitive]:function(h){log+=h;return '1.9';}}};Number=function(){throw 'global';};var a=Array.from(o);var result=log+':'+a.length+':'+a[0];`],
  ['array-like ToLength clamps without wrapping at 32 bits', `var seen=0,marker={};function C(n){seen=n;throw marker;}var result;try{Array.from.call(C,{length:4294967297});}catch(e){result=(e===marker)+':'+seen;}`],
  ['array-like ToLength clamps infinity at MAX_SAFE_INTEGER', `var seen=0,marker={};function C(n){seen=n;throw marker;}var result;try{Array.from.call(C,{length:Infinity});}catch(e){result=(e===marker)+':'+seen;}`],
  ['intrinsic Array rejects excessive array-like length', `var result;try{Array.from({length:4294967296});}catch(e){result=e.name;}`],
  ['negative and NaN lengths create empty arrays', `var result=Array.from({length:-1}).length+':'+Array.from({length:-Infinity}).length+':'+Array.from({length:NaN}).length;`],
  ['mapper class counts as callable until invocation', `var log='',o={};o[Symbol.iterator]=function(){log+='I';return {next:function(){log+='N';return {done:false,value:1};},return:function(){log+='R';return {};}};};class M{}var result;try{Array.from(o,M);}catch(e){result=e.name+':'+log;}`],
  ['nested mapping retains separate iterator records', `var a=Array.from([1,2],function(x){return Array.from('ab',function(y,k){return x+y+k;}).join(',');});var result=a.join(';');`],
  ['getters mapper and length setter can yield', `var k=0,target={set length(v){for(var n=0;n<1500;n++){}this.total=v;}},o={get [Symbol.iterator](){for(var n=0;n<1500;n++){}return function(){return {next:function(){for(var n=0;n<1500;n++){}return {get done(){for(var n=0;n<1500;n++){}return k===2;},get value(){return ++k;}};}};};}};function C(){for(var n=0;n<1500;n++){}return target;}var a=Array.from.call(C,o,function(x,k){for(var n=0;n<1500;n++){}return x+k;});var result=a[0]+':'+a[1]+':'+a.total;`],
];

for (const [name, next] of [
  ['next throws', 'function(){throw marker;}'],
  ['next returns primitive', 'function(){return 1;}'],
  ['done getter throws', 'function(){return {get done(){throw marker;}};}'],
  ['value getter throws', 'function(){return {done:false,get value(){throw marker;}};}'],
]) {
  cases.push([`${name} without closing`, `var closed=0,marker={},o={},i={next:${next},return:function(){closed++;return {};}};o[Symbol.iterator]=function(){return i;};var result;try{Array.from(o);}catch(e){result=(e===marker?'marker':e.name)+':'+closed;}`]);
}
for (const [name, close] of [
  ['getter throws', '{get:function(){log+=\'G\';throw closeMarker;}}'],
  ['method throws', '{value:function(){log+=\'C\';throw closeMarker;}}'],
  ['noncallable', '{get:function(){log+=\'G\';return 1;}}'],
  ['primitive result', '{value:function(){log+=\'C\';return 1;}}'],
  ['null method', '{get:function(){log+=\'G\';return null;}}'],
]) {
  cases.push([`mapper error wins when close ${name}`, `var log='',marker={},closeMarker={},o={},i={next:function(){return {done:false,value:1};}};Object.defineProperty(i,'return',${close});o[Symbol.iterator]=function(){return i;};var result;try{Array.from(o,function(){throw marker;});}catch(e){result=(e===marker)+':'+log;}`]);
}
for (const [name, setup] of [
  ['nonextensible result', 'Object.preventExtensions(target);'],
  ['nonconfigurable own index', "Object.defineProperty(target,'0',{value:99,writable:true,configurable:false});"],
]) {
  cases.push([`${name} closes on own data definition failure`, `var closed=0,target={},o={};${setup}function C(){return target;}o[Symbol.iterator]=function(){return {next:function(){return {done:false,value:42};},return:function(){closed++;throw 'secondary';}};};var result;try{Array.from.call(C,o);}catch(e){result=e.name+':'+closed;}`]);
}

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
for (const [name, source] of cases) {
  test(`JS Array.from: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, {timeout: 1000});
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), normalized(context.result));
  });
}
