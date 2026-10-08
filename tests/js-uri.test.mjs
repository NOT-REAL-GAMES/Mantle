import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['percent-free UTF16 including unpaired surrogates', String.raw`var a=['','a\0b','\ud800','\udfff','\ud83d\ude00','\ud800x\udfff',';/?:@&=+$,#'],result=true;for(var i=0;i<a.length;i++)result=result && decodeURI(a[i])===a[i] && decodeURIComponent(a[i])===a[i];`],
  ['decoder primitive and boxed coercion', `var result=decodeURI(42)==='42' && decodeURIComponent(null)==='null' && decodeURI(undefined)==='undefined' && decodeURIComponent(true)==='true' && decodeURI(new String('abc'))==='abc';`],
  ['symbols reject before fast return', `var errors=0;try{decodeURI(Symbol('s'));}catch(e){if(e instanceof TypeError)errors++;}try{decodeURIComponent(Symbol('s'));}catch(e){if(e instanceof TypeError)errors++;}var result=errors===2;`],
  ['reserved escapes and encoded Unicode', String.raw`var result=decodeURI('%2f%3F%23')==='%2f%3F%23' && decodeURIComponent('%2f%3F%23')==='/?#' && decodeURI('%F0%9F%98%80%00')==='\ud83d\ude00\0';`],
  ['malformed UTF8 and percent escapes', `var a=['%','%A','%GG','%C0%AF','%ED%A0%80','%F4%90%80%80'],errors=0;for(var i=0;i<a.length;i++){try{decodeURI(a[i]);}catch(e){if(e instanceof URIError)errors++;}try{decodeURIComponent(a[i]);}catch(e){if(e instanceof URIError)errors++;}}var result=errors===12;`],
  ['encoders keep surrogate errors and percent encoding', String.raw`var errors=0;try{encodeURI('\ud800');}catch(e){if(e instanceof URIError)errors++;}try{encodeURIComponent('\udfff');}catch(e){if(e instanceof URIError)errors++;}var result=errors===2 && encodeURI('a%')==='a%25' && encodeURIComponent('/#')==='%2F%23';`],
];

for (const [name, source] of cases) {
  test(`JS URI: ${name}`, { skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false }, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, { timeout: 1000 });
    assert.equal(context.result, true);
    const actual = spawnSync(binary, ['--stdin'], { input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536 });
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), { type: 'boolean', value: true });
  });
}
