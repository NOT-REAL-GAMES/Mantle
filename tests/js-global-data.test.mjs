import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['current values and typeof after primitive and object writes', `globalThis.slot=1;slot=42;var a=slot;slot={value:7};var result=a+':'+slot.value+':'+typeof slot;`],
  ['own undefined shadows inherited data', `Object.setPrototypeOf(globalThis,{slot:7});globalThis.slot=undefined;var result=typeof slot+':'+(slot===undefined);`],
  ['deletion and recreation do not retain old property position', `globalThis.slot=1;globalThis.other=9;delete globalThis.slot;globalThis.slot=42;var result=slot+':'+other;`],
  ['accessor replacement receives global receiver', `globalThis.slot=1;var calls='',good=true;Object.defineProperty(globalThis,'slot',{get:function(){good=good && this===globalThis;calls+='G';return 42;},set:function(v){good=good && this===globalThis;calls+='S'+v;},configurable:true});slot=7;var result=slot+':'+calls+':'+good;`],
  ['getter can replace itself with writable data', `var reads=0;Object.defineProperty(globalThis,'slot',{get:function(){reads++;Object.defineProperty(globalThis,'slot',{value:22,writable:true,configurable:true});return 20;},configurable:true});var first=slot;slot+=1;var result=first+':'+slot+':'+reads;`],
  ['setter can replace itself with data', `Object.defineProperty(globalThis,'slot',{set:function(v){Object.defineProperty(globalThis,'slot',{value:v,writable:true,configurable:true});},configurable:true});slot=20;slot+=22;var result=slot;`],
  ['setter-only property reads undefined', `var value=0;Object.defineProperty(globalThis,'slot',{set:function(v){value=v;},configurable:true});slot=42;var result=typeof slot+':'+value;`],
  ['own readonly data ignores sloppy writes and rejects strict ones', `globalThis.slot=7;Object.defineProperty(globalThis,'slot',{writable:false});slot=9;var caught=false;try{(function(){'use strict';slot=10;})();}catch(e){caught=e.name==='TypeError';}var result=slot+':'+caught;`],
  ['inherited readonly global retains normal Set behavior', `Object.defineProperty(Object.prototype,'slot',{value:7,writable:false,configurable:true});slot=9;var n=slot,caught=false;try{(function(){'use strict';slot=10;})();}catch(e){caught=e.name==='TypeError';}delete Object.prototype.slot;var result=n+':'+caught+':'+globalThis.hasOwnProperty('slot');`],
  ['inherited accessor executes instead of creating own data', `var stored=1;Object.defineProperty(Object.prototype,'slot',{get:function(){return stored;},set:function(v){stored=v;},configurable:true});slot=42;var n=slot,own=globalThis.hasOwnProperty('slot');delete Object.prototype.slot;var result=n+':'+own;`],
  ['typeof an accessor preserves its side effects', `var reads=0;Object.defineProperty(globalThis,'slot',{get:function(){reads++;return undefined;},configurable:true});var t=typeof slot;var result=t+':'+reads;`],
  ['missing reads and strict writes remain ReferenceErrors', `var result=typeof absent,caught=0;try{absent;}catch(e){if(e.name==='ReferenceError')caught++;}try{(function(){'use strict';absent=1;})();}catch(e){if(e.name==='ReferenceError')caught++;}result+=':'+caught;`],
  ['local undefined and catch bindings shadow own global data', `globalThis.slot=42;function f(slot){return typeof slot;}var caught;try{throw 7;}catch(slot){caught=slot;slot=9;}var result=f()+':'+caught+':'+slot;`],
  ['lexical TDZ precedes global property access', `globalThis.slot=42;var caught=false;{try{slot;}catch(e){caught=e.name==='ReferenceError';}let slot=7;}var result=caught+':'+slot;`],
  ['Unicode global identifiers keep their property keys', `globalThis.π=20;π+=22;var result=π+':'+globalThis['π'];`],
  ['direct eval observes subsequent property mutations', `globalThis.slot=1;eval('slot=20');Object.defineProperty(globalThis,'slot',{get:function(){return 22;},configurable:true});var result=eval('slot');`],
];
function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return {type: 'number', value, negativeZero: Object.is(value, -0)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
for (const [name, source] of cases) {
  test(`JS global data: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    // Contextified globals have Node-specific accessor/descriptor behavior.
    // Use an isolated ordinary Script global for the language comparison.
    const reference = spawnSync(process.execPath, ['-e', `
      const script = require('node:fs').readFileSync(0, 'utf8');
      new (require('node:vm').Script)(script).runInThisContext({timeout: 1000});
      process.stdout.write(JSON.stringify((${normalized.toString()})(globalThis.result)));
    `], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), JSON.parse(reference.stdout));
  });
}
