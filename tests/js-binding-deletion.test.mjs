import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['unresolved identifiers do not throw', `var result=delete absentName;`],
  ['declared script variable remains', `var x=42;var result=(delete x)+':'+x;`],
  ['parenthesized identifier is still a binding', `var x=42;var result=(delete (((x))))+':'+x;`],
  ['implicit global deletes', `implicitCreated=42;var result=(delete implicitCreated)+':'+typeof implicitCreated;`],
  ['global accessor is not evaluated', `Object.defineProperty(globalThis,'accessor',{get:function(){throw 1;},configurable:true});var result=(delete accessor)+':'+typeof accessor;`],
  ['nonconfigurable global accessor remains unread', `Object.defineProperty(globalThis,'accessor',{get:function(){throw 1;}});var result=delete accessor;`],
  ['inherited global is not removed from its prototype', `Object.defineProperty(Object.getPrototypeOf(globalThis),'inheritedName',{value:42,configurable:false});var result=(delete inheritedName)+':'+inheritedName;`],
  ['parameters and function locals remain', `function f(x){var y=2;function z(){}return (delete x)+':'+(delete y)+':'+(delete z)+':'+x+':'+y;}var result=f(1);`],
  ['catch binding shadows global', `var caught=1;var result;try{throw 2;}catch(caught){result=(delete caught)+':'+caught;}result+=':'+caught;`],
  ['named expression binding remains', `var f=function inner(){return (delete inner)+':'+typeof inner;};var result=f();`],
  ['eval globals delete', `eval('var made=42;');var result=(delete made)+':'+typeof made;`],
  ['eval locals delete', `function f(){eval('var made=42;');return (delete made)+':'+typeof made;}var result=f();`],
  ['eval local function deletes', `function f(){eval('function made(){return 42;}');return made()+':'+(delete made)+':'+typeof made;}var result=f();`],
  ['eval does not change prior var deletability', `function f(){var made=1;eval('var made=42;');return (delete made)+':'+made;}var result=f();`],
  ['eval does not change parameter deletability', `function f(made){eval('var made=42;');return (delete made)+':'+made;}var result=f(1);`],
  ['closure resolves outer name after deletion', `var x=9;function f(){eval('var x=42;');function read(){return x;}var before=read();var removed=delete x;return before+':'+removed+':'+read();}var result=f();`],
  ['deletion before lexical initialization is allowed', `var result;{result=delete later;let later=1;}`],
  ['lexical binding shadows configurable global property', `globalThis.shadow=42;var result;{let shadow=1;result=(delete shadow)+':'+shadow;}result+=':'+globalThis.shadow;`],
  ['comma expression evaluates value before deletion', `var calls=0,x=42;var result=(delete (calls++,x))+':'+calls+':'+x;`],
  ['strict eval rejects identifier deletion', `var result;try{(function(){'use strict';eval('delete missing;');})();}catch(e){result=e.name;}`],
];

for (const [name, source] of cases) {
  test(`binding deletion: ${name}`, {skip: !existsSync(binary)}, () => {
    // Use a real global object: Node's contextified sandbox can give global
    // deletion different attributes than a Script running in an actual realm.
    const reference = spawnSync(process.execPath, ['-e', `require('node:vm').runInThisContext(require('node:fs').readFileSync(0,'utf8'));process.stdout.write(JSON.stringify({type:typeof result,value:result}));`],
      {input:source, encoding:'utf8', timeout:5000, maxBuffer:65536});
    assert.equal(reference.status, 0, reference.stderr);
    const actual = spawnSync(binary, [], {input:source, encoding:'utf8', timeout:5000, maxBuffer:65536});
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    const expected = JSON.parse(reference.stdout);
    const value = JSON.parse(actual.stdout);
    if (expected.type === 'string') assert.deepEqual(value, {type:'string', units:Array.from({length:expected.value.length}, (_, i) => expected.value.charCodeAt(i))});
    else assert.deepEqual(value, expected);
  });
}
