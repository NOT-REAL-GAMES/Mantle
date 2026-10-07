import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['UTF-16 descriptors', `var s=new String('A\\uD800\\uDC00\\uDFFF'),d=Object.getOwnPropertyDescriptor(s,'1'); var result=s.length+':'+d.value.charCodeAt(0)+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['own names and canonical indices', `var s=new String('ab');s['01']=3;s['-0']=4;s['1.0']=5;s[5]=6;var result=Object.getOwnPropertyNames(s).join(',')+'|'+Object.keys(s).join(',');`],
  ['length descriptor', `var d=Object.getOwnPropertyDescriptor(new String('abc'),'length');var result=d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['nonextensible compatible redefinition', `var s=new String('ab');Object.preventExtensions(s);Object.defineProperty(s,'0',{value:'a'});var n=0;try{Object.defineProperty(s,'0',{value:new String('a')});}catch(e){if(e instanceof TypeError)n++;}var result=Object.isFrozen(s)+':'+n+':'+s[0];`],
  ['inherited virtual indices and shadowing', `var p=new String('ab'),o=Object.create(p);Object.defineProperty(o,'0',{value:9});var r='';for(var k in o)r+=k;var result=r+':'+o[1]+':'+('1' in o)+':'+o.hasOwnProperty('1');`],
  ['primitive deletion and strict failure', `var s='abc',n=0;try{(function(){'use strict';delete s[1];})();}catch(e){if(e instanceof TypeError)n++;}var result=(delete s[0])+':'+(delete s.length)+':'+(delete s[9])+':'+n;`],
  ['prototype getter is shadowed by own characters', `Object.defineProperty(String.prototype,'0',{get:function(){throw 'bad';}});var result='abc'[0]+':'+new String('xyz')[0];`],
  ['entries and values include each character once', `var s=new String('ab');s.extra='z';var result=Object.values(s).join(',')+'|'+Object.entries(s).map(function(p){return p.join('=');}).join(',');`],
];
for (const [name, source] of cases) {
  test(`JS string exotic: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, {timeout: 1000});
    const actual = spawnSync(binary, ['--stdin'], {input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536});
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), {type: 'string', units: Array.from({length: context.result.length}, (_, i) => context.result.charCodeAt(i))});
  });
}
