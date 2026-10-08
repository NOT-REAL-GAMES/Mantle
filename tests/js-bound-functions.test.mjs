import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
// Frozen ECMA-262 edition16 §§20.2.3.2,10.4.1.3,10.2.9,10.2.10.
// Fresh ordinary Script realms, unchanged guest source for both engines.
// Proxy/foreign realms and inherited restricted caller/arguments are separate
// prerequisites; the unchanged upstream selection still includes their cases.
const cases = [
  ['bind public metadata and valid-target bound nonconstruction', `var f=Function.prototype.bind,d=Object.getOwnPropertyDescriptor(Function.prototype,'bind'),l=Object.getOwnPropertyDescriptor(f,'length'),n=Object.getOwnPropertyDescriptor(f,'name'),target=function(){return 42;},caught=false;try{new (f.bind(target,null))();}catch(e){caught=e instanceof TypeError;}var result=f.name+':'+f.length+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+caught;`],
  ['bound own metadata order attributes and absence of invented properties', `function target(a,b,c){}var f=target.bind(null,1),l=Object.getOwnPropertyDescriptor(f,'length'),n=Object.getOwnPropertyDescriptor(f,'name');var result=Object.getOwnPropertyNames(f).join(',')+':'+Object.keys(f).length+':'+f.length+':'+f.name+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+Object.hasOwn(f,'prototype')+':'+Object.hasOwn(f,'caller')+':'+Object.hasOwn(f,'arguments');`],
  ['own length getter precedes name and uses exact target receiver once', `var log='';function target(){}Object.defineProperty(target,'length',{get:function(){log+='L'+(this===target);return 4;},configurable:true});Object.defineProperty(target,'name',{get:function(){log+='N'+(this===target);return 'named';},configurable:true});var f=target.bind(null,1,2);var result=log+':'+f.length+':'+f.name;`],
  ['missing own length ignores inherited getter but name uses inherited getter', `var log='',bind=Function.prototype.bind,p=Object.create(Function.prototype);function target(){}delete target.length;delete target.name;Object.defineProperty(p,'length',{get:function(){log+='L';throw 'length';}});Object.defineProperty(p,'name',{get:function(){log+='N'+(this===target);return 'inherited';}});Object.setPrototypeOf(target,p);var f=bind.call(target,null);var result=log+':'+f.length+':'+f.name+':'+(Object.getPrototypeOf(f)===p);`],
  ['deleted length defaults to zero without reading inherited numeric length', `var bind=Function.prototype.bind,p=Object.create(Function.prototype);Object.defineProperty(p,'length',{value:99});function target(a,b){}delete target.length;Object.setPrototypeOf(target,p);var f=bind.call(target,null,1);var result=f.length+':'+Object.hasOwn(f,'length');`],
  ['target prototype is captured before length changes it', `var bind=Function.prototype.bind,first={marker:1},later={marker:2},log='';function target(v){return this.base+v;}Object.setPrototypeOf(target,first);Object.defineProperty(target,'length',{get:function(){log+='L';Object.setPrototypeOf(target,later);return 1;}});Object.defineProperty(target,'name',{get:function(){log+='N';return 'target';}});var f=bind.call(target,{base:40},2);var result=(Object.getPrototypeOf(f)===first)+':'+(Object.getPrototypeOf(target)===later)+':'+f()+':'+log;`],
  ['null prototype is captured before length assigns Function prototype', `var bind=Function.prototype.bind;function target(){return 42;}Object.setPrototypeOf(target,null);Object.defineProperty(target,'length',{get:function(){Object.setPrototypeOf(target,Function.prototype);return 0;}});var f=bind.call(target,null);var result=(Object.getPrototypeOf(f)===null)+':'+f.name+':'+f.length+':'+f();`],
  ['name lookup observes prototype installed by length getter', `var bind=Function.prototype.bind,first={},later={get name(){return 'later';}};function target(){}delete target.name;Object.setPrototypeOf(target,first);Object.defineProperty(target,'length',{get:function(){Object.setPrototypeOf(target,later);return 0;}});var f=bind.call(target,null);var result=(Object.getPrototypeOf(f)===first)+':'+f.name;`],
  ['name getter changes target prototype without changing bound prototype', `var bind=Function.prototype.bind,first={},later={};function target(){}Object.setPrototypeOf(target,first);Object.defineProperty(target,'name',{get:function(){Object.setPrototypeOf(target,later);return 'n';}});var f=bind.call(target,null);var result=(Object.getPrototypeOf(f)===first)+':'+(Object.getPrototypeOf(target)===later)+':'+f.name;`],
  ['length getter deletion and name replacement are observed once', `var log='';function target(){}Object.defineProperty(target,'length',{get:function(){log+='L';delete target.length;Object.defineProperty(target,'name',{value:'new'});return 8;},configurable:true});var f=target.bind(null,1);var result=log+':'+f.length+':'+f.name+':'+Object.hasOwn(target,'length');`],
  ['name getter changing target length cannot alter captured result length', `function target(){}Object.defineProperty(target,'length',{value:8,configurable:true});Object.defineProperty(target,'name',{get:function(){Object.defineProperty(target,'length',{value:99});return 'n';}});var f=target.bind(null,1,2);var result=f.length+':'+target.length+':'+f.name;`],
  ['length getter throw stops name getter and preserves exact thrown identity', `var marker={},log='',caught=false;function target(){}Object.defineProperty(target,'length',{get:function(){log+='L';throw marker;}});Object.defineProperty(target,'name',{get:function(){log+='N';return 'n';}});try{target.bind(null);}catch(e){caught=e===marker;}var result=caught+':'+log;`],
  ['name getter throw follows length and preserves exact thrown identity', `var marker={},log='',caught=false;function target(){}Object.defineProperty(target,'length',{get:function(){log+='L';return 3;}});Object.defineProperty(target,'name',{get:function(){log+='N';throw marker;}});try{target.bind(null);}catch(e){caught=e===marker;}var result=caught+':'+log;`],
  ['metadata getter finally return overrides pending throw', `function target(){}var log='';Object.defineProperty(target,'length',{get:function(){try{throw 'discarded';}finally{log+='L';return 4;}}});Object.defineProperty(target,'name',{get:function(){try{return 'discarded';}finally{log+='N';return 'kept';}}});var f=target.bind(null,1);var result=f.length+':'+f.name+':'+log;`],
  ['yielding getters can reenter bind and retain independent results', `var log='';function target(){}Object.defineProperty(target,'length',{get:function(){for(var i=0;i<1500;i++){}var f=(function inner(a,b){}).bind(null,1);log+=f.name+':'+f.length+';';return 3;}});Object.defineProperty(target,'name',{get:function(){for(var i=0;i<1500;i++){}var f=(function other(){}).bind(null);log+=f.name+';';return 'outer';}});var f=target.bind(null,1);var result=log+':'+f.length+':'+f.name;`],
  ['metadata remains a snapshot after target mutation', `function target(a,b){}var f=target.bind(null,1);Object.defineProperty(target,'length',{value:50});Object.defineProperty(target,'name',{value:'changed'});var result=f.length+':'+f.name+':'+target.length+':'+target.name;`],
  ['bound metadata is configurable and readonly before replacement', `function target(a,b){}var f=target.bind(null),caught=0;f.length=99;f.name='x';try{(function(){'use strict';f.length=99;})();}catch(e){if(e instanceof TypeError)caught++;}try{(function(){'use strict';f.name='x';})();}catch(e){if(e instanceof TypeError)caught++;}var old=f.length+':'+f.name;Object.defineProperty(f,'length',{value:7,writable:true,enumerable:true});Object.defineProperty(f,'name',{value:'replacement',writable:true,enumerable:true});f.length=8;var result=old+':'+caught+':'+f.length+':'+f.name+':'+Object.keys(f).join(',');`],
  ['bound metadata can be deleted without changing invocation', `function target(a,b){return a+b;}var f=target.bind(null,20),deleted=(delete f.length)&&(delete f.name);var result=deleted+':'+Object.hasOwn(f,'length')+':'+Object.hasOwn(f,'name')+':'+f(22);`],
  ['rebinding subtracts more actual arguments and repeats name prefix', `function target(a,b,c,d){return this.base+a+b+c+d;}var first=target.bind({base:1},2),second=first.bind({base:100},3),third=second.bind(null,4);var result=first.length+':'+second.length+':'+third.length+':'+third.name+':'+third(5);`],
  ['rebinding reads bound own overridden metadata', `function target(a,b){}var first=target.bind(null);Object.defineProperty(first,'length',{value:10.8});Object.defineProperty(first,'name',{value:'custom'});var second=first.bind(null,1,2);var result=second.length+':'+second.name;`],
  ['rebinding captures immediate target prototype independently', `var bind=Function.prototype.bind;function target(){}var first=target.bind(null),p={};Object.setPrototypeOf(first,p);var second=bind.call(first,null);Object.setPrototypeOf(first,null);var result=(Object.getPrototypeOf(second)===p)+':'+second.name+':'+second();`],
  ['bound this is not coerced at creation and strict call preserves primitive', `var log='',receiver={get [Symbol.toPrimitive](){log+='P';throw 'coerce';}};function target(){'use strict';return this;}var a=target.bind(receiver),b=target.bind(null),c=target.bind(7),d=target.bind();var result=(a()===receiver)+':'+(b()===null)+':'+(c()===7)+':'+(d()===undefined)+':'+log;`],
  ['bound argument values remain live by identity and ignore spread protocols', `var s=Symbol('key'),arg={value:20,get [Symbol.iterator](){throw 'iterator';}},receiver={base:1};function target(a,b){return this.base+a.value+b+(a[s]||0);}var f=target.bind(receiver,arg);arg.value=21;arg[s]=18;var result=f(2);`],
  ['nested bound construction preserves original newTarget and argument order', `var seen;function Target(a,b,c){seen=new.target;this.sum=a+b+c;}var first=Target.bind({ignored:true},10),second=first.bind(null,20),r=new second(12);var result=(seen===Target)+':'+(Object.getPrototypeOf(r)===Target.prototype)+':'+r.sum+':'+first.length+':'+second.length+':'+second.name;`],
  ['constructor return object wins over bound this and implicit instance', `var value={answer:42};function Target(){return value;}var f=Target.bind({ignored:true});var result=(new f()===value)+':'+Object.hasOwn(f,'prototype');`],
  ['bound target prototype property is read at construction not bind time', `var bind=Function.prototype.bind,first={},later={};function Target(v){this.value=v;}Target.prototype=first;var f=bind.call(Target,null,42);Target.prototype=later;var result=(Object.getPrototypeOf(new f())===later)+':'+(Object.getPrototypeOf(f)===Function.prototype);`],
  ['arrow target preserves lexical this and remains nonconstructible', `var outer={base:40},f=(function(){return (x)=>this.base+x;}).call(outer),b=f.bind({base:100},2),caught=false;try{new b();}catch(e){caught=e instanceof TypeError;}var result=b()+':'+b.length+':'+b.name+':'+caught+':'+Object.hasOwn(b,'prototype');`],
  ['class target can bind then construct but ordinary call still throws', `class Target{constructor(a,b){this.sum=a+b;}}var f=Target.bind(null,20),r=new f(22),caught=false;try{f(22);}catch(e){caught=e instanceof TypeError;}var result=r.sum+':'+(r instanceof Target)+':'+f.length+':'+f.name+':'+caught;`],
  ['intrinsic Array can bind with sparse and dense construction', `var one=Array.bind(null,3),many=Array.bind(null,20,22),a=new one(),b=new many();var result=Array.isArray(a)+':'+a.length+':'+Object.keys(a).length+':'+b.join(',')+':'+one.length+':'+one.name;`],
  ['Array subclass dynamic bound super preserves final newTarget prototype', `class Sub extends Array{}Object.setPrototypeOf(Sub,Array.bind(null,20));var value=new Sub(22);var result=Array.isArray(value)+':'+(Object.getPrototypeOf(value)===Sub.prototype)+':'+value.join(',');`],
  ['bound species constructor retains metadata and constructor semantics', `var seen='',out={};function Result(prefix,n){seen=prefix+':'+n+':'+(new.target===Result);return out;}var bound=Result.bind(null,'p'),a=[20,22];a.constructor={[Symbol.species]:bound};var r=a.slice();var result=(r===out)+':'+r[0]+':'+r[1]+':'+r.length+':'+bound.length+':'+bound.name+':'+seen;`],
  ['poisoned mutable globals cannot replace intrinsic metadata machinery', `var bind=Function.prototype.bind,O=Object,N=Number,S=String,F=Function,has=O.hasOwn,define=O.defineProperty;function target(a,b){return a+b;}var f;try{Object=function(){throw 'Object';};Number=function(){throw 'Number';};String=function(){throw 'String';};Function=function(){throw 'Function';};O.hasOwn=function(){throw 'hasOwn';};O.defineProperty=function(){throw 'define';};f=bind.call(target,null,20);}finally{Object=O;Number=N;String=S;Function=F;O.hasOwn=has;O.defineProperty=define;}var result=f(22)+':'+f.length+':'+f.name;`],
  ['target custom Symbol conversion hooks are not consulted for binding', `var calls=0;function target(){}Object.defineProperty(target,Symbol.toPrimitive,{get:function(){calls++;throw 'primitive';}});var f=target.bind(null);var result=f.length+':'+f.name+':'+calls;`],
  ['frozen target may be bound without mutation', `function target(a,b){return a+b;}Object.freeze(target);var f=target.bind(null,20);var result=f(22)+':'+f.length+':'+f.name+':'+Object.isFrozen(target)+':'+Object.isExtensible(f);`],
  ['callable validation rejects nonfunctions without reading their metadata', `var log='',o={get length(){log+='L';throw 'length';},get name(){log+='N';throw 'name';}},caught=false;try{Function.prototype.bind.call(o,null);}catch(e){caught=e instanceof TypeError;}var result=caught+':'+log;`],
  ['metadata does not inspect target prototype property or bound argument fields', `var reads=0;function target(a){}var p={get x(){reads++;throw 'prototype';}},a={get name(){reads++;throw 'arg';}};target.prototype=p;var b=target.bind(null,a);var result=b.length+':'+b.name+':'+reads;`],
];

for (const expression of ['NaN','-Infinity','Infinity','-0','0','-0.9','0.9','1','1.9','-1.9','3.9','2147483648','4294967296','9007199254740991','9007199254740992','1e100','Number.MAX_VALUE']) {
  for (const count of [0,1,3]) {
    const args = count === 0 ? '' : ',' + Array(count).fill('1').join(',');
    cases.push([`numeric length ${expression} with ${count} bound arguments`, `function target(){}Object.defineProperty(target,'length',{value:${expression}});var f=target.bind(null${args});var result=f.length;`]);
  }
}
for (const [kind, expression] of [['undefined','undefined'],['null','null'],['boolean','true'],['string',"'17'"],['symbol',"Symbol('length')"],['boxed number','new Number(17)'],['object',"{valueOf:function(){throw 'valueOf';},toString:function(){throw 'toString';},get [Symbol.toPrimitive](){throw 'primitive';}}"]]) {
  cases.push([`nonnumeric ${kind} length does not coerce`, `function target(){}Object.defineProperty(target,'length',{value:${expression}});var f=target.bind(null,1);var result=f.length+':'+Object.is(f.length,-0)+':'+f.name;`]);
}
for (const [kind, expression] of [['undefined','undefined'],['null','null'],['boolean','false'],['number','42'],['symbol',"Symbol('name')"],['boxed string',"new String('boxed')"],['object',"{toString:function(){throw 'toString';},valueOf:function(){throw 'valueOf';},get [Symbol.toPrimitive](){throw 'primitive';}}"],['empty',"''"],['unicode',"'A'+String.fromCharCode(0xd800,0xdc00,0xd801)+'Z'"]]) {
  cases.push([`${kind} name is copied only for actual strings`, `function target(){}Object.defineProperty(target,'name',{value:${expression}});var f=target.bind(null);var result=f.name;`]);
}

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
  test(`JS bound functions [Node differential]: ${tapSafeName(name)}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), canonicalNumberTransport(JSON.parse(reference.stdout).result));
  });
}
