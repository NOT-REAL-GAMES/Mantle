import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
// Frozen ECMA-262 edition16 §§10.4.2.3,23.1.2.5,23.1.3.2/.8/.21/.28/.31.
// Each unchanged guest is an ordinary Script in its own process/realm. These
// local regressions avoid Proxy/foreign-realm prerequisites; unchanged upstream
// selections retain those tests and their explicit capability outcomes.
const methods = [
  ['map', `a.map(function(v,k){log+='B'+k+';';return v*2;})`, `a.map(function(){throw 'callback';})`],
  ['filter', `a.filter(function(v,k){log+='B'+k+';';return v>2;})`, `a.filter(function(){throw 'callback';})`],
  ['slice', `a.slice(0,3)`, `a.slice()`],
  ['splice', `a.splice(0,3)`, `a.splice()`],
  ['concat', `a.concat()`, `a.concat()`],
];
const cases = [
  ['Array species accessor metadata is standard', `var d=Object.getOwnPropertyDescriptor(Array,Symbol.species),g=d.get,n=Object.getOwnPropertyDescriptor(g,'name'),l=Object.getOwnPropertyDescriptor(g,'length');var result=typeof g+':'+(d.set===undefined)+':'+d.enumerable+':'+d.configurable+':'+g.name+':'+g.length+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+Object.hasOwn(g,'prototype');`],
  ['Array species getter preserves every receiver without coercion', `var g=Object.getOwnPropertyDescriptor(Array,Symbol.species).get,s=Symbol('receiver'),o={get [Symbol.toPrimitive](){throw 'coerce';}};var result=(g.call(Array)===Array)+':'+(g.call(o)===o)+':'+(g.call(s)===s)+':'+(g.call(null)===null)+':'+(g.call(undefined)===undefined)+':'+(g.call(7)===7);`],
  ['Array species getter and its bound version are nonconstructors', `var g=Object.getOwnPropertyDescriptor(Array,Symbol.species).get,b=g.bind(Array),result='';try{new g();}catch(e){result+=e.name;}try{new b();}catch(e){result+=':'+e.name;}`],
  ['map and filter validate callback before species getter', `var a=[1],log='',result='';Object.defineProperty(a,'constructor',{get:function(){log+='C';throw 'constructor';}});try{a.map(null);}catch(e){result+=e.name;}try{a.filter({});}catch(e){result+=':'+e.name;}result+=':'+log;`],
  ['slice coerces both bounds before constructor and species', `var a=[1,2,3],log='',holder={};Object.defineProperty(a,'constructor',{get:function(){log+='C';return holder;}});Object.defineProperty(holder,Symbol.species,{get:function(){log+='S';return function(n){log+='N'+n;return {};};}});var start={valueOf:function(){log+='A';return 1;}},end={valueOf:function(){log+='B';return 2;}},r=a.slice(start,end);var result=log+':'+r[0]+':'+r.length;`],
  ['splice coerces start and delete count before species', `var a=[1,2,3],log='',holder={};Object.defineProperty(a,'constructor',{get:function(){log+='C';return holder;}});Object.defineProperty(holder,Symbol.species,{get:function(){log+='S';return function(n){log+='N'+n;return {};};}});var r=a.splice({valueOf:function(){log+='A';return 1;}},{valueOf:function(){log+='B';return 1;}},9);var result=log+':'+r[0]+':'+r.length+':'+a.join(',');`],
  ['map species constructor mutation observes original length but live elements', `var a=[1,2,3],log='',target={};a.constructor={[Symbol.species]:function(n){log+='N'+n+';';a.length=1;a[1]=7;return target;}};var r=a.map(function(v,k){log+='B'+k+';';return v*2;});var result=(r===target)+':'+Object.keys(r).join(',')+':'+r[0]+':'+r[1]+':'+log;`],
  ['filter species constructor can add and remove source elements', `var a=[1,,3],log='',target={};a.constructor={[Symbol.species]:function(n){log+='N'+n+';';a[1]=2;delete a[2];return target;}};var r=a.filter(function(v,k){log+='B'+k+';';return true;});var result=(r===target)+':'+Object.keys(r).join(',')+':'+r[0]+':'+r[1]+':'+log;`],
  ['slice custom result length setter runs after copied data', `var a=[1,2],log='',target={set length(v){log+='L'+v+':'+this[0]+this[1];}};a.constructor={[Symbol.species]:function(n){log+='N'+n;return target;}};var r=a.slice();var result=(r===target)+':'+log;`],
  ['splice removed-result length setter runs before source mutation', `var a=[1,2,3],log='',target={set length(v){log+='L'+v+':'+a.join(',')+':'+this[0];}};a.constructor={[Symbol.species]:function(n){return target;}};var r=a.splice(1,1,9);var result=(r===target)+':'+log+':'+a.join(',');`],
  ['splice result length failure preserves original source contents', `var a=[1,2,3],marker={},target={set length(v){throw marker;}},caught=false;a.constructor={[Symbol.species]:function(){return target;}};try{a.splice(1,1,9);}catch(e){caught=e===marker;}var result=caught+':'+a.join(',')+':'+target[0];`],
  ['concat result length setter sees all data and final holes', `var a=[1,,],log='',target={set length(v){log+='L'+v+':'+this[0]+':'+this[2];}};a.constructor={[Symbol.species]:function(n){log+='N'+n;return target;}};var r=a.concat([3,,]);var result=(r===target)+':'+Object.keys(r).join(',')+':'+log;`],
  ['concat species construction precedes receiver spreadability', `var a=[1],log='',target={};Object.defineProperty(a,'constructor',{get:function(){log+='C';return {[Symbol.species]:function(n){log+='N'+n;return target;}};}});Object.defineProperty(a,Symbol.isConcatSpreadable,{get:function(){log+='S';return true;}});var r=a.concat();var result=log+':'+r[0]+':'+r.length;`],
  ['concat observes later input spreadability mutations from earlier getter', `var b={0:'b',length:1,[Symbol.isConcatSpreadable]:false},a={length:1,[Symbol.isConcatSpreadable]:true,get 0(){b[Symbol.isConcatSpreadable]=true;return 'a';}};var r=[].concat(a,b);var result=r.length+':'+r.join(',');`],
  ['concat spreadability getter runs before length conversion and elements', `var log='',o={get [Symbol.isConcatSpreadable](){log+='S';return true;},get length(){log+='L';return {[Symbol.toPrimitive]:function(h){log+='N'+h;return 2.9;}};},get 0(){log+='A';return 20;},get 1(){log+='B';return 22;}};var r=[].concat(o);var result=r.join(',')+':'+log;`],
  ['concat truthy spreadability does not convert the flag object', `var flag={get [Symbol.toPrimitive](){throw 'coercion';}},o={0:42,length:1,[Symbol.isConcatSpreadable]:flag};var result=[].concat(o)[0];`],
  ['concat false spreadability skips throwing length and indexed getters', `var o={get length(){throw 'length';},get 0(){throw 'index';},[Symbol.isConcatSpreadable]:false};var r=[].concat(o);var result=r.length+':'+(r[0]===o);`],
  ['concat primitive arguments never inspect prototype spreadability', `var calls=0,result;Object.defineProperty(Number.prototype,Symbol.isConcatSpreadable,{get:function(){calls++;throw 'number';},configurable:true});Object.defineProperty(String.prototype,Symbol.isConcatSpreadable,{get:function(){calls++;throw 'string';},configurable:true});try{var r=[].concat(7,'ab');result=r.length+':'+r[0]+':'+r[1]+':'+calls;}finally{delete Number.prototype[Symbol.isConcatSpreadable];delete String.prototype[Symbol.isConcatSpreadable];}`],
  ['concat primitive receiver is boxed before spreadability lookup', `var calls=0,result;Object.defineProperty(String.prototype,Symbol.isConcatSpreadable,{get:function(){calls++;return true;},configurable:true});try{var r=Array.prototype.concat.call('ab');result=r.length+':'+r.join(',')+':'+calls;}finally{delete String.prototype[Symbol.isConcatSpreadable];}`],
  ['concat inherited spreadable flag preserves source receiver', `var log='',p={get [Symbol.isConcatSpreadable](){log+=(this===o);return true;}},o=Object.create(p);o[0]=42;o.length=1;var r=[].concat(o);var result=r[0]+':'+log;`],
  ['concat sparse spreadable ordinary source preserves holes and inherited indices', `var p={1:42},o=Object.create(p);o.length=3;o[Symbol.isConcatSpreadable]=true;var r=[].concat(o);var result=r.length+':'+Object.keys(r).join(',')+':'+r[1];`],
  ['concat spreadable strings preserve UTF16 code units', `var s=Object('A\uD83D\uDE00\uD800');s[Symbol.isConcatSpreadable]=true;var r=[].concat(s);var result=r.length+':'+r[1].charCodeAt(0)+':'+r[2].charCodeAt(0)+':'+r[3].charCodeAt(0);`],
  ['concat ordinary source constructor is never read', `var o={0:42,length:1,[Symbol.isConcatSpreadable]:true,get constructor(){throw 'constructor';}};var r=[].concat(o);var result=r[0];`],
  ['concat live source writes do not extend the captured length', `var log='',o={length:2,[Symbol.isConcatSpreadable]:true,get 0(){log+='A';o[1]='new';o[2]='later';o.length=3;return 'first';}};var r=[].concat(o);var result=r.length+':'+r.join(',')+':'+log;`],
  ['concat spreadability exception wins over later arguments', `var marker={},log='',a={get [Symbol.isConcatSpreadable](){log+='A';throw marker;}},b={get [Symbol.isConcatSpreadable](){log+='B';throw 'later';}},result;try{[].concat(a,b);}catch(e){result=(e===marker)+':'+log;}`],
  ['concat Symbol length throws after spreadability', `var log='',o={get [Symbol.isConcatSpreadable](){log+='S';return true;},get length(){log+='L';return Symbol('length');}},result;try{[].concat(o);}catch(e){result=e.name+':'+log;}`],
  ['concat growth rejection precedes any source index Get', `var log='',o={length:Number.MAX_SAFE_INTEGER,[Symbol.isConcatSpreadable]:true,get 0(){log+='index';throw 'index';}},result;try{[1].concat(o);}catch(e){result=e.name+':'+log;}`],
  ['concat huge spreadable length reaches first getter without dense allocation', `var marker={},log='',o={length:Number.MAX_SAFE_INTEGER,[Symbol.isConcatSpreadable]:true,get 0(){log+='G';throw marker;}},result;try{[].concat(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['concat small spreadable length first getter control', `var marker={},log='',o={length:2,[Symbol.isConcatSpreadable]:true,get 0(){log+='G';throw marker;}},result;try{[].concat(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['concat negative spreadable length normalizes to zero', `var o={length:-1,[Symbol.isConcatSpreadable]:true,get 0(){throw 'index';}};var result=[].concat(o).length;`],
  ['concat spreadability getter can yield and reenter', `var log='',o={0:42,length:1,get [Symbol.isConcatSpreadable](){for(var i=0;i<1500;i++){}log+=[1].concat([2]).join('');return true;}};var r=[].concat(o);var result=r[0]+':'+log;`],
  ['slice result length setter may reenter species creation', `var a=[1],target={set length(v){var b=[2];b.constructor={[Symbol.species]:function(){return {};}};var inner=b.slice();this.saved=inner[0]+v;}};a.constructor={[Symbol.species]:function(){return target;}};var r=a.slice();var result=r[0]+':'+r.saved;`],
];

for (const [method, expression, emptyExpression] of methods) {
  cases.push([`${method} constructs arbitrary species result once with one length argument`, `var a=[,2,3],log='',target={},C=function(n){log+='N'+n+':'+arguments.length+':'+(new.target===C)+';';return target;},holder={};Object.defineProperty(a,'constructor',{get:function(){log+='C'+(this===a)+';';return holder;}});Object.defineProperty(holder,Symbol.species,{get:function(){log+='S'+(this===holder)+';';return C;}});var r=${expression};var result=(r===target)+':'+Object.keys(r).join(',')+':'+r[0]+':'+r[1]+':'+r[2]+':'+r.length+':'+log;`]);
  cases.push([`${method} zero-length input still resolves and constructs species`, `var a=[],log='',target={};a.constructor={get [Symbol.species](){log+='S';return function(n){log+='N'+n;return target;};}};var r=${emptyExpression};var result=(r===target)+':'+Object.keys(r).join(',')+':'+log;`]);
  cases.push([`${method} no Array receiver means constructor is ignored`, `var log='',a={0:1,1:2,length:2,get constructor(){log+='C';throw 'constructor';}},r=Array.prototype.${method}.call(a${method==='map'||method==='filter'?",function(v){return v;}" : method==='splice'?",0,2" : ''});var result=Array.isArray(r)+':'+r.length+':'+log;`]);
  cases.push([`${method} nullish species falls back to intrinsic Array`, `var log='',values=[null,undefined],result='';for(var i=0;i<values.length;i++){var a=[1];a.constructor={[Symbol.species]:values[i]};var r=${expression};result+=Array.isArray(r)+':'+r.length+';';}`]);
  cases.push([`${method} absent constructor defaults while null and primitive constructors reject`, `var result='',values=[undefined,null,1,false,'x',Symbol('constructor')];for(var i=0;i<values.length;i++){var a=[1],log='';a.constructor=values[i];try{var r=${expression};result+='ok:'+Array.isArray(r)+';';}catch(e){result+=e.name+';';}}`]);
  cases.push([`${method} invalid nonnull species is TypeError without coercion`, `var result='',values=[{},1,false,'x',Symbol('species'),()=>({})];for(var i=0;i<values.length;i++){var a=[1],log='';a.constructor={[Symbol.species]:values[i]};try{${expression};result+='wrong;';}catch(e){result+=e.name+';';}}`]);
  cases.push([`${method} constructor getter throw preserves identity before element reads`, `var marker={},log='',a=[1],result;Object.defineProperty(a,'0',{get:function(){log+='G';throw 'element';}});Object.defineProperty(a,'constructor',{get:function(){log+='C';throw marker;}});try{${expression};}catch(e){result=(e===marker)+':'+log;}`]);
  cases.push([`${method} species getter throw preserves identity before constructor invocation`, `var marker={},log='',a=[1],result;a.constructor={get [Symbol.species](){log+='S';throw marker;}};try{${expression};}catch(e){result=(e===marker)+':'+log;}`]);
  cases.push([`${method} constructor throw preserves identity before callbacks and reads`, `var marker={},log='',a=[1],result;a.constructor={[Symbol.species]:function(n){log+='N'+n;throw marker;}};try{${expression};}catch(e){result=(e===marker)+':'+log;}`]);
  cases.push([`${method} defines full own data over configurable readonly result property`, `var a=[1,2,3],log='',target={};Object.defineProperty(target,'0',{value:9,writable:false,enumerable:false,configurable:true});a.constructor={[Symbol.species]:function(){return target;}};var r=${expression},d=Object.getOwnPropertyDescriptor(r,'0');var result=(r===target)+':'+d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable;`]);
  cases.push([`${method} own data creation bypasses inherited setter`, `var hits=0,p={set 0(v){hits++;throw 'setter';}},target=Object.create(p),a=[1,2,3],log='';a.constructor={[Symbol.species]:function(){return target;}};var r=${expression};var result=(r===target)+':'+Object.hasOwn(r,'0')+':'+r[0]+':'+hits;`]);
  cases.push([`${method} nonconfigurable result property rejects before later callbacks`, `var a=[1,2,3],log='',target={},result;Object.defineProperty(target,'0',{value:9,writable:true,enumerable:true,configurable:false});a.constructor={[Symbol.species]:function(){return target;}};try{${expression};}catch(e){result=e.name+':'+target[0]+':'+log;}`]);
  cases.push([`${method} nonextensible result rejects actual data creation`, `var a=[1,2,3],log='',target=Object.preventExtensions({}),result;a.constructor={[Symbol.species]:function(){return target;}};try{${expression};}catch(e){result=e.name+':'+Object.keys(target).length+':'+log;}`]);
  cases.push([`${method} frozen empty result distinguishes final length Set`, `var a=[],log='',target=Object.freeze({}),result;a.constructor={[Symbol.species]:function(){return target;}};try{var r=${emptyExpression};result='ok:'+(r===target);}catch(e){result=e.name;}`]);
  cases.push([`${method} custom readonly length is untouched only by map and filter`, `var a=[1,2,3],log='',target={},result;Object.defineProperty(target,'length',{value:77,writable:false});a.constructor={[Symbol.species]:function(){return target;}};try{var r=${expression};result='ok:'+r.length+':'+r[0];}catch(e){result=e.name+':'+target.length+':'+target[0];}`]);
  cases.push([`${method} inherited species getter and bound constructor retain receivers`, `var a=[1,2,3],log='',target={},C=function(prefix,n){log+=prefix+':'+n+':'+(new.target===C);return target;},bound=C.bind(null,'bound'),parent={get [Symbol.species](){log+='S'+(this===holder)+';';return bound;}},holder=Object.create(parent);a.constructor=holder;var r=${expression};var result=(r===target)+':'+log;`]);
  cases.push([`${method} species constructor returning a primitive retains its instance`, `var a=[1,2,3],log='',C=function(n){this.request=n;return 7;};a.constructor={[Symbol.species]:C};var r=${expression};var result=(Object.getPrototypeOf(r)===C.prototype)+':'+r.request+':'+r[0]+':'+r.length;`]);
  cases.push([`${method} yielding species getter and constructor can reenter`, `var a=[1,2,3],log='',target={};a.constructor={get [Symbol.species](){for(var i=0;i<1500;i++){}log+='S';return function(n){for(var j=0;j<1500;j++){}log+='N'+n+':'+[7].slice()[0]+';';return target;};}};var r=${expression};var result=(r===target)+':'+r[0]+':'+log;`]);
  cases.push([`${method} intrinsic symbols and default creation survive global replacement`, `var A=Array,S=Symbol,a=[1,2,3],method=A.prototype.${method},log='',result;a.constructor=undefined;try{Array=function(){throw 'Array';};Symbol=function(){throw 'Symbol';};var r=method.call(a${method==='map'||method==='filter'?",function(v){return v;}" : method==='splice'?",0,3" : ''});result=A.isArray(r)+':'+r.length+':'+r[0];}finally{Array=A;Symbol=S;}`]);
}
for (const [name, flag] of [['false','false'],['null','null'],['zero','0'],['negative zero','-0'],['empty string',"''"],['NaN','NaN'],['true','true'],['object','{}'],['nonempty string',"'yes'"],['Symbol',"Symbol('flag')"],['undefined','undefined']]) {
  cases.push([`concat ${name} spreadability uses ToBoolean or default Array brand`, `var a=[42],o={0:7,length:1};a[Symbol.isConcatSpreadable]=${flag};o[Symbol.isConcatSpreadable]=${flag};var r=[].concat(a,o);var result=r.length+':'+(r[0]===a?'array':r[0])+':'+(r[r.length-1]===o?'object':r[r.length-1]);`]);
}
for (const [method, expression] of [['map','a.map(function(v){return v;})'],['filter','a.filter(function(){return true;})']]) {
  cases.push([`${method} result need not expose or accept length`, `var a=[1],target={get length(){throw 'read length';},set length(v){throw 'write length';}};a.constructor={[Symbol.species]:function(){return target;}};var r=${expression};var result=(r===target)+':'+r[0];`]);
}


for (const [method, expression] of methods) {
  cases.push([`${method} Array subclass default species keeps exotic brand and prototype`, `class Sub extends Array {} var a=new Sub(1,2,3),log='',r=${expression};var result=Array.isArray(a)+':'+(Object.getPrototypeOf(a)===Sub.prototype)+':'+Array.isArray(r)+':'+(Object.getPrototypeOf(r)===Sub.prototype)+':'+r.length+':'+r[0];`]);
  cases.push([`${method} subclass custom species may return an ordinary object`, `var target={},log='';function Result(n){log+='N'+n;return target;}class Sub extends Array {static get [Symbol.species](){log+='S';return Result;}}var a=new Sub(1,2,3),r=${expression};var result=(r===target)+':'+r[0]+':'+r.length+':'+log;`]);
}
cases.push(['Array subclass null species selects intrinsic Array', `class Sub extends Array {static get [Symbol.species](){return null;}}var a=new Sub(1,2),r=a.map(function(v){return v;});var result=Array.isArray(r)+':'+(Object.getPrototypeOf(r)===Array.prototype)+':'+r.join(',');`]);
cases.push(['Array subclass numeric construction preserves holes and range checking', `class Sub extends Array {}var a=new Sub(3),caught=false;try{new Sub(1.5);}catch(e){caught=e instanceof RangeError;}var result=Array.isArray(a)+':'+(Object.getPrototypeOf(a)===Sub.prototype)+':'+a.length+':'+Object.keys(a).length+':'+caught;`]);
cases.push(['Array subclass explicit super keeps newTarget and returned instance', `var seen;class Sub extends Array {constructor(a,b){super(a,b);seen=new.target;this.extra=7;}}var a=new Sub(20,22);var result=(seen===Sub)+':'+Array.isArray(a)+':'+(Object.getPrototypeOf(a)===Sub.prototype)+':'+(a[0]+a[1])+':'+a.extra;`]);
cases.push(['Array subclass dynamically bound superclass preserves final prototype', `class Sub extends Array {}Object.setPrototypeOf(Sub,Array.bind(null,1,2));var a=new Sub(3);var result=Array.isArray(a)+':'+(Object.getPrototypeOf(a)===Sub.prototype)+':'+a.join(',');`]);


for (const [method, expression] of methods) {
  cases.push([`${method} custom species receives exact large sparse Array request before traversal`, `var a=[],marker={},log='',seen,result;a.length=4294967295;a.constructor={[Symbol.species]:function(n){seen=n;throw marker;}};try{${method==='slice'?'a.slice()':method==='splice'?'a.splice(0)':expression};}catch(e){result=(e===marker)+':'+seen;}`]);
}
cases.push(['species data definition replaces a configurable accessor without calling it', `var calls=0,target={},a=[42];Object.defineProperty(target,'0',{get:function(){calls++;throw 'getter';},set:function(v){calls++;throw 'setter';},configurable:true});a.constructor={[Symbol.species]:function(){return target;}};var r=a.map(function(v){return v;}),d=Object.getOwnPropertyDescriptor(r,'0');var result=d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+calls+':'+Object.hasOwn(d,'get');`]);


for (const [kind, setup, expression] of [
  ['ordinary', 'function f(a,b){}', 'f'],
  ['arrow', 'var f=(a)=>a;', 'f'],
  ['class', 'class C {constructor(a){this.value=a;}}', 'C'],
]) {
  cases.push([`${kind} function metadata retains standard descriptor attributes`, `${setup}var fmeta=${expression},n=Object.getOwnPropertyDescriptor(fmeta,'name'),l=Object.getOwnPropertyDescriptor(fmeta,'length'),p=Object.getOwnPropertyDescriptor(fmeta,'prototype');var result=n.writable+':'+n.enumerable+':'+n.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+(p?p.writable+':'+p.enumerable+':'+p.configurable:'absent');`]);
}
cases.push(['ordinary function prototype cannot become a getter or be deleted', `function f(){}var before=f.prototype,caught=false,hits=0;try{Object.defineProperty(f,'prototype',{get:function(){hits++;return {};}});}catch(e){caught=e instanceof TypeError;}var deleted=delete f.prototype,replacement={};f.prototype=replacement;var result=caught+':'+deleted+':'+hits+':'+(f.prototype===replacement)+':'+(before!==replacement);`]);

// ECMA-262 edition16 §23.1.3.2 step 5.b.ii rejects n + len only when it
// exceeds 2^53 - 1. With n=0 and len=2^53-1, steps 5.b.iv.2/3 must reach
// source Get('0') and preserve its throw before any result write. The unchanged
// Test262 arg-length-near-integer-limit.js requires this same poisoned Get.
// Node18 and Node24 instead return without the Get for this case; retain the
// exact guest and report that reference observation separately from the oracle.
const normativeCases = [
  ['concat huge spreadable length reaches first getter without dense allocation',
    cases.find(([name]) => name === 'concat huge spreadable length reaches first getter without dense allocation')[1],
    'true:G'],
];
const normativeNames = new Set(normativeCases.map(([name]) => name));

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value: value === 0 ? 0 : value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
function canonicalNumberTransport(result) {
  return result.type === 'number' && result.value === 0 ? {...result, value: 0} : result;
}
function tapSafeName(name) {
  return name.replace(/[^\x20-\x7e]/g, unit => `\\u${unit.charCodeAt(0).toString(16).padStart(4, '0')}`);
}
function referenceResult(source) {
  return spawnSync(referenceBinary, ['-e', `
    (function(){
      const source = require('node:fs').readFileSync(0, 'utf8');
      new (require('node:vm').Script)(source).runInThisContext({timeout: 2000});
      process.stdout.write(JSON.stringify({version: process.version, result: (${normalized.toString()})(globalThis.result)}));
    })();
  `], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
}
function mantleResult(source) {
  const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
  assert.equal(actual.error, undefined);
  assert.equal(actual.status, 0, actual.stdout + actual.stderr);
  return canonicalNumberTransport(JSON.parse(actual.stdout));
}
for (const [name, source] of cases) {
  if (normativeNames.has(name)) continue;
  test(`JS Array species [Node differential]: ${tapSafeName(name)}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), canonicalNumberTransport(JSON.parse(reference.stdout).result));
  });
}
for (const [name, source, expected] of normativeCases) {
  test(`JS Array species [ES2025 normative]: ${tapSafeName(name)}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
    const required = normalized(expected);
    assert.deepEqual(mantleResult(source), required);
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const observation = JSON.parse(reference.stdout);
    t.diagnostic(`Node ${observation.version} reference observation: ${JSON.stringify({required, observed: canonicalNumberTransport(observation.result)})}; ES2025 §23.1.3.2 requires the first getter throw.`);
  });
}
