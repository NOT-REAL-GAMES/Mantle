import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['mixed ordinary entries, holes and spread values', `var a=[,1,...[,3],,...'ab',,4,...[],];var result=a.length+':'+Object.keys(a).join(',')+':'+a.join('|')+':'+a.hasOwnProperty(2);`],
  ['empty spread does not add an element', `var a=[...[]],b=[...[],],c=[...[],,],d=[,,...[],,];var result=a.length+':'+b.length+':'+c.length+':'+d.length+':'+Object.keys(d).length;`],
  ['adjacent spreads preserve exact evaluation order', `var log='';function x(n){log+=n;return n;}function iter(n){var k=0,o={next:function(){log+='N'+n;return {done:k===n,value:++k};}};o[Symbol.iterator]=function(){log+='I'+n;return this;};return o;}var a=[x(0),...iter(2),x(3),...iter(1),x(4)];var result=a.join(',')+':'+log;`],
  ['nested spread stays independent', `var a=[0,...[1,...'ab'],...[[...[]],[...'cd']],5];var result=a.length+':'+a[1]+':'+a[2]+':'+a[3]+':'+a[4].length+':'+a[5].join('')+':'+a[6];`],
  ['string iteration yields Unicode code points and lone surrogates', String.raw`var a=[...'A\uD83D\uDE00\uD800\uDC00\uDFFFZ'];var result=a.length+':'+a[1].length+':'+a[2].length+':'+a[3].charCodeAt(0)+':'+a[4];`],
  ['string iterator override receives primitive source', `var receiver,args;String.prototype[Symbol.iterator]=function(){'use strict';receiver=this;args=arguments.length;return {next:function(){return {done:true};}};};var a=[...'hi'];var result=receiver+':'+args+':'+a.length;`],
  ['uses overridden Array iterator', `var a=[8,9];a[Symbol.iterator]=function(){var n=0;return {next:function(){return {done:n===2,value:++n};}};};var result=[...a].join(',');`],
  ['Array prototype inherited iterator override is observable', `Array.prototype[Symbol.iterator]=function(){var done=false;return {next:function(){var was=done;done=true;return {done:was,value:42};}};};var a=[...[1,2]];var result=a.length+':'+a[0];`],
  ['next is captured once and called with no arguments', `var reads=0,calls=0,ok=true,i={get next(){reads++;return function(){ok=ok && this===i && arguments.length===0;Object.defineProperty(i,'next',{value:function(){throw 'changed';},configurable:true});return {done:calls===2,value:++calls};};}};i[Symbol.iterator]=function(){return this;};var a=[...i];var result=ok+':'+reads+':'+calls+':'+a.join(',');`],
  ['iterator method getter is read once and method receives source', `var gets=0,calls=0,source={};Object.defineProperty(source,Symbol.iterator,{get:function(){gets++;return function(){calls++;return {next:function(){return {done:true};}};};}});var a=[...source];var result=gets+':'+calls+':'+a.length;`],
  ['done truthiness suppresses value and return getters', `var log='',i={next:function(){return {get done(){log+='D';return {};},get value(){throw 'value';}};},get return(){throw 'return';}};i[Symbol.iterator]=function(){return this;};var result=[...i,42][0]+':'+log;`],
  ['function objects are valid iterator step results', `var n=0,i={next:function(){var f=function(){};f.done=n===2;f.value=++n;return f;}};i[Symbol.iterator]=function(){return this;};var result=[...i].join(',');`],
  ['sparse Array spread visits inherited indexed getters', `var a=[1,,3],p=Object.create(Array.prototype),gets=0;Object.defineProperty(p,'1',{get:function(){gets++;return 2;}});Object.setPrototypeOf(a,p);var b=[...a];var result=b.join(',')+':'+gets+':'+b.hasOwnProperty(1);`],
  ['Array source growth and shrinkage is live', `var a=[1,2,3];Object.defineProperty(a,'0',{get:function(){a.push(4);return 1;}});var b=[...a];var c=[1,2,3];Object.defineProperty(c,'0',{get:function(){c.length=1;return 9;}});var result=b.join(',')+':'+[...c].join(',');`],
  ['literal target ignores global Array, Symbol, and push replacements', `var p=Array.prototype,s=[2,3];Array=function(){throw 'Array';};Symbol=undefined;p.push=function(){throw 'push';};var a=[1,...s,4];var result=Object.getPrototypeOf(a)===p && a.join(',')==='1,2,3,4';`],
  ['literal definitions bypass poisoned inherited setters and readonly indices', `var p=Array.prototype,s=[2,3],writes=0;Object.defineProperty(p,'0',{set:function(){writes++;},configurable:true});Object.defineProperty(p,'1',{value:99,writable:false,configurable:true});var a=[1,...s,4],d=Object.getOwnPropertyDescriptor(a,'1');delete p[0];delete p[1];var result=a.join(',')+':'+writes+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['elisions do not invoke inherited indexed setters', `var calls=0,p=Array.prototype;Object.defineProperty(p,'0',{set:function(){calls++;},configurable:true});var a=[,...[],];delete p[0];var result=a.length+':'+a.hasOwnProperty(0)+':'+calls;`],
  ['spread values are not coerced', `var v={toString:function(){throw 'string';},valueOf:function(){throw 'number';}},s=Symbol('x'),a=[...[v,s]];var result=a[0]===v && a[1]===s;`],
  ['next and value callbacks can perform nested spreads', `var k=0,log='',i={next:function(){log+=[...'xy'].join('');return {done:k===2,get value(){k++;return [...'ab'].join('')+k;}};}};i[Symbol.iterator]=function(){return this;};var result=[...i].join(',')+':'+log;`],
  ['return is not consulted on normal exhaustion', `var i={next:function(){return {done:true};},get return(){throw 'should not close';}};i[Symbol.iterator]=function(){return this;};var result=[...i,1].join(',');`],
  ['ordinary expression error after completed spread does not close', `var closed=0,marker={},i={next:function(){return {done:true};},return:function(){closed++;return {};}};i[Symbol.iterator]=function(){return this;};function bad(){throw marker;}var result;try{var a=[...i,bad()];}catch(e){result=(e===marker)+':'+closed;}`],
  ['array spread also runs inside a strict function', `function f(){'use strict';return [, ...'ab',, ...[3]];}var a=f();var result=a.length+':'+Object.keys(a).join(',')+':'+a.join('|');`],
];

for (const [phase, next] of [
  ['next throw', `function(){throw marker;}`],
  ['primitive result', `function(){return 1;}`],
  ['done getter', `function(){return {get done(){throw marker;}};}`],
  ['value getter', `function(){return {done:false,get value(){throw marker;}};}`],
]) {
  cases.push([`${phase} aborts without closing or visiting later expression`, `var marker={},later=false,closed=0,i={next:${next},get return(){closed++;return function(){closed++;return {};};}};i[Symbol.iterator]=function(){return this;};var result;try{var a=[1,...i,(later=true)];}catch(e){result=(e===marker?'marker':e.name)+':'+closed+':'+later;}`]);
}
for (const [label, operand] of [
  ['null', 'null'], ['undefined', 'undefined'], ['number', '1'], ['boolean', 'true'],
  ['plain object', '{}'], ['Symbol', "Symbol('x')"], ['array-like only', '{0:42,length:1}'],
  ['null iterator method', '{[Symbol.iterator]:null}'],
  ['noncallable iterator method', '{[Symbol.iterator]:1}'],
  ['primitive iterator', '{[Symbol.iterator]:function(){return 1;}}'],
  ['missing next', '{[Symbol.iterator]:function(){return {};}}'],
]) {
  cases.push([`${label} rejects instead of silently copying`, `var later=false,result;try{var a=[...(${operand}),(later=true)];}catch(e){result=e.name+':'+later;}`]);
}
for (const [label, definition] of [
  ['iterator getter', `Object.defineProperty(o,Symbol.iterator,{get:function(){throw marker;}});`],
  ['iterator call', `o[Symbol.iterator]=function(){throw marker;};`],
  ['next getter', `o[Symbol.iterator]=function(){return {get next(){throw marker;},get return(){closed++;throw 'return';}};};`],
]) {
  cases.push([`${label} preserves thrown identity and stops`, `var marker={},closed=0,later=false,o={},result;${definition}try{var a=[...o,(later=true)];}catch(e){result=(e===marker)+':'+closed+':'+later;}`]);
}

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
for (const [name, source] of cases) {
  test(`JS array spread: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, {timeout: 1000});
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), normalized(context.result));
  });
}
