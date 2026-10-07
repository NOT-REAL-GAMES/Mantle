import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['empty and literal', 'var result=``+`hello`;'],
  ['primitive conversion', 'var result=`${null}|${undefined}|${false}|${true}|${42}|${-0}|${NaN}|${Infinity}`;'],
  ['cooked UTF16 and escapes', 'var result=`\\uD800${"😀"}\\uDFFF\\uFFFD\\n\\t\\x41\\u{42}`;'],
  ['line ending normalization', 'var result=`a\r\nb\rc\nd`;'],
  ['line continuation', 'var result=`a\\\r\nb`;'],
  ['escaped syntax', 'var result=`\\`\\${literal}\\\\`;'],
  ['conversion precedes following evaluation', "var log='',next=1;var o={toString:function(){log+='C';next=42;return 'x';},valueOf:function(){throw 'bad hint';}};var result=`${(log+='A',o)}${(log+='B',next)}`+':'+log;"],
  ['nested substitution', 'var result=`a${`b${42}c`}d`;'],
  ['global String ignored', "String=function(){throw 'bad';};var result=`${42}:${{toString:function(){return 'right';}}}`;"],
  ['lexical String ignored', "function f(String){return `${42}:${false}`;}var result=f(function(){throw 'bad';});"],
  ['string hint getter and fallback', "var log='',o={get toString(){log+='G';return function(){log+='S';return {};};},valueOf:function(){log+='V';return 42;}};var result=`${o}`+':'+log;"],
  ['noncallable string method falls back', "var o={toString:42,valueOf:function(){return 7;}};var result=`${o}`;"],
  ['ordinary object and array conversion', 'var result=`${{}}:${[1,2,3]}:${new Number(42)}:${new Boolean(false)}`;'],
  ['getter throw skips next substitution', "var marker={},next=false,result;try{`${{get toString(){throw marker;}}}${(next=true)}`;}catch(e){result=(e===marker)+':'+next;}"],
  ['method throw skips next substitution', "var marker={},next=false,result;try{`${{toString:function(){throw marker;}}}${(next=true)}`;}catch(e){result=(e===marker)+':'+next;}"],
  ['nonprimitive conversion rejects', "var next=false,result;try{`${{toString:function(){return {};},valueOf:function(){return {};}}}${(next=true)}`;}catch(e){result=e.name+':'+next;}"],
  ['conversion yields and preserves receiver', "var o={x:42,toString:function(){for(var i=0;i<3000;i++){}return `${this.x}`;}};var result=`prefix${o}suffix`;"],
  ['conversion may replace future method', "var b={toString:function(){return 'before';}},a={toString:function(){b.toString=function(){return 'after';};return 'a';}};var result=`${a}${b}`;"],
  ['template inside arrow captures', 'var x=42;var f=()=>`answer:${x}`;var result=f();'],
  ['template is not use strict directive', '`use strict`;implicitTemplateGlobal=42;var result=implicitTemplateGlobal;'],
];
function normalized(value) {
  if (typeof value === 'string') return { type: 'string', units: Array.from({ length: value.length }, (_, i) => value.charCodeAt(i)) };
  if (typeof value === 'number') return Number.isFinite(value) ? { type: 'number', value, negativeZero: Object.is(value, -0) } : { type: 'number', special: String(value) };
  if (typeof value === 'boolean') return { type: 'boolean', value };
  return { type: typeof value };
}
for (const [name, source] of cases) {
  test(`JS templates: ${name}`, { skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false }, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, { timeout: 1000 });
    const actual = spawnSync(binary, ['--stdin'], { input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536 });
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), normalized(context.result));
  });
}
