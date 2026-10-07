import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['Annex B descriptor', `var d=Object.getOwnPropertyDescriptor(RegExp.prototype,'compile');var result=d.value===RegExp.prototype.compile && d.writable && !d.enumerable && d.configurable;`],
  ['function metadata and nonconstructor', `var result=RegExp.prototype.compile.name+':'+RegExp.prototype.compile.length;try{new RegExp.prototype.compile();}catch(e){result+=':'+e.name;}`],
  ['same receiver and custom properties', `var r=/a/;r.tag=42;var p=Object.getPrototypeOf(r);var result=r.compile('b','gi')===r && r.tag===42 && Object.getPrototypeOf(r)===p && r.test('B');`],
  ['empty and undefined arguments', `var r=/old/g;r.lastIndex=7;var same=r.compile()===r;var result=same+':'+r.source+':'+r.flags+':'+r.lastIndex;r.compile(undefined,'i');result+=':'+r.source+':'+r.flags;`],
  ['null and numeric patterns convert', `var r=/a/;r.compile(null);var result=r.source;r.compile(42);result+=':'+r.source;`],
  ['receiver brand before either argument', `var log='',p={toString:function(){log+='p';return 'a';}},result;try{RegExp.prototype.compile.call({},p,p);}catch(e){result=e.name+':'+log;}`],
  ['prototype is not a RegExp receiver', `var result;try{RegExp.prototype.compile('a');}catch(e){result=e.name;}`],
  ['null undefined primitive and derived objects reject', `var n=0,values=[null,undefined,0,'a',Object.create(/a/)];for(var i=0;i<values.length;i++){try{RegExp.prototype.compile.call(values[i],'a');}catch(e){if(e.name==='TypeError')n++;}}var result=n;`],
  ['pattern then flags string hint', `var log='',r=/a/;r.compile({toString:function(){log+='p';return 'b';},valueOf:function(){throw 1;}},{toString:function(){log+='f';return 'i';},valueOf:function(){throw 2;}});var result=log+':'+r.source+':'+r.flags;`],
  ['conversion getter and fallback', `var log='',r=/a/;r.compile({get toString(){log+='get';return function(){log+='string';return {};};},valueOf:function(){log+='value';return 42;}});var result=log+':'+r.source;`],
  ['invalid pattern still converts flags first', `var log='',r=/a/,result;try{r.compile({toString:function(){log+='p';return '[';}},{toString:function(){log+='f';return 'g';}});}catch(e){result=log+':'+e.name+':'+r.source;}`],
  ['pattern conversion throw skips flags', `var log='',marker={},r=/a/,result;try{r.compile({toString:function(){throw marker;}},{toString:function(){log+='f';return 'g';}});}catch(e){result=(e===marker)+':'+log+':'+r.source;}`],
  ['flags conversion throw keeps matcher', `var marker={},r=/a/g;r.lastIndex=3;var result;try{r.compile('b',{toString:function(){throw marker;}});}catch(e){result=(e===marker)+':'+r.source+':'+r.flags+':'+r.lastIndex;}`],
  ['regexp pattern copies internal slots', `var p=/b/gim,r=/a/;p.lastIndex=8;p.toString=function(){throw 'unexpected';};var result=r.compile(p)===r && r.source==='b' && r.flags==='gim' && r.lastIndex===0 && p.lastIndex===8;`],
  ['regexp pattern supplied flags reject without conversion', `var p=/b/,r=/a/,log='',result;try{r.compile(p,{toString:function(){log+='bad';return 'g';}});}catch(e){result=e.name+':'+log+':'+r.source;}`],
  ['regexp null or empty flags reject', `var r=/a/,n=0;try{r.compile(/b/,null);}catch(e){if(e.name==='TypeError')n++;}try{r.compile(/b/,'');}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
  ['self compile resets lastIndex and retains matcher', `var r=/a/gi;r.lastIndex=9;var result=r.compile(r)===r && r.lastIndex===0 && r.source==='a' && r.flags==='gi';`],
  ['syntax and duplicate flags leave state unchanged', `var r=/old/g;r.lastIndex=4;var n=0;try{r.compile('[');}catch(e){if(e.name==='SyntaxError')n++;}try{r.compile('new','gg');}catch(e){if(e.name==='SyntaxError')n++;}var result=n+':'+r.source+':'+r.flags+':'+r.lastIndex;`],
  ['readonly lastIndex commits matcher before failure', `var r=/old/;Object.defineProperty(r,'lastIndex',{value:9,writable:false});var result;try{r.compile('new','i');}catch(e){result=e.name+':'+r.source+':'+r.flags+':'+r.lastIndex+':'+r.test('NEW');}`],
  ['readonly zero lastIndex still throws', `var r=/old/;Object.defineProperty(r,'lastIndex',{writable:false});var result;try{r.compile('new');}catch(e){result=e.name+':'+r.source+':'+r.lastIndex;}`],
  ['frozen receiver matcher changes', `var r=Object.freeze(/old/),result;try{r.compile('new','i');}catch(e){result=e.name+':'+r.source+':'+r.flags;}`],
  ['sealed receiver remains recompilable', `var r=Object.seal(/a/);var result=r.compile('b','i')===r && r.source==='b' && r.ignoreCase;`],
  ['lastIndex remains nonconfigurable own data', `var r=/a/;r.compile('b');var d=Object.getOwnPropertyDescriptor(r,'lastIndex');var result=d.value+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+delete r.lastIndex;`],
  ['nested compile in conversion uses outer result', `var r=/a/;r.compile({toString:function(){r.compile('inner','g');return 'outer';}},{toString:function(){return 'i';}});var result=r.source+':'+r.flags;`],
  ['source escapes slash and line terminators', String.raw`var r=/a/,result='';for(var i=0;i<5;i++){r.compile(['/','[/]','\n','\r',String.fromCharCode(8232)][i]);result+=r.source+'|';}`],
  ['lone UTF16 surrogates remain exact', `var r=/a/;r.compile(String.fromCharCode(55296),'i');var result=r.source.charCodeAt(0)+':'+r.test(String.fromCharCode(55296));`],
  ['coercion may yield repeatedly', `var r=/a/;r.compile({toString:function(){for(var i=0;i<3000;i++){}return 'b';}},{toString:function(){for(var i=0;i<3000;i++){}return 'i';}});var result=r.test('B');`],
];
function normalized(value) {
  if (value === null) return { type: 'null' };
  if (typeof value === 'string') return { type: 'string', units: Array.from({ length: value.length }, (_, i) => value.charCodeAt(i)) };
  if (typeof value === 'number') return Number.isFinite(value) ? { type: 'number', value, negativeZero: Object.is(value, -0) } : { type: 'number', special: String(value) };
  if (typeof value === 'boolean') return { type: 'boolean', value };
  return { type: typeof value };
}
for (const [name, source] of cases) {
  test(`JS RegExp.compile: ${name}`, { skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false }, () => {
    const context = vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context, { timeout: 1000 });
    const actual = spawnSync(binary, ['--stdin'], { input: source, encoding: 'utf8', timeout: 10000, maxBuffer: 65536 });
    assert.equal(actual.error, undefined);
    assert.equal(actual.status, 0, actual.stdout + actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout), normalized(context.result));
  });
}
