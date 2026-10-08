import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
// Frozen ECMA-262 edition 16: RegExp.prototype properties (22.2.6),
// RegExpHasFlag (22.2.6.4.1), EscapeRegExpPattern (22.2.6.13.1), and
// the web-compatibility compile method (B.2.4.1). Every guest runs unchanged
// in an isolated ordinary Script global, without a Proxy or foreign realm.
// A third tuple item is a predeclared ES2025 normative expected value. Node18
// lacks unicodeSets and its eighth flags Get; these cases are never dropped
// or selected according to the engine's outcome. The same reference still runs
// and its observation is reported. MANTLE_JS_REFERENCE_NODE can select Node24.
const cases = [
  ['fresh instance owns only nonenumerable lastIndex', `var r=/a/g,d=Object.getOwnPropertyDescriptor(r,'lastIndex');var result=Reflect.ownKeys(r).join(',')+':'+Object.keys(r).length+':'+d.value+':'+Object.is(d.value,0)+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['constructor and literal have the same own property shape', `var a=/x/gimsy,b=new RegExp('x','ymigs');var result=Object.getOwnPropertyNames(a).join(',')+':'+Object.getOwnPropertyNames(b).join(',')+':'+a.flags+':'+b.flags+':'+Object.getOwnPropertySymbols(a).length;`],
  ['prototype is ordinary and constructor prototype is immutable', `var p=RegExp.prototype,d=Object.getOwnPropertyDescriptor(RegExp,'prototype');var result=(Object.getPrototypeOf(p)===Object.prototype)+':'+Object.hasOwn(p,'lastIndex')+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+p.source+':'+p.flags+':'+p.toString();`],
  ['prototype has no matcher for exec and compile', `var result='';try{RegExp.prototype.exec('');}catch(e){result+=e.name;}try{RegExp.prototype.compile('');}catch(e){result+=':'+e.name;}`],
  ['descriptors sees guest insertion order without intrinsic mirrors', `var r=/x/g;r.z=1;Object.defineProperty(r,'source',{value:'override',configurable:true});r.a=2;var d=Object.getOwnPropertyDescriptors(r);var result=Object.keys(d).join(',')+':'+d.source.value+':'+d.lastIndex.enumerable;`],
  ['inherited getter-only properties ignore sloppy assignments', `var r=/a/g;r.source='b';r.global=false;r.flags='i';var result=r.source+':'+r.global+':'+r.flags+':'+Reflect.ownKeys(r).join(',');`],
  ['strict inherited getter-only assignment rejects without an own property', `var r=/a/g,result='';function f(){'use strict';try{r.source='b';}catch(e){result+=e.name;}try{r.flags='i';}catch(e){result+=':'+e.name;}}f();result+=':'+r.source+':'+Object.hasOwn(r,'source')+':'+Object.hasOwn(r,'flags');`],
  ['own source and flags shadows are ordinary and removable', `var r=/a/g;Object.defineProperty(r,'source',{value:'public',writable:true,configurable:true});Object.defineProperty(r,'flags',{get:function(){return 'publicFlags';},configurable:true});var result=r.toString();r.source='changed';result+=':'+r.toString();delete r.source;delete r.flags;result+=':'+r.toString();`],
  ['flag getter reads slots while generic flags observes overrides', `var r=/a/g,globalGetter=Object.getOwnPropertyDescriptor(RegExp.prototype,'global').get;Object.defineProperty(r,'global',{value:false,configurable:true});Object.defineProperty(r,'sticky',{value:true,configurable:true});var result=globalGetter.call(r)+':'+r.global+':'+r.flags+':'+r.toString();`],
  ['getter slots are independent of mutable public source and flags', `var r=/a/g;Object.defineProperty(r,'flags',{get:function(){throw 'flags';}});Object.defineProperty(r,'source',{get:function(){throw 'source';}});var source=Object.getOwnPropertyDescriptor(RegExp.prototype,'source').get;var global=Object.getOwnPropertyDescriptor(RegExp.prototype,'global').get;var result=source.call(r)+':'+global.call(r);`],
  ['slot getter does not inspect receiver prototype', `var r=/a/i;Object.setPrototypeOf(r,null);var p=RegExp.prototype;var result=Object.getOwnPropertyDescriptor(p,'source').get.call(r)+':'+Object.getOwnPropertyDescriptor(p,'ignoreCase').get.call(r);`],
  ['matcher getters retain brand after prototype mutation', `var p=Object.create(RegExp.prototype),r=new RegExp('a','siy');Object.setPrototypeOf(r,p);var result=(Object.getPrototypeOf(r)===p)+':'+r.source+':'+r.flags+':'+r.dotAll+':'+r.ignoreCase+':'+r.sticky+':'+Reflect.ownKeys(r).join(',');`],
  ['borrowed getter ignores extra arguments without conversion', `var getter=Object.getOwnPropertyDescriptor(RegExp.prototype,'source').get,bad={get [Symbol.toPrimitive](){throw 'coercion';}};var result=getter.call(/a/,bad,bad);`],
  ['empty source displays the noncapturing empty pattern', `var a=new RegExp(''),b=/(?:)/,c=/x/;c.compile('');var result=a.source+':'+b.source+':'+c.source+':'+a.toString()+':'+c.toString();`],
  ['source escapes all literal line terminators without changing matching', `var units=[10,13,8232,8233],result='';for(var i=0;i<units.length;i++){var s=String.fromCharCode(units[i]),r=new RegExp(s),clone=new RegExp(r.source);result+=r.source+':'+r.test(s)+':'+clone.test(s)+';';}`],
  ['source preserves lone surrogate and paired UTF16 units', `var s=String.fromCharCode(55296,55357,56832,56320),r=new RegExp(s),u=r.source,result='';for(var i=0;i<u.length;i++)result+=u.charCodeAt(i)+',';result+=':'+r.test(s)+':'+new RegExp(u).test(s);`],
  ['source handles slash inside and outside character classes', String.raw`var patterns=['/','[/]','a/b','a\\/b','[\\]/]'],result='';for(var i=0;i<patterns.length;i++){var r=new RegExp(patterns[i]);result+=r.source+'|';}`],
  ['source getter agrees after constructor and compile', `var patterns=['','/','[/]',String.fromCharCode(10),String.fromCharCode(13),String.fromCharCode(8232),String.fromCharCode(8233),String.fromCharCode(55296)],r=/old/,result=true;for(var i=0;i<patterns.length;i++){r.compile(patterns[i],'i');var made=new RegExp(patterns[i],'i');result=result&&r.source===made.source&&r.toString()===made.toString();}`],
  ['source presentation is not read from mutated global helpers', `var O=Object,S=String,R=RegExp,r=new R('/'),result;function poison(){throw 'global';}try{Object=poison;String=poison;RegExp=poison;result=r.source+':'+r.toString();}finally{Object=O;String=S;RegExp=R;}`],

  ['generic flags accepts functions and boxed primitives', `var flags=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get;function f(){}f.global=true;var boxed=Object(3);boxed.ignoreCase=1;var result=flags.call(f)+':'+flags.call(boxed)+':'+flags.call(Object(Symbol('x')));`],
  ['generic flags rejects primitives before boxed prototype properties', `var getter=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get,log='',values=[undefined,null,1,false,'x',Symbol('x')],result='';Object.defineProperty(Number.prototype,'global',{get:function(){log+='G';return true;},configurable:true});try{for(var i=0;i<values.length;i++){try{getter.call(values[i]);}catch(e){result+=e.name+';';}}result+=':'+log;}finally{delete Number.prototype.global;}`],
  ['generic flags inherited accessors receive the original object', `var object=Object.create({get global(){return this===object;},get ignoreCase(){return this===object;}});var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(object);`],
  ['generic flags does not stringify or numerically coerce truthy values', `var bad={get [Symbol.toPrimitive](){throw 'primitive';},get valueOf(){throw 'valueOf';},get toString(){throw 'toString';}},o={global:bad,ignoreCase:Symbol('x'),multiline:[],dotAll:function(){},sticky:'0'};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`],
  ['generic flags applies falsiness without coercing objects', `var o={hasIndices:undefined,global:false,ignoreCase:0,multiline:-0,dotAll:NaN,unicode:'',unicodeSets:null,sticky:undefined};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`],
  ['generic flags sees changes to later properties', `var o={get global(){delete o.ignoreCase;o.multiline=true;return true;},ignoreCase:true};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`],
  ['generic flags uses later current prototypes', `var o={get global(){Object.setPrototypeOf(o,{ignoreCase:true,multiline:true});return false;}};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`],
  ['generic flags does not invoke a truthy function property', `var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call({global:function(){throw 'called';},dotAll:function(){throw 'called';}});`],
  ['generic flags can reenter while retaining the outer accumulator', `var flags=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get,log='',o={get global(){log+=flags.call({ignoreCase:true});return true;},get multiline(){log+='m';return true;}};var result=flags.call(o)+':'+log;`],
  ['generic flags getter can yield and override its return in finally', `var o={get global(){for(var i=0;i<2500;i++){}try{return false;}finally{return true;}},get sticky(){for(var j=0;j<2500;j++){}return true;}};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`],

  ['generic toString uses public source then public flags', `var log='',o={get source(){log+='S';return 'pattern';},get flags(){log+='F';return 'gi';}};var result=RegExp.prototype.toString.call(o)+':'+log;`],
  ['generic toString converts source before getting flags', `var log='',o={get source(){log+='G';return {[Symbol.toPrimitive]:function(h){log+='C'+h;Object.defineProperty(o,'flags',{value:'new',configurable:true});return 'source';}};},get flags(){log+='old';return 'old';}};var result=RegExp.prototype.toString.call(o)+':'+log;`],
  ['generic toString uses string hints and original conversion receivers', `var log='',s={[Symbol.toPrimitive]:function(h){log+=(this===s?'S':'bad')+h;return 'x';}},f={[Symbol.toPrimitive]:function(h){log+=(this===f?'F':'bad')+h;return 'i';}};var result=RegExp.prototype.toString.call({source:s,flags:f})+':'+log;`],
  ['generic toString conversion falls back from toString to valueOf', `var log='',source={toString:function(){log+='S';return {};},valueOf:function(){log+='V';return 42;}},flags={toString:function(){log+='F';return false;}};var result=RegExp.prototype.toString.call({source:source,flags:flags})+':'+log;`],
  ['generic toString accepts undefined null and numeric property values', `var result=RegExp.prototype.toString.call({})+':'+RegExp.prototype.toString.call({source:null,flags:42})+':'+RegExp.prototype.toString.call({source:-0,flags:false});`],
  ['generic toString accepts function and boxed receivers', `function f(){}f.source='function';f.flags='g';var boxed=Object('box');boxed.source='boxed';boxed.flags='';var result=RegExp.prototype.toString.call(f)+':'+RegExp.prototype.toString.call(boxed);`],
  ['generic toString rejects primitive receivers without conversion', `var values=[undefined,null,1,false,'x',Symbol('x')],result='';for(var i=0;i<values.length;i++){try{RegExp.prototype.toString.call(values[i]);}catch(e){result+=e.name+';';}}`],
  ['generic toString inherits properties with original receiver', `var o=Object.create({get source(){return this.x;},get flags(){return this.y;}});o.x='x';o.y='y';var result=RegExp.prototype.toString.call(o);`],
  ['generic toString source getter throw skips flags and conversion', `var marker={},log='',o={get source(){log+='S';throw marker;},get flags(){log+='F';return 'g';}},result;try{RegExp.prototype.toString.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['generic toString source conversion throw skips flags', `var marker={},log='',o={source:{[Symbol.toPrimitive]:function(h){log+='C'+h;throw marker;}},get flags(){log+='F';return 'g';}},result;try{RegExp.prototype.toString.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['generic toString flags getter throw follows source conversion', `var marker={},log='',o={source:{toString:function(){log+='S';return 'x';}},get flags(){log+='F';throw marker;}},result;try{RegExp.prototype.toString.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['generic toString flags conversion throw preserves identity', `var marker={},log='',o={get source(){log+='S';return 'x';},flags:{toString:function(){log+='F';throw marker;}}},result;try{RegExp.prototype.toString.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['generic toString source Symbol rejects before flags access', `var log='',result;try{RegExp.prototype.toString.call({source:Symbol('x'),get flags(){log+='F';return ''}});}catch(e){result=e.name+':'+log;}`],
  ['generic toString flags Symbol rejects after source conversion', `var log='',result;try{RegExp.prototype.toString.call({source:{toString:function(){log+='S';return 'x';}},flags:Symbol('flags')});}catch(e){result=e.name+':'+log;}`],
  ['generic toString preserves lone UTF16 without escaping arbitrary public source', `var s=String.fromCharCode(55296,47,10,56320),f=String.fromCharCode(55297);var result=RegExp.prototype.toString.call({source:s,flags:f});`],
  ['generic toString can reenter during both conversions', `var method=RegExp.prototype.toString,log='',o={source:{toString:function(){log+=method.call({source:'inner',flags:'s'});return 'outer';}},flags:{toString:function(){log+=method.call({source:'second',flags:''});return 'g';}}};var result=method.call(o)+':'+log;`],
  ['generic toString yields with intermediate strings still live', `var o={source:{toString:function(){for(var i=0;i<2500;i++){}return 'first';}},get flags(){for(var j=0;j<2500;j++){}return {toString:function(){for(var k=0;k<2500;k++){}return 'second';}};}};var result=RegExp.prototype.toString.call(o);`],
  ['generic toString uses intrinsic conversion despite poisoned globals', `var S=String,O=Object,R=RegExp,method=R.prototype.toString,result;function poison(){throw 'global';}try{String=poison;Object=poison;RegExp=poison;result=method.call({source:{toString:function(){return 'x';}},flags:{toString:function(){return 'i';}}});}finally{String=S;Object=O;RegExp=R;}`],
  ['generic toString preserves destination when callback throws', `var marker={},original={},out=original,result;try{out=RegExp.prototype.toString.call({source:'a',flags:{toString:function(){throw marker;}}});}catch(e){result=(e===marker)+':'+(out===original);}`],
  ['generic toString object conversion cannot return an object', `var result;try{RegExp.prototype.toString.call({source:{[Symbol.toPrimitive]:function(){return {};}}});}catch(e){result=e.name;}`],

  ['compile copies intrinsic pattern without reading any public properties', `var p=/b/gimsy,r=/a/,log='',names=['source','flags','global','ignoreCase','multiline','dotAll','hasIndices','unicode','unicodeSets','sticky'];for(var i=0;i<names.length;i++){Object.defineProperty(p,names[i],{get:function(){log+='property';throw 'public';},configurable:true});}Object.defineProperty(p,Symbol.match,{get:function(){log+='match';throw 'match';}});Object.defineProperty(p,Symbol.toPrimitive,{get:function(){log+='primitive';throw 'primitive';}});var result=(r.compile(p)===r)+':'+r.source+':'+r.flags+':'+r.lastIndex+':'+log;`],
  ['compile leaves receiver public overrides unchanged', `var r=/old/,sourceGet=Object.getOwnPropertyDescriptor(RegExp.prototype,'source').get,globalGet=Object.getOwnPropertyDescriptor(RegExp.prototype,'global').get;Object.defineProperty(r,'source',{value:'shadow',configurable:false});Object.defineProperty(r,'flags',{value:'custom',configurable:false});Object.defineProperty(r,'global',{value:false,configurable:false});r.compile('new','g');var result=r.source+':'+r.flags+':'+r.global+':'+sourceGet.call(r)+':'+globalGet.call(r)+':'+Object.getOwnPropertyNames(r).join(',');`],
  ['compile does not invoke target public accessors', `var log='',r=/old/;Object.defineProperty(r,'source',{get:function(){log+='S';throw 'source';}});Object.defineProperty(r,'flags',{get:function(){log+='F';throw 'flags';}});var result=(r.compile('new','i')===r)+':'+Object.getOwnPropertyDescriptor(RegExp.prototype,'source').get.call(r)+':'+log;`],
  ['compile readonly lastIndex changes slots but preserves public overrides', `var r=/old/,getter=Object.getOwnPropertyDescriptor(RegExp.prototype,'source').get;Object.defineProperty(r,'source',{value:'shadow'});Object.defineProperty(r,'lastIndex',{value:9,writable:false});var result;try{r.compile('new','i');}catch(e){result=e.name+':'+r.source+':'+getter.call(r)+':'+r.ignoreCase+':'+r.lastIndex;}`],
  ['compile validates syntax before attempting readonly lastIndex update', `var r=/old/g;Object.defineProperty(r,'lastIndex',{value:7,writable:false});var result;try{r.compile('[');}catch(e){result=e.name+':'+r.source+':'+r.flags+':'+r.lastIndex;}`],
  ['compile frozen slots can change without creating reflected properties', `var r=Object.freeze(/old/),result;try{r.compile('new','s');}catch(e){result=e.name+':'+r.source+':'+r.dotAll+':'+Object.getOwnPropertyNames(r).join(',');}`],
  ['compile nonextensible receiver needs no property creation', `var r=Object.preventExtensions(/old/);var result=(r.compile('new','y')===r)+':'+r.source+':'+r.sticky+':'+Reflect.ownKeys(r).join(',');`],
  ['compile keeps lastIndex descriptor and property order', `var r=/old/;r.z=1;Object.defineProperty(r,'global',{value:'shadow'});r.a=2;r.lastIndex=5;r.compile('new','g');var d=Object.getOwnPropertyDescriptor(r,'lastIndex');var result=Reflect.ownKeys(r).join(',')+':'+r.global+':'+d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['compile receiver brand precedes poisoned input conversion', `var log='',p={get [Symbol.toPrimitive](){log+='P';throw 'input';}},values=[null,undefined,0,RegExp.prototype,Object.create(/a/)],result='';for(var i=0;i<values.length;i++){try{RegExp.prototype.compile.call(values[i],p,p);}catch(e){result+=e.name+';';}}result+=':'+log;`],
  ['compile regexp argument rejects provided flags without reading overrides', `var p=/new/,r=/old/,log='',bad={get [Symbol.toPrimitive](){log+='flags';throw 'flags';}},result;Object.defineProperty(p,'source',{get:function(){log+='source';throw 'source';}});try{r.compile(p,bad);}catch(e){result=e.name+':'+r.source+':'+log;}`],
  ['compile source callback exception skips flags and matcher mutation', `var marker={},r=/old/g,log='',result;try{r.compile({get toString(){log+='S';throw marker;}},{toString:function(){log+='F';return 'i';}});}catch(e){result=(e===marker)+':'+log+':'+r.source+':'+r.flags;}`],
  ['compile callback reentrancy preserves each operation receiver', `var a=/old/,b=/other/;a.compile({toString:function(){b.compile('inner','s');return 'outer';}},{toString:function(){return 'i';}});var result=a.source+':'+a.flags+':'+b.source+':'+b.flags;`],
];

const getters = ['source', 'flags', 'global', 'ignoreCase', 'multiline', 'dotAll', 'hasIndices', 'unicode', 'unicodeSets', 'sticky'];
for (const property of getters) {
  const modernOnly = property === 'unicodeSets';
  const metadataExpected = `function:undefined:false:true:get ${property}:0:false:false:true:false:false:true:false`;
  cases.push([`${property} has standard accessor and getter metadata`, `var d=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}'),f=d.get,n=Object.getOwnPropertyDescriptor(f,'name'),l=Object.getOwnPropertyDescriptor(f,'length');var result=typeof d.get+':'+typeof d.set+':'+d.enumerable+':'+d.configurable+':'+f.name+':'+f.length+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+Object.hasOwn(f,'prototype');`, ...(modernOnly ? [metadataExpected] : [])]);
  const special = property === 'source' ? '(?:)' : property === 'flags' ? '' : 'undefined';
  cases.push([`${property} prototype result uses exact intrinsic identity`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get,v=f.call(RegExp.prototype);var result=typeof v==='undefined'?'undefined':v;`, ...(modernOnly ? [special] : [])]);
  if (property !== 'flags') {
    cases.push([`${property} rejects an object inheriting the prototype`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get,result;try{f.call(Object.create(RegExp.prototype));}catch(e){result=e.name;}`, ...(modernOnly ? ['TypeError'] : [])]);
    cases.push([`${property} rejects an object inheriting a real RegExp`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get,result;try{f.call(Object.create(/a/g));}catch(e){result=e.name;}`, ...(modernOnly ? ['TypeError'] : [])]);
    cases.push([`${property} rejects unbranded objects without property reads`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get,log='',o={get source(){log+='S';throw 'source';},get flags(){log+='F';throw 'flags';},get [Symbol.match](){log+='M';throw 'match';}},result;try{f.call(o);}catch(e){result=e.name+':'+log;}`, ...(modernOnly ? ['TypeError:'] : [])]);
    cases.push([`${property} rejects primitives and boxed primitives`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get,values=[null,undefined,1,'x',true,Symbol('x'),Object('x'),Object(Symbol('x'))],result='';for(var i=0;i<values.length;i++){try{f.call(values[i]);}catch(e){result+=e.name+';';}}`, ...(modernOnly ? ['TypeError;'.repeat(8)] : [])]);
    cases.push([`${property} configurable getter can be deleted and restored`, `var p=RegExp.prototype,d=Object.getOwnPropertyDescriptor(p,'${property}'),result;try{result=delete p.${property};result+=':'+Object.hasOwn(p,'${property}');}finally{Object.defineProperty(p,'${property}',d);}result+=':'+(Object.getOwnPropertyDescriptor(p,'${property}').get===d.get);`, ...(modernOnly ? ['true:false:true'] : [])]);
  }
}
for (const [property, flag] of [['global','g'],['ignoreCase','i'],['multiline','m'],['dotAll','s'],['sticky','y']]) {
  cases.push([`${property} reads true and false from admitted matcher slots`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get,a=new RegExp('a','${flag}'),b=/a/;Object.defineProperty(a,'${property}',{value:false});Object.defineProperty(b,'${property}',{value:true});var result=f.call(a)+':'+f.call(b)+':'+a.${property}+':'+b.${property};`]);
}
for (const property of ['hasIndices','unicode','unicodeSets']) {
  cases.push([`${property} is false on the currently admitted flag set`, `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'${property}').get;var result=f.call(/a/gimsy);`, ...(property === 'unicodeSets' ? [false] : [])]);
}

const flagGets = ['hasIndices','global','ignoreCase','multiline','dotAll','unicode','unicodeSets','sticky'];
const flagOrder = flagGets.join(',');
cases.push(['generic flags performs all eight Gets in edition16 order', `var names=${JSON.stringify(flagGets)},o={},log='';for(var i=0;i<names.length;i++){(function(n){Object.defineProperty(o,n,{get:function(){log+=(log?',':'')+n;return true;}});})(names[i]);}var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o)+':'+log;`, `dgimsuvy:${flagOrder}`]);
for (let index = 0; index < flagGets.length; index++) {
  const property = flagGets[index];
  cases.push([`generic flags stops immediately when ${property} getter throws`, `var names=${JSON.stringify(flagGets)},o={},log='',marker={};for(var i=0;i<names.length;i++){(function(n,index){Object.defineProperty(o,n,{get:function(){log+=(log?',':'')+n;if(index===${index})throw marker;return true;}});})(names[i],i);}var result;try{Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);}catch(e){result=(e===marker)+':'+log;}`, `true:${flagGets.slice(0,index+1).join(',')}`]);
}
cases.push(['generic flags applies ToBoolean to unicodeSets without conversion', `var o={unicodeSets:{get [Symbol.toPrimitive](){throw 'coercion';}},sticky:true};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`, 'vy']);
cases.push(['generic flags sees unicodeSets mutation performed by unicode getter', `var o={get unicode(){o.unicodeSets=true;return true;}};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o);`, 'uv']);
cases.push(['generic flags gets sticky only after a yielding unicodeSets getter', `var log='',o={get unicodeSets(){for(var i=0;i<2500;i++){}log+='V';return true;},get sticky(){log+='Y';return true;}};var result=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get.call(o)+':'+log;`, 'vy:VY']);
for (const name of ['toString','compile']) {
  const length = name === 'compile' ? 2 : 0;
  cases.push([`${name} retains standard builtin function metadata`, `var f=RegExp.prototype.${name},d=Object.getOwnPropertyDescriptor(RegExp.prototype,'${name}'),n=Object.getOwnPropertyDescriptor(f,'name'),l=Object.getOwnPropertyDescriptor(f,'length');var result=f.name+':'+(f.length===${length})+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+Object.hasOwn(f,'prototype');`]);
}
cases.push(['generic toString remains nonconstructible with usable prototype properties', `var f=RegExp.prototype.toString;f.prototype={source:'usable',flags:'i'};var result;try{new f();result='constructed';}catch(e){result=e.name;}`]);
cases.push(['generic flags getter remains nonconstructible with usable prototype properties', `var f=Object.getOwnPropertyDescriptor(RegExp.prototype,'flags').get;f.prototype={global:true};var result;try{new f();result='constructed';}catch(e){result=e.name;}`]);

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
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
  return JSON.parse(actual.stdout);
}
for (const [name, source, ...normative] of cases) {
  test(`JS RegExp properties [${normative.length ? 'ES2025 normative' : 'Node differential'}]: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
    const actual = mantleResult(source);
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    if (normative.length) {
      assert.deepEqual(actual, normalized(normative[0]));
      const observed = reference.status === 0 ? JSON.parse(reference.stdout) : {exitStatus: reference.status, stderr: reference.stderr.slice(0, 500)};
      t.diagnostic(`Reference ${referenceBinary}; fixed ES2025 expectation ${JSON.stringify(normalized(normative[0]))}; observation ${JSON.stringify(observed)}`);
    } else {
      assert.equal(reference.status, 0, reference.stdout + reference.stderr);
      assert.deepEqual(actual, JSON.parse(reference.stdout).result);
    }
  });
}

// This exact initial guest program is valid in both recorded Node18 and Node24
// references. Mantle currently rejects the intrinsic superclass declaration
// with a runtime TypeError. This guard preserves that visible limitation and
// is NOT a semantic conformance pass or an Unsupported-category assertion.
const intrinsicSubclassLimitation = "class R extends RegExp{}var r=new RegExp('a','siy');Object.setPrototypeOf(r,R.prototype);var result=(Object.getPrototypeOf(r)===R.prototype)+':'+r.source+':'+r.flags+':'+r.dotAll+':'+r.ignoreCase+':'+r.sticky+':'+Reflect.ownKeys(r).join(',');";
test('JS RegExp properties [known limitation, not semantic pass]: intrinsic subclass declaration remains rejected', {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
  const actual = spawnSync(binary, ['--stdin'], {input: intrinsicSubclassLimitation, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
  assert.equal(actual.error, undefined);
  assert.equal(actual.status, 1, actual.stdout + actual.stderr);
  const failure = JSON.parse(actual.stdout);
  assert.equal(failure.error, 'runtime');
  assert.match(failure.message, /^JavaScript TypeError: subclassing intrinsic constructors is not implemented at /);
  const reference = referenceResult(intrinsicSubclassLimitation);
  assert.equal(reference.error, undefined);
  assert.equal(reference.status, 0, reference.stdout + reference.stderr);
  const observed = JSON.parse(reference.stdout);
  assert.deepEqual(observed.result, normalized('true:a:isy:true:true:true:lastIndex'));
  t.diagnostic(`Known implementation limitation, not semantic pass: ${failure.message}; successful unchanged reference ${JSON.stringify(observed)}`);
});
