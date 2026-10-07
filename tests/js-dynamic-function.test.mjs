import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['parameters precede body with intrinsic string hint',`var log='',F=Function;function part(label,text){return {get toString(){log+=label;return function(){log+=label;return text;};},valueOf:function(){throw 'wrong hint';}};}String=function(){throw 'global String';};var fn=F(part('a','x'),part('b','y'),part('c','return x+y;'));var result=fn(19,23)+':'+log;`],
 ['body throw precedes malformed parameter parsing',`var marker={},log='',result=false;try{Function({toString:function(){log+='p';return ')';}},{toString:function(){log+='b';throw marker;}});}catch(e){result=e===marker&&log==='pb';}`],
 ['abrupt earlier conversion skips later arguments',`var marker={},log='',result=false;try{Function({get toString(){log+='a';throw marker;}},{toString:function(){log+='b';return '';}});}catch(e){result=e===marker&&log==='a';}`],
 ['string-hint fallback conversion order',`var log='',f=Function({get toString(){log+='t';return function(){log+='T';return {};};},get valueOf(){log+='v';return function(){log+='V';return 'return 42;';};}});var result=f()+':'+log;`],
 ['all primitive constructor arguments use ToString',`var f=Function('x',7),g=Function(null),h=Function(undefined),j=Function(true);var result=[f(1),g(),h(),j()].join('|');`],
 ['zero arguments creates empty body',`var f=Function();var result=f()===undefined&&f.name==='anonymous'&&f.length===0;`],
 ['parameter fragments combine across comments',`var f=Function('x/*','*/','return x;');var result=f(42)+':'+f.length;`],
 ['parameter comma text forms shared formal list',`var f=Function('x,y','z','return x+y+z;');var result=f(10,20,12)+':'+f.length;`],
 ['trailing parameter line comment ends at required newline',`var f=Function('x // parameter','return x+1 // body');var result=f(41);`],
 ['HTML open comment parameter',`var f=Function('<!--','');var result=f()===undefined;`],
 ['HTML close comment parameter',String.raw`var f=Function('\n-->','');var result=f()===undefined;`],
 ['HTML body comments remain within function body',String.raw`var a=Function('<!-- body\nreturn 42;'),b=Function('\n--> body\nreturn 43;');var result=a()+':'+b();`],
 ['unclosed parameter comment cannot consume body fragment',`var result=false;try{Function('/*','*/ ) {');}catch(e){result=e instanceof SyntaxError;}`],
 ['body fragment cannot create wrapper side effects',`var touched=0,result=false;try{Function('}); touched=1; (function anonymous(){');}catch(e){result=e instanceof SyntaxError&&touched===0;}`],
 ['parameter fragment cannot create wrapper side effects',`var touched=0,result=false;try{Function('){}); touched=2; (function anonymous(', 'return 1;');}catch(e){result=e instanceof SyntaxError&&touched===0;}`],
 ['global environment excludes constructor caller locals',`var value=42;var f=(function(){var value=3;return Function('return value;');})();var result=f();`],
 ['anonymous metadata does not introduce a self binding',`var anonymous=7;var f=(function(){var anonymous=9;return Function('return anonymous;');})();var a=f();anonymous=11;var result=a+':'+f()+':'+f.name;`],
 ['caller strictness does not constrain duplicate parameters',`var f=(function(){'use strict';return Function('x','x','return [x,this];');})();var v=f(1,42);var result=v[0]+':'+(v[1]===globalThis);`],
 ['strict body imposes its own early errors',`var count=0;try{Function('a','a','"use strict";return a;');}catch(e){if(e instanceof SyntaxError)count++;}try{Function('eval','"use strict";');}catch(e){if(e instanceof SyntaxError)count++;}try{Function('"use strict";with({}){}');}catch(e){if(e instanceof SyntaxError)count++;}var f=Function('"use strict";return this;');var result=count+':'+(f()===undefined);`],
 ['normal function metadata descriptors',`var f=Function('a','b','return a+b;'),n=Object.getOwnPropertyDescriptor(f,'name'),l=Object.getOwnPropertyDescriptor(f,'length'),p=Object.getOwnPropertyDescriptor(f,'prototype');var result=[f.name,f.length,n.writable,n.enumerable,n.configurable,l.writable,l.enumerable,l.configurable,p.writable,p.enumerable,p.configurable,p.value.constructor===f,Object.getPrototypeOf(f)===Function.prototype].join('|');`],
 ['dynamic functions are ordinary constructors',`var F=Function('value','this.value=value;'),o=new F(42),T=Function('return new.target;');var result=o.value+':'+(o instanceof F)+':'+(T()===undefined)+':'+(new T()===T);`],
 ['derived Function constructor uses the derived prototype',`class Derived extends Function{}var f=new Derived('a','return a+1;');var result=f(41)+':'+(f instanceof Derived)+':'+(Object.getPrototypeOf(f)===Derived.prototype)+':'+f.name;`],
 ['explicit super initializes the derived callable receiver',`class Explicit extends Function{constructor(parameter,body){super(parameter,body);this.marker='after super';}}var f=new Explicit('a','return a+1;');var result=f(41)+':'+(f instanceof Explicit)+':'+(Object.getPrototypeOf(f)===Explicit.prototype)+':'+f.marker;`],
 ['bound Function constructors forward parameter strings',`var Bound=Function.bind(null,'a'),f=new Bound('return a+1;');var result=f(41)+':'+(Object.getPrototypeOf(f)===Function.prototype);`],
 ['ordinary call ignores receiver and mutable global binding',`var F=Function;Function=function(){throw 'replacement';};var f=F.call({wrong:true},'return 42;');var result=f();`],
 ['reentrant yielding conversions preserve constructor state',`var log='',F=Function;var f=F({toString:function(){log+='p';for(var i=0;i<3000;i++){}return 'x';}},{toString:function(){log+='b';var g=F('return "return x+1;";');for(var i=0;i<3000;i++){}return g();}});var result=f(41)+':'+log;`],
 ['parameter callbacks can mutate later body conversion',`var body={toString:function(){return 'return 1;';}},p={toString:function(){body.toString=function(){return 'return x+1;';};return 'x';}};var result=Function(p,body)(41);`],
 ['escaped UTF16 remains a string code-unit sequence',`var f=Function('return "\\uD800\\uDFFF";'),s=f();var result=s.length+':'+s.charCodeAt(0)+':'+s.charCodeAt(1);`],
 ['returned function exceptions preserve primitive identity',`var caught;try{Function('throw 7;')();}catch(e){caught=e;}var result=caught;`],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){
 test('JS dynamic Function: '+name,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
  const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
  const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
  assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
  assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
 });
}
