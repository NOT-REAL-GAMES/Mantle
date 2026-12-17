import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const cases = [
  ['strict direct eval', "function f(){'use strict';return eval('var secret=1;secret;');}var result=f();"],
  ['strict source direct eval', `function f(){return eval('"use strict";var secret=1;secret;');}var result=f();`],
  ['strict eval isolates declarations and closes over caller', "function f(x){'use strict';var saved=eval('var local=x+1;(function(){return local;});');return typeof local+':'+saved();}var result=f(41);"],
  ['class rejects bound arrow heritage', "var B=(()=>0).bind(null);B.prototype={};var result='accepted';try{class C extends B{}}catch(e){result=e.name;}"],
  ['class bound ordinary heritage constructible', "function A(v){this.n=v;}var Bound=A.bind(null,40);Bound.prototype=A.prototype;class B extends Bound{}var result=new B().n;"],
  ['class super array length receiver truncates', "class A{}class C extends A{m(){super.length=1;}}var a=[1,2,3];C.prototype.m.call(a);var result=a.length+':'+a[1];"],
  ['class super array nonconfigurable truncation', "class A{}class C extends A{m(){super.length=0;}}var a=[1,2,3];Object.defineProperty(a,'1',{configurable:false});var result;try{C.prototype.m.call(a);}catch(e){result=e.name+':'+a.length+':'+a[1]+':'+a[2];}"],
  ['class super arguments receiver remains mapped', "class A{}class C extends A{m(){super[0]=42;}}function f(a){C.prototype.m.call(arguments);return a;}var result=f(1);"],
  ['class super boxed string index readonly', "class A{}class C extends A{m(){super[0]='x';}}var a=new String('ab');var result;try{C.prototype.m.call(a);}catch(e){result=e.name+':'+a[0];}"],
  ['class super key mutation changes base', "class A{}A.prototype.x=1;class B extends A{m(){return super[(Object.setPrototypeOf(B.prototype,{x:2}),'x')];}}var result=new B().m();"],
  ['class super call key mutation changes base', "class A{m(){return 1;}}class B extends A{m(){return super[(Object.setPrototypeOf(B.prototype,{m:function(){return this.n;}}),'m')]();}}var b=new B;b.n=42;var result=b.m();"],
  ['class super setter key mutation changes base', "class A{}class B extends A{m(){super[(Object.setPrototypeOf(B.prototype,{set x(v){this.n=v;}}),'x')]=42;}}var b=new B;b.m();var result=b.n;"],
  ['class super uninitialized this prevents key effects', "var changed=false;class A{}class B extends A{constructor(){super[(changed=true,'x')];}}var result;try{new B;}catch(e){result=e.name+':'+changed;}"],
  ['class heritage is strict', 'var result;try{class C extends (heritageUndeclared=class{}){}}catch(e){result=e.name;}'],
  ['class null super base still evaluates computed key', "class A extends null{m(){return super[(globalThis.trace=42,'x')];}}globalThis.trace=0;var result;try{A.prototype.m.call({});}catch(e){result=e.name+':'+trace;}"],
  ["class constructor and prototype methods", "class A{constructor(n){this.n=n;}get(){return this.n;}}var result=new A(42).get();"],
  ["class lexical TDZ", "var result;try{new A();}catch(e){result=e.name;}class A{}result+=':'+typeof globalThis.A;"],
  ["class mutable outer immutable inner name", "class A{self(){return A;}change(){A=1;}}var a=new A;var old=A;A=42;var result=a.self()===old;try{a.change();}catch(e){result+=':'+e.name+':'+A;}"],
  ["class expression inner name", "var A=class Inner{self(){return Inner;}};var result=new A().self()===A;result+=':'+typeof Inner+':'+A.name;"],
  ["class anonymous variable inferred name", "var A=class{};var result=A.name+':'+A.length;"],
  ["class methods strict", "class A{run(){classUndeclared=42;}}var result;try{new A().run();}catch(e){result=e.name;}"],
  ["class cannot call and method cannot construct", "class A{m(){}}var result='';try{A();}catch(e){result=e.name;}try{new A.prototype.m();}catch(e){result+=':'+e.name;}result+=':'+typeof A.prototype.m.prototype;"],
  ["class constructor method descriptors", "class A{m(){}}var p=Object.getOwnPropertyDescriptor(A,'prototype'),m=Object.getOwnPropertyDescriptor(A.prototype,'m'),c=Object.getOwnPropertyDescriptor(A.prototype,'constructor');var result=p.writable+':'+p.enumerable+':'+p.configurable+':'+m.writable+':'+m.enumerable+':'+m.configurable+':'+c.enumerable;"],
  ["class instance accessors and borrowed receiver", "class A{get x(){return this.n;}set x(v){this.n=v;}getThis(){return this;}}var a=new A;a.x=42;var result=a.x+':'+(a.getThis.call({n:2}).n);"],
  ["class static inheritance receiver", "class A{static get n(){return this.v;}static set n(v){this.v=v;}static method(){return this.n;}}class B extends A{}B.n=42;var result=B.method()+':'+typeof A.n+':'+(Object.getPrototypeOf(B)===A);"],
  ["class default derived forwards arguments", "class A{constructor(a,b){this.n=a+b;}}class B extends A{}var b=new B(40,2);var result=b.n+':'+(b instanceof A)+':'+(b instanceof B);"],
  ["class new target propagates", "class A{constructor(){this.target=new.target;}}class B extends A{constructor(){super();}}var result=new B().target===B;"],
  ["class arrow shares super initialized this", "class A{constructor(v){this.n=v;}}class B extends A{constructor(){var f=()=>this.n;super(42);this.f=f;}}var result=new B().f();"],
  ["class this before super rejects", "class A{}class B extends A{constructor(){(()=>this)();super();}}var result;try{new B;}catch(e){result=e.name;}"],
  ["class double super side effects", "var calls=0;class A{constructor(){calls++;}}class B extends A{constructor(){super();super();}}var result;try{new B;}catch(e){result=e.name+':'+calls;}"],
  ["class derived primitive rejects after finally", "var done=false;class A{}class B extends A{constructor(){try{return 42;}finally{done=true;}}}var result;try{new B;}catch(e){result=e.name+':'+done;}"],
  ["class derived undefined requires this", "class A{}class B extends A{constructor(){return;}}var result;try{new B;}catch(e){result=e.name;}"],
  ["class derived may return object without super", "class A{}class B extends A{constructor(){return {n:42};}}var result=new B().n;"],
  ["class extends null explicit return", "class A extends null{constructor(){return Object.create(new.target.prototype);}}var a=new A;var result=(Object.getPrototypeOf(A.prototype)===null)+':'+(a instanceof A);"],
  ["class extends null default rejects", "var result;try{new (class extends null{});}catch(e){result=e.name;}"],
  ["class extends nonconstructor rejects", "var result='';try{class A extends {}{}}catch(e){result=e.name;}try{class B extends (()=>1){}}catch(e){result+=':'+e.name;}"],
  ["class computed keys order and lexical this", "var trace='';var o={key:'answer',make:function(){return class{[(trace+='a',this.key)](){return 42;}[(trace+='b','other')](){}};}};var A=o.make();var result=new A().answer()+':'+trace;"],
  ["class computed name TDZ", "var result;try{class A{[A](){}}}catch(e){result=e.name;}"],
  ["class computed name strict", "var result;try{class A{[(computedUndeclared=1)](){}}}catch(e){result=e.name;}"],
  ["class super getter uses receiver", "class A{get x(){return this.n;}}class B extends A{m(){return super.x;}}var b=new B;b.n=42;var result=b.m();"],
  ["class super setter uses receiver", "class A{set x(v){this.n=v;}}class B extends A{m(){super.x=42;}}var b=new B;b.m();var result=b.n+':'+typeof A.prototype.n;"],
  ["class super method receiver and arrow", "class A{m(){return this.n;}}class B extends A{m(){return (()=>super.m())();}}var b=new B;b.n=42;var result=b.m();"],
  ["class super constructor captured before arguments", "class A{constructor(){this.n=42;}}class Other{constructor(){this.n=7;}}class B extends A{constructor(){super(Object.setPrototypeOf(B,Other));}}var result=new B().n;"],
  ["class super nonextensible receiver", "class A{}class B extends A{m(){super.x=42;}}var b=Object.preventExtensions(new B);var result;try{b.m();}catch(e){result=e.name+':'+typeof b.x;}"],
  ["class bound constructor new target", "class A{constructor(n){this.n=n;this.target=new.target;}}var B=A.bind(null,42);var b=new B;var result=b.n+':'+(b.target===A)+':'+(b instanceof A);"],
  ["class method override accessor pair", "class A{get x(){return 1;}set x(v){this.n=v;}get x(){return this.n;}m(){}}var a=new A;a.x=42;var d=Object.getOwnPropertyDescriptor(A.prototype,'x');var result=a.x+':'+d.get.name+':'+d.set.name+':'+d.enumerable;"],
  ["class prototype property reserved", "var result;try{class A{static ['prototype'](){}}}catch(e){result=e.name;}"],
  ["class nested arrow new target", "class A{constructor(){this.f=()=>()=>new.target;}}var result=new A().f()()===A;"],
  ["class ordinary function superclass", "function A(n){this.n=n;this.target=new.target;}class B extends A{}var b=new B(42);var result=b.n+':'+(b.target===B);"],

  ["lexical block shadowing", "let x=1;var result;{let x=42;result=x;}result+=\":\"+x;"],
  ["lexical const assignment throws", "const x=1;var result;try{x=2;}catch(e){result=e.name+\":\"+x;}"],
  ["lexical TDZ reads throw", "var result;try{{result=x;let x=1;}}catch(e){result=e.name;}"],
  ["lexical TDZ typeof throws", "var result;try{{result=typeof x;const x=1;}}catch(e){result=e.name;}"],
  ["lexical TDZ assignment throws", "var result;try{{x=42;let x;}}catch(e){result=e.name;}"],
  ["lexical self initializer TDZ", "var result;try{let x=x;}catch(e){result=e.name;}"],
  ["lexical declarations initialize in order", "let a=1,b=a+41;var result=b;"],
  ["lexical uninitialized let is undefined", "let x;var result=typeof x;"],
  ["lexical closure cell shared", "let x=1;const f=()=>x;x=42;var result=f();"],
  ["lexical block closure survives exit", "var f;{let x=42;f=()=>x;}var result=f()+\":\"+typeof x;"],
  ["lexical catch binding shadow", "let x=7;var f;try{throw 42;}catch(x){let y=x;f=()=>y;}var result=f()+\":\"+x;"],
  ["lexical finally scopes", "let x=1;var result;try{let x=2;throw x;}catch(e){const x=e+3;result=x;}finally{let x=9;result+=\":\"+x;}result+=\":\"+x;"],
  ["lexical switch case TDZ", "var result;try{switch(1){case 1:result=typeof x;break;case 2:let x=42;}}catch(e){result=e.name;}"],
  ["lexical switch scope exits on break", "let x=42;switch(1){case 1:let x=7;break;}var result=x;"],
  ["lexical labeled block cleanup", "let x=42;done:{let x=1;break done;}var result=x;"],
  ["lexical per iteration closures", "var fs=[];for(let i=0;i<3;i++){fs.push(()=>i);}var result=fs.map(f=>f()).join(\",\")+\":\"+typeof i;"],
  ["lexical continue clones iteration", "var fs=[];for(let i=0;i<3;i++){fs.push(()=>i);continue;}var result=fs.map(f=>f()).join(\",\");"],
  ["lexical finally continue clones iteration", "var fs=[];for(let i=0;i<3;i++){try{continue;}finally{fs.push(()=>i);}}var result=fs.map(f=>f()).join(\",\");"],
  ["lexical initial loop closure distinct", "var values=[];for(let i=0,f=()=>i;i<3;i++){values.push(f());}var result=values.join(\",\");"],
  ["lexical loop condition closures", "var fs=[];for(let i=0;(fs.push(()=>i),i<2);i++){}var result=fs.map(f=>f()).join(\",\");"],
  ["lexical nested labeled continue", "var fs=[];outer:for(let i=0;i<3;i++){for(let j=0;j<2;j++){fs.push(()=>i+\":\"+j);continue outer;}}var result=fs.map(f=>f()).join(\",\");"],
  ["lexical const for update throws", "var result;try{for(const i=0;i<1;i++){}}catch(e){result=e.name+\":\"+typeof i;}"],
  ["lexical for in captures", "var fs=[];for(const key in {a:1,b:2,c:3}){fs.push(()=>key);}var result=fs.map(f=>f()).join(\",\")+\":\"+typeof key;"],
  ["lexical for in continue cleanup", "var fs=[];for(let key in {a:1,b:2}){try{fs.push(()=>key);continue;}finally{let local=1;}}var result=fs.map(f=>f()).join(\",\");"],
  ["lexical for in RHS TDZ", "let obj={a:1};var result;try{for(let obj in obj){}}catch(e){result=e.name;}"],
  ["lexical eval has its own lexical scope", "function f(){let x=1;var inside=eval(\"let x=42;x;\");return inside+\":\"+x;}var result=f();"],
  ["lexical eval closure retains binding", "var f=eval(\"let x=42;()=>x;\");var result=f()+\":\"+typeof x;"],
  ["lexical eval var conflicts with outer let", "function f(){let x=1;try{eval(\"var x=2;\");}catch(e){return e.name+\":\"+x;}}var result=f();"],
  ["lexical arguments shadows implicit binding", "function f(){let arguments=42;return arguments;}var result=f(7);"],
  ["global lexical binding stays off object", "let privateGlobal=42;var result=privateGlobal+\":\"+typeof globalThis.privateGlobal;"],
  ["global lexical shadows configurable property", "globalThis.sameName=1;let sameName=42;var result=sameName+\":\"+globalThis.sameName;"],
  ["arrow concise return", "var f=(a,b)=>a+b;var result=f(40,2);"],
  ["arrow block return", "var f=(a)=>{const b=2;return a+b;};var result=f(40);"],
  ["arrow lexical this", "var o={x:42,make:function(){return ()=>this.x;}};var f=o.make();var result=f.call({x:7});"],
  ["arrow strict undefined this", "function f(){\"use strict\";return ()=>this;}var result=f()()===undefined;"],
  ["arrow nested lexical this", "var o={x:42,f:function(){return ()=>()=>this.x;}};var result=o.f()()();"],
  ["arrow lexical arguments", "function f(a){return ()=>arguments[0];}var result=f(42)(1);"],
  ["arrow arguments parameter shadow", "var f=(arguments)=>arguments;var result=f(42);"],
  ["arrow own var arguments", "function f(){return ()=>{var arguments=42;return arguments;};}var result=f(7)();"],
  ["arrow bound this ignored arguments retained", "var o={x:40,f:function(){return (a)=>this.x+a;}};var f=o.f().bind({x:1},2);var result=f();"],
  ["arrow rejects construct and omits prototype", "var f=()=>1;var result=typeof f.prototype;try{new f();}catch(e){result+=\":\"+e.name;}"],
  ["arrow object expression body", "var f=()=>({answer:42});var result=f().answer;"],
  ['numeric coercion', 'var result=("40"-0)+2;'],
  ['string addition', 'var result=40+"2";'],
  ['shared strings stay immutable', 'var a="hello";var b=a;b+=" world";var o={value:a};var result=a+":"+o.value+":"+b;'],
  ['short circuit', 'var x=0;false&&(x=1);true||(x=2);var result=x;'],
  ['hoisted declaration', 'var result=f(42);function f(n){return n;}'],
  ['closure cell', 'var f=(function(){var n=0;return function(){return ++n;};})();f();var result=f();'],
  ['constructor prototype', 'function C(v){this.v=v;}C.prototype.get=function(){return this.v;};var result=new C(42).get();'],
  ['argument mapping', 'function f(a){arguments[0]=42;return a;}var result=f(1);'],
  ['duplicate parameter mapping', 'function f(a,a){arguments[0]=9;arguments[1]=42;return a;}var result=f(1,2);'],
  ['deleted argument mapping', 'function f(a){delete arguments[0];arguments[0]=42;return a;}var result=f(1);'],
  ['argument descriptor detach', 'function f(a){Object.defineProperty(arguments,"0",{value:42,writable:false});a=1;return arguments[0];}var result=f(9);'],
  ['arguments parameter', 'function f(arguments){return arguments;}var result=f(42);'],
  ['arguments callee identity', 'function f(){return arguments.callee===f;}var result=f();'],
  ['literal replaces accessor', 'var o={set x(v){throw 9;},x:42};var result=o.x;'],
  ['strict arguments', 'function f(a){"use strict";arguments[0]=42;return a;}var result=f(1);'],
  ['method this', 'var a={n:42,f:function(){return this.n;}};var result=(a.f)();'],
  ['missing typeof', 'var result=typeof doesNotExist;'],
  ['global descriptor creates identifier binding', 'Object.defineProperty(globalThis,"freshBinding",{value:function(){return 42;},writable:true,configurable:true});var result=typeof freshBinding+":"+freshBinding();'],
  ['global descriptor updates existing var', 'var globalValue=1;Object.defineProperty(globalThis,"globalValue",{value:42});var result=globalValue+":"+globalThis.globalValue+":"+Object.getOwnPropertyDescriptor(globalThis,"globalValue").value;'],
  ['global descriptor assignment updates property', 'Object.defineProperty(globalThis,"globalValue",{value:1,writable:true,configurable:true});globalValue=42;var result=globalValue+":"+globalThis.globalValue;'],
  ['global getter invoked by read and typeof', 'var reads=0;Object.defineProperty(globalThis,"globalGetter",{configurable:true,get:function(){reads++;return this===globalThis?42:0;}});var value=globalGetter;var kind=typeof globalGetter;var result=value+":"+kind+":"+reads;'],
  ['global accessor setter receiver', 'Object.defineProperty(globalThis,"globalAccessor",{configurable:true,get:function(){return this.backingValue;},set:function(value){this.backingValue=value;}});globalAccessor=42;var result=globalAccessor+":"+globalThis.globalAccessor;'],
  ['global getter throws through finally', 'var cleaned=false;Object.defineProperty(globalThis,"globalGetter",{get:function(){throw 42;}});var result;try{try{globalGetter;}finally{cleaned=true;}}catch(e){result=e+":"+cleaned;}'],
  ['global readonly sloppy assignment', 'Object.defineProperty(globalThis,"globalReadonly",{value:7});var assigned=(globalReadonly=42);var result=globalReadonly+":"+assigned;'],
  ['global readonly strict assignment', 'Object.defineProperty(globalThis,"globalReadonly",{value:7});var result;try{(function(){"use strict";globalReadonly=42;})();}catch(e){result=e.name+":"+globalReadonly;}'],
  ['global descriptor preserves parameter shadow', 'Object.defineProperty(globalThis,"shadowed",{value:7});function f(shadowed){shadowed=42;return shadowed;}var result=f(1)+":"+shadowed;'],
  ['global descriptor preserves local shadow', 'Object.defineProperty(globalThis,"shadowed",{get:function(){throw 0;}});function f(){var shadowed=42;return shadowed;}var result=f();'],
  ['global descriptor preserves catch shadow', 'Object.defineProperty(globalThis,"shadowed",{value:7});var result;try{throw 42;}catch(shadowed){result=shadowed;}result+=":"+shadowed;'],
  ['global configurable deletion removes identifier', 'Object.defineProperty(globalThis,"globalDeleted",{value:42,configurable:true});var removed=delete globalThis.globalDeleted;var result=removed+":"+typeof globalDeleted;'],
  ['global nonconfigurable deletion retains identifier', 'Object.defineProperty(globalThis,"globalKept",{value:42});var removed=delete globalThis.globalKept;var result=removed+":"+globalKept;'],
  ['global inherited property resolves identifier', 'var prototype={inheritedGlobal:42};Object.setPrototypeOf(globalThis,prototype);var result=inheritedGlobal;'],
  ['global inherited data write creates own property', 'var prototype={inheritedGlobal:7};Object.setPrototypeOf(globalThis,prototype);inheritedGlobal=42;var result=inheritedGlobal+":"+prototype.inheritedGlobal+":"+globalThis.hasOwnProperty("inheritedGlobal");'],
  ['global inherited accessor receiver', 'var prototype={get inheritedGlobal(){return this.savedGlobal;},set inheritedGlobal(value){this.savedGlobal=value;}};Object.setPrototypeOf(globalThis,prototype);inheritedGlobal=42;var result=inheritedGlobal+":"+globalThis.savedGlobal;'],
  ['global script var stays nonconfigurable', 'var declaredGlobal=42;var configurable=Object.getOwnPropertyDescriptor(globalThis,"declaredGlobal").configurable;var removed=delete globalThis.declaredGlobal;var result=configurable+":"+removed+":"+declaredGlobal;'],
  ['global eval var is configurable', 'eval("var evalCreated=42;");var configurable=Object.getOwnPropertyDescriptor(globalThis,"evalCreated").configurable;var removed=delete globalThis.evalCreated;var result=configurable+":"+removed+":"+typeof evalCreated;'],
  ['global eval declaration preserves existing descriptor', 'Object.defineProperty(globalThis,"existingGlobal",{value:7});eval("var existingGlobal=42;");var result=existingGlobal+":"+Object.getOwnPropertyDescriptor(globalThis,"existingGlobal").writable;'],
  ['global direct eval local declaration stays local', 'function f(){eval("var evalLocal=42;");return evalLocal;}var value=f();var result=value+":"+typeof evalLocal+":"+globalThis.hasOwnProperty("evalLocal");'],
  ['global inherited strict method receiver', 'var prototype={inheritedMethod:function(){"use strict";return this===undefined;}};Object.setPrototypeOf(globalThis,prototype);var result=inheritedMethod()+":"+globalThis.inheritedMethod();'],
  ['global yielding getter typeof awaits finally return', 'Object.defineProperty(globalThis,"slowGlobal",{get:function(){var n=0;for(var i=0;i<1300;i++)n++;try{return n;}finally{return "done";}}});var result=typeof slowGlobal+":"+slowGlobal;'],
  ['global strict nonconfigurable deletion throws', 'Object.defineProperty(globalThis,"keptGlobal",{value:42});var result;try{(function(){"use strict";delete globalThis.keptGlobal;})();}catch(e){result=e.name+":"+keptGlobal;}'],
  ['global nonconfigurable writable transition', 'Object.defineProperty(globalThis,"transitionGlobal",{value:42,writable:true});Object.defineProperty(globalThis,"transitionGlobal",{writable:false});Object.defineProperty(globalThis,"transitionGlobal",{value:42});var error="";try{Object.defineProperty(globalThis,"transitionGlobal",{value:43});}catch(e){error=e.name;}var result=transitionGlobal+":"+Object.getOwnPropertyDescriptor(globalThis,"transitionGlobal").writable+":"+error;'],
  ['global nonconfigurable NaN same value', 'Object.defineProperty(globalThis,"nanGlobal",{value:NaN});Object.defineProperty(globalThis,"nanGlobal",{value:NaN});var result=isNaN(nanGlobal);'],
  ['global nonconfigurable negative zero differs', 'Object.defineProperty(globalThis,"zeroGlobal",{value:-0});var error="";try{Object.defineProperty(globalThis,"zeroGlobal",{value:0});}catch(e){error=e.name;}var result=error+":"+(1/zeroGlobal);'],
  ['global configurable data accessor conversion', 'Object.defineProperty(globalThis,"convertedGlobal",{value:42,writable:true,configurable:true});Object.defineProperty(globalThis,"convertedGlobal",{get:function(){return 7;}});var before=convertedGlobal;Object.defineProperty(globalThis,"convertedGlobal",{value:9});var result=before+":"+convertedGlobal+":"+Object.getOwnPropertyDescriptor(globalThis,"convertedGlobal").writable;'],
  ['global explicit undefined getter clears accessor', 'Object.defineProperty(globalThis,"clearedGlobal",{get:function(){return 42;},configurable:true});Object.defineProperty(globalThis,"clearedGlobal",{get:undefined});var descriptor=Object.getOwnPropertyDescriptor(globalThis,"clearedGlobal");var result=typeof clearedGlobal+":"+descriptor.hasOwnProperty("get")+":"+typeof descriptor.get;'],
  ['global explicit undefined setter clears accessor', 'var backing=1;Object.defineProperty(globalThis,"clearedSetter",{get:function(){return backing;},set:function(v){backing=v;},configurable:true});Object.defineProperty(globalThis,"clearedSetter",{set:undefined});clearedSetter=42;var result=clearedSetter;'],
  ['catch scope', 'var e=40;var result=0;try{throw 2;}catch(e){result=e;}result+=e;'],
  ['finally normal order', 'var result="";try{result+="t";}finally{result+="f";}result+="a";'],
  ['finally after catch', 'var result="";try{throw 3;}catch(e){result+="c"+e;}finally{result+="f";}'],
  ['finally propagates throw', 'var result="";try{try{throw 3;}finally{result+="f";}}catch(e){result+=e;}'],
  ['finally return snapshot', 'var x=1;function f(){try{return x;}finally{x=2;}}var result=f()+":"+x;'],
  ['finally pending object remains reference', 'function f(){var x={n:1};try{return x;}finally{x.n=42;}}var result=f().n;'],
  ['finally return overrides return', 'function f(){try{return 1;}finally{return 42;}}var result=f();'],
  ['finally return overrides throw', 'function f(){try{throw 1;}finally{return 42;}}var result=f();'],
  ['finally throw overrides return', 'function f(){try{return 1;}finally{throw 42;}}var result;try{f();}catch(e){result=e;}'],
  ['finally after catch return', 'var x=0;function f(){try{throw 3;}catch(e){return e;}finally{x=4;}}var result=f()+":"+x;'],
  ['finally continue and break', 'var result="";for(var i=0;i<4;i++){try{if(i===1)continue;if(i===2)break;result+="t"+i;}finally{result+="f"+i;}}'],
  ['finally labeled outer continue', 'var result="";outer:for(var i=0;i<3;i++){for(var j=0;j<2;j++){try{result+=i;continue outer;}finally{result+="f";}}}'],
  ['finally chained labels', 'var result="";outer:inner:for(var i=0;i<2;i++){try{continue outer;}finally{result+=i;}}'],
  ['finally labeled try exit', 'var result="";label:try{result+="t";break label;}finally{result+="f";}'],
  ['finally unlabeled break ignores block label', 'var result="";for(var i=0;i<2;i++){label:{try{result+="t";break;}finally{result+="f";}}result+="bad";}'],
  ['finally continue overrides return', 'function f(){for(var i=0;i<2;i++){try{return 1;}finally{continue;}}return 42;}var result=f();'],
  ['finally break overrides throw', 'var result=0;outer:{try{throw 1;}finally{result=42;break outer;}}'],
  ['finally nested cleanup order', 'var result="";function f(){try{try{return 42;}finally{result+="i";}}finally{result+="o";}}result=f()+":"+result;'],
  ['finally caught inner throw retains pending return', 'function f(){try{return 42;}finally{try{throw 1;}catch(e){}}}var result=f();'],
  ['finally inner loop retains pending return', 'function f(){try{return 42;}finally{for(var i=0;i<2;i++){if(i===0)continue;break;}}}var result=f();'],
  ['finally catch environment restored', 'var e=40;var result=0;try{throw 2;}catch(e){result=e;}finally{result+=e;}'],
  ['finally vars are hoisted', 'function f(){var before=typeof x;try{}finally{var x=42;}return before+":"+x;}var result=f();'],
  ['finally eval normal completion', 'var result=eval("try{1;}finally{2;}");'],
  ['finally eval catch completion', 'var result=eval("try{throw 0;}catch(e){3;}finally{4;}");'],
  ['finally eval pending break completion', 'var result=eval("outer:{try{1;break outer;}finally{2;}}");'],
  ['finally eval overriding break completion', 'var result=eval("outer:{try{1;}finally{2;break outer;}}");'],
  ['finally eval empty try completion', 'var result=eval("7;try{}finally{2;}");'],
  ['loop and switch', 'var result=0;for(var i=0;i<5;i++){if(i===1)continue;result+=i;}switch(result){case 9:result=42;break;default:result=0;}'],
  ['for in', 'var o={b:2,a:1};var result="";for(var k in o){result+=k;}'],
  ['UTF16 astral', 'var result="😀".length;'],
  ['UTF16 lone surrogate', 'var result="\\ud800";'],
  ['global UTF16 keys retain identity', "globalThis['\\uD800']=1;globalThis['\\uD801']=2;globalThis['\\uFFFD']=3;delete globalThis['\\uD800'];var result=typeof globalThis['\\uD800']+':'+globalThis['\\uD801']+':'+globalThis['\\uFFFD'];"],
  ['substring surrogate', 'var result="😀".substring(0,1);'],
  ['numeric postfix', 'var n="40";var result=n++;'],
  ['negative zero', 'var result=-0;'],
  ['NaN', 'var result=0/0;'],
  ['accessor literal', 'var o={get x(){return 42;}};var result=o.x;'],
  ['accessor setter', 'var o={n:0,get x(){return this.n;},set x(v){this.n=v;}};o.x=42;var result=o.x;'],
  ['descriptor', 'var o={};Object.defineProperty(o,"x",{value:42});var result=o.x;'],
  ['fractional hexadecimal', 'var result=(0.5).toString(16);'],
  ['fractional binary', 'var result=(10.5).toString(2);'],
  ['date local calendar', 'var result=new Date(2010,0,1).getTime();'],
  ['date month normalization', 'var result=new Date(2020,13,0).getTime();'],
  ['date UTC leap day', 'var result=Date.UTC(2020,1,29,12,34,56,789);'],
  ['date UTC missing year', 'var result=Date.UTC();'],
  ['date ISO parse', 'var result=Date.parse("2013-04-12T06:06:37.307Z");'],
  ['date ISO format', 'var result=new Date(-1).toISOString();'],
  ['regex capture', 'var result=/(a+)(b)/.exec("xxaaab")[1];'],
  ['regex literal intrinsic', 'RegExp=function(){return 42;};var result=/a/.test("a");'],
  ['regex prefix alternation', 'var result=/abca|abcb/.exec("xxabcb")[0];'],
  ['regex prefix priority', 'var result=/ab|abc/.exec("xxabc")[0];'],
  ['regex prefix overlap', 'var result=/a{2,3}b/.exec("aaaab").index;'],
  ['regex nullable prefix', 'var result=/a?b/.exec("xxb")[0];'],
  ['regex prefix unicode case', 'var result=/éx/i.exec("xxÉX")[0];'],
  ['regex prefix global replacement', 'var result="ababab".replace(/aba/g,"x");'],
  ['regex backreference', 'var result=/(a+)b\\1/.test("aaabaaa");'],
  ['replacement capture', 'var result="hello".replace(/(ell)/,"[$1]");'],
  ['replacement callback', 'var result="a2b3".replace(/([0-9])/g,function(v){return Number(v)+1;});'],
  ['direct eval', 'function f(){var x=40;return eval("x+2");}var result=f();'],
  ['Function constructor', 'var f=new Function("x","return x+2;");var result=f(40);'],
  ['named expression', 'var f=function rec(n){return n?rec(n-1)+1:0;};var result=f(42);'],
  ['prototype initializer', 'var o={__proto__:{x:42}};var result=o.x;'],
];
function normalized(value) {
  if(value===null)return {type:'null'};
  if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
  if(typeof value==='number') {
    if(!Number.isFinite(value))return {type:'number',special:String(value)};
    return {type:'number',value,negativeZero:Object.is(value,-0)};
  }
  if(typeof value==='boolean')return {type:'boolean',value};
  return {type:typeof value};
}
function reference(source, realGlobalObject) {
  if (realGlobalObject) {
    // Node's contextified sandbox proxy changes accessor receiver identity and
    // inherited setter behavior. Exercise these cases in a fresh actual realm.
    const child=spawnSync(process.execPath,['-e',
      `const vm=require('node:vm'),fs=require('node:fs');new vm.Script(fs.readFileSync(0,'utf8')).runInThisContext({timeout:250});process.stdout.write(JSON.stringify((${normalized.toString()})(globalThis.result)));`],
      {input:source,encoding:'utf8',timeout:5000,maxBuffer:65536});
    assert.equal(child.error,undefined);
    assert.equal(child.status,0,child.stdout+child.stderr);
    return JSON.parse(child.stdout);
  }
  const context=vm.createContext(Object.create(null));
  new vm.Script(source).runInContext(context,{timeout:250});
  return normalized(context.result);
}
for(const [name, source] of cases) {
  test(`JS differential: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js examples before differential execution' : false}, () => {
    const expected=reference(source,name.startsWith('global ') || name==='class heritage is strict');
    const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:5000,maxBuffer:65536});
    assert.equal(actual.error,undefined);
    assert.equal(actual.status,0,actual.stdout+actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout),expected);
  });
}

// Synthetic scoring controls, not browser-runtime evidence: the unchanged
// calculator and metadata must distinguish no support from known positive
// results. Event registration is stubbed only in this isolated test host.
const scoringSource = 'var window={addEventListener:function(){}};var document={addEventListener:function(){}};\n'
  + readFileSync(new URL('./corpus/html5test/scripts/base.js', import.meta.url), 'utf8')
  + '\n' + readFileSync(new URL('./corpus/html5test/scripts/9/data.js', import.meta.url), 'utf8');
for (const [name, setup, expected] of [
  ['empty results', 'var results="";', '0:588'],
  ['JSON positive control', 'var results="scripting.es5.json=1";', '2:588'],
  ['all metadata positive control', 'var keys=[];for(var key in metadata.list)keys.push(key+"=1");var results=keys.join(",");', '588:588'],
]) {
  test(`Synthetic HTML5test calculator differential: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js examples before differential execution' : false}, () => {
    const source=scoringSource+'\nvar metadata=new Metadata(tests);'+setup
      +'var calculated=new Calculate({results:results},metadata.data);var result=calculated.score+":"+calculated.maximum;';
    const context=vm.createContext(Object.create(null));
    new vm.Script(source).runInContext(context,{timeout:1000});
    assert.equal(context.result,expected);
    const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:5000,maxBuffer:65536});
    assert.equal(actual.error,undefined);
    assert.equal(actual.status,0,actual.stdout+actual.stderr);
    assert.deepEqual(JSON.parse(actual.stdout),normalized(expected));
  });
}

// These are valid JavaScript. The current compatibility lane must reject them
// explicitly until it implements their scope/prototype semantics. The list is
// empty since object-literal prototype initializers became a differential case.
for (const [name, source, stage] of [
]) {
  test(`Unsupported JS rejects explicitly: ${name}`, {skip: !existsSync(binary) ? 'Build rustscript-js examples before differential execution' : false}, () => {
    new vm.Script(source).runInContext(vm.createContext(Object.create(null)), {timeout:250});
    const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:5000,maxBuffer:65536});
    assert.equal(actual.error,undefined);
    assert.equal(actual.status,1,actual.stdout+actual.stderr);
    const error=JSON.parse(actual.stdout);
    assert.equal(error.error,stage);
    assert.match(error.message,/not supported|not implemented|unsupported/);
  });
}
