import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ["strict block initialized before statement", "'use strict';var result;{result=f();function f(){return 42;}}result+=':'+typeof f;"],
 ["sloppy block initialized before statement", "var before=typeof f,result;{result=f();function f(){return 42;}}result+=':'+before+':'+f();"],
 ["untaken block creates undefined outer binding", "if(false){function f(){}}var result=typeof f+':'+Object.prototype.hasOwnProperty.call(globalThis,'f');"],
 ["conditional singleton true", "var before=typeof f;if(true)function f(){return 42;}var result=before+':'+f();"],
 ["conditional singleton else", "if(false)function f(){return 1;}else function f(){return 42;}var result=f();"],
 ["conditional singleton untaken", "if(false)function f(){}var result=typeof f+':'+('f' in globalThis);"],
 ["block closure retains lexical state", "var out;{let x=40;out=f;function f(){return ++x;}}var result=out()+':'+out();"],
 ["mutually recursive block functions", "'use strict';var result;{result=even(8);function even(n){return n===0||odd(n-1);}function odd(n){return n!==0&&even(n-1);}}"],
 ["block closure sees lexical TDZ", "var result;try{{f();let x=42;function f(){return x;}}}catch(e){result=e.name;}"],
 ["function parameter suppresses Annex copy", "function g(f){{function f(){return 42;}}return f;}var result=g(7);"],
 ["root lexical suppresses Annex copy", "let f=7;{function f(){return 42;}}var result=f+':'+typeof globalThis.f;"],
 ["ancestor lexical suppresses Annex binding", "function g(){{let f=7;{function f(){return 42;}}}return typeof f;}var result=g();"],
 ["ancestor block function suppresses inner bridge", "function g(){{function f(){return 1;}{function f(){return 2;}}}return f();}var result=g();"],
 ["intervening assignment copied at declaration", "var f=1;{f=42;function f(){return 2;}}var result=f;"],
 ["copy only happens when declaration is reached", "var f=7;done:{if(true)break done;function f(){return 42;}}var result=f;"],
 ["copy timing before and after declaration", "var f=1,result;{result=globalThis.f;function f(){return 2;}result+=':'+globalThis.f();f=3;}result+=':'+f();"],
 ["duplicate sloppy functions last initializer wins", "var result;{result=f();function f(){return 1;}function f(){return 42;}}result+=':'+f();"],
 ["duplicate declaration copies modified local value", "function g(){{function f(){return 1;}f=42;function f(){return 2;}}return f;}var result=g();"],
 ["separate blocks replace outer binding", "{function f(){return 1;}}var a=f;{function f(){return 42;}}var result=a()+':'+f();"],
 ["loop blocks create distinct closure environments", "var a=[];for(let i=0;i<3;i++){a.push(f);function f(){return i;}}var result=a[0]()+':'+a[1]()+':'+a[2]()+':'+f();"],
 ["loop lexical name suppresses bridge", "for(let f=0;f<1;f++){function f(){return 42;}}var result=typeof f;"],
 ["for in lexical closure", "var a=[];for(let k in {x:1,y:2}){a.push(f);function f(){return k;}}var result=a[0]()+a[1]();"],
 ["continue skips bridge with finally scope restoration", "var result=0;for(let i=0;i<3;i++){try{if(i===1)continue;function f(){return i;}result+=f();}finally{result+=10;}}result+=':'+f();"],
 ["switch declarations initialized before case expressions", "var result;switch(2){case f():result=f();break;case 9:function f(){return 2;}break;}result+=':'+typeof f;"],
 ["switch executed declaration copies to outer", "switch(1){case 1:function f(){return 42;}break;}var result=f();"],
 ["switch no match does not copy", "switch(9){case 1:function f(){return 42;}}var result=typeof f;"],
 ["strict switch scope never leaks", "'use strict';var result;switch(1){case 1:result=f();break;default:function f(){return 42;}}result+=':'+typeof f;"],
 ["catch-bound function retains thrown value", "var result;try{throw 42;}catch(e){function f(){return e;}result=f();}result+=':'+f();"],
 ["nested catch parameter permits outer var bridge", "function g(){try{throw 1;}catch(f){{function f(){return 42;}}}return f();}var result=g();"],
 ["finally block closure overrides pending return", "function g(){try{return 1;}finally{return f();function f(){return 42;}}}var result=g();"],
 ["labelled function at top level remains hoisted", "var result=f();label:function f(){return 42;}"],
 ["labelled function in block remains block scoped", "var result;{result=f();label:function f(){return 42;}}result+=':'+f();"],
 ["arrow arguments bridge remains local", "function g(){var old=arguments;var value=(()=>{{function arguments(){return 42;}}return arguments();})();return value+':'+(old===arguments);}var result=g();"],
 ["eval bridge creates configurable global var", "eval('{function f(){return 42;}}');var d=Object.getOwnPropertyDescriptor(globalThis,'f');var result=f()+':'+d.configurable;"],
 ["direct eval bridge suppresses enclosing lexical", "function g(){let f=7;eval('{function f(){return 42;}}');return f;}var result=g();"],
 ["direct eval bridge updates parameter", "function g(f){eval('{function f(){return 42;}}');return f();}var result=g(7);"],
 ["direct eval bridge crosses catch binding", "function g(){try{throw 7;}catch(f){eval('{function f(){return 42;}}');}return f();}var result=g();"],
 ["eval skipped declaration keeps earlier completion", "var result=eval('42; { function f(){} }');"],
 ["global readonly var does not throw in sloppy bridge", "Object.defineProperty(globalThis,'f',{value:7,writable:false,configurable:false});eval('{function f(){return 42;}}');var result=f;"],
 ["global setter invoked with actual closure", "var seen;Object.defineProperty(globalThis,'f',{set:function(v){seen=v();},configurable:true});eval('{function f(){return 42;}}');var result=seen;"],
];
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){test(`JS block function: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
});}

// ES2025 and V8 differ here, so this case has a fixed expectation instead of
// the Node reference. FunctionDeclarationInstantiation appends "arguments" to
// parameterNames when the function has an arguments object, which excludes a
// block function of that name from Annex B hoisting. The pinned Test262 file
// annexB/language/function-code/block-decl-func-skip-arguments.js requires it.
for(const [name,source,expected] of [
 ['normal function keeps its arguments object', "function g(){{function arguments(){return 42;}}return typeof arguments+':'+Object.prototype.toString.call(arguments);}var result=g();", 'object:[object Arguments]'],
]){test(`JS block function ES2025: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(expected));
});}

for(const [name,source] of [
 ['strict duplicate block functions', "'use strict';{function f(){}function f(){}}"],
 ['block let collision', '{let f;function f(){}}'],
 ['block var collision', '{var f;function f(){}}'],
 ['catch parameter collision', 'try{}catch(f){function f(){}}'],
 ['strict conditional declaration', "'use strict';if(true)function f(){}"],
 ['while bare function is invalid', 'while(false)function f(){}'],
 ['switch lexical collision', 'switch(1){case 1:let f;break;default:function f(){}}'],
]) {test(`JS block function early error: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 assert.throws(()=>new vm.Script(source),{name:'SyntaxError'});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,1,actual.stdout+actual.stderr);
 assert.equal(JSON.parse(actual.stdout).error,'compile');
});}
