import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
  ["all unary methods convert only the first argument with number hint", "\nvar names=['abs','floor','ceil','round','trunc','sqrt','sin','cos','tan','asin','acos','atan','exp','log','log10','sign'],result=true;\nfor(var i=0;i<names.length;i++){var name=names[i],calls='',o={};o[Symbol.toPrimitive]=function(h){calls+=h;return 0.5;};\nvar expected=Math[name](0.5),actual=Math[name](o,Symbol('ignored'),{valueOf:function(){throw 'unused';}});\nresult=result && calls==='number' && (actual===expected || actual!==actual&&expected!==expected);}\n"],
  ["binary math converts left to right and ignores surplus arguments", "\nvar names=['pow','atan2'],result=true;\nfor(var i=0;i<names.length;i++){var log='',a={},b={};a[Symbol.toPrimitive]=function(h){log+='a'+h;return 2;};b[Symbol.toPrimitive]=function(h){log+='b'+h;return 3;};\nvar actual=Math[names[i]](a,b,Symbol('ignored'));result=result && actual===Math[names[i]](2,3) && log==='anumberbnumber';}\n"],
  ["min and max convert all arguments even after nan", "\nvar names=['min','max'],result=true;\nfor(var i=0;i<names.length;i++){var log='',a={},b={},c={};a[Symbol.toPrimitive]=function(){log+='a';return NaN;};b[Symbol.toPrimitive]=function(){log+='b';return 2;};c[Symbol.toPrimitive]=function(){log+='c';return 3;};\nvar actual=Math[names[i]](a,b,c);result=result && actual!==actual && log==='abc';}\n"],
  ["a symbol after nan still throws for all argument consumers", "\nvar n=0;try{Math.min(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}try{Math.max(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}\ntry{Math.pow(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}try{Math.atan2(NaN,Symbol());}catch(e){if(e instanceof TypeError)n++;}var result=n===4;\n"],
  ["random never coerces arguments", "\nvar touched=false,bad={};bad[Symbol.toPrimitive]=function(){touched=true;throw 'unused';};var value=Math.random(Symbol(),bad);var result=!touched && value>=0 && value<1;\n"],
  ["missing arguments and zero argument minmax keep intrinsic defaults", "\nvar a=Math.abs(),p=Math.pow(2),t=Math.atan2(2);var result=a!==a && p!==p && t!==t && Math.min()===Infinity && Math.max()===-Infinity && Math.abs(undefined)!==Math.abs(undefined);\n"],
  ["ordinary number conversion getters and fallback order are observable", "\nvar log='',o={get valueOf(){log+='v';return function(){log+='V';return {};};},get toString(){log+='s';return function(){log+='S';return '-3';};}};\nvar result=Math.abs(o)===3 && log==='vVsS';\n"],
  ["conversion is intrinsic and captured math function survives mutation", "\nvar f=Math.pow,log='',a={},b={};a[Symbol.toPrimitive]=function(h){log+='a';Math.pow=function(){throw 'changed';};Number=function(){throw 'global Number';};return 2;};b[Symbol.toPrimitive]=function(h){log+='b';return 3;};\nvar result=f(a,b)===8 && log==='ab';\n"],
  ["abrupt conversion preserves identity and skips later arguments", "\nvar marker={},a={},b={},log='',result=false;a[Symbol.toPrimitive]=function(){log+='a';throw marker;};b[Symbol.toPrimitive]=function(){log+='b';return 2;};\ntry{Math.max(a,b);}catch(e){result=e===marker && log==='a';}\nvar c={};Object.defineProperty(c,Symbol.toPrimitive,{get:function(){throw marker;}});try{Math.abs(c);}catch(e){result=result && e===marker;}\n"],
  ["a late throw after nan remains observable", "\nvar marker={},late={},calls=0,result=false;late[Symbol.toPrimitive]=function(){calls++;throw marker;};\ntry{Math.min(NaN,late);}catch(e){result=e===marker && calls===1;}\n"],
  ["private argument storage ignores poisoned numeric array prototypes", "\nvar calls='',a={},b={};a[Symbol.toPrimitive]=function(){calls+='a';return 7;};b[Symbol.toPrimitive]=function(){calls+='b';return 2;};\nObject.defineProperty(Array.prototype,'0',{configurable:true,get:function(){throw 'scratch get';},set:function(){throw 'scratch set';}});\nObject.defineProperty(Array.prototype,'1',{configurable:true,get:function(){throw 'scratch get';},set:function(){throw 'scratch set';}});\nvar value=Math.min(a,b);delete Array.prototype[0];delete Array.prototype[1];var result=value===2 && calls==='ab';\n"],
  ["nested math calls keep conversion state separate", "\nvar log='',a={},b={},inner={};inner[Symbol.toPrimitive]=function(){log+='i';return 4;};a[Symbol.toPrimitive]=function(){log+='a';return Math.sqrt(inner);};b[Symbol.toPrimitive]=function(){log+='b';return 3;};\nvar result=Math.pow(a,b)===8 && log==='aib';\n"],
  ["boxed symbols throw unless their primitive hook is overridden", "\nvar o=Object(Symbol()),n=0;try{Math.abs(o);}catch(e){if(e instanceof TypeError)n++;}\nObject.defineProperty(o,Symbol.toPrimitive,{value:function(h){return h==='number'?-9:99;}});var result=n===1 && Math.abs(o)===9;\n"],
 ];
for(const [name,source] of cases){
  test('JS Math coercion: '+name,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
    const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
    assert.equal(context.result,true,'reference semantic assertion');
    const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
    assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout),{type:'boolean',value:context.result});
  });
}
