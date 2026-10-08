import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
// ECMA-262 edition 16: 20.1.2.7/.9/.14/.15 and AddEntriesFromIterable
// (24.1.1.2). Sources run unchanged in fresh ordinary Script globals. These
// cases require no Proxy, generators or foreign-realm adapter. Unsupported
// prerequisites remain present in the separate, unchanged Test262 selections.
const cases = [
  ['is distinguishes signed zero and equates NaN', `var result=Object.is(0,-0)+':'+Object.is(-0,-0)+':'+Object.is(NaN,NaN)+':'+Object.is(Infinity,Infinity)+':'+Object.is(Infinity,-Infinity);`],
  ['is compares types without coercion', `var result=Object.is(1,'1')+':'+Object.is(false,0)+':'+Object.is(null,undefined)+':'+Object.is(undefined,undefined)+':'+Object.is(null,null);`],
  ['is keeps object and symbol identity', `var a={},b={},s=Symbol('x'),t=Symbol('x');var result=Object.is(a,a)+':'+Object.is(a,b)+':'+Object.is(s,s)+':'+Object.is(s,t)+':'+Object.is(s,Object(s));`],
  ['is never invokes conversion hooks', `var a={get [Symbol.toPrimitive](){throw 'primitive';},get valueOf(){throw 'number';},get toString(){throw 'string';}};var result=Object.is(a,a)+':'+Object.is(a,1)+':'+Object.is(a,'x');`],
  ['is handles missing and extra arguments', `var count=0;var result=Object.is()+':'+Object.is(undefined)+':'+Object.is(1)+':'+Object.is(1,1,count++)+':'+count;`],
  ['is compares UTF16 units including lone surrogates', `var a=String.fromCharCode(55296),b=String.fromCharCode(55297);var result=Object.is(a,String.fromCharCode(55296))+':'+Object.is(a,b)+':'+Object.is('e\u0301','\u00E9');`],
  ['is ignores its receiver', `var receiver={get [Symbol.toPrimitive](){throw 'receiver';}};var result=Object.is.call(receiver,42,42)+':'+Object.is.call(null,0,-0);`],

  ['hasOwn distinguishes own inherited absent and undefined properties', `var p={inherited:1},o=Object.create(p);o.present=undefined;Object.defineProperty(o,'hidden',{value:2});var result=Object.hasOwn(o,'present')+':'+Object.hasOwn(o,'hidden')+':'+Object.hasOwn(o,'inherited')+':'+Object.hasOwn(o,'absent');`],
  ['hasOwn does not read a getter or setter', `var reads=0,o={get x(){reads++;throw 'get';},set y(v){throw 'set';}};var result=Object.hasOwn(o,'x')+':'+Object.hasOwn(o,'y')+':'+reads;`],
  ['hasOwn accepts null prototype and poisoned method names', `var o=Object.create(null);o.hasOwnProperty=function(){throw 'method';};o.__proto__=42;var result=Object.hasOwn(o,'hasOwnProperty')+':'+Object.hasOwn(o,'__proto__')+':'+Object.hasOwn(o,'toString');`],
  ['hasOwn rejects nullish target before key conversion', `var log='',key={toString:function(){log+='K';throw 'key';}},result='';for(var i=0;i<2;i++){try{Object.hasOwn(i?undefined:null,key);}catch(e){result+=e.name+':'+log+';';}}`],
  ['hasOwn missing target rejects before any lookup', `var result;try{Object.hasOwn();}catch(e){result=e.name;}`],
  ['hasOwn missing key means the undefined string key', `var o={undefined:42};var result=Object.hasOwn(o)+':'+Object.hasOwn({},undefined);`],
  ['hasOwn key conversion receives string hint and original receiver', `var log='',o={answer:42},key={get [Symbol.toPrimitive](){log+='G';return function(h){log+=(this===key?':self:':':bad:')+h;return 'answer';};}};var result=Object.hasOwn(o,key)+':'+log;`],
  ['hasOwn key conversion can return a Symbol without stringification', `var s=Symbol('x'),o={},key={toString:function(){return s;}};o[s]=42;var result=Object.hasOwn(o,key)+':'+Object.hasOwn(o,Symbol('x'))+':'+Object.hasOwn(o,'Symbol(x)');`],
  ['hasOwn ordinary string-hint conversion tries toString before valueOf', `var log='',key={toString:function(){log+='S';return {};},valueOf:function(){log+='V';return 'x';}};var result=Object.hasOwn({x:42},key)+':'+log;`],
  ['hasOwn observes mutation during key conversion', `var o={before:1},key={toString:function(){delete o.before;o.after=42;return 'after';}};var result=Object.hasOwn(o,key)+':'+Object.hasOwn(o,'before');`],
  ['hasOwn propagates key conversion getter exception by identity', `var marker={},key={get [Symbol.toPrimitive](){throw marker;}},result;try{Object.hasOwn({},key);}catch(e){result=e===marker;}`],
  ['hasOwn rejects object result from exotic key conversion', `var key={[Symbol.toPrimitive]:function(){return {};}},result;try{Object.hasOwn({},key);}catch(e){result=e.name;}`],
  ['hasOwn boxes primitive strings with UTF16 indices and hidden length', `var s=String.fromCharCode(55357,56832,55296);var result=Object.hasOwn(s,'0')+':'+Object.hasOwn(s,'2')+':'+Object.hasOwn(s,'3')+':'+Object.hasOwn(s,'length')+':'+Object.hasOwn(s,'charAt');`],
  ['hasOwn other primitive boxes have no own prototype members', `var result=Object.hasOwn(42,'valueOf')+':'+Object.hasOwn(false,'toString')+':'+Object.hasOwn(Symbol('x'),'description');`],
  ['hasOwn canonical property keys preserve signed zero and lone surrogates', `var s=String.fromCharCode(55296),o={0:1,'-0':2};o[s]=3;var result=Object.hasOwn(o,-0)+':'+Object.hasOwn(o,'-0')+':'+Object.hasOwn(o,s)+':'+Object.hasOwn(o,String.fromCharCode(65533));`],
  ['hasOwn returns false for holes despite inherited indices', `Array.prototype[0]=42;var result;try{var a=[,undefined];result=Object.hasOwn(a,'0')+':'+Object.hasOwn(a,'1')+':'+Object.hasOwn(a,'length');}finally{delete Array.prototype[0];}`],
  ['hasOwn key getter and conversion may yield and finally override', `var key={get [Symbol.toPrimitive](){for(var i=0;i<2000;i++){}return function(){for(var j=0;j<2000;j++){}try{return 'old';}finally{return 'answer';}};}};var result=Object.hasOwn({answer:42},key);`],
  ['hasOwn recursive conversion keeps outer target and key state', `var o={outer:42},key={toString:function(){if(!Object.hasOwn({inner:1},{toString:function(){return 'inner';}}))throw 'inner';return 'outer';}};var result=Object.hasOwn(o,key);`],

  ['descriptors includes nonenumerable data without invoking getters', `var calls=0,o={get x(){calls++;throw 'getter';}};Object.defineProperty(o,'hidden',{value:42});var ds=Object.getOwnPropertyDescriptors(o);var result=Object.keys(ds).join(',')+':'+ds.hidden.value+':'+ds.hidden.writable+':'+ds.hidden.enumerable+':'+ds.hidden.configurable+':'+calls;`],
  ['descriptors preserves getter and setter identity', `function get(){throw 'get';}function set(v){throw 'set';}var o={};Object.defineProperty(o,'x',{get:get,set:set,enumerable:true,configurable:true});var d=Object.getOwnPropertyDescriptors(o).x;var result=(d.get===get)+':'+(d.set===set)+':'+d.enumerable+':'+d.configurable+':'+Object.hasOwn(d,'value')+':'+Object.hasOwn(d,'writable');`],
  ['descriptors includes undefined accessor functions', `var o={set x(v){throw 'set';},get y(){throw 'get';}},ds=Object.getOwnPropertyDescriptors(o);var result=Object.hasOwn(ds.x,'get')+':'+typeof ds.x.get+':'+typeof ds.x.set+':'+Object.hasOwn(ds.y,'set')+':'+typeof ds.y.set;`],
  ['descriptors data fields and outer entries have ordinary attributes', `var o={x:42},ds=Object.getOwnPropertyDescriptors(o),outer=Object.getOwnPropertyDescriptor(ds,'x'),d=ds.x,fields=Object.keys(d),ok=true;for(var i=0;i<fields.length;i++){var f=Object.getOwnPropertyDescriptor(d,fields[i]);ok=ok&&f.writable&&f.enumerable&&f.configurable;}var result=fields.join(',')+':'+outer.writable+':'+outer.enumerable+':'+outer.configurable+':'+ok;`],
  ['descriptors accessor field order is get set enumerable configurable', `var d=Object.getOwnPropertyDescriptors({get x(){return 1;}}).x;var result=Object.keys(d).join(',');`],
  ['descriptors uses index string Symbol order including nonenumerable keys', `var a=Symbol('a'),b=Symbol('b'),o={};o.z=1;o[2]=2;o[a]=3;Object.defineProperty(o,'hidden',{value:4});o[1]=5;o[b]=6;var ds=Object.getOwnPropertyDescriptors(o),keys=Reflect.ownKeys(ds);var result=Object.keys(ds).join(',')+':'+(keys[4]===a)+':'+(keys[5]===b)+':'+ds[a].value+':'+ds.hidden.enumerable;`],
  ['descriptors distinguishes same-description Symbols and string keys', `var a=Symbol('x'),b=Symbol('x'),o={x:1};o[a]=20;o[b]=21;var ds=Object.getOwnPropertyDescriptors(o);var result=ds.x.value+ds[a].value+ds[b].value+':'+Object.getOwnPropertySymbols(ds).length;`],
  ['descriptors excludes inherited accessors without invoking them', `var p={get inherited(){throw 'inherited';}},o=Object.create(p);o.own=42;var ds=Object.getOwnPropertyDescriptors(o);var result=Object.keys(ds).join(',')+':'+Object.hasOwn(ds,'inherited');`],
  ['descriptors string primitive preserves virtual UTF16 and length attributes', `var s=String.fromCharCode(55357,56832,55296),ds=Object.getOwnPropertyDescriptors(s);var result=Object.keys(ds).join(',')+':'+ds[1].value.charCodeAt(0)+':'+ds[2].value.charCodeAt(0)+':'+ds[0].writable+':'+ds[0].enumerable+':'+ds[0].configurable+':'+ds.length.value+':'+ds.length.enumerable;`],
  ['descriptors boxed string combines virtual indices and custom properties', `var o=Object('x'),s=Symbol('extra');o.extra=20;o[s]=22;var ds=Object.getOwnPropertyDescriptors(o);var result=Object.keys(ds).join(',')+':'+ds.extra.value+ds[s].value+':'+ds[0].value;`],
  ['descriptors numeric boolean and Symbol primitive boxes are empty', `var result=Reflect.ownKeys(Object.getOwnPropertyDescriptors(42)).length+':'+Reflect.ownKeys(Object.getOwnPropertyDescriptors(false)).length+':'+Reflect.ownKeys(Object.getOwnPropertyDescriptors(Symbol('x'))).length;`],
  ['descriptors rejects both nullish inputs', `var result='';for(var i=0;i<2;i++){try{Object.getOwnPropertyDescriptors(i?undefined:null);}catch(e){result+=e.name+';';}}`],
  ['descriptors array holes remain absent and length is included', `var a=[,42],ds=Object.getOwnPropertyDescriptors(a);var result=Object.keys(ds).join(',')+':'+Object.hasOwn(ds,'0')+':'+ds[1].value+':'+ds.length.value+':'+ds.length.writable+':'+ds.length.enumerable+':'+ds.length.configurable;`],
  ['descriptors sees live mapped Arguments rather than original argument value', `function f(a){a=42;return Object.getOwnPropertyDescriptors(arguments)['0'].value;}var result=f(1);`],
  ['descriptors sees unmapped strict Arguments and real callee accessor', `function f(a){'use strict';a=42;var ds=Object.getOwnPropertyDescriptors(arguments),c=ds.callee;return ds[0].value+':'+c.enumerable+':'+c.configurable+':'+(c.get===c.set)+':'+typeof c.get;}var result=f(1);`],
  ['descriptors snapshots data values and preserves referenced object identity', `var value={},o={x:1,value:value},ds=Object.getOwnPropertyDescriptors(o);o.x=2;ds.x.value=3;var result=o.x+':'+ds.x.value+':'+(ds.value.value===value);`],
  ['descriptors creates a fresh ordinary result even for a null prototype source', `var o=Object.create(null);o.x=42;var a=Object.getOwnPropertyDescriptors(o),b=Object.getOwnPropertyDescriptors(o);var result=(a!==b)+':'+(Object.getPrototypeOf(a)===Object.prototype)+':'+Object.isExtensible(a)+':'+(Object.getPrototypeOf(a.x)===Object.prototype);`],
  ['descriptors treats __proto__ as own data in its result', `var o=Object.create(null);o.__proto__=42;var ds=Object.getOwnPropertyDescriptors(o),d=Object.getOwnPropertyDescriptor(ds,'__proto__');var result=(Object.getPrototypeOf(ds)===Object.prototype)+':'+d.value.value+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['descriptors bypasses inherited setters for descriptor fields and outer keys', `var o={x:42},calls=0,result;Object.defineProperty(Object.prototype,'x',{set:function(){calls++;throw 'outer';},configurable:true});Object.defineProperty(Object.prototype,'value',{set:function(){calls++;throw 'field';},configurable:true});try{var ds=Object.getOwnPropertyDescriptors(o);result=ds.x.value+':'+calls;}finally{delete Object.prototype.value;delete Object.prototype.x;}`],
  ['descriptors reads no conversion or iterator hooks', `var calls=0,o={x:42};Object.defineProperty(o,Symbol.toPrimitive,{get:function(){calls++;throw 'primitive';}});Object.defineProperty(o,Symbol.iterator,{get:function(){calls++;throw 'iterator';}});var ds=Object.getOwnPropertyDescriptors(o);var result=ds.x.value+':'+calls+':'+typeof ds[Symbol.toPrimitive].get+':'+typeof ds[Symbol.iterator].get;`],

  ['fromEntries creates ordinary own data with last duplicate value', `var o=Object.fromEntries([['x',1],['y',22],['x',20]]),d=Object.getOwnPropertyDescriptor(o,'x');var result=Object.keys(o).join(',')+':'+(o.x+o.y)+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+(Object.getPrototypeOf(o)===Object.prototype);`],
  ['fromEntries empty iterator returns fresh extensible ordinary result', `var a=Object.fromEntries([]),b=Object.fromEntries([]);var result=(a!==b)+':'+Object.keys(a).length+':'+Object.isExtensible(a)+':'+(Object.getPrototypeOf(a)===Object.prototype);`],
  ['fromEntries keeps Symbol identity and index ordering', `var a=Symbol('same'),b=Symbol('same'),o=Object.fromEntries([[a,20],['z',1],['2',2],[b,22],['1',3],['01',4]]),keys=Reflect.ownKeys(o);var result=Object.keys(o).join(',')+':'+(keys[4]===a)+':'+(keys[5]===b)+':'+(o[a]+o[b]);`],
  ['fromEntries coerces negative zero to zero while preserving lone surrogate keys', `var s=String.fromCharCode(55296),o=Object.fromEntries([[-0,20],[s,22]]);var result=o[0]+o[s]+':'+Object.keys(o)[1].charCodeAt(0)+':'+Object.hasOwn(o,'-0');`],
  ['fromEntries undefined null and missing entry fields become ordinary values', `var o=Object.fromEntries([[undefined,20],[null,22],{}]);var result=Object.keys(o).join(',')+':'+typeof o.undefined+':'+o.null;`],
  ['fromEntries entry need not be iterable or an Array', `var entry={0:'answer',1:42,get length(){throw 'length';},get [Symbol.iterator](){throw 'entry iterator';}};var result=Object.fromEntries([entry]).answer;`],
  ['fromEntries entry inherits key and value normally', `var entry=Object.create({0:'answer',get 1(){return this.extra;}});entry.extra=42;var result=Object.fromEntries([entry]).answer;`],
  ['fromEntries gets both entry fields before coercing key', `var log='',key={[Symbol.toPrimitive]:function(h){log+='K'+h;return 'answer';}},entry={get 0(){log+='0';return key;},get 1(){log+='1';return 42;}};var o=Object.fromEntries([entry]);var result=log+':'+o.answer;`],
  ['fromEntries key conversion sees mutations performed by value getter', `var log='',key={toString:function(){log+='old';return 'old';}},entry={get 0(){log+='0';return key;},get 1(){log+='1';key.toString=function(){log+='new';return 'answer';};return 42;}};var o=Object.fromEntries([entry]);var result=log+':'+o.answer+':'+Object.hasOwn(o,'old');`],
  ['fromEntries key conversion can return Symbol using string hint', `var s=Symbol('answer'),hint='',key={[Symbol.toPrimitive]:function(h){hint=h;return s;}};var o=Object.fromEntries([[key,42]]);var result=hint+':'+o[s]+':'+(Reflect.ownKeys(o)[0]===s);`],
  ['fromEntries never coerces entry values', `var value={get [Symbol.toPrimitive](){throw 'coercion';}},o=Object.fromEntries([['value',value]]);var result=o.value===value;`],
  ['fromEntries evaluates entries sequentially against live iterator state', `var i=0,log='',items={};items[Symbol.iterator]=function(){return {next:function(){log+='N'+i;return i++===0?{value:[{toString:function(){log+='K';i=2;return 'answer';}},42],done:false}:{done:true};}};};var o=Object.fromEntries(items);var result=log+':'+o.answer;`],
  ['fromEntries captures next once and uses iterator receiver with zero arguments', `var log='',i=0,iter={get next(){log+='G';return function(){log+=(this===iter&&arguments.length===0?'N':'bad');Object.defineProperty(iter,'next',{value:function(){throw 'new next';},configurable:true});return i++?{done:true}:{done:false,value:['answer',42]};};}};var items={};items[Symbol.iterator]=function(){log+=(this===items&&arguments.length===0?'I':'bad');return iter;};var result=Object.fromEntries(items).answer+':'+log;`],
  ['fromEntries truthy done avoids value and return getters', `var items={};items[Symbol.iterator]=function(){return {next:function(){return {done:{},get value(){throw 'value';}};},get return(){throw 'return';}};};var result=Object.keys(Object.fromEntries(items)).length;`],
  ['fromEntries never reads an iterable length', `var items={get length(){throw 'length';}};items[Symbol.iterator]=function(){return {next:function(){return {done:true};}};};var result=Object.keys(Object.fromEntries(items)).length;`],
  ['fromEntries primitive iterable keeps primitive receiver', `var good=false;Number.prototype[Symbol.iterator]=function(){'use strict';good=this===7;return {next:function(){return {done:true};}};};var result;try{result=Object.keys(Object.fromEntries(7)).length+':'+good;}finally{delete Number.prototype[Symbol.iterator];}`],
  ['fromEntries rejects nullish inputs', `var result='';for(var i=0;i<2;i++){try{Object.fromEntries(i?undefined:null);}catch(e){result+=e.name+';';}}`],
  ['fromEntries empty string succeeds but a character is not an entry object', `var result=Object.keys(Object.fromEntries('')).length;try{Object.fromEntries('x');}catch(e){result+=':'+e.name;}`],
  ['fromEntries rejects array-like input without an iterator', `var result;try{Object.fromEntries({0:['answer',42],length:1});}catch(e){result=e.name;}`],
  ['fromEntries bypasses inherited setter and readonly target properties', `var entries=[['x',20],['y',22]],calls=0,result;Object.defineProperty(Object.prototype,'x',{set:function(){calls++;throw 'setter';},configurable:true});Object.defineProperty(Object.prototype,'y',{value:0,writable:false,configurable:true});try{var o=Object.fromEntries(entries);result=o.x+o.y+':'+calls+':'+Object.hasOwn(o,'x')+':'+Object.hasOwn(o,'y');}finally{delete Object.prototype.x;delete Object.prototype.y;}`],
  ['fromEntries __proto__ is data without prototype mutation', `var value={},o=Object.fromEntries([['__proto__',value]]),d=Object.getOwnPropertyDescriptor(o,'__proto__');var result=(Object.getPrototypeOf(o)===Object.prototype)+':'+(d.value===value)+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['fromEntries ignores foreign this and its prototype getter', `var receiver={get prototype(){throw 'prototype';},get [Symbol.toPrimitive](){throw 'this';}},from=Object.fromEntries;var a=from.call(receiver,[['answer',42]]),b=from.call(null,[]);var result=a.answer+':'+(Object.getPrototypeOf(a)===Object.prototype)+':'+Object.keys(b).length;`],
  ['fromEntries does not use mutable Object helpers or global String', `var O=Object,S=String,from=O.fromEntries,define=O.defineProperty,assign=O.assign,create=O.create,result;function poison(){throw 'global helper';}try{O.defineProperty=poison;O.assign=poison;O.create=poison;Object=poison;String=poison;result=from([[{toString:function(){return 'answer';}},42]]).answer;}finally{Object=O;String=S;O.defineProperty=define;O.assign=assign;O.create=create;}`],
  ['fromEntries does not use Array push or map to build its result', `var push=Array.prototype.push,map=Array.prototype.map,result;function poison(){throw 'Array helper';}try{Array.prototype.push=poison;Array.prototype.map=poison;result=Object.fromEntries([['answer',42]]).answer;}finally{Array.prototype.push=push;Array.prototype.map=map;}`],
  ['fromEntries reentrancy during key conversion keeps independent results', `var key={toString:function(){var inner=Object.fromEntries([['inner',40]]);if(inner.inner!==40)throw 'inner';return 'outer';}},o=Object.fromEntries([[key,42]]);var result=o.outer+':'+Object.keys(o).join(',');`],
  ['fromEntries entry access and key conversion can yield', `var key={toString:function(){for(var i=0;i<2000;i++){}return 'answer';}},entry={get 0(){for(var i=0;i<2000;i++){}return key;},get 1(){for(var i=0;i<2000;i++){}return 42;}};var result=Object.fromEntries([entry]).answer;`],
  ['fromEntries value getter failure precedes key coercion', `var marker={},log='',entry={0:{toString:function(){log+='K';throw 'key';}},get 1(){log+='V';throw marker;}},items={};items[Symbol.iterator]=function(){return {next:function(){return {done:false,value:entry};},return:function(){log+='R';return {};}};};var result;try{Object.fromEntries(items);}catch(e){result=(e===marker)+':'+log;}`],
  ['fromEntries key coercion failure skips later steps and preserves destination binding', `var original={},out=original,marker={},log='',items={};items[Symbol.iterator]=function(){return {next:function(){log+='N';return {done:false,value:[{toString:function(){throw marker;}},42]};},return:function(){log+='R';return {};}};};var result;try{out=Object.fromEntries(items);}catch(e){result=(e===marker)+':'+(out===original)+':'+log;}`],
  ['fromEntries close sees iterator receiver zero arguments and can yield', `var marker={},log='',iter={next:function(){return {done:false,value:{get 0(){throw marker;}}};},return:function(){for(var i=0;i<2000;i++){}log+=(this===iter&&arguments.length===0?'R':'bad');return {};}};var items={};items[Symbol.iterator]=function(){return iter;};var result;try{Object.fromEntries(items);}catch(e){result=(e===marker)+':'+log;}`],

  ['descriptor roundtrip preserves getters symbols and hidden data', `var symbol=Symbol('x'),get=function(){return 20;},o={};Object.defineProperty(o,'x',{get:get,enumerable:true,configurable:true});Object.defineProperty(o,symbol,{value:22});var clone=Object.defineProperties({},Object.getOwnPropertyDescriptors(o));var result=clone.x+clone[symbol]+':'+Object.hasOwn(clone,symbol)+':'+Object.is(Object.getOwnPropertyDescriptor(clone,'x').get,get)+':'+Object.getOwnPropertyDescriptor(clone,symbol).enumerable;`],
  ['entries fromEntries and assign retain their distinct property semantics', `var gets=0,sets=0,source={get x(){gets++;return 42;}},target={set x(v){sets+=v;}};var data=Object.fromEntries(Object.entries(source));Object.assign(target,data);var spread={...data};var result=gets+':'+sets+':'+Object.getOwnPropertyDescriptors(data).x.value+':'+Object.hasOwn(spread,'x')+':'+Object.is(data.x,spread.x);`],
  ['getOwnPropertyDescriptors does not call the mutable singular method', `var O=Object,all=O.getOwnPropertyDescriptors,one=O.getOwnPropertyDescriptor,own=Reflect.ownKeys,result;function poison(){throw 'reflection';}try{O.getOwnPropertyDescriptor=poison;Reflect.ownKeys=poison;result=all({x:42}).x.value;}finally{O.getOwnPropertyDescriptor=one;Reflect.ownKeys=own;}`],
  ['hasOwn does not call mutable prototype hasOwnProperty', `var saved=Object.prototype.hasOwnProperty,result;Object.prototype.hasOwnProperty=function(){throw 'mutable';};try{result=Object.hasOwn({x:42},'x');}finally{Object.prototype.hasOwnProperty=saved;}`],
  ['all four ignore unused receiver conversion hooks', `var receiver={get [Symbol.toPrimitive](){throw 'receiver';}},o={x:42};var result=Object.is.call(receiver,o,o)+':'+Object.hasOwn.call(receiver,o,'x')+':'+Object.fromEntries.call(receiver,[['x',42]]).x+':'+Object.getOwnPropertyDescriptors.call(receiver,o).x.value;`],
];

for (const [name, length, validArguments] of [['is', 2, '1,1'], ['hasOwn', 2, "{},'x'"], ['fromEntries', 1, '[]'], ['getOwnPropertyDescriptors', 1, '{}']]) {
  cases.push([`${name} has standard name length and method descriptors`, `var f=Object.${name},method=Object.getOwnPropertyDescriptor(Object,'${name}'),n=Object.getOwnPropertyDescriptor(f,'name'),l=Object.getOwnPropertyDescriptor(f,'length');var result=f.name+':'+f.length+':'+(f.length===${length})+':'+method.writable+':'+method.enumerable+':'+method.configurable+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+Object.hasOwn(f,'prototype');`]);
  cases.push([`${name} is not a constructor even when bound`, `var f=Object.${name},result='';try{new f(${validArguments});}catch(e){result+=e.name;}try{var bound=f.bind(null,${validArguments});new bound();}catch(e){result+=':'+e.name;}`]);
}
for (const [name, step] of [
  ['next throws', 'function(){throw marker;}'],
  ['next returns a primitive', 'function(){return 1;}'],
  ['done getter throws', 'function(){return {get done(){throw marker;}};}'],
  ['value getter throws', 'function(){return {done:false,get value(){throw marker;}};}'],
]) {
  cases.push([`fromEntries ${name} does not close`, `var marker={},log='',iter={next:${step},get return(){log+='R';return function(){log+='C';return {};};}},items={};items[Symbol.iterator]=function(){return iter;};var result;try{Object.fromEntries(items);}catch(e){result=(e===marker?'marker':e.name)+':'+log;}`]);
}
for (const [name, setup] of [
  ['iterator getter throws', "Object.defineProperty(items,Symbol.iterator,{get:function(){throw marker;}});"],
  ['iterator is noncallable', 'items[Symbol.iterator]=1;'],
  ['iterator call throws', 'items[Symbol.iterator]=function(){throw marker;};'],
  ['iterator call returns primitive', 'items[Symbol.iterator]=function(){return 1;};'],
  ['next getter throws', "Object.defineProperty(iter,'next',{get:function(){throw marker;}});items[Symbol.iterator]=function(){return iter;};"],
  ['next is noncallable', 'iter.next=1;items[Symbol.iterator]=function(){return iter;};'],
]) {
  cases.push([`fromEntries ${name} fails without close`, `var marker={},log='',items={},iter={get return(){log+='R';return function(){return {};};}};${setup}var result;try{Object.fromEntries(items);}catch(e){result=(e===marker?'marker':e.name)+':'+log;}`]);
}
for (const [name, entry] of [
  ['primitive entry', '42'],
  ['null entry', 'null'],
  ['entry key getter throws', '{get 0(){throw marker;},get 1(){log+=\'wrong value\';throw 1;}}'],
  ['entry value getter throws', '{0:\'x\',get 1(){throw marker;}}'],
  ['entry key conversion throws', '[{[Symbol.toPrimitive]:function(){throw marker;}},42]'],
]) {
  for (const [closeName, close] of [
    ['return getter throws', '{get:function(){log+=\'G\';throw secondary;}}'],
    ['return call throws', '{value:function(){log+=\'R\';throw secondary;}}'],
    ['return is noncallable', '{get:function(){log+=\'G\';return 1;}}'],
    ['return result is primitive', '{value:function(){log+=\'R\';return 1;}}'],
    ['return is null', '{get:function(){log+=\'G\';return null;}}'],
  ]) {
    cases.push([`fromEntries ${name} keeps original throw when ${closeName}`, `var marker={},secondary={},log='',iter={next:function(){return {done:false,value:${entry}};}},items={};Object.defineProperty(iter,'return',${close});items[Symbol.iterator]=function(){return iter;};var result;try{Object.fromEntries(items);}catch(e){result=(e===marker?'marker':e===secondary?'secondary':e.name)+':'+log;}`]);
  }
}

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
function referenceResult(source) {
  return spawnSync(process.execPath, ['-e', `
    (function(){
      const source = require('node:fs').readFileSync(0, 'utf8');
      new (require('node:vm').Script)(source).runInThisContext({timeout: 2000});
      process.stdout.write(JSON.stringify((${normalized.toString()})(globalThis.result)));
    })();
  `], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
}
// Edition 16, AddEntriesFromIterable 24.1.1.2 step 2.a propagates
// ? IteratorStepValue directly. Close applies only after a successful step,
// when the entry or its processing fails (steps 2.c, 2.e, 2.g and 2.i):
// https://262.ecma-international.org/16.0/#sec-add-entries-from-iterable
// https://262.ecma-international.org/16.0/#sec-iteratorstepvalue
// The initial Node reference closes in these five cases. Keep the exact guest
// programs above and assert the normative empty return-access log explicitly;
// a throwing return alone cannot prove that no close occurred. Original source
// and observations remain in object-builtins/oracle-review and
// object-builtins/checks-compile-fix/node.log under the ignored evidence tree.
const normativeCases = [
  ['fromEntries next throws does not close', 'marker:'],
  ['fromEntries next returns a primitive does not close', 'TypeError:'],
  ['fromEntries done getter throws does not close', 'marker:'],
  ['fromEntries value getter throws does not close', 'marker:'],
  ['fromEntries next is noncallable fails without close', 'TypeError:'],
].map(([name, expected]) => {
  const matches = cases.filter(([caseName]) => caseName === name);
  assert.equal(matches.length, 1, `Expected one unchanged guest program for ${name}`);
  return [name, matches[0][1], expected];
});
const normativeNames = new Set(normativeCases.map(([name]) => name));
function mantleResult(source) {
  const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
  assert.equal(actual.error, undefined);
  assert.equal(actual.status, 0, actual.stdout + actual.stderr);
  return JSON.parse(actual.stdout);
}
for (const [name, source] of cases) {
  if (normativeNames.has(name)) continue;
  test(`JS Object builtins [Node differential]: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), JSON.parse(reference.stdout));
  });
}
for (const [name, source, expected] of normativeCases) {
  test(`JS Object builtins [ES2025 normative]: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
    const required = normalized(expected);
    assert.deepEqual(mantleResult(source), required);
    // Reference observations remain visible; they cannot select or weaken the
    // fixed conformance assertion, skip a case, or change the guest program.
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    const observed = reference.status === 0 ? JSON.parse(reference.stdout) : {exitStatus: reference.status, stderr: reference.stderr.slice(0, 500)};
    t.diagnostic(`Node ${process.version} reference observation (ES2025 assertion above): ${JSON.stringify({required, observed})}`);
  });
}
