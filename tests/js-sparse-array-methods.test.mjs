import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['million-length sparse map retains holes and callback arguments', `var a=[0,1,true,null,{},'five'],calls=0,ok=true;a[999999]=-6.6;var b=a.map(function(v,k,o){calls++;ok=ok && o===a && o[k]===v;return k;});var result=ok+':'+calls+':'+b.length+':'+b[999999]+':'+(500000 in b);`],
  ['getter removes itself and adds future element', `var a=[],log='';a.length=100;Object.defineProperty(a,'20',{get:function(){log+='G;';delete a[20];a[30]=3;return 2;},configurable:true});a.forEach(function(v,k){log+=k+':'+v+';';});var result=log;`],
  ['callback removes the next candidate', `var a=[],log='';a.length=100;a[10]=1;a[20]=2;a[90]=9;a.forEach(function(v,k){log+=k+':'+v+';';if(k===10)delete a[20];});var result=log;`],
  ['length shrink does not replace snapshotted range', `var a=[],log='';a.length=100;a[10]=1;a[90]=9;a.forEach(function(v,k){log+=k+':'+v+';';if(k===10){a.length=20;a[60]=6;}});var result=log;`],
  ['own deletion reveals inherited future index', `var p={50:5},a=Object.create(p),log='';a.length=100;a[10]=1;a[50]=50;Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v+';';if(k===10)delete a[50];});var result=log;`],
  ['inherited getter uses original receiver and mutates later chain', `var p={get 20(){this[40]=4;Object.setPrototypeOf(this,{60:6});return this.marker;}},a=Object.create(p),log='';a.length=100;a.marker=2;Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v+';';});var result=log;`],
  ['nonenumerable indices count but noncanonical numeric names do not', `var a={length:100},log='';Object.defineProperty(a,'40',{value:4,enumerable:false});a['01']=99;a['1.0']=99;a['-0']=99;a['4e1']=99;a[Symbol('20')]=99;Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v+';';});var result=log;`],
  ['boxed String prototype contributes virtual indices', `var a=Object.create(new String('abc')),log='';Object.defineProperty(a,'length',{value:100});a[50]='x';Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v+';';});var result=log;`],
  ['sparse map keeps output inherited setters uncalled', `var calls=0,a=[];a.length=100;a[50]=42;Object.defineProperty(Array.prototype,'50',{set:function(v){calls++;},configurable:true});var b=a.map(function(v){return v;});var result=b[50]+':'+calls+':'+Object.getOwnPropertyDescriptor(b,'50').value;`],
  ['sparse filter emits dense selected values', `var a=[];a.length=100;a[20]=2;a[50]=5;a[90]=9;var b=a.filter(function(v){return v%2;});var result=b.length+':'+b.join(',')+':'+Object.keys(b).join(',');`],
  ['some exits before later getter', `var a=[],calls=0;a.length=1000000;a[25]=42;Object.defineProperty(a,'900000',{get:function(){throw 'late';}});var result=a.some(function(v,k){calls++;return true;})+':'+calls;`],
  ['every exits before later getter', `var a=[],calls=0;a.length=1000000;a[25]=42;Object.defineProperty(a,'900000',{get:function(){throw 'late';}});var result=a.every(function(v,k){calls++;return false;})+':'+calls;`],
  ['scan cap returns to per-index traversal', `var a={length:4},log='';for(var n=0;n<4100;n++)a['named'+n]=n;a[2]=42;Array.prototype.forEach.call(a,function(v,k){log+=k+':'+v;});var result=log;`],
  ['callback exception stops before the next getter', `var a=[],marker={},calls=0;a.length=100;a[10]=1;Object.defineProperty(a,'20',{get:function(){calls++;throw 'late';}});var caught=false;try{a.forEach(function(){throw marker;});}catch(e){caught=e===marker;}var result=caught+':'+calls;`],
  ['getters and callbacks can yield before next sparse lookup', `var a=[],log='';a.length=10000;a[100]=1;Object.defineProperty(a,'500',{get:function(){for(var j=0;j<1500;j++){}a[750]=3;return 2;}});a.forEach(function(v,k){for(var j=0;j<1500;j++){}log+=k+':'+v+';';});var result=log;`],
];
for (const method of ['forEach', 'map', 'filter', 'every', 'some']) {
  cases.push([`${method} rescans prototype and own mutations`, `var log='',p={90:9},a=Object.create(p);a.length=100;a[10]=1;Array.prototype.${method}.call(a,function(v,k){log+=k+':'+v+';';if(k===10){a[5]=5;delete p[90];Object.defineProperty(a,'50',{get:function(){log+='G;';Object.setPrototypeOf(a,{70:7});a[60]=6;return 5;}});}return ${method === 'some' ? 'false' : 'true'};});var result=log;`]);
}

for (const [name, source] of cases) {
  test(`JS sparse callbacks: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, {timeout: 1000});
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    const expected = typeof context.result === 'string'
      ? {type: 'string', units: Array.from({length: context.result.length}, (_, i) => context.result.charCodeAt(i))}
      : {type: typeof context.result, value: context.result};
    assert.deepEqual(JSON.parse(actual.stdout), expected);
  });
}
