import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['entries key order and own enumerability',`var o=Object.create({inherited:7});o.z=3;o[10]=10;o[2]=2;o.a=4;Object.defineProperty(o,'hidden',{value:9});var result=Object.entries(o).map(function(pair){return pair.join(':');}).join('|');`],
 ['values sparse arrays skip holes and length',`var a=[];a[2]='two';a[0]='zero';a.extra='last';var result=Object.values(a).join(',');`],
 ['entries primitive UTF16 indices',`var result=Object.entries('A😀').map(function(pair){return pair.join(':');}).join('|');`],
 ['entries boxed string indices',`var s=Object('xy');s.extra=7;var result=Object.entries(s).map(function(pair){return pair.join(':');}).join('|');`],
 ['entries ignores inherited getter',`var p={get x(){throw 1;}};var o=Object.create(p);o.a=42;var result=Object.values(o)[0];`],
 ['values getters change later enumerability',`var o={get a(){Object.defineProperty(o,'b',{enumerable:true});return 1;}};Object.defineProperty(o,'b',{value:2,enumerable:false,configurable:true});var result=Object.values(o).join(',');`],
 ['values getters delete later key',`var o={get a(){delete o.b;o.c=3;return 1;},b:2};var result=Object.values(o).join(',');`],
 ['values getter yields and finally returns',`var o={get x(){var n=0;for(var i=0;i<3000;i++)n++;try{return n;}finally{return 42;}}};var result=Object.values(o)[0];`],
 ['entries guest exception propagates',`var result;try{Object.entries({get x(){throw 'caught';}});}catch(e){result=e;}`],
 ['entries reject null',`var result;try{Object.entries(null);}catch(e){result=e.name;}`],
 ['values numeric primitive has no keys',`var result=Object.values(42).length;`],
 ['assign skips null sources and boxes target',`var o=Object.assign(3,null,undefined,{a:1},{a:42});var result=o.a+':'+o.valueOf();`],
 ['assign key order getter setter continuation',`var order='';var target={set a(v){var n=0;while(n<3000)n++;order+='set'+v;}};var source={get a(){order+='get';return 42;}};var result=Object.assign(target,source)===target && order==='getset42';`],
 ['assign rechecks enumerability after getter',`var o={get a(){Object.defineProperty(o,'b',{enumerable:false});return 1;},b:2};var target=Object.assign({},o);var result=Object.keys(target).join(',')+':'+Object.values(target).join(',');`],
 ['assign future nonenum becomes enumerable',`var o={get a(){Object.defineProperty(o,'b',{enumerable:true});return 1;}};Object.defineProperty(o,'b',{value:2,enumerable:false,configurable:true});var result=Object.entries(Object.assign({},o)).map(function(pair){return pair.join(':');}).join('|');`],
 ['assign readonly throws even in sloppy caller',`var o={};Object.defineProperty(o,'b',{value:7});var result;try{Object.assign(o,{a:1,b:2,c:3});}catch(e){result=e.name+':'+o.a+':'+o.b+':'+typeof o.c;}`],
 ['assign setter throw retains earlier writes',`var o={set b(v){throw 'stop';}};var result;try{Object.assign(o,{a:1,b:2,c:3});}catch(e){result=e+':'+o.a+':'+typeof o.c;}`],
 ['assign inherited setter',`var seen=0;var o=Object.create({set x(v){seen=v;}});Object.assign(o,{x:42});var result=seen+':'+o.hasOwnProperty('x');`],
 ['assign boxed string indices are readonly',`var result;try{Object.assign('abc',{'0':'z'});}catch(e){result=e.name;}`],
 ['assign null target throws',`var result;try{Object.assign(null,{a:1});}catch(e){result=e.name;}`],
 ['assign legacy proto setter changes prototype',`var prototype={answer:42};var source=Object.create(null);source.__proto__=prototype;var target=Object.assign({},source);var result=Object.getPrototypeOf(target)===prototype && target.answer===42 && !target.hasOwnProperty('__proto__');`],
 ['assign proto on null prototype stays own data',`var source=Object.create(null);source.__proto__={answer:42};var target=Object.assign(Object.create(null),source);var result=Object.getPrototypeOf(target)===null && Object.prototype.hasOwnProperty.call(target,'__proto__') && target.__proto__.answer===42;`],
 ['assign own proto property shadows inherited accessor',`var source=Object.create(null);source.__proto__=42;var target={};Object.defineProperty(target,'__proto__',{value:1,writable:true,configurable:true});Object.assign(target,source);var result=target.__proto__===42 && Object.getPrototypeOf(target)===Object.prototype;`],
 ['assign inherited data property shadows proto accessor',`var base=Object.create(null);base.__proto__=1;var target=Object.create(base);var source=Object.create(null);source.__proto__=42;Object.assign(target,source);var result=target.__proto__===42 && Object.getPrototypeOf(target)===base;`],
 ['legacy prototype descriptor and primitive receiver',`var d=Object.getOwnPropertyDescriptor(Object.prototype,'__proto__');var result=!d.enumerable && d.configurable && d.get.call(1)===Number.prototype && d.get.call('x')===String.prototype && d.set.call(1,null)===undefined && (1).__proto__===Number.prototype && 'x'.__proto__===String.prototype;`],
 ['legacy prototype invalid values are ignored',`var o={};var d=Object.getOwnPropertyDescriptor(Object.prototype,'__proto__');var result=d.set.call(o,1)===undefined && Object.getPrototypeOf(o)===Object.prototype;`],
 ['legacy prototype null receiver rejects',`var d=Object.getOwnPropertyDescriptor(Object.prototype,'__proto__');var result=0;try{d.get.call(null);}catch(e){if(e.name==='TypeError')result++;}try{d.set.call(undefined,1);}catch(e){if(e.name==='TypeError')result++;}`],
 ['prototype mutation rejects cycles and nonextensible target',`var o={},p=Object.getPrototypeOf(o),result=0;try{o.__proto__=o;}catch(e){if(e.name==='TypeError')result++;}Object.preventExtensions(o);if(Object.setPrototypeOf(o,p)===o)result++;try{Object.setPrototypeOf(o,null);}catch(e){if(e.name==='TypeError')result++;}try{o.__proto__=null;}catch(e){if(e.name==='TypeError')result++;}`],
 ['Object prototype is immutable but null identity permitted',`var result=0;if(Object.setPrototypeOf(Object.prototype,null)===Object.prototype)result++;try{Object.setPrototypeOf(Object.prototype,Object.create(null));}catch(e){if(e.name==='TypeError')result++;}`],
 ['setPrototypeOf primitive passes through with valid prototype',`var result=Object.setPrototypeOf(42,null);`],
 ['padding defaults and repeated clipping',`var result='x'.padStart(5)+':'+ 'x'.padEnd(6,'abc')+':'+ 'word'.padStart(2,'x');`],
 ['padding truncates length and preserves code units',String.raw`var result='x'.padStart(4.9,'😀')+':'+ '\uD800'.padEnd(3,'\uD801');`],
 ['padding empty filler permits infinity',`var result='x'.padStart(Infinity,'')+':'+ 'x'.padEnd(-3,'!')+':'+ 'x'.padStart(NaN);`],
 ['padding coercion order and hint',`var log='';var receiver={toString:function(){log+='r';return 'x';}};var length={valueOf:function(){log+='n';return 3;}};var filler={toString:function(){log+='p';return '!';}};var result=String.prototype.padStart.call(receiver,length,filler)+':'+log;`],
 ['padding does not coerce unneeded filler',`var result='long'.padEnd(2,{toString:function(){throw 1;}});`],
 ['padding null receiver throws before arguments',`var result;try{String.prototype.padStart.call(null,{valueOf:function(){throw 1;}});}catch(e){result=e.name;}`],
 ['replaceAll literal nonoverlap',`var result='aaaaa'.replaceAll('aa','x');`],
 ['replaceAll empty search UTF16 positions',`var result='😀'.replaceAll('','-');`],
 ['replaceAll substitution strings',`var result='abac'.replaceAll('a',"[$$][$&][$\u0060][$'][$1]");`],
 ['replaceAll global regex capture substitutions',`var result='a1 b22'.replaceAll(/([a-z])([0-9]+)/g,'$2-$1-$$-$&-$3');`],
 ['replaceAll optional capture substitution',`var result='a ab'.replaceAll(/a(b)?/g,'[$1]');`],
 ['replaceAll non-global regex rejects before coercion',`var result;try{String.prototype.replaceAll.call({toString:function(){throw 'receiver';}},/x/,'y');}catch(e){result=e.name;}`],
 ['replaceAll callback UTF16 offsets and input',`var offsets=[];var result='😀a😀'.replaceAll('😀',function(match,index,input){offsets.push(index);return input.length+match.length;})+':'+offsets.join(',');`],
 ['replaceAll regex callback capture arguments',`var result='a1 b2'.replaceAll(/([a-z])([0-9])/g,function(all,letter,digit,index,input){return letter+digit+index+input.length;});`],
 ['replaceAll callback returns object with string hint',`var result='xx'.replaceAll('x',function(){return {toString:function(){return 'right';},valueOf:function(){return 'wrong';}};});`],
 ['replaceAll callback apply property ignored',`var f=function(){return 'ok';};f.apply=function(){throw 'wrong';};var result='x'.replaceAll('x',f);`],
 ['replaceAll callback yield and guest exception',`var count=0,result;try{'xx'.replaceAll('x',function(){for(var i=0;i<3000;i++){}if(++count===2)throw 'stop';return 'y';});}catch(e){result=e+':'+count;}`],
 ['replaceAll all coercions happen with string hint',`var log='';var receiver={toString:function(){log+='r';return 'xx';}};var search={toString:function(){log+='s';return 'x';}};var replacement={toString:function(){log+='p';return 'y';}};var result=String.prototype.replaceAll.call(receiver,search,replacement)+':'+log;`],
 ['replaceAll missing replacement becomes undefined',`var result='ax'.replaceAll('x');`],
 ['replaceAll no match still coerces replacement',`var seen=0;var result='abc'.replaceAll('z',{toString:function(){seen++;return 'q';}})+':'+seen;`],
 ['replaceAll regex lastIndex resets before callbacks',`var re=/x/g;re.lastIndex=9;var result='xx'.replaceAll(re,function(){return re.lastIndex;})+':'+re.lastIndex;`],
 ['replaceAll readonly lastIndex throws',`var re=/x/g;Object.defineProperty(re,'lastIndex',{writable:false});var result;try{'x'.replaceAll(re,'y');}catch(e){result=e.name;}`],
 ['replaceAll empty regex progresses',`var result='ab'.replaceAll(/(?:)/g,'-');`],
 ['builder builtins are not constructors',`var names=[Object.entries,Object.values,Object.assign,String.prototype.padStart,String.prototype.padEnd,String.prototype.replaceAll];var result=0;for(var i=0;i<names.length;i++){try{new names[i]();}catch(e){if(e.name==='TypeError')result++;}}`],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){test(`JS builder builtin: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
});}
