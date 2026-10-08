import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
// Frozen ECMA-262 edition 16: Number statics §21.1.2, parseFloat §19.2.4,
// parseInt §19.2.5, and ToInt32 §7.1.6. Guests run unchanged in fresh ordinary
// Script globals. No Proxy, BigInt, intrinsic subclass or Reflect.construct
// prerequisite is used. The current Node reference is selectable explicitly.
const cases = [
  ['constants have exact binary64 values', `var result=(Number.EPSILON===2.220446049250313e-16)+':'+(Number.MAX_SAFE_INTEGER===9007199254740991)+':'+(Number.MIN_SAFE_INTEGER===-9007199254740991)+':'+(1+Number.EPSILON>1)+':'+(1+Number.EPSILON/2===1);`],
  ['safe integer classifies finite integral Numbers without overflow', `var values=[0,-0,1,-1,1.5,-1.5,Number.MIN_VALUE,NaN,Infinity,-Infinity,9007199254740990,9007199254740991,9007199254740992,-9007199254740990,-9007199254740991,-9007199254740992,1e100],result='';for(var i=0;i<values.length;i++)result+=Number.isSafeInteger(values[i])+',';`],
  ['existing predicates distinguish Number categories', `var values=[0,-0,1.5,Number.MIN_VALUE,NaN,Infinity,-Infinity,9007199254740992],result='';for(var i=0;i<values.length;i++)result+=Number.isFinite(values[i])+':'+Number.isInteger(values[i])+':'+Number.isNaN(values[i])+':'+Number.isSafeInteger(values[i])+';';`],
  ['all predicates ignore nonnumbers and their coercion hooks', `var log='',o={get [Symbol.toPrimitive](){log+='P';throw 'primitive';},get valueOf(){log+='V';throw 'number';},get toString(){log+='S';throw 'string';}},values=[undefined,null,true,false,'0','NaN',[],o,function(){},Object(1),Object(NaN),Symbol('x'),Object(Symbol('x'))],methods=['isFinite','isNaN','isInteger','isSafeInteger'],result='';for(var i=0;i<methods.length;i++){for(var j=0;j<values.length;j++)result+=Number[methods[i]](values[j])?'1':'0';result+=';';}result+=':'+log;`],
  ['Number predicates ignore receiver and unused arguments', `var bad={get [Symbol.toPrimitive](){throw 'convert';}},result='';var methods=['isFinite','isNaN','isInteger','isSafeInteger'];for(var i=0;i<methods.length;i++)result+=Number[methods[i]].call(bad,1,bad)+',';`],
  ['unused argument expressions are evaluated without subsequent coercion', `var log='',bad={get [Symbol.toPrimitive](){log+='coerced';throw 'bad';}};function extra(){log+='evaluated';return bad;}var result=Number.isSafeInteger(1,extra())+':'+parseFloat('2',extra())+':'+log;`],
  ['safe integer does not consult mutable global Number or isFinite', `var N=Number,F=isFinite,f=N.isSafeInteger,result;try{Number=function(){throw 'Number';};isFinite=function(){throw 'finite';};result=f(9007199254740991)+':'+f(Infinity);}finally{Number=N;isFinite=F;}`],
  ['aliases initially share exact global intrinsic identity', `var result=(Number.parseInt===parseInt)+':'+(Number.parseFloat===parseFloat)+':'+(Number.parseInt!==Number.parseFloat);`],
  ['alias object mutation is shared in both directions', `Number.parseInt.marker={};parseFloat.marker=7;var result=(parseInt.marker===Number.parseInt.marker)+':'+Number.parseFloat.marker;parseInt.marker=9;Number.parseFloat.marker=11;result+=':'+Number.parseInt.marker+':'+parseFloat.marker;`],
  ['replacing global bindings leaves aliases attached to captured intrinsics', `var pi=parseInt,pf=parseFloat,result;try{parseInt=function(){return 90;};parseFloat=function(){return 80;};result=Number.parseInt('12',10)+':'+Number.parseFloat('2.5')+':'+parseInt('12')+':'+parseFloat('2.5')+':'+(Number.parseInt===pi)+':'+(Number.parseFloat===pf);}finally{parseInt=pi;parseFloat=pf;}`],
  ['replacing Number aliases leaves global intrinsics unchanged', `var pi=Number.parseInt,pf=Number.parseFloat,result;try{Number.parseInt=function(){return 90;};Number.parseFloat=function(){return 80;};result=parseInt('12',10)+':'+parseFloat('2.5')+':'+Number.parseInt('12')+':'+Number.parseFloat('2.5');}finally{Number.parseInt=pi;Number.parseFloat=pf;}`],
  ['deleting either alias does not delete the global parser', `var pi=Number.parseInt,pf=Number.parseFloat,result;try{result=delete Number.parseInt;result+=':'+(delete Number.parseFloat)+':'+parseInt('21',10)+':'+parseFloat('2.1')+':'+Object.hasOwn(Number,'parseInt')+':'+Object.hasOwn(Number,'parseFloat');}finally{Object.defineProperty(Number,'parseInt',{value:pi,writable:true,configurable:true});Object.defineProperty(Number,'parseFloat',{value:pf,writable:true,configurable:true});}`],
  ['aliases expose the same own name descriptor after mutation', `var f=parseInt,d=Object.getOwnPropertyDescriptor(f,'name');try{Object.defineProperty(Number.parseInt,'name',{value:'changed'});var result=parseInt.name+':'+(Number.parseInt===parseInt);}finally{Object.defineProperty(f,'name',d);}`],

  ['parseInt input string hint precedes radix number hint', `var log='',s={[Symbol.toPrimitive]:function(h){log+='S:'+h+';';return '21';}},r={[Symbol.toPrimitive]:function(h){log+='R:'+h+';';return 3;}};var result=parseInt(s,r)+':'+log;`],
  ['parseInt ordinary conversion uses toString then valueOf for input', `var log='',s={get toString(){log+='getS;';return function(){log+='callS;';return {};};},get valueOf(){log+='getV;';return function(){log+='callV;';return '20';};}},r={valueOf:function(){log+='radix;';return 3;}};var result=parseInt(s,r)+':'+log;`],
  ['parseInt radix ordinary conversion uses valueOf before toString', `var log='',r={get valueOf(){log+='getV;';return function(){log+='callV;';return {};};},get toString(){log+='getS;';return function(){log+='callS;';return '16';};}};var result=parseInt('ff',r)+':'+log;`],
  ['parseInt input conversion can replace the later radix method', `var log='',r={valueOf:function(){throw 'old';}},s={toString:function(){log+='S';r.valueOf=function(){log+='R';return 16;};return 'f';}};var result=parseInt(s,r)+':'+log;`],
  ['parseInt radix conversion happens for empty input', `var log='',r={valueOf:function(){log+='R';return 10;}};var result=Number.isNaN(parseInt('',r))+':'+log;`],
  ['parseInt radix conversion happens for sign-only and invalid input', `var log='',r={valueOf:function(){log+='R';return 10;}};var result=Number.isNaN(parseInt('-',r))+':'+Number.isNaN(parseInt('invalid',r))+':'+log;`],
  ['parseInt invalid input does not suppress radix exception', `var marker={},result,log='';try{parseInt('',{get valueOf(){log+='R';throw marker;}});}catch(e){result=(e===marker)+':'+log;}`],
  ['parseInt invalid radix is tested after input conversion', `var log='',s={toString:function(){log+='S';return '10';}},r={valueOf:function(){log+='R';return 1;}};var result=Number.isNaN(parseInt(s,r))+':'+log;`],
  ['parseInt input exception prevents every radix property read', `var marker={},log='',result;try{parseInt({get toString(){log+='S';throw marker;}},{get [Symbol.toPrimitive](){log+='R';throw 'radix';}});}catch(e){result=(e===marker)+':'+log;}`],
  ['parseInt object-valued input primitive fails before radix', `var log='',result;try{parseInt({[Symbol.toPrimitive]:function(){log+='S';return {}; }},{valueOf:function(){log+='R';return 10;}});}catch(e){result=e.name+':'+log;}`],
  ['parseInt Symbol input fails before radix conversion', `var log='',result;try{parseInt(Symbol('10'),{valueOf:function(){log+='R';return 10;}});}catch(e){result=e.name+':'+log;}`],
  ['parseInt Symbol radix fails after input conversion', `var log='',result;try{parseInt({toString:function(){log+='S';return '10';}},Symbol('radix'));}catch(e){result=e.name+':'+log;}`],
  ['parseInt null exotic hook falls back but noncallable hook rejects', `var log='',a={[Symbol.toPrimitive]:null,toString:function(){log+='S';return '12';}},b={[Symbol.toPrimitive]:1,toString:function(){log+='B';return '13';}},result=parseInt(a);try{parseInt(b);}catch(e){result+=':'+e.name+':'+log;}`],
  ['parseInt yielding input and radix callbacks retain values and order', `var log='',s={toString:function(){for(var i=0;i<2500;i++){}log+='S';try{return 'bad';}finally{return 'ff';}}},r={valueOf:function(){for(var j=0;j<2500;j++){}log+='R';try{return 10;}finally{return 16;}}};var result=Number.parseInt(s,r)+':'+log;`],
  ['parseInt recursive coercion retains outer string and radix', `var log='',s={toString:function(){log+=parseInt('11',2);return 'ff';}},r={valueOf:function(){log+=':'+Number.parseInt('10',3);return 16;}};var result=parseInt(s,r)+':'+log;`],
  ['parseInt borrowed receiver is ignored without conversion', `var bad={get [Symbol.toPrimitive](){throw 'this';}};var result=Number.parseInt.call(bad,'21',3);`],
  ['parseInt exception preserves assignment destination through finally', `var marker={},old={},out=old,log='',result;try{try{out=parseInt('1',{valueOf:function(){throw marker;}});}finally{log+='F';}}catch(e){result=(e===marker)+':'+(out===old)+':'+log;}`],
  ['parseFloat intrinsic string hint precedes ordinary scanning', `var log='',s={[Symbol.toPrimitive]:function(h){log+=h;return '12.5tail';}};var result=parseFloat(s)+':'+log;`],
  ['parseFloat ordinary string conversion tries valueOf after object return', `var log='',s={toString:function(){log+='S';return {};},valueOf:function(){log+='V';return '2.5';}};var result=Number.parseFloat(s)+':'+log;`],
  ['parseFloat never converts a supplied second argument', `var bad={get [Symbol.toPrimitive](){throw 'unused';}};var result=parseFloat('1.5',bad);`],
  ['parseFloat yielding conversion and finally override', `var s={toString:function(){for(var i=0;i<2500;i++){}try{return '1';}finally{return '-2.5';}}};var result=parseFloat(s);`],
  ['parseFloat recursive conversion keeps outer argument', `var log='',s={toString:function(){log+=Number.parseFloat('3.5');log+=':'+parseInt('11',2);return '8.25x';}};var result=Number.parseFloat(s)+':'+log;`],
  ['parseFloat getter exception retains identity and destination', `var marker={},old={},out=old,result;try{out=parseFloat({get [Symbol.toPrimitive](){throw marker;}});}catch(e){result=(e===marker)+':'+(out===old);}`],
  ['parseFloat rejects Symbol and object-valued primitive conversion', `var result='';try{parseFloat(Symbol('2'));}catch(e){result+=e.name;}try{parseFloat({[Symbol.toPrimitive]:function(){return {};}});}catch(e){result+=':'+e.name;}`],
  ['parseFloat borrowed receiver is ignored', `var bad={get [Symbol.toPrimitive](){throw 'this';}};var result=Number.parseFloat.call(bad,'1.25');`],
  ['parsers do not call poisoned mutable global conversion helpers', `var S=String,N=Number,pi=parseInt,pf=parseFloat,result;function bad(){throw 'global';}try{String=bad;Number=bad;result=pi({toString:function(){return 'ff';}},{valueOf:function(){return 16;}})+':'+pf({toString:function(){return '1.5';}});}finally{String=S;Number=N;}`],
  ['parser callbacks can mutate global bindings without redirecting active alias', `var pi=parseInt,pf=parseFloat,result;try{result=Number.parseInt({toString:function(){parseInt=function(){throw 'new';};return '12';}},10)+':'+Number.parseFloat({toString:function(){parseFloat=function(){throw 'new';};return '2.5';}});}finally{parseInt=pi;parseFloat=pf;}`],
  ['radix StringToNumber uses its whole input rather than a numeric prefix', `var radices=['16x','0x10','0b10','0o10','2.9','Infinity','',null,true,false],result='';for(var i=0;i<radices.length;i++)result+=parseInt('10',radices[i])+',';`],
  ['radix StringToNumber has exact ECMAScript whitespace', String.raw`var radices=['\uFEFF16\uFEFF','\u008516','16\u0085','\u180E16','\u200B16'],result='';for(var i=0;i<radices.length;i++)result+=parseInt('ff',radices[i])+',';`],
  ['radix conversion preserves complete large power-radix strings', `var radices=['0x100000002','0x100000024','0x10000000000000000','0x10000000000000001','0b100000000000000000000000000000010'],result='';for(var i=0;i<radices.length;i++)result+=parseInt('10',radices[i])+',';`],
  ['parseFloat primitive inputs use normal ToString', `var values=[undefined,null,true,false,0,-0,123.5,1e-7,Infinity,-Infinity,NaN],result='';for(var i=0;i<values.length;i++)result+=parseFloat(values[i])+',';`],
  ['parseInt primitive inputs use decimal Number string representation', `var values=[undefined,null,true,false,0,-0,123.5,1e21,1e-7,Infinity,NaN],result='';for(var i=0;i<values.length;i++)result+=parseInt(values[i])+',';`],
  ['UTF16 scanning stops rather than replacing lone surrogates', String.raw`var values=['\uD80012','12\uD8003','\uDC0012','12\uDC003','\uD83D\uDE0012','12\uD83D\uDE003'],result='';for(var i=0;i<values.length;i++)result+=parseInt(values[i])+':'+parseFloat(values[i])+';';`],
  ['non-ASCII digits and Unicode signs are not numeric prefixes', String.raw`var values=['\u0661','\uFF11','\u22121','\uFF0B1','1\u0662','1\uFF12'],result='';for(var i=0;i<values.length;i++)result+=parseInt(values[i])+':'+parseFloat(values[i])+';';`],
  ['embedded NUL terminates a prefix without truncating its initial input', String.raw`var values=['\u000012','12\u00003','1.5\u00009'],result='';for(var i=0;i<values.length;i++)result+=parseInt(values[i])+':'+parseFloat(values[i])+';';`],
];

for (const name of ['EPSILON', 'MAX_SAFE_INTEGER', 'MIN_SAFE_INTEGER']) {
  cases.push([`${name} has immutable nonenumerable own descriptor`, `var d=Object.getOwnPropertyDescriptor(Number,'${name}');var result=typeof d.value+':'+(d.value===Number.${name})+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+Object.hasOwn(Number,'${name}');`]);
  cases.push([`${name} ignores sloppy assignment and rejects strict assignment`, `var before=Number.${name},result;Number.${name}=5;result=Number.${name}===before;try{(function(){'use strict';Number.${name}=6;})();}catch(e){result+=':'+e.name;}result+=':'+(Number.${name}===before)+':'+(delete Number.${name});`]);
  cases.push([`${name} allows same-value definition and rejects incompatible definition`, `var v=Number.${name},result=Object.defineProperty(Number,'${name}',{value:v})===Number;try{Object.defineProperty(Number,'${name}',{value:0});}catch(e){result+=':'+e.name;}result+=':'+(Number.${name}===v);`]);
}
for (const [name, length, argumentsSource] of [['isFinite',1,'1'],['isNaN',1,'NaN'],['isInteger',1,'1'],['isSafeInteger',1,'1'],['parseInt',2,"'1',10"],['parseFloat',1,"'1'"]]) {
  cases.push([`${name} has standard function and property metadata`, `var f=Number.${name},d=Object.getOwnPropertyDescriptor(Number,'${name}'),n=Object.getOwnPropertyDescriptor(f,'name'),l=Object.getOwnPropertyDescriptor(f,'length');var result=(typeof f==='function')+':'+f.name+':'+(f.length===${length})+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+n.writable+':'+n.enumerable+':'+n.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+':'+Object.hasOwn(f,'prototype');`]);
  cases.push([`${name} is nonconstructible with valid arguments and poisoned own prototype`, `var f=Number.${name},result='';f.prototype={};try{new f(${argumentsSource});result+='constructed';}catch(e){result+=e.name;}var bound=f.bind(null,${argumentsSource});try{new bound();result+=':constructed';}catch(e){result+=':'+e.name;}`]);
  cases.push([`${name} methods are writable configurable and nonenumerable`, `var f=Number.${name},result;try{Number.${name}=7;result=Number.${name}+':'+(Object.keys(Number).indexOf('${name}')===-1)+':'+(delete Number.${name})+':'+Object.hasOwn(Number,'${name}');}finally{Object.defineProperty(Number,'${name}',{value:f,writable:true,configurable:true});}`]);
}

// Each whitespace input is one unchanged guest case, so a failing unit remains
// identifiable. U+0085, U+180E, U+200B and U+2060 intentionally are NOT JS trim.
for (const code of [9,10,11,12,13,32,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288,65279,133,6158,8203,8288]) {
  cases.push([`leading U+${code.toString(16).toUpperCase().padStart(4,'0')} whitespace boundary`, `var s=String.fromCharCode(${code})+'-12.5x';var result=parseInt(s)+':'+parseFloat(s)+':'+Number.parseInt(s)+':'+Number.parseFloat(s);`]);
}

for (const [source, radix] of [
  ['-0','undefined'],['+0','undefined'],['-000','10'],['-0x0','undefined'],
  ['0x10','undefined'],['+0Xf','0'],['-0xF','16'],['0x10','10'],['0x10','8'],
  ['0b11','undefined'],['0o77','undefined'],['0b11','2'],['077','undefined'],
  ['0x','undefined'],['-0x','16'],['+ 1','10'],['  - 1','10'],['--1','10'],
  ['10102','2'],['zz','36'],['Zz','36'],['infinity','36'],['Infinity','10'],
  ['10','2.9'],['10','36.9'],['10','37'],['10','1'],['10','-2'],
  ['10','4294967298'],['10','4294967332'],['10','-4294967294'],['10','-4294967260'],
  ['0x10','4294967296'],['0x10','-0'],['0x10','NaN'],['0x10','Infinity'],['0x10','-Infinity'],
  ['9007199254740991','10'],['9007199254740993','10'],['9007199254740995','10'],
  ['18446744073709551615','10'],['18446744073709551616','10'],['18446744073709551617','10'],
  ['20000000000001','16'],['20000000000003','16'],['ffffffffffffffff','16'],
  ['100000000000000000000000000000000000000000000000000001','2'],
  ['100000000000000000000000000000000000000000000000000011','2'],
  ['7777777777777777777','8'],['vvvvvvvvvvv','32'],
]) {
  cases.push([`parseInt ${JSON.stringify(source)} radix ${radix}`, `var result=parseInt(${JSON.stringify(source)},${radix});`]);
}
for (const source of [
  '', ' ', '.', '+.', '-.', '.5', '1.', '1e', '1e+', '1e-', '1e+2x', '1e-2x',
  '-0', '-0.000', '-0e99', '1_000', '0x10', '0b10', '0o10',
  'Infinity', '+Infinityx', '-Infinityx', 'infinity', 'Inf', 'NaN',
  '1.7976931348623157e308', '1.7976931348623159e308', '-1.7976931348623159e308',
  '5e-324', '2e-324', '-2e-324', '2.2250738585072014e-308',
  '9007199254740993', '9007199254740995', '0.1000000000000000055511151231257827021181583404541015625',
  '1.00000000000000011102230246251565404236316680908203125',
  '1.00000000000000033306690738754696212708950042724609375',
  '1e9999999999999999999999999', '-1e-9999999999999999999999999',
]) {
  cases.push([`parseFloat ${JSON.stringify(source)}`, `var result=parseFloat(${JSON.stringify(source)});`]);
}
cases.push(['parseInt long exact power-radix integer overflows to infinity', `var s='1';for(var i=0;i<1024;i++)s+='0';var result=parseInt(s,2);`]);
cases.push(['parseInt many leading zeroes preserve its first significant digit', `var s='';for(var i=0;i<1200;i++)s+='0';var result=parseInt(s+'fftail',16);`]);
cases.push(['parseFloat many leading zeroes retain fractional exponent meaning', `var s='0.';for(var i=0;i<400;i++)s+='0';var result=parseFloat(s+'1e401tail');`]);
cases.push(['parseFloat long significand retains rounding and prefix boundary', `var s='1.';for(var i=0;i<900;i++)s+='0';var result=parseFloat(s+'1e0tail');`]);

// Shared StringNumericLiteral conversion consumes the complete trimmed input;
// unlike parseFloat/parseInt, a trailing token makes the result NaN. These inputs
// are primitive strings, without broadening Number's object-conversion scope.
for (const source of [
  '', ' ', '\uFEFF12\uFEFF', '\u008512', '12\u0085', '\u180E12', '\u200B12',
  '\u202812\u2029', '\u000B12\u000C', '-0', '+0', '-0e10', '.5', '1.',
  '1e', '1e+', '1e-2', '1.2x', '1_000', 'Infinity', '+Infinity', '-Infinity',
  'Infinityx', 'infinity', 'Inf', 'NaN', '0x10', '0X10', '+0x10', '-0x10',
  '0b10', '0B10', '+0b10', '-0b10', '0o10', '0O10', '+0o10', '-0o10',
  '0x', '0b', '0o', '0x1g', '0b12', '0o18', '077', '\uD8001', '1\uDC00', '1\u0000',
  '0x10000000000000000', '0x10000000000000001', '0x10000000000000800',
  '0x10000000000000801', '0x10000000000001800',
  '0b10000000000000000000000000000000000000000000000000000000000000001',
  '0o2000000000000000000001',
  '1.7976931348623159e308', '-2e-324', '9007199254740993',
]) {
  cases.push([`Number primitive StringNumericLiteral ${JSON.stringify(source)}`, `var result=Number(${JSON.stringify(source)});`]);
}
cases.push(['unary plus shares complete primitive string conversion', String.raw`var inputs=['\uFEFF-0\uFEFF','\u008512','12\u0085','1e','1.25','0x10000000000000801','0b10000000000000000000000000000000000000000000000000000000000000001','-0x1','Infinity','-2e-324','\uD8001'],result='';for(var i=0;i<inputs.length;i++){var n=+inputs[i];result+=n+':'+Object.is(n,-0)+':'+Object.is(n,Number(inputs[i]))+';';}`]);
cases.push(['Math conversion shares primitive StringNumericLiteral boundaries', String.raw`var inputs=['\uFEFF12\uFEFF','\u008512','12\u0085','0x10000000000000801','-0x1','-Infinity','-2e-324'],result='';for(var i=0;i<inputs.length;i++)result+=Math.abs(inputs[i])+',';`]);
cases.push(['primitive StringNumericLiteral scans long nondecimal input and overflow', `var h='0x1',b='0b1',o='0o1';for(var i=0;i<260;i++)h+='0';for(var j=0;j<1040;j++)b+='0';for(var k=0;k<350;k++)o+='0';var result=Number(h)+':'+Number(b)+':'+Number(o)+':'+Number(h+'x');`]);

// §19.2.5 permits implementation-approximated integers in nonpower radices and
// optional zeroing after 20 significant decimal digits. These assertions verify
// Mantle's chosen exact-accumulation policy, not a unique normative requirement.
// Constants are independently computed from exact integer values; reference
// observations remain visible even where Node makes another permitted choice.
const exactPolicy = [
  ['large ternary integer', "var result=parseInt('1222222222222222222222222222222222222222',3);", 8.105110306037953e18],
  ['large base36 integer', "var result=parseInt('zzzzzzzzzzzzzzzzzzzz',36);", 1.3367494538843734e31],
  ['long decimal significand', "var result=parseInt('123456789012345678901234567890123456789',10);", 1.2345678901234568e38],
];

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value: value === 0 ? 0 : value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
// JSON.stringify emits +0 for -0, whereas the Rust JSON writer can emit -0.0.
// Canonicalize only that transport field; the independent negativeZero bit must
// still agree, so a guest sign error remains an assertion failure.
function canonicalNumberTransport(result) {
  return result.type === 'number' && result.value === 0 ? {...result, value: 0} : result;
}
// Node18's TAP transport interprets some raw Unicode/control characters as line
// syntax. Escape names only, one UTF-16 code unit at a time; guest input is intact.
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
  test(`JS Number builtins [Node differential]: ${tapSafeName(name)}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), canonicalNumberTransport(JSON.parse(reference.stdout).result));
  });
}
for (const [name, source, expected] of exactPolicy) {
  test(`JS Number builtins [exact accumulation policy]: ${tapSafeName(name)}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, (t) => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), normalized(expected));
    t.diagnostic(`Implementation policy within §19.2.5 latitude; exact expected ${JSON.stringify(normalized(expected))}; unchanged reference ${JSON.stringify(JSON.parse(reference.stdout))}`);
  });
}
