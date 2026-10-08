import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
// ECMA-262 edition 16, 13.2.5.5 and 7.3.25: one OwnPropertyKeys snapshot,
// current own descriptor per key, Get then CreateDataPropertyOrThrow. These
// ordinary Script differentials use identical authored source in both engines.
// Proxy, generators, object rest and prototype-literal syntax remain separate
// features; their unchanged upstream cases remain in the focused corpus plan.
const cases = [
  ['null and undefined are empty sources at any position', `var o={a:1,...null,...undefined,b:2,...null};var result=Object.keys(o).join(',')+':'+o.a+':'+o.b;`],
  ['number boolean and symbol primitives have no enumerable own properties', `var o={...0,...-0,...NaN,...Infinity,...true,...false,...Symbol('x')};var result=Reflect.ownKeys(o).length;`],
  ['empty string has no own enumerable properties', `var result=Reflect.ownKeys({...''}).length;`],
  ['string source uses UTF16 code units rather than iterator code points', `var source=String.fromCharCode(65,55357,56832,55296,66,56320),o={...source},s='';for(var i=0;i<6;i++){s+=(i?',':'')+o[i].charCodeAt(0);}var result=Object.keys(o).join(',')+':'+s+':'+o.hasOwnProperty('length');`],
  ['string index result descriptors are writable enumerable configurable', `var o={...'x'},d=Object.getOwnPropertyDescriptor(o,'0');o[0]='y';var result=d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+o[0]+':'+delete o[0];`],
  ['boxed string combines virtual indices with actual own keys', `var s=new String('ab'),symbol=Symbol('extra');s.extra=3;s[symbol]=4;var o={...s};var result=Object.keys(o).join(',')+':'+o[0]+o[1]+':'+o.extra+':'+o[symbol]+':'+o.hasOwnProperty('length');`],
  ['boxed primitive custom properties are copied', `var a=new Number(1),b=new Boolean(false),c=Object(Symbol('x'));a.x=10;b.y=20;c.z=12;var o={...a,...b,...c};var result=o.x+o.y+o.z;`],
  ['source inherited properties are never read', `var p={};Object.defineProperty(p,'bad',{enumerable:true,get:function(){throw 'inherited';}});var s=Object.create(p);s.good=42;var o={...s};var result=Object.keys(o).join(',')+':'+o.good+':'+o.hasOwnProperty('bad');`],
  ['nonenumerable own getter is never read', `var s={a:42};Object.defineProperty(s,'hidden',{get:function(){throw 'hidden';}});var o={...s};var result=o.a+':'+o.hasOwnProperty('hidden');`],
  ['getter receives the original source and runs once', `var count=0,s={get x(){count++;return this===s?42:0;}},o={...s};var result=o.x+':'+count;`],
  ['accessor becomes a plain fully mutable data property', `var s={get x(){return 42;},set x(v){throw 'setter';}},o={...s},d=Object.getOwnPropertyDescriptor(o,'x');var result=d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+('get' in d)+':'+('set' in d);`],
  ['setter-only source copies undefined without invoking setter', `var calls=0,s={set x(v){calls++;}},o={...s};var result=o.hasOwnProperty('x')+':'+typeof o.x+':'+calls;`],
  ['readonly nonconfigurable source data produces mutable result data', `var s={};Object.defineProperty(s,'x',{value:42,enumerable:true});var o={...s},d=Object.getOwnPropertyDescriptor(o,'x');o.x=9;var result=d.writable+':'+d.enumerable+':'+d.configurable+':'+o.x+':'+s.x;`],
  ['frozen source is not mutated', `var s=Object.freeze({x:20,y:22}),o={...s};o.x=1;delete o.y;var result=s.x+s.y+':'+Object.isFrozen(s)+':'+o.x+':'+o.hasOwnProperty('y');`],
  ['property values retain object and symbol identity without coercion', `var value={toString:function(){throw 'string';},valueOf:function(){throw 'number';}},symbol=Symbol('v'),o={...{value:value,symbol:symbol}};var result=(o.value===value)+':'+(o.symbol===symbol);`],
  ['integer strings other strings and symbols are visited in own-key order', `var log='',s={},a=Symbol('a'),b=Symbol('b');function add(k,label){Object.defineProperty(s,k,{enumerable:true,get:function(){log+=label;return label;}});}add('z','z');add('2','2');add(a,'A');add('1','1');add('01','o');add(b,'B');var o={...s},symbols=Object.getOwnPropertySymbols(o);var result=log+':'+Object.keys(o).join(',')+':'+(symbols[0]===a)+':'+(symbols[1]===b);`],
  ['array-index boundary excludes leading zeros negative zero and maximum uint32', `var s={};s['4294967295']='a';s['00']='b';s['4294967294']='c';s['-0']='d';s['0']='e';s['01']='f';var result=Object.keys({...s}).join(',');`],
  ['same-description symbols remain distinct from string names', `var a=Symbol('x'),b=Symbol('x'),s={x:1};s[a]=20;s[b]=21;var o={...s},keys=Reflect.ownKeys(o);var result=o.x+o[a]+o[b]+':'+keys.length+':'+(keys[1]===a)+':'+(keys[2]===b);`],
  ['well-known symbol keys retain identity without invoking their values', `var called=0,s={};s[Symbol.iterator]=function(){called++;throw 'iterator';};s[Symbol.toPrimitive]=function(){called++;throw 'primitive';};var o={...s};var result=(o[Symbol.iterator]===s[Symbol.iterator])+':'+(o[Symbol.toPrimitive]===s[Symbol.toPrimitive])+':'+called;`],
  ['nonenumerable symbol keys are skipped without getter calls', `var symbol=Symbol('hidden'),s={x:42};Object.defineProperty(s,symbol,{get:function(){throw 'symbol';}});var o={...s};var result=o.x+':'+Object.getOwnPropertySymbols(o).length;`],
  ['getter can delete a later captured key', `var s={get a(){delete s.b;return 1;},b:2,c:3},o={...s};var result=Object.keys(o).join(',')+':'+o.hasOwnProperty('b');`],
  ['deleted own key does not fall through to inherited getter', `var p={get b(){throw 'prototype';}},s=Object.create(p);Object.defineProperty(s,'a',{enumerable:true,get:function(){delete s.b;return 1;}});Object.defineProperty(s,'b',{value:2,enumerable:true,configurable:true});var o={...s};var result=Object.keys(o).join(',');`],
  ['getter can hide a later key by changing current enumerability', `var s={get a(){Object.defineProperty(s,'b',{enumerable:false});return 1;},b:2};var result=Object.keys({...s}).join(',');`],
  ['initially nonenumerable captured key can become enumerable', `var s={get a(){Object.defineProperty(s,'b',{enumerable:true});return 1;}};Object.defineProperty(s,'b',{value:42,configurable:true});var o={...s};var result=Object.keys(o).join(',')+':'+o.b;`],
  ['newly added keys do not extend the captured snapshot', `var symbol=Symbol('new'),s={get a(){s.b=2;s[0]=3;s[symbol]=4;return 1;}},o={...s};var result=Reflect.ownKeys(o).length+':'+Object.keys(o).join(',')+':'+Object.keys(s).join(',');`],
  ['deleting and recreating a captured key keeps snapshot visit position', `var log='',s={get a(){delete s.b;s.b=42;return 1;},b:2,get c(){log+=Object.keys(s).join(',');return 3;}},o={...s};var result=Object.keys(o).join(',')+':'+o.b+':'+log;`],
  ['later accessor replacement uses the new getter', `var log='',s={get a(){Object.defineProperty(s,'b',{enumerable:true,configurable:true,get:function(){log+='new';return 42;}});return 1;},get b(){throw 'old';}},o={...s};var result=o.b+':'+log;`],
  ['later getter replaced by data is never invoked', `var s={get a(){Object.defineProperty(s,'b',{value:42,enumerable:true,configurable:true});return 1;},get b(){throw 'old';}};var result=({...s}).b;`],
  ['earlier getter changes a later ordinary value before Get', `var s={get a(){s.b=42;return 1;},b:2};var result=({...s}).b;`],
  ['string getters can delete captured symbols and add uncaptured ones', `var a=Symbol('a'),b=Symbol('b'),s={get x(){delete s[a];s[b]=9;return 42;}};s[a]=7;var o={...s};var result=o.x+':'+Object.getOwnPropertySymbols(o).length;`],
  ['initially hidden captured symbol may become enumerable', `var symbol=Symbol('x'),s={get a(){Object.defineProperty(s,symbol,{enumerable:true});return 1;}};Object.defineProperty(s,symbol,{value:42,configurable:true});var o={...s};var result=o[symbol]+':'+(Object.getOwnPropertySymbols(o)[0]===symbol);`],
  ['symbol getter can mutate a subsequent symbol value', `var a=Symbol('a'),b=Symbol('b'),s={};Object.defineProperty(s,a,{enumerable:true,get:function(){s[b]=42;return 1;}});s[b]=2;var o={...s};var result=o[a]+':'+o[b];`],
  ['source getter can replace its prototype without copying inheritance', `var s={get a(){Object.setPrototypeOf(s,{b:99,c:100});return 1;},b:42},o={...s};var result=o.b+':'+o.hasOwnProperty('c');`],
  ['mapped Arguments property Get observes changed parameter bindings', `function f(a,b){var source=arguments;Object.defineProperty(source,'0',{enumerable:true,configurable:true,get:function(){b=42;return 1;}});var o={...source};return o[0]+':'+o[1]+':'+b+':'+o.hasOwnProperty('length');}var result=f(0,2);`],
  ['strict unmapped Arguments remains independent of parameter updates', `function f(a,b){'use strict';var source=arguments;Object.defineProperty(source,'0',{enumerable:true,configurable:true,get:function(){b=42;return 1;}});var o={...source};return o[0]+':'+o[1]+':'+b;}var result=f(0,2);`],
  ['Arguments restriction accessors are not evaluated when nonenumerable', `function f(){'use strict';var o={...arguments};return Object.keys(o).join(',')+':'+o[0]+':'+o.hasOwnProperty('callee');}var result=f(42);`],
  ['array holes length and inherited indices are not copied', `var a=[,42,,];a.extra=9;Array.prototype[0]=20;var result;try{var o={...a};result=Object.keys(o).join(',')+':'+o[1]+':'+o.extra+':'+o.hasOwnProperty('0')+':'+o.hasOwnProperty('length');}finally{delete Array.prototype[0];}`],
  ['function source exposes custom enumerable properties only', `function f(a){}f.extra=42;var o={...f};var result=Object.keys(o).join(',')+':'+o.extra+':'+o.hasOwnProperty('prototype')+':'+o.hasOwnProperty('length');`],
  ['multiple spreads and ordinary definitions preserve evaluation order', `var log='',a={get x(){log+='A';return 1;}},b={get y(){log+='B';return 2;}};function mark(v){log+=v;return v;}var o={[mark('K')]:mark('V'),...a,z:mark('Z'),...b,last:mark('L')};var result=log+':'+Object.keys(o).join(',');`],
  ['duplicate overwrite preserves first insertion position', `var o={x:0,...{a:1,x:2},b:3,...{a:4,c:5},x:6};var result=Object.keys(o).join(',')+':'+o.x+':'+o.a;`],
  ['spread replaces earlier target getter without invoking it', `var calls=0,o={get x(){calls++;throw 'target getter';},...{x:42}},d=Object.getOwnPropertyDescriptor(o,'x');var result=o.x+':'+calls+':'+('get' in d)+':'+d.writable;`],
  ['spread replaces earlier target setter without invoking it', `var calls=0,o={set x(v){calls++;},...{x:42}};var result=o.x+':'+calls;`],
  ['later accessor definition replaces copied target data', `var o={...{x:1},get x(){return 42;}},d=Object.getOwnPropertyDescriptor(o,'x');var result=o.x+':'+typeof d.get+':'+('value' in d);`],
  ['inherited setter and readonly data cannot intercept target definitions', `var writes=0,s={poisoned:20,readonlySpread:22},result;Object.defineProperty(Object.prototype,'poisoned',{set:function(){writes++;},configurable:true});Object.defineProperty(Object.prototype,'readonlySpread',{value:0,writable:false,configurable:true});try{var o={...s};result=o.poisoned+o.readonlySpread+':'+writes+':'+o.hasOwnProperty('poisoned')+':'+o.hasOwnProperty('readonlySpread');}finally{delete Object.prototype.poisoned;delete Object.prototype.readonlySpread;}`],
  ['inherited numeric setter cannot intercept copied string indices', `var writes=0,result;Object.defineProperty(Object.prototype,'0',{set:function(){writes++;},configurable:true});try{var o={...'x'};result=o[0]+':'+writes+':'+o.hasOwnProperty('0');}finally{delete Object.prototype[0];}`],
  ['own __proto__ from a source is data and does not change prototype', `var source=Object.create(null),prototype={x:42};source.__proto__=prototype;var o={...source},d=Object.getOwnPropertyDescriptor(o,'__proto__');var result=(Object.getPrototypeOf(o)===Object.prototype)+':'+(o.__proto__===prototype)+':'+o.hasOwnProperty('x')+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['computed __proto__ followed by spread remains an ordinary data key', `var a={},b={},o={['__proto__']:a,...{['__proto__']:b}};var result=(o.__proto__===b)+':'+(Object.getPrototypeOf(o)===Object.prototype)+':'+Object.keys(o).join(',');`],
  ['copied __proto__ accessor evaluates once and defines data', `var calls=0,s={};Object.defineProperty(s,'__proto__',{enumerable:true,get:function(){calls++;return null;}});var o={...s},d=Object.getOwnPropertyDescriptor(o,'__proto__');var result=(o.__proto__===null)+':'+(Object.getPrototypeOf(o)===Object.prototype)+':'+calls+':'+('get' in d);`],
  ['constructor and prototype named keys have no special treatment', `var s={constructor:20,prototype:22},o={...s};var result=o.constructor+o.prototype+':'+Object.keys(o).join(',');`],
  ['no source ToPrimitive toString or valueOf conversion is performed', `var s={x:42};Object.defineProperty(s,Symbol.toPrimitive,{value:function(){throw 'primitive';}});Object.defineProperty(s,'toString',{value:function(){throw 'string';}});Object.defineProperty(s,'valueOf',{value:function(){throw 'value';}});var result=({...s}).x;`],
  ['copying never acquires an iterator', `var s={x:42};Object.defineProperty(s,Symbol.iterator,{get:function(){throw 'iterator';}});var result=({...s}).x;`],
  ['mutable Object assign keys and reflection globals are not helper dependencies', `var O=Object,assign=O.assign,keys=O.keys,ownKeys=Reflect.ownKeys,descriptor=O.getOwnPropertyDescriptor,s={x:42},result;function poison(){throw 'mutable helper';}try{O.assign=poison;O.keys=poison;O.getOwnPropertyDescriptor=poison;Reflect.ownKeys=poison;Object=poison;result=({...s}).x;}finally{Object=O;O.assign=assign;O.keys=keys;O.getOwnPropertyDescriptor=descriptor;Reflect.ownKeys=ownKeys;}`],
  ['key snapshot is independent of poisoned Array prototype', `var push=Array.prototype.push,iterator=Array.prototype[Symbol.iterator],result;function poison(){throw 'array helper';}try{Array.prototype.push=poison;Array.prototype[Symbol.iterator]=poison;result=({...{a:20,b:22}}).a+({...{a:20,b:22}}).b;}finally{Array.prototype.push=push;Array.prototype[Symbol.iterator]=iterator;}`],
  ['nested spread in getter has independent snapshot and target', `var inner={get x(){return 20;}},outer={get a(){var o={...inner,b:22};return o.x+o.b;},z:1};var result=({...outer}).a;`],
  ['nested getter exception can be caught without corrupting outer copy', `var marker={},bad={get x(){throw marker;}},s={get a(){try{var lost={...bad};}catch(e){return e===marker?40:0;}},b:2};var o={...s};var result=o.a+o.b;`],
  ['spread getter can yield repeatedly before returning a value', `var s={get a(){for(var i=0;i<2000;i++){}return 20;},get b(){for(var i=0;i<2000;i++){}return 22;}};var o={...s};var result=o.a+o.b;`],
  ['throw prevents later keys later properties and assignment to the binding', `var marker={},later=false,visited=false,original={},o=original,s={get a(){throw marker;},get b(){visited=true;return 1;}},result;try{o={...s,z:(later=true)};}catch(e){result=(e===marker)+':'+(o===original)+':'+visited+':'+later;}`],
  ['getter finally override determines the propagated exception', `var first={},second={},source={get x(){try{throw first;}finally{throw second;}}},result;try{var o={...source};}catch(e){result=e===second;}`],
  ['caught copy failure permits a subsequent successful spread', `var marker={},s={get x(){throw marker;}},caught=false;try{var ignored={...s};}catch(e){caught=e===marker;}var o={...{x:42}};var result=caught+':'+o.x;`],
  ['evaluation of the spread source occurs only once', `var calls=0;function source(){calls++;return {x:42};}var result=({...source()}).x+':'+calls;`],
  ['reference GetValue failure prevents later properties', `var later=false,result;try{var o={...missingObjectSpreadSource,z:(later=true)};}catch(e){result=e.name+':'+later;}`],
  ['source getter may run direct eval without changing helper receiver', `var s={x:40,get y(){return eval('this.x+2');}};var result=({...s}).y;`],
  ['multiple snapshots observe mutations between spreads', `var s={x:1};function change(){s.x=2;s.y=42;return 0;}var o={...s,between:change(),...s};var result=Object.keys(o).join(',')+':'+o.x+':'+o.y;`],
  ['spread result is a fresh ordinary extensible object', `var source=Object.create(null);source.x=42;var a={...source},b={...source};var result=(a!==source)+':'+(a!==b)+':'+(Object.getPrototypeOf(a)===Object.prototype)+':'+Object.isExtensible(a);`],
];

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
for (const [name, source] of cases) {
  test(`JS object spread [Node differential]: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), JSON.parse(reference.stdout));
  });
}
