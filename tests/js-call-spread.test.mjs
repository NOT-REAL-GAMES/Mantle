import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['ordinary empty and multiple spreads retain argument positions', `function f(){return arguments.length+':'+Array.prototype.join.call(arguments,'|');}var result=f(1,...[],2,...[3,4],...[5],6);`],
  ['sparse array iteration passes own undefined arguments', `function f(){return arguments.length+':'+arguments.hasOwnProperty(0)+':'+typeof arguments[0]+':'+arguments[1]+':'+arguments.hasOwnProperty(2);}var result=f(...[,42,,]);`],
  ['string iteration combines pairs and preserves lone surrogates', `function f(){return arguments.length+':'+arguments[0].charCodeAt(0)+':'+arguments[1].length+':'+arguments[2].charCodeAt(0);}var result=f(...String.fromCharCode(55296,55357,56832,56320));`],
  ['argument values retain identity without conversion', `var value={valueOf:function(){throw 'number';},toString:function(){throw 'string';}},symbol=Symbol('x');function f(a,b){return a===value && b===symbol;}var result=f(...[value,symbol]);`],
  ['spread is exhausted before the next expression', `var log='',k=0,o={};o[Symbol.iterator]=function(){log+='I';return {next:function(){log+='N';return {get done(){log+='D';return k===2;},get value(){log+='V';return ++k;}};}};};function mark(n){log+='E'+n;return n;}function f(){log+='F';return Array.prototype.join.call(arguments,',');}var text=f(mark(0),...o,mark(3));var result=text+':'+log;`],
  ['later spreads observe mutations from earlier argument expressions', `var a=[1];function change(){a.push(2);return 9;}function f(){return Array.prototype.join.call(arguments,',');}var result=f(...a,change(),...a);`],
  ['member function and original receiver are captured before arguments', `var o={tag:40,get f(){return function(n){return this.tag+n;};}};function replace(){Object.defineProperty(o,'f',{value:function(){throw 'replacement';}});o={tag:0};return 2;}var result=o.f(...[replace()]);`],
  ['computed key and member getter precede spread acquisition', `var log='',o={get f(){log+='G';return function(){log+='F';return this===o;};}},items={};items[Symbol.iterator]=function(){log+='I';return {next:function(){log+='N';return {done:true};}};};function key(){log+='K';return 'f';}var ok=o[key()](...items);var result=ok+':'+log;`],
  ['parenthesized member call keeps receiver', `var o={x:40,f:function(n){'use strict';return this.x+n;}};var result=(((o.f)))(...[2]);`],
  ['comma call loses receiver in strict function', `var o={f:function(){'use strict';return this===undefined;}};var result=(0,o.f)(...[]);`],
  ['strict primitive method receiver is not boxed', `Number.prototype.spreadMethod=function(n){'use strict';return this===40 && n===2;};var result=(40).spreadMethod(...[2]);delete Number.prototype.spreadMethod;`],
  ['sloppy identifier call receives the actual global object', `function f(){return this===globalThis;}var result=f(...[]);`],
  ['bound calls preserve receiver and prefix order', `function f(a,b,c){return this.x+':'+a+':'+b+':'+c;}var o={x:7},g=f.bind(o,1).bind({x:0},2);var result=g(...[3]);`],
  ['arrow calls retain lexical this and arguments', `function outer(v){var f=(n)=>this.x+arguments[0]+n;return f(...[2]);}var result=outer.call({x:30},10);`],
  ['callee getter throw prevents argument effects', `var marker={},seen=false,o={get f(){throw marker;}},result;try{o.f(...(seen=true,[]));}catch(e){result=(e===marker)+':'+seen;}`],
  ['nullish callee property fails before argument effects', `var seen=false,result;try{null.f(...(seen=true,[]));}catch(e){result=e.name+':'+seen;}`],
  ['noncallable target is checked after all argument effects', `var log='',o={};o[Symbol.iterator]=function(){log+='I';return {next:function(){log+='N';return {done:true};}};};function after(){log+='A';return 1;}var result;try{null(...o,after());}catch(e){result=e.name+':'+log;}`],
  ['argument exception wins over noncallable target error', `var marker={},result;function bad(){throw marker;}try{null(...[],bad());}catch(e){result=e===marker;}`],
  ['captured next method survives replacement while iterating', `var n=0,reads=0,i={get next(){reads++;return function(){Object.defineProperty(i,'next',{value:function(){throw 'replacement';},configurable:true});return {done:n===2,value:++n};};}};i[Symbol.iterator]=function(){return this;};function f(a,b){return a+':'+b;}var result=f(...i)+':'+reads;`],
  ['truthy done avoids value access and return lookup', `var i={next:function(){return {done:{},get value(){throw 'value';}};},get return(){throw 'return';}};i[Symbol.iterator]=function(){return this;};function f(){return arguments.length;}var result=f(...i);`],
  ['iterator callbacks may build nested dynamic lists', `var k=0,i={next:function(){function add(a,b){return a+b;}return {done:k===2,get value(){return add(...[20,++k]);}};}};i[Symbol.iterator]=function(){return this;};function f(a,b){return a+b;}var result=f(...i);`],
  ['normal exhaustion does not close even when the callee throws', `var closed=0,marker={},i={next:function(){return {done:true};},get return(){closed++;throw 'return';}};i[Symbol.iterator]=function(){return this;};function f(){throw marker;}var result;try{f(...i);}catch(e){result=(e===marker)+':'+closed;}`],
  ['later ordinary error does not close an exhausted spread', `var closed=0,marker={},i={next:function(){return {done:true};},get return(){closed++;throw 'return';}};i[Symbol.iterator]=function(){return this;};function bad(){throw marker;}var called=false;function f(){called=true;}var result;try{f(...i,bad());}catch(e){result=(e===marker)+':'+closed+':'+called;}`],
  ['failed argument build can be caught and followed by another spread', `var marker={},i={next:function(){throw marker;}};i[Symbol.iterator]=function(){return this;};function f(a,b){return a+b;}var caught=false;try{f(1,...i);}catch(e){caught=e===marker;}var result=caught+':'+f(...[20,22]);`],
  ['nested argument calls keep independent storage', `function f(){return Array.prototype.join.call(arguments,',');}var result=f(0,...[f(...[1,2]),f(3,...[4])],5);`],
  ['callee and iterator callbacks may yield repeatedly', `var k=0,o={get f(){for(var n=0;n<1500;n++){}return function(a,b){for(var n=0;n<1500;n++){}return a+b;};}},i={next:function(){for(var n=0;n<1500;n++){}return {get done(){for(var n=0;n<1500;n++){}return k===2;},get value(){for(var n=0;n<1500;n++){}return ++k;}};}};i[Symbol.iterator]=function(){return this;};var result=o.f(...i);`],
  ['spread does not use mutable Array push apply or call helpers', `var savedArray=Array,savedPush=Array.prototype.push,savedApply=Function.prototype.apply,savedCall=Function.prototype.call,items=[20,22];function poison(){throw 'mutable helper';}function f(a,b){return a+b;}var result;try{savedArray.prototype.push=poison;Function.prototype.apply=poison;Function.prototype.call=poison;Array=poison;result=f(...items);}finally{Array=savedArray;savedArray.prototype.push=savedPush;Function.prototype.apply=savedApply;Function.prototype.call=savedCall;}`],
  ['fresh arguments ignore poisoned inherited numeric properties', `var writes=0,o={},k=0;o[Symbol.iterator]=function(){return {next:function(){return {done:k===2,value:++k};}};};Object.defineProperty(Object.prototype,'0',{set:function(){writes++;},configurable:true});Object.defineProperty(Object.prototype,'1',{value:99,writable:false,configurable:true});function f(){return arguments.length+':'+arguments[0]+':'+arguments[1]+':'+arguments.hasOwnProperty(0);}var result;try{result=f(...o)+':'+writes;}finally{delete Object.prototype[0];delete Object.prototype[1];}`],
  ['many dynamic arguments are not limited by the source register vector', `var n=0,o={};o[Symbol.iterator]=function(){return {next:function(){return {done:n===4096,value:n++};}};};function f(){return arguments.length+':'+arguments[0]+':'+arguments[2048]+':'+arguments[4095];}var result=f(...o);`],
  ['Array call and construction admit dense dynamic values and retain the one-number sparse rule', `function items(){var n=0,o={};o[Symbol.iterator]=function(){return {next:function(){return {done:n===3000,value:n++};}};};return o;}var a=Array(...items()),b=new Array(...items()),s=Array(...[3]),t=new Array(...[3]),u=Array(...[,]);var result=Array.isArray(a) && Array.isArray(b) && a.length===3000 && b.length===3000 && a[0]===0 && b[0]===0 && a[2999]===2999 && b[2999]===2999 && a.hasOwnProperty(1500) && b.hasOwnProperty(1500) && s.length===3 && t.length===3 && !s.hasOwnProperty(0) && !t.hasOwnProperty(2) && u.length===1 && u.hasOwnProperty(0) && u[0]===undefined;`],
  ['bound prefix plus dynamic arguments retains every position', `var k=0,o={};o[Symbol.iterator]=function(){return {next:function(){return {done:k===512,value:k++};}};};function f(){return arguments.length+':'+arguments[0]+':'+arguments[511]+':'+arguments[512]+':'+arguments[513];}var g=f.bind(null,...o);var result=g(...[20,22]);`],
  ['empty eval spread returns undefined', `var result=eval(...[])===undefined;`],
  ['nonstring direct eval preserves identity after evaluating extra arguments', `var value={},seen=0;function more(){seen++;return 1;}var result=(eval(...[value],more())===value)+':'+seen;`],
  ['all eval spreads finish before evaluating its first source', `var log='',o={};o[Symbol.iterator]=function(){log+='I';return {next:function(){log+='N';return {done:true};}};};var value=eval(...["log+='E';42"],...o);var result=value+':'+log;`],
  ['shadowed eval uses the ordinary call path', `function f(eval){return eval(...[20,22]);}var result=f(function(a,b){return a+b;});`],
  ['property eval remains indirect', `var x=42;function f(){var x=1,o={eval:eval};return o.eval(...['x']);}var result=f();`],
  ['comma eval remains indirect', `var x=42;function f(){var x=1;return (0,eval)(...['x']);}var result=f();`],
  ['new captures constructor before argument mutation', `function C(n){this.n=n;this.good=new.target===C;}var original=C;function change(){C=function(){throw 'replacement';};return 42;}var o=new C(...[change()]);var result=o.n+':'+(Object.getPrototypeOf(o)===original.prototype);`],
  ['new reads current prototype after argument evaluation', `function C(n){this.n=n;}var p={tag:1};function change(){C.prototype=p;return 42;}var o=new C(...[change()]);var result=o.n+':'+(Object.getPrototypeOf(o)===p);`],
  ['ordinary construction preserves new target and exact arguments', `function C(a,b){this.value=a+b;this.target=new.target;this.count=arguments.length;}var o=new C(...[20,22]);var result=o.value+':'+o.count+':'+(o.target===C);`],
  ['bound construction substitutes new target and preserves prefix', `function C(a,b){this.value=a+b;this.target=new.target;}var Bound=C.bind({wrong:true},20);var o=new Bound(...[22]);var result=o.value+':'+(o.target===C)+':'+(o instanceof C);`],
  ['nested bound constructors retain inner to outer prefix order', `function C(a,b,c){this.text=a+':'+b+':'+c;this.target=new.target;}var B=C.bind(null,1).bind(null,2),o=new B(...[3]);var result=o.text+':'+(o.target===C);`],
  ['class construction receives spread values', `class C{constructor(a,b){this.value=a+b;this.target=new.target;}}var o=new C(...[20,22]);var result=o.value+':'+(o.target===C);`],
  ['constructor return object wins', `var target={};function C(n){target.value=n;return target;}var o=new C(...[42]);var result=(o===target)+':'+o.value;`],
  ['nonconstructor is checked after argument effects', `var seen=false,result;try{new ((x)=>x)(...(seen=true,[]));}catch(e){result=e.name+':'+seen;}`],
  ['argument throw wins over nonconstructor error', `var marker={},result;function bad(){throw marker;}try{new ({ })(...[],bad());}catch(e){result=e===marker;}`],
  ['constructor throw after exhaustion does not close', `var marker={},closed=0,i={next:function(){return {done:true};},get return(){closed++;throw 'return';}};i[Symbol.iterator]=function(){return this;};function C(){throw marker;}var result;try{new C(...i);}catch(e){result=(e===marker)+':'+closed;}`],
  ['super spread keeps derived new target', `class B{constructor(a,b){this.value=a+b;this.target=new.target;}}class D extends B{constructor(){super(...[20,22]);}}var o=new D();var result=o.value+':'+(o.target===D)+':'+(o instanceof D);`],
  ['super constructor is captured before argument side effects', `class B{constructor(n){this.value='B'+n;this.target=new.target;}}class Other{constructor(){throw 'replacement';}}class D extends B{constructor(){super(...[change()]);}}function change(){Object.setPrototypeOf(D,Other);return 42;}var o=new D();var result=o.value+':'+(o.target===D);`],
  ['super spread in a nested arrow initializes the enclosing this', `class B{constructor(n){this.value=n;}}class D extends B{constructor(){var initialize=()=>super(...[42]);initialize();this.more=1;}}var o=new D();var result=o.value+':'+o.more;`],
  ['uninitialized this in super arguments throws before base construction', `var calls=0;class B{constructor(){calls++;}}class D extends B{constructor(){super(...[this]);}}var result;try{new D();}catch(e){result=e.name+':'+calls;}`],
  ['duplicate super invokes base before rejecting second this binding', `var calls=0;class B{constructor(n){calls++;this.value=n;}}class D extends B{constructor(){super(...[1]);try{super(...[2]);}catch(e){this.error=e.name;}}}var o=new D();var result=calls+':'+o.value+':'+o.error;`],
  ['super method captures its function and actual receiver before arguments', `class B{method(n){return this.x+n;}}class D extends B{constructor(){super();this.x=40;}method(){return super.method(...[change()]);}}function change(){B.prototype.method=function(){throw 'replacement';};return 2;}var result=new D().method();`],
  ['computed super method key precedes spread acquisition', `var log='';class B{get method(){log+='G';return function(n){log+='F';return this.x+n;};}}class D extends B{constructor(){super();this.x=40;}run(){return super[key()](...items);}}function key(){log+='K';return 'method';}var k=0,items={};items[Symbol.iterator]=function(){log+='I';return {next:function(){log+='N';return {done:k++>0,value:2};}};};var n=new D().run();var result=n+':'+log;`],
  ['implicit forwarding uses exact incoming list through multiple classes', `function make(){var k=0,o={};o[Symbol.iterator]=function(){return {next:function(){return {done:k===1024,value:k++};}};};return o;}class B{constructor(){this.value=arguments.length+':'+arguments[0]+':'+arguments[1023];this.target=new.target;}}class D extends B{}class E extends D{}var o=new E(...make());var result=o.value+':'+(o.target===E);`],
  ['explicit super arguments spread uses the own iterator', `class B{constructor(n){this.value=n;}}class D extends B{constructor(){arguments[Symbol.iterator]=function(){var k=0;return {next:function(){return {done:k++>0,value:42};}};};super(...arguments);}}var result=new D(1).value;`],
];

// These seven cases use fixed ES2025 outcomes instead of a Node oracle. The
// sources are unchanged from the initial differential run, whose seven
// reference discrepancies remain in call-spread/initial-node/node-focused.log.
// ECMA-262 edition 16, 13.3.6.1 step 6.a.i-v applies ArgumentListEvaluation
// followed by PerformEval(..., true), including a final spread argument:
// https://262.ecma-international.org/16.0/#sec-function-calls-runtime-semantics-evaluation
// V8 bug 5690 was fixed on 2026-01-20; Node 18 and the available Node 24.19.0
// still evaluate the affected final-spread form indirectly:
// https://chromium.googlesource.com/v8/v8/+/0aeec0ba5ff5211bd2ec0d57e31527a819ec6f0d
// The final case follows ClassDefinitionEvaluation step 14.a.iv: an implicit
// derived constructor forwards the internal argument List without invoking an
// Array iterator. Node 18 diverges; the available Node 24.19.0 agrees:
// https://262.ecma-international.org/16.0/#sec-runtime-semantics-classdefinitionevaluation
const normativeCases = [
  ['direct eval spread resolves and changes caller bindings', `function f(){var x=20;eval(...['x+=22']);return x;}var result=f();`, 42],
  ['parenthesized identifier eval spread is direct', `function f(){let x=42;return (eval)(...['x']);}var result=f();`, 42],
  ['strict direct eval inherits caller and preserves isolated var scope', `function f(){'use strict';var x=20;eval(...['x+=22;var hidden=1;']);return x+':'+typeof hidden+':'+eval(...['this===undefined']);}var result=f();`, '42:undefined:true'],
  ['direct eval in an arrow uses the surrounding lexical environment', `function f(){let x=40;var g=()=>eval(...['x+2']);return g();}var result=f();`, 42],
  ['direct eval keeps caller this', `function f(){return eval(...['this.x']);}var result=f.call({x:42});`, 42],
  ['captured intrinsic eval stays direct after global eval replacement', `var original=eval;function f(){var x=42;var o={},k=0;o[Symbol.iterator]=function(){eval=function(){throw 'replacement';};return {next:function(){return {done:k++>0,value:'x'};}};};return eval(...o);}var result;try{result=f();}finally{eval=original;}`, 42],
  ['implicit derived constructor forwards without Array iteration', `var original=Array.prototype[Symbol.iterator];Array.prototype[Symbol.iterator]=function(){throw 'iterator';};class B{constructor(a,b){this.value=a+b;}}class D extends B{}var result;try{result=new D(20,22).value;}finally{Array.prototype[Symbol.iterator]=original;}`, 42],
];

// Every abrupt step path must skip later arguments and must not perform
// IteratorClose. Construction and SuperCall share ArgumentListEvaluation.
for (const [kind, setup, expression] of [
  ['call', 'function target(){called=true;}', 'target(1,...items,(later=true))'],
  ['new', 'function target(){called=true;}', 'new target(1,...items,(later=true))'],
  ['super', 'class Base{constructor(){called=true;}}class Target extends Base{constructor(){super(1,...items,(later=true));}}', 'new Target()'],
]) {
  for (const [phase, next] of [
    ['next throws', `function(){throw marker;}`],
    ['next returns primitive', `function(){return 1;}`],
    ['done getter throws', `function(){return {get done(){throw marker;}};}`],
    ['value getter throws', `function(){return {done:false,get value(){throw marker;}};}`],
  ]) {
    cases.push([`${kind}: ${phase} does not close`, `var marker={},closed=0,called=false,later=false,items={};var iterator={next:${next},get return(){closed++;throw 'close';}};items[Symbol.iterator]=function(){return iterator;};${setup}var result;try{${expression};}catch(e){result=(e===marker?'marker':e.name)+':'+closed+':'+called+':'+later;}`]);
  }
  for (const [phase, initialize] of [
    ['iterator getter throws', `Object.defineProperty(items,Symbol.iterator,{get:function(){throw marker;}});`],
    ['iterator call throws', `items[Symbol.iterator]=function(){throw marker;};`],
    ['next getter throws', `items[Symbol.iterator]=function(){return {get next(){throw marker;},get return(){closed++;throw 'close';}};};`],
  ]) {
    cases.push([`${kind}: ${phase} stops argument construction`, `var marker={},closed=0,called=false,later=false,items={};${initialize}${setup}var result;try{${expression};}catch(e){result=(e===marker)+':'+closed+':'+called+':'+later;}`]);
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
  // A fresh ordinary Script global avoids Node's contextified-proxy changes
  // to global descriptors, receiver identity and direct/indirect eval.
  return spawnSync(process.execPath, ['-e', `
    const script = require('node:fs').readFileSync(0, 'utf8');
    new (require('node:vm').Script)(script).runInThisContext({timeout: 2000});
    process.stdout.write(JSON.stringify((${normalized.toString()})(globalThis.result)));
  `], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
}

function mantleResult(source) {
  const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
  assert.equal(actual.error, undefined);
  assert.equal(actual.status, 0, actual.stdout + actual.stderr);
  return JSON.parse(actual.stdout);
}

for (const [name, source] of cases) {
  test(`JS call spread [Node differential]: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), JSON.parse(reference.stdout));
  });
}

for (const [name, source, expected] of normativeCases) {
  test(`JS call spread [ES2025 normative]: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
    const required = normalized(expected);
    assert.deepEqual(mantleResult(source), required);
    // Preserve the independent reference observation as a diagnostic. It does
    // not select, skip, weaken, or change the fixed conformance assertion.
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    const observed = reference.status === 0 ? JSON.parse(reference.stdout) : {exitStatus: reference.status, stderr: reference.stderr.slice(0, 500)};
    t.diagnostic(`Node ${process.version} reference observation (ES2025 assertion above): ${JSON.stringify({required, observed})}`);
  });
}
