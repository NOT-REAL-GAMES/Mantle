import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const methods=['setYear','setTime','setFullYear','setUTCFullYear','setMonth','setUTCMonth','setDate','setUTCDate','setHours','setUTCHours','setMinutes','setUTCMinutes','setSeconds','setUTCSeconds','setMilliseconds','setUTCMilliseconds'];
const counts=[1,1,3,3,2,2,1,1,4,4,3,3,2,2,1,1];
const cases=methods.map((name,index)=>[name+' valid-date argument order and surplus values',`
 var name=${JSON.stringify(name)},count=${counts[index]},log='',out=[];
 function argument(i){return {get valueOf(){log+='g'+i;return function(){log+='v'+i;return i===0?2001:i;};}};}
 var date=new Date(1592051696789);
 var returned=Date.prototype[name].apply(date,[argument(0),argument(1),argument(2),argument(3),argument(4)]);
 out.push(returned,date.getTime(),log);
 var result=out.join('|');
`]);
cases.push(
 ['brand validation precedes argument getters',`var count=0,touched=0,methods=${JSON.stringify(methods)},receivers=[null,undefined,1,'x',{},Date.prototype,Object.create(Date.prototype)];var arg={get valueOf(){touched++;throw 'bad';}};for(var i=0;i<methods.length;i++)for(var j=0;j<receivers.length;j++){try{Date.prototype[methods[i]].call(receivers[j],arg);}catch(e){if(e instanceof TypeError)count++;}}var result=count+':'+touched;`],
 ['number hint is intrinsic and falls back once',`var log='',d=new Date(0),arg={get valueOf(){log+='v';return function(){log+='V';return {};};},get toString(){log+='s';return function(){log+='S';return '37';};}};Number=function(){throw 'global Number';};var result=d.setTime(arg)+':'+log;`],
 ['first NaN still converts every consumed argument',`var methods=${JSON.stringify(methods)},out=[],log='';function arg(i){return {valueOf:function(){log+=i;return i===0?NaN:1;}};}for(var i=0;i<methods.length;i++){log='';var d=new Date(0);var v=Date.prototype[methods[i]].apply(d,[arg(0),arg(1),arg(2),arg(3),arg(4)]);out.push(v,d.getTime(),log);}var result=out.join('|');`],
 ['omitted versus undefined optional arguments',`var methods=${JSON.stringify(methods)},out=[];for(var i=0;i<methods.length;i++){var d=new Date(1592051696789),e=new Date(1592051696789),f=new Date(1592051696789);out.push(d[methods[i]](2001),e[methods[i]](2001,undefined),f[methods[i]]());}var result=out.join('|');`],
 ['throwing conversion preserves mutations and identity',`var d=new Date(0),marker={},log='',ok=false;try{d.setFullYear({valueOf:function(){log+='a';d.setTime(91);return 2000;}},{get valueOf(){log+='b';throw marker;}},{valueOf:function(){log+='c';return 1;}});}catch(e){ok=e===marker;}var result=ok+':'+log+':'+d.getTime();`],
 ['legacy year adjustment and clipping boundaries',`var values=[-1,0,0.9,99.9,100,2000,NaN,Infinity,-Infinity],out=[];for(var i=0;i<values.length;i++){var d=new Date(0),e=new Date(0);out.push(d.setYear({valueOf:function(){return values[i];}}),e.setFullYear({valueOf:function(){return values[i];}}),d.getFullYear(),e.getFullYear());}var result=out.join('|');`],
 ['setTime ignores original date and normalizes negative zero',`var d=new Date(NaN);var a=d.setTime({valueOf:function(){d.setTime(55);return -0;}});var result=[a,1/a,d.getTime(),1/d.getTime(),d.setTime({valueOf:function(){return 8640000000000001;}})].join('|');`],
 ['reentrant setters preserve independent snapshots',`var d=new Date(0),e=new Date(0),log='';var v=d.setUTCFullYear({valueOf:function(){log+='a';d.setUTCFullYear(2010);e.setYear({valueOf:function(){log+='b';return 2002;}});for(var i=0;i<3000;i++){}log+='c';return 2001;}});var result=[v,d.getTime(),e.getFullYear(),log].join('|');`],
 ['later converters can modify earlier conversion hooks only after use',`var log='',d=new Date(0),year={valueOf:function(){log+='y';return 2000;}},month={valueOf:function(){log+='m';year.valueOf=function(){throw 'again';};return 1;}},day={valueOf:function(){log+='d';return 3;}};var result=d.setUTCFullYear(year,month,day)+':'+log;`],

);

// Edition 16 captures [[DateValue]] before any argument conversion. Local Node
// v18.16.1/V8 10.2 rereads the mutated receiver for 15 setters; it is not an
// oracle for this ordering. It also skips optional conversions when an ordinary
// setter starts with NaN. Valid-date differentials stay above; every invalid-date
// and mutation case is checked below against explicit ES2025 expectations. Calculate
// these expected values with an independent, unmutated native Date receiving
// already-numeric arguments. No failing assertion is skipped or relaxed.
// https://262.ecma-international.org/16.0/#sec-properties-of-the-date-prototype-object
// https://262.ecma-international.org/16.0/#sec-date.prototype.setyear
const specCases=methods.map((name,index)=>[name+' captures the original date before conversion',`
 var name=${JSON.stringify(name)},log='',out=[];
 function argument(i){return {get valueOf(){log+='g'+i;return function(){log+='v'+i;date.setTime(123456);return i===0?2001:i;};}};}
 for(var invalid=0;invalid<2;invalid++){
  var date=new Date(invalid?NaN:1592051696789);log='';
  var returned=Date.prototype[name].apply(date,[argument(0),argument(1),argument(2),argument(3),argument(4)]);
  out.push(returned,date.getTime(),log);
 }
 var result=out.join('|');
`,'UTC',`
 var name=${JSON.stringify(name)},count=${counts[index]},out=[],log='';
 for(var i=0;i<count;i++)log+='g'+i+'v'+i;
 for(var invalid=0;invalid<2;invalid++){
  var original=new Date(invalid?NaN:1592051696789);
  var returned=Date.prototype[name].apply(original,[2001,1,2,3].slice(0,count));
  // Ordinary invalid-date setters return NaN without writing after conversion;
  // the callback's repair survives. Full-year/legacy-year and setTime do write.
  var noWrite=invalid&&name!=='setYear'&&name!=='setTime'&&name!=='setFullYear'&&name!=='setUTCFullYear';
  out.push(returned,noWrite?123456:original.getTime(),log);
 }
 var result=out.join('|');
`]);
specCases.push(
 ['invalid-date local recovery uses wall zero, not local epoch',`var d=new Date(NaN),e=new Date(NaN),f=new Date(NaN);var a=d.setYear({valueOf:function(){d.setTime(0);return 2000;}}),b=e.setFullYear({valueOf:function(){e.setTime(0);return 2000;}}),c=f.setUTCFullYear({valueOf:function(){f.setTime(0);return 2000;}});var result=[a,b,c,d.getFullYear(),d.getMonth(),d.getDate(),d.getHours(),e.getHours(),f.getUTCHours()].join('|');`,'America/New_York',`var d=new Date(NaN),e=new Date(NaN),f=new Date(NaN);var a=d.setYear(2000),b=e.setFullYear(2000),c=f.setUTCFullYear(2000);var result=[a,b,c,d.getFullYear(),d.getMonth(),d.getDate(),d.getHours(),e.getHours(),f.getUTCHours()].join('|');`],
 ['local snapshot stays valid across date mutation and DST normalization',`var d=new Date(2024,2,10,0,30),expected=new Date(2024,2,10,0,30),calls='';var v=d.setHours({valueOf:function(){calls+='h';d.setTime(NaN);return 2;}},{valueOf:function(){calls+='m';d.setTime(0);return 30;}});var result=[v,expected.setHours(2,30),d.getTime(),calls].join('|');`,'America/New_York',`var d=new Date(2024,2,10,0,30);var v=d.setHours(2,30);var result=[v,v,v,'hm'].join('|');`],
 ['local full-year capture precedes optional mutation',`var d=new Date(2024,6,15,13,45),e=new Date(2024,6,15,13,45),log='';var a=d.setFullYear({valueOf:function(){log+='y';d.setTime(NaN);return 2025;}},{valueOf:function(){log+='m';d.setTime(0);return 1;}},{valueOf:function(){log+='d';return 28;}});var result=[a,e.setFullYear(2025,1,28),d.getTime(),log].join('|');`,'Pacific/Honolulu',`var d=new Date(2024,6,15,13,45);var v=d.setFullYear(2025,1,28);var result=[v,v,v,'ymd'].join('|');`],
);
const reference=`const vm=require('node:vm'),fs=require('node:fs');const c=vm.createContext(Object.create(null));new vm.Script(fs.readFileSync(0,'utf8')).runInContext(c,{timeout:1000});const v=c.result;let r;if(typeof v==='string')r={type:'string',units:Array.from({length:v.length},(_,i)=>v.charCodeAt(i))};else if(typeof v==='boolean')r={type:'boolean',value:v};else throw Error('unexpected result');process.stdout.write(JSON.stringify(r));`;
for(const [name,source,timezone='UTC',specExpectedSource] of [...cases,...specCases]){
 test((specExpectedSource?'JS Date ES2025 snapshot: ':'JS Date yielding coercion: ')+name,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
  // Each timezone comparison is confined to fresh child processes; the test
  // runner and physical-device environment are never mutated.
  const env={...process.env,TZ:timezone};
  const expected=spawnSync(process.execPath,['-e',reference],{input:specExpectedSource??source,encoding:'utf8',env,timeout:10000,maxBuffer:65536});
  assert.equal(expected.error,undefined);assert.equal(expected.status,0,expected.stderr);
  const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',env,timeout:10000,maxBuffer:65536});
  assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
  assert.deepEqual(JSON.parse(actual.stdout),JSON.parse(expected.stdout));
 });
}
