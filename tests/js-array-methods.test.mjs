import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const cases=[
 ['sort symbol result is a TypeError before writes',`var a=[2,1],calls=0,result;try{a.sort(function(){calls++;return Symbol();});}catch(e){result=(e instanceof TypeError)+':'+calls+':'+a.join(',');}`],
 ['sort result symbol hook uses number hint once',`var a=[3,1,2],calls=0,conversions=0,good=true;a.sort(function(x,y){calls++;var o={};Object.defineProperty(o,Symbol.toPrimitive,{get:function(){good=good && this===o;return function(h){conversions++;good=good && this===o && h==='number';return ''+(x-y);};}});return o;});var result=good && calls===conversions && a.join(',')==='1,2,3';`],
 ['reduce sums with seed',`var result=[1,2,3].reduce(function(a,b){return a+b;},10);`],
 ['reduceRight preserves argument order',`var result=[1,2,3].reduceRight(function(a,b,k){return '('+a+'-'+b+'@'+k+')';},'s');`],
 ['missing seed uses first present value',`var a=[];a[2]=7;a[5]=9;var result=a.reduce(function(a,b){return a+b;});`],
 ['right missing seed uses last present value',`var a=[];a[2]=7;a[5]=9;var result=a.reduceRight(function(a,b){return a-b;});`],
 ['explicit undefined seed invokes callback',`var calls=0;var result=[42].reduce(function(a,b,k){calls++;return typeof a+':'+b+':'+k;},undefined)+':'+calls;`],
 ['empty with seed preserves identity',`var seed={},result=[].reduce(function(){throw 1;},seed)===seed;`],
 ['all holes with seed returns seed',`var result=new Array(5).reduceRight(function(){throw 1;},42);`],
 ['empty no seed throws',`var n=0;try{[].reduce(function(){});}catch(e){if(e.name==='TypeError')n++;}try{new Array(5).reduceRight(function(){});}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
 ['Test262 15.4.4.21-4-1 invalid callback even with no entries',`var n=0;try{[].reduce();}catch(e){if(e.name==='TypeError')n++;}try{[].reduceRight(null,42);}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
 ['length getter happens before callback validation',`var seen='';var o={get length(){seen+='length';throw 'stop';}};var result;try{Array.prototype.reduce.call(o,null);}catch(e){result=seen+':'+e;}`],
 ['length conversion getter callback yields',`var o={0:1,1:2,get length(){for(var i=0;i<3000;i++){}return {valueOf:function(){for(var j=0;j<3000;j++){}return 2;}};}};var result=Array.prototype.reduce.call(o,function(a,b){return a+b;},0);`],
 ['fractional length truncates once',`var reads=0,o={0:1,1:2,2:3,get length(){reads++;return '2.9';}};var result=Array.prototype.reduce.call(o,function(a,b){return a+b;},0)+':'+reads;`],
 ['nonfinite length becomes zero in ES5 and current NaN case',`var result=Array.prototype.reduce.call({length:NaN},function(){throw 1;},42);`],
 ['callback strict this is undefined and exact arguments',`var a=[4,5];var result=a.reduce(function(acc,v,k,o){'use strict';return acc && this===undefined && arguments.length===4 && o===a && v===a[k];},true);`],
 ['sloppy callback receives global this',`var result=[1].reduce(function(a,b){return this===globalThis;},0);`],
 ['bound callback retains bound receiver',`var o={x:40};function f(a,b){'use strict';return this.x+a+b;}var result=[2].reduce(f.bind(o),0);`],
 ['callback call property is ignored',`function f(a,b){return a+b;}f.call=function(){throw 1;};var result=[1,2].reduce(f,0);`],
 ['singleton missing seed never calls callback',`var result=[42].reduce(function(){throw 1;});`],
 ['inherited indices are visited',`var p={1:20};var a=Object.create(p);a[0]=1;a[2]=3;a.length=3;var result=Array.prototype.reduce.call(a,function(a,b){return a+b;},0);`],
 ['source callback argument is boxed string',`var seen;var result=Array.prototype.reduce.call('abc',function(a,v,k,o){if(!seen)seen=o;return a+v+':'+(o===seen && typeof o==='object');},'');`],
 ['generic boolean receiver uses prototype length',`Boolean.prototype.length=1;Boolean.prototype[0]=42;var result=Array.prototype.reduce.call(false,function(a,b){return a+b;},0);`],
 ['null and undefined receivers reject before callback',`var n=0;try{Array.prototype.reduce.call(null,function(){},0);}catch(e){if(e.name==='TypeError')n++;}try{Array.prototype.reduceRight.call(undefined,function(){},0);}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
 ['deleting and creating future entries is live',`var a=[1,2,,4];var result=a.reduce(function(s,v,k){if(k===0){delete a[1];a[2]=30;}return s+v;},0);`],
 ['changing length does not extend snapshot',`var a=[1,2];var result=a.reduce(function(s,v,k){a.push(99);return s+v;},0)+':'+a.length;`],
 ['shrinking length removes future entries',`var a=[1,2,3];var result=a.reduce(function(s,v,k){if(k===0)a.length=1;return s+v;},0);`],
 ['right changing prior entries is live',`var a=[1,2,3];var result=a.reduceRight(function(s,v,k){if(k===2){delete a[1];a[0]=40;}return s+v;},0);`],
 ['element getter and callback ordering',`var log='',a=[1,2];Object.defineProperty(a,'0',{get:function(){log+='g';return 1;}});var result=a.reduce(function(s,v,k){log+='c'+k;return s+v;},0)+':'+log;`],
 ['first getter without seed can mutate following elements',`var a=[1,2,3];Object.defineProperty(a,'0',{get:function(){delete a[1];a[2]=30;return 1;}});var result=a.reduce(function(a,b){return a+b;});`],
 ['callback throw propagates identity',`var o={},result;try{[1,2].reduce(function(){throw o;},0);}catch(e){result=e===o;}`],
 ['callback return object remains accumulator identity',`var o={};var result=[1,2].reduce(function(a,b){return o;},null)===o;`],
 ['methods nonenumerable arity and nonconstructible',`var n=0;try{new Array.prototype.reduce(function(){});}catch(e){if(e.name==='TypeError')n++;}try{new Array.prototype.reduceRight(function(){});}catch(e){if(e.name==='TypeError')n++;}var result=Array.prototype.reduce.length+':'+Array.prototype.reduceRight.length+':'+Array.prototype.propertyIsEnumerable('reduce')+':'+n;`],
 ['sort numbers uses lexicographic default',`var a=[80,9,100,2];var result=a.sort()===a && a.join(',')==='100,2,80,9';`],
 ['sort numeric comparator stable ties',`var a=[{n:2,id:'a'},{n:1,id:'b'},{n:2,id:'c'},{n:1,id:'d'}];a.sort(function(a,b){return a.n-b.n;});var result=a.map(function(x){return x.id;}).join('');`],
 ['Test262 S15.4.4.11_A1.1_T1 keeps all holes',`var a=new Array(2);a.sort();var result=a.length+':'+a.hasOwnProperty('0')+':'+a.hasOwnProperty('1');`],
 ['sort undefined precedes holes without callback',`var a=new Array(6),calls=0;a[1]=undefined;a[3]=3;a[5]=1;a.sort(function(a,b){if(a===undefined || b===undefined)throw 'bad';calls++;return a-b;});var result=a.join(',')+':'+Object.keys(a).join(',')+':'+(calls>0);`],
 ['sort comparator strict receiver and argument count',`var good=true,a=[3,1,2];a.sort(function(x,y){'use strict';good=good && this===undefined && arguments.length===2;return x-y;});var result=good+':'+a.join(',');`],
 ['sort comparator object result runs numeric conversion',`var a=[3,1,2];a.sort(function(x,y){return {valueOf:function(){for(var i=0;i<2000;i++){}return x-y;}};});var result=a.join(',');`],
 ['sort default conversion honors string hint',`var a=[{toString:function(){return 'b';},valueOf:function(){throw 1;}},{toString:function(){return 'a';},valueOf:function(){throw 1;}}];a.sort();var result=a[0].toString()+a[1].toString();`],
 ['sort comparator NaN preserves order',`var a=[3,2,1];a.sort(function(){return NaN;});var result=a.join(',');`],
 ['sort generic receiver and readonly length',`var o={0:'b',2:'a'};Object.defineProperty(o,'length',{value:4});var result=Array.prototype.sort.call(o)===o && o[0]==='a' && o[1]==='b' && !(2 in o) && !(3 in o) && o.length===4;`],
 ['sort inherited values become own output',`var p={1:'a'},o=Object.create(p);o[0]='b';o.length=3;Array.prototype.sort.call(o);var result=o[0]+':'+o[1]+':'+o.hasOwnProperty('1')+':'+o.hasOwnProperty('2');`],
 ['sort source accessors and target setters',`var store={0:3,1:1,2:2},o={length:3};for(var i=0;i<3;i++){(function(k){Object.defineProperty(o,k,{get:function(){return store[k];},set:function(v){store[k]=v;},configurable:true});})(i);}Array.prototype.sort.call(o,function(a,b){return a-b;});var result=store[0]+','+store[1]+','+store[2];`],
 ['sort length getter coerces once',`var reads=0,o={0:'b',1:'a',get length(){reads++;return {valueOf:function(){return 2.9;}};}};Array.prototype.sort.call(o);var result=o[0]+o[1]+':'+reads;`],
 ['sort callback can mutate source but snapshot survives',`var a=[3,1,2];a.sort(function(x,y){a[0]=99;a.push(7);return x-y;});var result=a.slice(0,3).join(',');`],
 ['sort comparator exception preserves identity',`var marker={},a=[3,2,1],result;try{a.sort(function(){throw marker;});}catch(e){result=e===marker && a.join(',')==='3,2,1';}`],
 ['sort default conversion exception preserves identity',`var marker={},a=[{toString:function(){throw marker;}},1],result;try{a.sort();}catch(e){result=e===marker;}`],
 ['sort rejects invalid comparator',`var n=0;try{[].sort(null);}catch(e){if(e.name==='TypeError')n++;}try{[1].sort({});}catch(e){if(e.name==='TypeError')n++;}var result=n;`],
 ['sort frozen array writeback throws',`var a=Object.freeze([2,1]),result;try{a.sort();}catch(e){result=e.name;}`],
 ['sort protected tail deletion throws',`var a=[];Object.defineProperty(a,'2',{value:1,writable:true,configurable:false});var result;try{a.sort();}catch(e){result=e.name+':'+a[0]+':'+a[2]+':'+a.length;}`],
 ['sort Unicode compares UTF16',`var a=[String.fromCharCode(55296),'😀','a',String.fromCharCode(65535),String.fromCharCode(56320)];var result=a.sort().join('|');`],
 ['sort is nonenumerable and not a constructor',`var result=Array.prototype.sort.length+':'+Array.prototype.propertyIsEnumerable('sort');try{new Array.prototype.sort();}catch(e){result+=':'+e.name;}`],

 ['sort invalid comparator precedes length getter',`var reads=0,o={get length(){reads++;throw 'length';}},result;try{Array.prototype.sort.call(o,null);}catch(e){result=e.name+':'+reads;}`],
 ['nested sort keeps separate scratch and frames',`var good=true,a=[5,3,4,1,2];a.sort(function(x,y){var inner=[9,7,8];inner.sort(function(a,b){return a-b;});good=good && inner.join(',')==='7,8,9';return x-y;});var result=good+':'+a.join(',');`],
 ['sort scratch ignores poisoned Array prototype indices',`var a=[5,3,4,1,2],poisoned=false;try{a.sort(function(x,y){if(!poisoned){Object.defineProperty(Array.prototype,'0',{get:function(){throw 'scratch getter';},set:function(){throw 'scratch setter';},configurable:true});poisoned=true;}return x-y;});}finally{delete Array.prototype[0];}var result=a.join(',');`],

 ['map preserves holes and snapshot length',`var a=[1,,3];var b=a.map(function(v,k){if(k===0){a.push(9);a[2]=30;}return v*2;});var result=b.length+':'+Object.keys(b).join(',')+':'+b.join(',');`],
 ['filter keeps value read before callback mutation',`var a=[1,2,3];var b=a.filter(function(v,k){a[k]=99;return k!==1;});var result=b.join(',')+':'+a.join(',');`],
 ['map creates own data despite inherited numeric setter',`var hits=0;Object.defineProperty(Array.prototype,'0',{set:function(){hits++;},configurable:true});var b;try{b=[42].map(function(v){return v+1;});}finally{delete Array.prototype[0];}var d=Object.getOwnPropertyDescriptor(b,'0');var result=b[0]+':'+hits+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
 ['filter creates own data despite inherited readonly index',`Object.defineProperty(Array.prototype,'0',{value:99,writable:false,configurable:true});var b;try{b=[42].filter(function(){return true;});}finally{delete Array.prototype[0];}var result=b[0]+':'+b.hasOwnProperty('0');`],
 ['every and some short circuit before throwing getter',`var a=[1,2];Object.defineProperty(a,'1',{get:function(){throw 'late';}});var result=a.every(function(){return false;})+':'+a.some(function(){return {};});`],
 ['forEach returns undefined and ignores return values',`var n=0;var value=[1,2].forEach(function(v){n+=v;return false;});var result=typeof value+':'+n;`],
 ['some skips deleted entries and reads new inherited values',`var p={2:3},a=Object.create(p);a[0]=1;a[1]=2;a.length=3;var log='';var result=Array.prototype.some.call(a,function(v,k){log+=k+':'+v+';';if(k===0){delete a[1];p[2]=30;}return false;})+':'+log;`],
 ['map rejects invalid callback after numeric length conversion',`var log='',o={length:{valueOf:function(){log+='number';return 0;}}},result;try{Array.prototype.map.call(o,null);}catch(e){result=log+':'+e.name;}`],
 ['filter callback exception preserves identity',`var marker={},result;try{[1,2].filter(function(){throw marker;});}catch(e){result=e===marker;}`],
 ['callback array methods ignore callback call property',`function f(v){return v*2;}f.call=function(){throw 'bad';};var result=[1,2].map(f).join(',');`],
 ['indexOf and lastIndexOf search sparse undefined properly',`var a=new Array(4);a[2]=undefined;var result=a.indexOf(undefined)+':'+a.lastIndexOf(undefined)+':'+new Array(3).indexOf(undefined);`],
 ['lastIndexOf missing from differs from explicit undefined',`var a=[1,2,1];var result=a.lastIndexOf(1)+':'+a.lastIndexOf(1,undefined);`],
 ['search length snapshot precedes from coercion',`var log='',a=[1,2,3],o={0:1,1:2,2:3,get length(){log+='L';return {valueOf:function(){log+='N';return 3;}};}};var from={valueOf:function(){log+='F';delete o[1];o[2]=2;return 0;}};var result=Array.prototype.indexOf.call(o,2,from)+':'+log;`],
 ['search empty length avoids from conversion',`var from={valueOf:function(){throw 'unexpected';}};var result=[].indexOf(1,from)+':'+[].lastIndexOf(1,from);`],
 ['search fractions negatives and infinities',`var a=[1,2,1];var result=a.indexOf(1,-1.9)+':'+a.indexOf(1,Infinity)+':'+a.indexOf(1,-Infinity)+':'+a.lastIndexOf(1,Infinity)+':'+a.lastIndexOf(1,-Infinity)+':'+a.lastIndexOf(1,-4)+':'+a.lastIndexOf(1,1.9);`],
 ['search NaN and signed zero strict equality',`var a=[NaN,-0,0];var result=a.indexOf(NaN)+':'+a.lastIndexOf(NaN)+':'+a.indexOf(0)+':'+a.lastIndexOf(-0);`],
 ['search negative zero position returns positive zero',`var result=[1].indexOf(1,-0);`],
 ['search value never coerced',`var search={valueOf:function(){throw 'bad';},toString:function(){throw 'bad';}};var a=[{},search];var result=a.indexOf(search)+':'+a.lastIndexOf(search);`],
 ['search inherited getter and mutation',`var p={get 0(){this[1]=42;return 1;}},o=Object.create(p);o.length=2;var result=Array.prototype.indexOf.call(o,42);`],
 ['search stops before subsequent getter',`var a=[1,2,3];Object.defineProperty(a,'1',{get:function(){throw 'bad';}});var result=a.indexOf(1)+':'+a.lastIndexOf(3);`],
 ['search getter errors preserve identity',`var marker={},a=[1],result;Object.defineProperty(a,'0',{get:function(){throw marker;}});try{a.indexOf(1);}catch(e){result=e===marker;}`],
 ['search primitive boolean uses boxed prototype',`var target={};Boolean.prototype[1]=target;Boolean.prototype.length=2;var result=Array.prototype.indexOf.call(true,target)+':'+Array.prototype.lastIndexOf.call(false,target);`],
 ['search generic strings use UTF16 indices',`var result=Array.prototype.indexOf.call('abca','a')+':'+Array.prototype.lastIndexOf.call('abca','a')+':'+Array.prototype.indexOf.call('😀',String.fromCharCode(56832));`],
 ['search length coercion string fraction',`var o={0:'x',1:'x',2:'x',length:'2.9'};var result=Array.prototype.indexOf.call(o,'x',1)+':'+Array.prototype.lastIndexOf.call(o,'x');`],
 ['search from conversion yields before walking',`var from={valueOf:function(){for(var i=0;i<3000;i++){}return 1;}};var result=[1,2,1].indexOf(1,from);`],

];
for(const method of ['forEach','map','filter','every','some']) {
 cases.push([`${method} reads length once and yields through getters`, `var log='',o={get length(){log+='L';return {valueOf:function(){for(var i=0;i<1500;i++){}log+='N';return 2;}};},get 0(){log+='G';return 1;},1:2};Array.prototype.${method}.call(o,function(v,k){log+='C'+k;return true;});var result=log;`]);
 cases.push([`${method} strict thisArg and callback arguments`, `var receiver={},o={0:42,length:1},good=false;Array.prototype.${method}.call(o,function(v,k,a){'use strict';good=this===receiver && v===42 && k===0 && a===o && arguments.length===3;return true;},receiver);var result=good;`]);
 cases.push([`${method} boxes primitive source and sloppy thisArg`, `var good=false;Array.prototype.${method}.call('x',function(v,k,a){good=v==='x' && k===0 && typeof a==='object' && this===globalThis;return true;},null);var result=good;`]);
 cases.push([`${method} observes deletion and inherited indices`, `var p={2:3},o=Object.create(p);o[0]=1;o[1]=2;o.length=3;var log='';Array.prototype.${method}.call(o,function(v,k){log+=k+':'+v+';';if(k===0)delete o[1];return '${method}'==='every';});var result=log;`]);
 cases.push([`${method} length exception precedes callback validation`, `var marker={},o={get length(){throw marker;}},result;try{Array.prototype.${method}.call(o,null);}catch(e){result=e===marker;}`]);
}
for(const method of ['indexOf','lastIndexOf','forEach','map','filter','every','some']) {
 cases.push([`${method} null receiver rejects`, `var result;try{Array.prototype.${method}.call(null,function(){return true;});}catch(e){result=e.name;}`]);
}
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){test(`JS array algorithm: ${name}`,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
 const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
 const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
 assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
 assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
});}
