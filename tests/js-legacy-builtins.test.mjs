import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['safe ASCII and every byte',`var text='';for(var i=0;i<256;i++)text+=String.fromCharCode(i);var result=escape(text);`],
 ['hex width boundaries and surrogate units',`var result=escape(String.fromCharCode(255,256,4095,4096,55296,56319,56320,57343,65535));`],
 ['malformed and lowercase escapes',`var result=unescape('%U0041%u004g%2g%%41%u123%%uabcd%uD800%uDC00%00%C3%A9');`],
 ['single pass decoding',`var result=unescape('%2520%25u0041%2525');`],
 ['missing primitive arguments',`var result=[escape(),unescape(),escape(null),escape(true),escape(-0),escape(Infinity),unescape(false)].join('|');`],
 ['string hint getters and fallback coercion',`var log='',o={get toString(){log+='g';return function(){log+='s';return {};};},get valueOf(){log+='v';return function(){log+='c';return 'é';};}};var result=escape(o)+':'+log;`],
 ['guest conversion yields',`var n=0;var result=escape({toString:function(){for(var i=0;i<3000;i++)n++;return 'ð';}})+':'+n;`],
 ['nested calls',`var result=escape({toString:function(){return unescape('%u0100');}})+':'+unescape({toString:function(){return escape('é');}});`],
 ['throwing getter identity',`var marker={},result=false;try{escape({get toString(){throw marker;}});}catch(e){result=e===marker;}`],
 ['failed conversion TypeError',`var result=false;try{unescape({toString:function(){return {};},valueOf:function(){return {};}});}catch(e){result=e instanceof TypeError;}`],
 ['no surplus argument conversion',`var bad={toString:function(){throw 1;}};var result=escape('x',bad)+unescape('y',bad);`],
 ['global attributes and arities',`var names=['escape','unescape'],result='';for(var i=0;i<names.length;i++){var f=globalThis[names[i]],d=Object.getOwnPropertyDescriptor(globalThis,names[i]),l=Object.getOwnPropertyDescriptor(f,'length');result+=f.name+':'+f.length+':'+d.writable+':'+d.enumerable+':'+d.configurable+':'+l.writable+':'+l.enumerable+':'+l.configurable+';';}`],
 ['nonconstructible functions',`var n=0;try{new escape();}catch(e){if(e instanceof TypeError)n++;}try{new unescape();}catch(e){if(e instanceof TypeError)n++;}try{new Date.prototype.toGMTString();}catch(e){if(e instanceof TypeError)n++;}var result=n;`],
 ['GMT UTC identity and name',`var a=Date.prototype.toGMTString,b=Date.prototype.toUTCString;var d=Object.getOwnPropertyDescriptor(Date.prototype,'toGMTString');var result=(a===b)+':'+a.name+':'+a.length+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
 ['UTC formatting full Date range',`var a=[-8640000000000000,-62198755200000,-62167219200000,-1,0,Date.UTC(2000,1,29,12,34,56),253402300800000,8640000000000000],result='';for(var i=0;i<a.length;i++)result+=new Date(a[i]).toUTCString()+'|';`],
 ['invalid dates and prototype receiver',`var rejected=false;try{Date.prototype.toGMTString();}catch(e){rejected=e instanceof TypeError;}var result=new Date(NaN).toGMTString()+':'+rejected;`],
 ['modern ordinary Date prototype',`var methods=['getTime','valueOf','toUTCString','toGMTString'],caught=0;for(var i=0;i<methods.length;i++){try{Date.prototype[methods[i]]();}catch(e){if(e instanceof TypeError)caught++;}}var result=caught+':'+Object.prototype.toString.call(Date.prototype)+':'+Object.prototype.toString.call(new Date(0))+':'+(Object.getPrototypeOf(Date.prototype)===Object.prototype)+':'+(Date.prototype.constructor===Date);`],
 ['borrowed UTC formatter rejects impostors without coercion',`var n=0,o={valueOf:function(){throw 'wrong';}};try{Date.prototype.toUTCString.call(o);}catch(e){if(e instanceof TypeError)n++;}try{Date.prototype.toGMTString.call(null);}catch(e){if(e instanceof TypeError)n++;}var result=n;`],
 ['alias survives reassignment',`var f=Date.prototype.toGMTString;Date.prototype.toUTCString=function(){return 'replacement';};var result=(f===Date.prototype.toGMTString)+':'+new Date(0).toGMTString();`],
 ['canonical UTC parses for ordinary years',`var a=[-2208988800000,0,Date.UTC(2000,1,29),253402300800000,8640000000000000],result=true;for(var i=0;i<a.length;i++)result=result && Date.parse(new Date(a[i]).toUTCString())===a[i];`],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){test(`JS legacy builtin: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
});}
