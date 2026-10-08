import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const iterable = `function iter(n){var k=0,o={next:function(){return {done:k===n,value:++k};},return:function(){log+='R';return {};}};o[Symbol.iterator]=function(){return this;};return o;}`;
const cases = [
  ['mapped Arguments iterator descriptor', `var result=(function(){var d=Object.getOwnPropertyDescriptor(arguments,Symbol.iterator);return d.value===Array.prototype.values && d.writable && !d.enumerable && d.configurable;})();`],
  ['unmapped Arguments iterator descriptor', `var result=(function(){'use strict';var d=Object.getOwnPropertyDescriptor(arguments,Symbol.iterator);return d.value===Array.prototype.values && d.writable && !d.enumerable && d.configurable;})();`],
  ['Arguments iterator uses canonical intrinsic after replacement', `var saved=Array.prototype.values;Array.prototype.values=function(){throw 'changed';};delete Array.prototype[Symbol.iterator];var result=(function(){var sum=0;for(var x of arguments){sum+=x;}return arguments[Symbol.iterator]===saved && sum===42;})(20,22);`],
  ['Arguments iteration observes mapped aliases and live length', `var result=(function(a,b){var i=arguments[Symbol.iterator]();a=20;var first=i.next().value;arguments[1]=22;var second=i.next().value;arguments.length=1;return first+second===42 && b===22 && i.next().done;})(1,2);`],
  ['custom next is cached while return is fetched at close', `var log='',k=0;var i={get next(){log+='N';return function(){Object.defineProperty(i,'next',{value:function(){throw 'changed';}});i.return=function(){log+='new';return {};};return {done:false,value:++k};};},return:function(){log+='old';return {};}};i[Symbol.iterator]=function(){return this;};for(var x of i){log+=x;if(x===2)break;}var result=log;`],
  ['acquisition stepping and body have specified access order', `var log='',k=0,o={};Object.defineProperty(o,Symbol.iterator,{get:function(){log+='I';return function(){log+='C';return {get next(){log+='N';return function(){log+='S';return {get done(){log+='D';return k===2;},get value(){log+='V';return ++k;}};};}};};}});for(var x of o){log+='B'+x;}var result=log;`],
  ['method receiver and argument counts are exact', `var good=true,i={next:function(){good=good && this===i && arguments.length===0;return {value:1,done:false};},return:function(){good=good && this===i && arguments.length===0;return {};}};var o={};o[Symbol.iterator]=function(){good=good && this===o && arguments.length===0;return i;};for(var x of o){break;}var result=good;`],
  ['primitive iterator method receives unboxed original value', `var good=false;String.prototype[Symbol.iterator]=function(){'use strict';good=this==='x';return {next:function(){return {done:true};}};};for(var x of 'x'){}var result=good;`],
  ['done truthiness skips value read', `var reads=0,i={next:function(){return {done:{},get value(){reads++;throw 1;}};},return:function(){reads+=100;return {};}};i[Symbol.iterator]=function(){return this;};for(var x of i){reads+=1000;}var result=reads;`],
  ['missing next fails at call without close', `var log='',i={get next(){log+='N';return undefined;},return:function(){log+='R';return {};}};i[Symbol.iterator]=function(){return this;};try{for(var x of i){}}catch(e){log+=e.name;}var result=log;`],
  ['function objects are valid iterator results and close results', `var i={next:function(){var f=function(){};f.done=false;f.value=42;return f;},return:function(){return function(){};}};i[Symbol.iterator]=function(){return this;};var result;for(var x of i){result=x;break;}`],
  ['same loop continue never closes', `var log='';${iterable}for(var x of iter(3)){if(x<3)continue;log+=x;}var result=log;`],
  ['outer continue closes only inner iterator', `var log='';${iterable}outer:for(var x of iter(2)){for(var y of iter(2)){log+=x+':'+y;continue outer;}}var result=log;`],
  ['nested label break closes inside out', `var log='';function make(name){var i={next:function(){return {done:false,value:1};},return:function(){log+=name;return {};}};i[Symbol.iterator]=function(){return this;};return i;}outer:for(var x of make('A')){for(var y of make('B')){break outer;}}var result=log;`],
  ['finally overrides pending return before close', `var log='';${iterable}function f(){for(var x of iter(1)){try{return 1;}finally{log+='F';return 42;}}}var result=f()+':'+log;`],
  ['finally continue suppresses pending return and close', `var log='';${iterable}function f(){for(var x of iter(2)){try{return 1;}finally{log+=x;continue;}}return 42;}var result=f()+':'+log;`],
  ['return expression captured before close mutation', `var n=1,i={next:function(){return {done:false,value:1};},return:function(){n=9;return {};}};i[Symbol.iterator]=function(){return this;};function f(){for(var x of i){return n;}}var result=f()+':'+n;`],
  ['close failure overrides pending return', `var marker={},result;var i={next:function(){return {done:false,value:1};},return:function(){throw marker;}};i[Symbol.iterator]=function(){return this;};function f(){for(var x of i){return 1;}}try{f();}catch(e){result=e===marker;}`],
  ['close can run nested iteration without sharing state', `var log='';${iterable}var i=iter(2);i.return=function(){for(var x of iter(2)){log+='C'+x;}return {};};for(var x of i){log+='B'+x;break;}var result=log;`],
  ['nested loops can reuse the same guest iterator', `var log='';${iterable}var i=iter(4);for(var x of i){log+='O'+x;for(var y of i){log+='I'+y;break;}}var result=log;`],
  ['lexical closures survive continue and break', `var list=[];for(let x of [1,2,3]){list.push(function(){return x;});if(x===1)continue;if(x===2)break;}var result=list[0]()+':'+list[1]()+':'+typeof x;`],
  ['const targets create distinct initialized bindings', `var list=[];for(const x of [1,2,3]){list.push(function(){return x;});}var result=list[0]()+list[1]()+list[2]();`],
  ['head lexical TDZ covers RHS', `var x=[1],result;try{for(let x of x){}}catch(e){result=e.name;}`],
  ['RHS closure retains head TDZ after fresh iteration binding', `var x='outer',probe,body;for(let x of (probe=function(){return x;},[1])){body=function(){return x;};}var result;try{probe();}catch(e){result=e.name+':'+body()+':'+x;}`],
  ['loop lexical binding blocks Annex B outer var bridge', `var x=7,seen=[];for(let x of [1,2]){{function x(){return 42;}seen.push(x());}seen.push(x);}var result=x+':'+seen.join(',');`],
  ['consecutive labels share same-loop continue cleanup', `var log='';${iterable}A:B:for(let x of iter(3)){log+='O'+x;if(x===1)continue A;for(let y of iter(2)){log+='I'+y;if(x===2)continue B;break A;}}var result=log;`],
  ['assignment reference is evaluated after iterator value', `var log='',target={set x(v){log+='S'+v;}};var i={next:function(){log+='N';return {done:false,get value(){log+='V';return 42;}};},return:function(){log+='R';return {};}};i[Symbol.iterator]=function(){return this;};function object(){log+='O';return target;}function key(){log+='K';return 'x';}for(object()[key()] of i){log+='B';break;}var result=log;`],
  ['assignment target failure closes and preserves error', `var log='',marker={},i={next:function(){return {done:false,value:1};},return:function(){log+='R';return {};}};i[Symbol.iterator]=function(){return this;};function target(){throw marker;}var result;try{for(target().x of i){}}catch(e){result=(e===marker)+':'+log;}`],
  ['const outer assignment failure closes', `var log='';${iterable}const target=0;var result;try{for(target of iter(1)){}}catch(e){result=e.name+':'+log;}`],
  ['unexecuted loop still hoists var', `function f(){var before=typeof x;for(var v of []){var x=42;}return before+':'+typeof x;}var result=f();`],
  ['for-of works when global Symbol is replaced', `var a=[1,2,3];Symbol=undefined;var result=0;for(var x of a){result+=x;}`],
  ['eval completion preserves loop and finally values', `var result=eval('for(var x of [1,2,3]){try{x;break;}finally{99;}}')+':'+eval('1;for(var x of []){2;}');`],
  ['array iteration is live and visits holes via prototype', `var a=[1,,3],p=Object.create(Array.prototype);p[1]=20;Object.setPrototypeOf(a,p);var seen='';for(var x of a){seen+=x+',';if(x===1)a.push(4);}var result=seen;`],
  ['array iterator creation does not read length', `var reads=0,o={get length(){reads++;return 0;}};var i=Array.prototype.values.call(o);var before=reads;var r=i.next();var result=before+':'+reads+':'+r.done;`],
  ['keys skip indexed getter and values visit it', `var reads=0,o={length:1,get 0(){reads++;return 42;}};var a=Array.prototype.keys.call(o).next();var b=Array.prototype.values.call(o).next();var result=a.value+':'+b.value+':'+reads;`],
  ['length above 32 bits is not wrapped', `var o={0:42,length:4294967296};var r=Array.prototype.values.call(o).next();var result=r.done+':'+r.value;`],
  ['live length conversion uses numeric hint', `var log='',o={0:42,get length(){log+='L';return {[Symbol.toPrimitive]:function(h){log+=h;return 1;}};}};var r=Array.prototype.values.call(o).next();var result=r.value+':'+log;`],
  ['array exhaustion stays done after growth', `var a=[1],i=a.values();var x=i.next(),y=i.next();a.push(2);var z=i.next();var result=x.value+':'+y.done+':'+z.done+':'+(y!==z);`],
  ['array iterator reentrancy throws while getter is running', `var i,caught=false,o={get length(){try{i.next();}catch(e){caught=e.name==='TypeError';}return 1;},0:42};i=Array.prototype.values.call(o);var r=i.next();var result=caught+':'+r.value;`, 'true:42'],
  ['array getter throw completes iterator permanently', `var first=true,marker={},o={length:1,get 0(){if(first){first=false;throw marker;}return 42;}},i=Array.prototype.values.call(o),caught=false;try{i.next();}catch(e){caught=e===marker;}var result=caught+':'+i.next().done;`],
  ['array length throw completes iterator permanently', `var first=true,marker={},o={get length(){if(first){first=false;throw marker;}return 1;},0:42},i=Array.prototype.values.call(o),caught=false;try{i.next();}catch(e){caught=e===marker;}var result=caught+':'+i.next().done;`, 'true:true'],
  ['entries create fresh pairs without inherited setter', `var calls=0;Object.defineProperty(Array.prototype,'0',{set:function(){calls++;},configurable:true});var pair;try{pair=[42].entries().next().value;}finally{delete Array.prototype[0];}var d=Object.getOwnPropertyDescriptor(pair,'0');var result=pair[0]+':'+pair[1]+':'+calls+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['iterator results bypass poisoned Object prototype setters', `var calls=0,d=Object.create(null);d.set=function(){calls++;};d.configurable=true;Object.defineProperty(Object.prototype,'value',d);Object.defineProperty(Object.prototype,'done',d);var r;try{r=[42].values().next();}finally{delete Object.prototype.value;delete Object.prototype.done;}var result=r.value+':'+r.done+':'+calls+':'+r.hasOwnProperty('value')+':'+r.hasOwnProperty('done');`],
  ['string iterator preserves pairs and lone surrogates', `var s=String.fromCharCode(55296,65,55357,56832,56320,101,769),out='';for(var x of s){out+=x.length+':'+x.charCodeAt(0)+',';}var result=out;`],
  ['string creation coerces exactly once using intrinsic string hint', `var log='',o={[Symbol.toPrimitive]:function(h){log+=h;return 'ab';}};var i=String.prototype[Symbol.iterator].call(o);String=function(){throw 'global';};var a=i.next(),b=i.next(),c=i.next();var result=log+':'+a.value+b.value+':'+c.done;`],
  ['string iterator requires coercible receiver and rejects symbols', `var n=0;try{String.prototype[Symbol.iterator].call(null);}catch(e){if(e.name==='TypeError')n++;}try{String.prototype[Symbol.iterator].call(Symbol());}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
  ['array methods metadata identity and nonconstruction', `var p=Array.prototype;var result=p.values===p[Symbol.iterator] && p.values.name==='values' && p.values.length===0 && p.keys.length===0 && p.entries.length===0 && !p.propertyIsEnumerable('values');try{new p.values();result=false;}catch(e){result=result && e.name==='TypeError';}`],
  ['iterator prototypes brands and generic self-return', `var a=[1].values(),s='x'[Symbol.iterator](),ap=Object.getPrototypeOf(a),sp=Object.getPrototypeOf(s),common=Object.getPrototypeOf(ap),n=0;try{ap.next.call(sp);}catch(e){if(e.name==='TypeError')n++;}try{ap.next.call(Object.create(a));}catch(e){if(e.name==='TypeError')n++;}try{sp.next.call(ap);}catch(e){if(e.name==='TypeError')n++;}var result=Object.getPrototypeOf(sp)===common && common[Symbol.iterator].call(42)===42 && a[Symbol.iterator]()===a && n===3 && Object.prototype.toString.call(a)==='[object Array Iterator]' && Object.prototype.toString.call(s)==='[object String Iterator]';`],
  ['callbacks may yield and iterate independently', `var log='',i={next:function(){for(var n=0;n<1500;n++){}return {get done(){for(var n=0;n<1500;n++){}return false;},get value(){for(var x of [1,2]){log+=x;}return 42;}};},get return(){for(var n=0;n<1500;n++){}return function(){for(var x of 'ab'){log+=x;}return {};};}};i[Symbol.iterator]=function(){return this;};for(var x of i){log+=x;break;}var result=log;`],
];

for (const [phase, expression] of [
  ['next throw', 'function(){throw marker;}'],
  ['next primitive', 'function(){return 1;}'],
  ['done getter', 'function(){return {get done(){throw marker;}};}'],
  ['value getter', 'function(){return {done:false,get value(){throw marker;}};}'],
]) {
  cases.push([`${phase} failure does not close`, `var log='',marker={},i={next:${expression},return:function(){log+='R';return {};}};i[Symbol.iterator]=function(){return this;};try{for(var x of i){log+='B';}}catch(e){log+=(e===marker?'marker':e.name);}var result=log;`]);
}
for (const [kind, descriptor] of [
  ['throwing getter', `{get:function(){log+='G';throw closeMarker;}}`],
  ['noncallable getter', `{get:function(){log+='G';return 1;}}`],
  ['throwing call', `{value:function(){log+='C';throw closeMarker;}}`],
  ['primitive return', `{value:function(){log+='C';return 1;}}`],
  ['null return', `{get:function(){log+='G';return null;}}`],
  ['undefined return', `{get:function(){log+='G';return undefined;}}`],
]) {
  for (const completion of ['throw', 'break', 'return']) {
    const exit = completion === 'throw' ? 'throw bodyMarker;' : completion === 'return' ? 'return 42;' : 'break;';
    cases.push([`${kind} with original ${completion}`, `var log='',bodyMarker={},closeMarker={},i={next:function(){return {done:false,value:1};}};i[Symbol.iterator]=function(){return this;};Object.defineProperty(i,'return',${descriptor});function f(){for(var x of i){${exit}}return 7;}var answer;try{answer=f();}catch(e){answer=e===bodyMarker?'body':e===closeMarker?'close':e.name;}var result=answer+':'+log;`]);
  }
}

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
// ES2025 23.1.5.1 uses CreateIteratorFromClosure; 27.5.3.2 rejects executing
// iterators and 27.5.3.1 completes them on abrupt closure exit. Node 18.16.1
// disagrees in these two cases, which use normative expectations instead.
for (const [name, source, normative] of cases) {
  test(`JS iterators${normative === undefined ? '' : ' (ES2025 normative)'}: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    let expected = normative;
    if (normative === undefined) {
      const context = vm.createContext(Object.create(null));
      new vm.Script(source).runInContext(context, {timeout: 1000});
      expected = context.result;
    }
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), normalized(expected));
  });
}
