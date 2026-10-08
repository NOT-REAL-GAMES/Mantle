import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import test from 'node:test';

const binary = process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval', import.meta.url));
const referenceBinary = process.env.MANTLE_JS_REFERENCE_NODE ?? process.execPath;
// Frozen ECMA-262 edition16: LengthOfArrayLike/ToLength and Array.prototype
// algorithms in §23.1.3. Large logical lengths are exercised with early exits,
// explicitly chosen search positions or small suffix results. No guest requires
// a billion-iteration loop, giant dense allocation, Proxy or custom species.
// Whole-result/resource admission is tested separately in the Rust suite.
const cases = [
  ['indexOf uses indices above uint32 without wrapping', `var o={length:4294967298};o[4294967296]='target';var result=Array.prototype.indexOf.call(o,'target',4294967295);`],
  ['lastIndexOf uses indices above uint32 without wrapping', `var o={length:4294967298};o[4294967296]='target';var result=Array.prototype.lastIndexOf.call(o,'target');`],
  ['indexOf starts near maximum safe length', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]='target';var result=Array.prototype.indexOf.call(o,'target',n-2);`],
  ['lastIndexOf begins at the maximum safe tail', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]='target';var result=Array.prototype.lastIndexOf.call(o,'target');`],
  ['infinite length clamps before explicit indexOf start', `var n=Number.MAX_SAFE_INTEGER,o={length:Infinity};o[n-1]=7;var result=Array.prototype.indexOf.call(o,7,n-1);`],
  ['overmaximum length clamps before lastIndexOf', `var n=Number.MAX_SAFE_INTEGER,o={length:1e100};o[n-1]=7;o[n]=8;var result=Array.prototype.lastIndexOf.call(o,7);`],
  ['large lastIndexOf absent from differs from explicit undefined', `var n=Number.MAX_SAFE_INTEGER,o={0:'x',length:n};o[n-1]='x';var result=Array.prototype.lastIndexOf.call(o,'x')+':'+Array.prototype.lastIndexOf.call(o,'x',undefined);`],
  ['large negative fractional search positions truncate before offset', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]=8;o[n-2]=9;var result=Array.prototype.indexOf.call(o,8,-1.9)+':'+Array.prototype.lastIndexOf.call(o,9,-2.9);`],
  ['out-of-range search positions return without index access', `var hits=0,o={length:Infinity,get 0(){hits++;throw 'index';}};var result=Array.prototype.indexOf.call(o,1,Infinity)+':'+Array.prototype.lastIndexOf.call(o,1,-Infinity)+':'+hits;`],
  ['large search uses inherited current index descriptor', `var n=Number.MAX_SAFE_INTEGER,p={},o=Object.create(p),log='';o.length=n;Object.defineProperty(p,''+(n-1),{get:function(){log+=(this===o);return 'x';}});var result=Array.prototype.indexOf.call(o,'x',n-1)+':'+log;`],
  ['length snapshot precedes yielding large search offset conversion', `var n=Number.MAX_SAFE_INTEGER,log='',o={get length(){log+='L';return {valueOf:function(){log+='N';return n;}};}},from={valueOf:function(){for(var i=0;i<1500;i++){}log+='F';o[n-1]='x';return n-1;}};var result=Array.prototype.indexOf.call(o,'x',from)+':'+log;`],
  ['indexOf high getter mutation cannot extend the snapshot', `var n=Number.MAX_SAFE_INTEGER,o={length:n},log='';Object.defineProperty(o,''+(n-2),{get:function(){log+='G';o[n]='later';o[n-1]='target';return 'other';}});var result=Array.prototype.indexOf.call(o,'target',n-2)+':'+log;`],
  ['large includes reads holes as undefined', `var n=Number.MAX_SAFE_INTEGER,o={length:n};var result=Array.prototype.includes.call(o,undefined,n-1);`],
  ['large includes uses SameValueZero and exact tail index', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]=NaN;var result=Array.prototype.includes.call(o,NaN,n-1)+':'+Array.prototype.indexOf.call(o,NaN,n-1);`],
  ['large includes early success avoids later getter', `var o={0:7,length:Infinity,get 1(){throw 'late';}};var result=Array.prototype.includes.call(o,7);`],
  ['large includes offset is converted after snapshot', `var log='',n=Number.MAX_SAFE_INTEGER,o={get length(){log+='L';return n;}},from={valueOf:function(){log+='F';o[n-1]=9;return -1;}};var result=Array.prototype.includes.call(o,9,from)+':'+log;`],
  ['empty includes does not convert fromIndex', `var result=Array.prototype.includes.call({length:-1},undefined,{valueOf:function(){throw 'unused';}});`],

  ['push appends one ordinary property at the safe tail', `var n=Number.MAX_SAFE_INTEGER,o={length:n-1};var value={};var result=Array.prototype.push.call(o,value)+':'+o.length+':'+(o[n-1]===value)+':'+Object.keys(o).join(',');`],
  ['push rejects overflow before observing any indexed setter', `var n=Number.MAX_SAFE_INTEGER,log='',o={length:n};Object.defineProperty(o,''+n,{set:function(){log+='index';}});var result;try{Array.prototype.push.call(o,1);}catch(e){result=e.name+':'+log+':'+o.length;}`],
  ['push rejects two-item overflow without a partial write', `var n=Number.MAX_SAFE_INTEGER,o={length:n-1},result;try{Array.prototype.push.call(o,1,2);}catch(e){result=e.name+':'+Object.hasOwn(o,''+(n-1))+':'+o.length;}`],
  ['push zero arguments still strictly writes normalized safe length', `var n=Number.MAX_SAFE_INTEGER,log='',o={get length(){log+='G';return Infinity;},set length(v){log+='S'+v;}};var result=Array.prototype.push.call(o)+':'+log;`],
  ['push zero arguments does not bypass readonly length', `var o={},result;Object.defineProperty(o,'length',{value:9007199254740991});try{Array.prototype.push.call(o);}catch(e){result=e.name;}`],
  ['push length conversion can yield and final length setter can reenter', `var log='',other=[],o={get length(){log+='L';return {valueOf:function(){for(var i=0;i<1500;i++){}log+='N';return 4294967296;}};},set length(v){log+='S'+v;other.push('nested');}};var value=Array.prototype.push.call(o,'x');var result=value+':'+o[4294967296]+':'+log+':'+other.join(',');`],
  ['push actual Array can set non-index key before length RangeError', `var a=[];a.length=4294967295;var result;try{a.push('x');}catch(e){result=e.name+':'+a.length+':'+a[4294967295]+':'+Object.hasOwn(a,'4294967295');}`],
  ['pop reads deletes and updates only the safe tail', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]='x';var result=Array.prototype.pop.call(o)+':'+o.length+':'+Object.hasOwn(o,''+(n-1));`],
  ['pop high inherited accessor receives original object', `var n=Number.MAX_SAFE_INTEGER,p={},o=Object.create(p),log='';o.length=n;Object.defineProperty(p,''+(n-1),{get:function(){log+=(this===o);return 9;}});var result=Array.prototype.pop.call(o)+':'+o.length+':'+log+':'+Object.hasOwn(p,''+(n-1));`],
  ['pop high nonconfigurable property rejects before length update', `var n=Number.MAX_SAFE_INTEGER,o={length:n},result;Object.defineProperty(o,''+(n-1),{value:'x',configurable:false});try{Array.prototype.pop.call(o);}catch(e){result=e.name+':'+o.length+':'+o[n-1];}`],
  ['pop throwing length setter follows element deletion', `var n=Number.MAX_SAFE_INTEGER,marker={},o={get length(){return n;},set length(v){throw marker;}};o[n-1]='x';var result;try{Array.prototype.pop.call(o);}catch(e){result=(e===marker)+':'+Object.hasOwn(o,''+(n-1));}`],
  ['pop empty normalized length still calls length setter', `var log='',o={get length(){return -Infinity;},set length(v){log+=v+':'+Object.is(v,-0);}};var result=typeof Array.prototype.pop.call(o)+':'+log;`],
  ['pop high getter can yield and nested pop does not replace outer value', `var n=Number.MAX_SAFE_INTEGER,other=[7],o={length:n},log='';Object.defineProperty(o,''+(n-1),{get:function(){for(var i=0;i<1500;i++){}log+=other.pop();return 'outer';},configurable:true});var result=Array.prototype.pop.call(o)+':'+o.length+':'+log;`],
  ['shift first getter abrupt happens before any movement at large length', `var marker={},log='',o={length:Number.MAX_SAFE_INTEGER,get 0(){log+='first';throw marker;},get 1(){log+='next';return 1;}},result;try{Array.prototype.shift.call(o);}catch(e){result=(e===marker)+':'+log+':'+o.length;}`],
  ['shift source getter is read before overwriting first target', `var marker={},log='',o={length:Number.MAX_SAFE_INTEGER,get 0(){log+='G0';return 0;},set 0(v){log+='S0';},get 1(){log+='G1';throw marker;}},result;try{Array.prototype.shift.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['shift target setter failure terminates the large loop immediately', `var marker={},log='',o={length:Number.MAX_SAFE_INTEGER,get 0(){log+='G0';return 0;},set 0(v){log+='S'+v;throw marker;},get 1(){log+='G1';return 1;},get 2(){log+='G2';throw 'late';}},result;try{Array.prototype.shift.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['unshift zero arguments does not scan a huge logical range', `var log='',o={get length(){log+='G';return Infinity;},set length(v){log+='S'+v;},get 0(){throw 'scan';}};var result=Array.prototype.unshift.call(o)+':'+log;`],
  ['unshift overflow rejects before high-index property reads', `var n=Number.MAX_SAFE_INTEGER,log='',o={length:n},result;Object.defineProperty(o,''+(n-1),{get:function(){log+='tail';throw 'read';}});try{Array.prototype.unshift.call(o,1);}catch(e){result=e.name+':'+log+':'+o.length;}`],
  ['unshift begins moving the high tail rather than the head', `var n=Number.MAX_SAFE_INTEGER,marker={},log='',o={length:n-1,get 0(){log+='head';throw 'head';}},result;Object.defineProperty(o,''+(n-2),{get:function(){log+='tail';throw marker;}});try{Array.prototype.unshift.call(o,'x');}catch(e){result=(e===marker)+':'+log+':'+o.length;}`],
  ['unshift strict target failure preserves original safe length', `var n=Number.MAX_SAFE_INTEGER,marker={},log='',o={length:n-1},result;o[n-2]='tail';Object.defineProperty(o,''+(n-1),{set:function(v){log+=v;throw marker;}});try{Array.prototype.unshift.call(o,'x');}catch(e){result=(e===marker)+':'+log+':'+o.length;}`],

  ['slice tiny safe-tail range returns ordinary Array data descriptors', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-2]='a';o[n-1]='b';var a=Array.prototype.slice.call(o,-2),d=Object.getOwnPropertyDescriptor(a,'0');var result=Array.isArray(a)+':'+a.length+':'+a.join(',')+':'+d.writable+':'+d.enumerable+':'+d.configurable;`],
  ['slice high range preserves holes and inherited entries', `var n=Number.MAX_SAFE_INTEGER,p={},o=Object.create(p);o.length=n;p[n-1]='tail';var a=Array.prototype.slice.call(o,n-3,n);var result=a.length+':'+Object.keys(a).join(',')+':'+a[2]+':'+Object.hasOwn(a,'2');`],
  ['slice performs start and end conversion in order after length', `var n=Number.MAX_SAFE_INTEGER,log='',o={get length(){log+='L';return {valueOf:function(){log+='N';return n;}};}},start={valueOf:function(){log+='S';return n-2;}},end={valueOf:function(){for(var i=0;i<1500;i++){}log+='E';o[n-1]=8;return n;}};var a=Array.prototype.slice.call(o,start,end);var result=a.length+':'+a[1]+':'+log;`],
  ['slice empty high range performs no source Gets', `var n=Number.MAX_SAFE_INTEGER,o={length:Infinity,get 0(){throw 'index';}};var a=Array.prototype.slice.call(o,n,n);var result=a.length+':'+Object.keys(a).length;`],
  ['slice negative fractional endpoints truncate before relative offset', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-2]='a';o[n-1]='b';var a=Array.prototype.slice.call(o,-2.9,-0.9);var result=a.length;`],
  ['slice oversized intrinsic result throws before source Get', `var log='',o={length:4294967296,get 0(){log+='index';throw 'get';}},result;try{Array.prototype.slice.call(o);}catch(e){result=e.name+':'+log;}`],
  ['slice creates own data despite inherited target setter', `var n=Number.MAX_SAFE_INTEGER,o={length:n},hits=0,a;o[n-1]='x';Object.defineProperty(Array.prototype,'0',{set:function(){hits++;},configurable:true});try{a=Array.prototype.slice.call(o,n-1);}finally{delete Array.prototype[0];}var result=a[0]+':'+Object.hasOwn(a,'0')+':'+hits;`],
  ['slice tail getter mutations are observed without rereading length', `var n=Number.MAX_SAFE_INTEGER,o={length:n},log='';Object.defineProperty(o,''+(n-2),{get:function(){log+='A';o[n-1]='new';o.length=0;return 'first';}});o[n-1]='old';var a=Array.prototype.slice.call(o,-2);var result=a.join(',')+':'+a.length+':'+log;`],
  ['splice equal-size high-tail replacement has bounded work', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]='old';var a=Array.prototype.splice.call(o,n-1,1,'new');var result=a.length+':'+a[0]+':'+o[n-1]+':'+o.length;`],
  ['splice safe-tail deletion changes length and removes last key', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]='old';var a=Array.prototype.splice.call(o,n-1,1);var result=a[0]+':'+o.length+':'+Object.hasOwn(o,''+(n-1));`],
  ['splice high-end insertion reaches but does not exceed MAX_SAFE', `var n=Number.MAX_SAFE_INTEGER,o={length:n-1};var a=Array.prototype.splice.call(o,n-1,0,'x');var result=a.length+':'+o[n-1]+':'+o.length;`],
  ['splice overflowing final length rejects before source Gets', `var n=Number.MAX_SAFE_INTEGER,log='',o={length:n,get 0(){log+='index';throw 'get';}},result;try{Array.prototype.splice.call(o,0,0,'x');}catch(e){result=e.name+':'+log+':'+o.length;}`],
  ['splice no arguments performs no deletion but still sets length', `var n=Number.MAX_SAFE_INTEGER,log='',o={get length(){log+='G';return n;},set length(v){log+='S'+v;},get 0(){throw 'index';}};var a=Array.prototype.splice.call(o);var result=a.length+':'+log;`],
  ['splice explicit undefined deleteCount differs from omission', `var n=Number.MAX_SAFE_INTEGER,a={length:n},b={length:n};a[n-1]='x';b[n-1]='x';var x=Array.prototype.splice.call(a,n-1,undefined),y=Array.prototype.splice.call(b,n-1);var result=x.length+':'+a.length+':'+y.length+':'+y[0]+':'+b.length;`],
  ['splice start and delete conversion precede safe-length overflow', `var n=Number.MAX_SAFE_INTEGER,log='',o={length:n},result;try{Array.prototype.splice.call(o,{valueOf:function(){log+='S';return 0;}},{valueOf:function(){log+='D';return 0;}},'x');}catch(e){result=e.name+':'+log;}`],
  ['splice length snapshot survives deletion-count mutation', `var n=Number.MAX_SAFE_INTEGER,o={length:n};o[n-1]='old';var a=Array.prototype.splice.call(o,n-1,{valueOf:function(){o.length=1;return 1;}},'new');var result=a[0]+':'+o[n-1]+':'+o.length;`],
  ['splice huge deleted result fails before indexed reads', `var log='',o={length:4294967296,get 0(){log+='index';throw 'get';}},result;try{Array.prototype.splice.call(o,0);}catch(e){result=e.name+':'+log;}`],
  ['splice high nonconfigurable deletion preserves earlier observable state', `var n=Number.MAX_SAFE_INTEGER,o={length:n},result;Object.defineProperty(o,''+(n-1),{value:'x',configurable:false});try{Array.prototype.splice.call(o,n-1,1);}catch(e){result=e.name+':'+o[n-1]+':'+o.length;}`],
  ['reverse reads low getter before safe high getter', `var n=Number.MAX_SAFE_INTEGER,marker={},log='',o={length:n,get 0(){log+='low';throw marker;}},result;Object.defineProperty(o,''+(n-1),{get:function(){log+='high';throw 'later';}});try{Array.prototype.reverse.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['reverse high getter is reached after a low data read', `var n=Number.MAX_SAFE_INTEGER,marker={},log='',o={0:1,length:n},result;Object.defineProperty(o,''+(n-1),{get:function(){log+='high';throw marker;}});try{Array.prototype.reverse.call(o);}catch(e){result=(e===marker)+':'+log+':'+o[0];}`],
  ['reverse high-to-low setter failure stops further pairs', `var n=Number.MAX_SAFE_INTEGER,marker={},log='',o={length:n,get 0(){log+='G0';return 'left';},set 0(v){log+='S'+v;throw marker;}},result;o[n-1]='right';try{Array.prototype.reverse.call(o);}catch(e){result=(e===marker)+':'+log+':'+o[n-1];}`],
  ['reverse empty normalized range does not write readonly length', `var o={};Object.defineProperty(o,'length',{value:-1});var result=Array.prototype.reverse.call(o)===o;`],

  ['concat generic receiver does not consult unrelated length getter', `var log='',o={get length(){log+='length';throw 'length';}};var a=Array.prototype.concat.call(o,7);var result=a.length+':'+(a[0]===o)+':'+a[1]+':'+log;`],
  ['concat nonspead ordinary arguments ignore large length and iterator', `var log='',o={get length(){log+='L';throw 'length';},get [Symbol.iterator](){log+='I';throw 'iterator';}};var a=[1].concat(o);var result=a.length+':'+(a[1]===o)+':'+log;`],
  ['concat boxes a primitive receiver instead of spreading its string', `var a=Array.prototype.concat.call('ab',3);var result=a.length+':'+typeof a[0]+':'+a[0].valueOf()+':'+a[1];`],
  ['concat keeps holes and does not invoke inherited target setter', `var a=[1,,3],b,hits=0;Object.defineProperty(Array.prototype,'0',{set:function(){hits++;},configurable:true});try{b=a.concat([4]);}finally{delete Array.prototype[0];}var result=b.length+':'+Object.keys(b).join(',')+':'+b.join(',')+':'+hits;`],
  ['toString gets current join without reading receiver length', `var log='',o={get join(){log+='J';return function(){log+=(this===o);return 'custom';};},get length(){throw 'length';}};var result=Array.prototype.toString.call(o)+':'+log;`],
  ['toString noncallable join falls back to intrinsic Object tag', `var log='',o={get join(){log+='J';return 17;},get length(){log+='L';throw 'length';},get [Symbol.toStringTag](){log+='T';return 'custom';}};var result=Array.prototype.toString.call(o)+':'+log;`],
  ['toString null join does not coerce it or inspect length', `var o={join:null,get length(){throw 'length';}};var result=Array.prototype.toString.call(o);`],
  ['join converts separator before first element and uses string hint', `var log='',o={get length(){log+='L';return 2;},get 0(){log+='G0';return {toString:function(){for(var i=0;i<1500;i++){}log+='S0';return 'a';}};},get 1(){log+='G1';return 'b';}},sep={[Symbol.toPrimitive]:function(h){log+='sep:'+h;return '|';}};var result=Array.prototype.join.call(o,sep)+':'+log;`],
  ['join empty length still converts separator', `var log='',o={length:0},sep={toString:function(){log+='separator';return '|';}};var result=Array.prototype.join.call(o,sep)+':'+log;`],
  ['join empty length does not suppress Symbol separator error', `var result;try{Array.prototype.join.call({length:0},Symbol('separator'));}catch(e){result=e.name;}`],
  ['join length above old logical cap reaches first throwing getter', `var marker={},log='',o={length:2097153,get 0(){log+='first';throw marker;}},result;try{Array.prototype.join.call(o);}catch(e){result=(e===marker)+':'+log;}`],
  ['join uses snapshotted length while reading live values', `var log='',o={length:3,get 0(){log+='A';o.length=0;o[1]='b';return 'a';},2:'c'};var result=Array.prototype.join.call(o,'|')+':'+log;`],
  ['join recursive guest conversion retains outer output', `var o={length:2,0:{toString:function(){return Array.prototype.join.call({0:'nested',1:'value',length:2},':');}},1:'tail'};var result=Array.prototype.join.call(o,'|');`],

  ['map actual result Array length is checked before callback and index Gets', `var log='',o={length:4294967296,get 0(){log+='index';throw 'get';}},result;try{Array.prototype.map.call(o,function(){log+='callback';});}catch(e){result=e.name+':'+log;}`],
  ['map callback validation precedes oversized result Array creation', `var o={length:Number.MAX_SAFE_INTEGER},result;try{Array.prototype.map.call(o,null);}catch(e){result=e.name;}`],
  ['map largest valid sparse result can reach its first callback', `var marker={},log='',o={0:'x',length:4294967295},result;try{Array.prototype.map.call(o,function(v,k){log+=v+':'+k;throw marker;});}catch(e){result=(e===marker)+':'+log;}`],
  ['reduceRight high initial callback has exact safe index and source', `var n=Number.MAX_SAFE_INTEGER,o={length:n},marker={},result;o[n-1]='tail';try{Array.prototype.reduceRight.call(o,function(a,v,k,s){'use strict';result=(this===undefined)+':'+a+':'+v+':'+k+':'+(s===o);throw marker;},'seed');}catch(e){result+=':'+(e===marker);}`],
  ['reduceRight unseeded reads the tail before its first callback', `var n=Number.MAX_SAFE_INTEGER,o={length:n},marker={},log='',result;o[n-1]='seed';o[n-2]='value';try{Array.prototype.reduceRight.call(o,function(a,v,k){log+=a+':'+v+':'+k;throw marker;});}catch(e){result=(e===marker)+':'+log;}`],
  ['reduce large inherited zero is visible before callback throws', `var marker={},p={0:7},o=Object.create(p),result;o.length=Number.MAX_SAFE_INTEGER;try{Array.prototype.reduce.call(o,function(a,v,k,s){result=a+':'+v+':'+k+':'+(s===o);throw marker;},'seed');}catch(e){result+=':'+(e===marker);}`],
  ['reduce first getter changes the next current value', `var marker={},o={length:Number.MAX_SAFE_INTEGER,get 0(){o[1]='next';return 'seed';}},result;try{Array.prototype.reduce.call(o,function(a,v,k){result=a+':'+v+':'+k;throw marker;});}catch(e){result+=':'+(e===marker);}`],
  ['some early success supports infinite logical length', `var o={0:42,length:Infinity,get 1(){throw 'late';}};var result=Array.prototype.some.call(o,function(v,k,s){return v===42 && k===0 && s===o;});`],
  ['every early failure supports infinite logical length', `var o={0:42,length:Infinity,get 1(){throw 'late';}};var result=Array.prototype.every.call(o,function(v,k,s){return !(v===42 && k===0 && s===o);});`],
  ['filter large logical range does not allocate an output of that length', `var marker={},log='',o={0:'x',length:Number.MAX_SAFE_INTEGER},result;try{Array.prototype.filter.call(o,function(v,k){log+=v+':'+k;throw marker;});}catch(e){result=(e===marker)+':'+log;}`],
  ['forEach callback is reached after yielding large length conversion', `var marker={},log='',o={0:1,get length(){log+='L';return {valueOf:function(){for(var i=0;i<1500;i++){}log+='N';return Number.MAX_SAFE_INTEGER;}};}},result;try{Array.prototype.forEach.call(o,function(v,k){log+='C'+k;throw marker;});}catch(e){result=(e===marker)+':'+log;}`],

  ['sort callback validation rejects before even a huge length getter', `var log='',o={get length(){log+='length';return Number.MAX_SAFE_INTEGER;}},result;try{Array.prototype.sort.call(o,null);}catch(e){result=e.name+':'+log;}`],
  ['sort length coercion can yield before zero-length return', `var log='',o={get length(){log+='L';return {valueOf:function(){for(var i=0;i<1500;i++){}log+='N';return -Infinity;}};},get 0(){throw 'index';}};var result=(Array.prototype.sort.call(o)===o)+':'+log;`],
  ['apply normalized negative length supplies no arguments', `var log='',o={get length(){log+='L';return -1;},get 0(){throw 'index';}};function f(){'use strict';return arguments.length+':'+this;}var result=f.apply('receiver',o)+':'+log;`],
  ['apply current length getter and conversion precede ordered index Gets', `var log='',o={get length(){log+='L';return {valueOf:function(){for(var i=0;i<1500;i++){}log+='N';return 2.9;}};},get 0(){log+='A';return 'a';},get 1(){log+='B';return 'b';},get 2(){throw 'past';}};function f(a,b){return a+b+':'+arguments.length;}var result=f.apply(null,o)+':'+log;`],
  ['apply rejects noncallable receiver before argument-list length', `var log='',o={get length(){log+='L';throw 'length';}},result;try{Function.prototype.apply.call({},null,o);}catch(e){result=e.name+':'+log;}`],
];

for (const method of ['indexOf','lastIndexOf','includes','forEach','filter','every','some','reduce','reduceRight','sort','slice','splice','join','push','pop','shift','unshift','reverse']) {
  const args = ['forEach','filter','every','some'].includes(method) ? ',function(){throw "callback";}' : ['reduce','reduceRight'].includes(method) ? ',function(){throw "callback";},17' : method === 'sort' ? '' : ['indexOf','lastIndexOf','includes'].includes(method) ? ',17' : '';
  cases.push([`${method} length getter exception has authored identity`, `var marker={},log='',o={get length(){log+='L';throw marker;}},result;try{Array.prototype.${method}.call(o${args});}catch(e){result=(e===marker)+':'+log;}`]);
  cases.push([`${method} modern negative length normalizes to zero`, `var log='',o={length:-1,get 0(){log+='index';throw 'index';}},v=Array.prototype.${method}.call(o${args});var result=typeof v+':'+(Array.isArray(v)?v.length:v===o?'self':v)+':'+log+':'+o.length;`]);
}
for (const method of ['forEach','filter','every','some','reduce']) {
  const args = method === 'reduce' ? ',function(a,v,k){log+=v+":"+k;throw marker;},0' : ',function(v,k){log+=v+":"+k;throw marker;}';
  cases.push([`${method} length exactly uint32 range does not wrap to zero`, `var marker={},log='',o={0:'x',length:4294967296},result;try{Array.prototype.${method}.call(o${args});}catch(e){result=(e===marker)+':'+log;}`]);
}
for (const method of ['indexOf','lastIndexOf','includes']) {
  cases.push([`${method} empty normalized range skips yielding from conversion`, `var log='',o={length:0},from={valueOf:function(){log+='from';throw 'unexpected';}};var result=Array.prototype.${method}.call(o,undefined,from)+':'+log;`]);
  cases.push([`${method} Symbol length fails before from conversion`, `var log='',o={length:Symbol('length')},from={valueOf:function(){log+='from';throw 'late';}},result;try{Array.prototype.${method}.call(o,undefined,from);}catch(e){result=e.name+':'+log;}`]);
}

// The shared global-data lookup optimization is exercised independently of the
// Array algorithms: no cached descriptor may survive mutation or shadowing.
cases.push(['short ASCII global reads see current data values and deletion', `globalThis.arrayLengthProbe=1;var first=arrayLengthProbe;globalThis.arrayLengthProbe=2;var second=arrayLengthProbe;delete globalThis.arrayLengthProbe;var result=first+':'+second+':'+typeof arrayLengthProbe;`]);
cases.push(['non-BMP identifier globals preserve exact UTF16 keys', `globalThis.𝒜=1;globalThis.𝒞=2;var result=𝒜+':'+𝒞;globalThis.𝒜=3;result+=':'+𝒜+':'+𝒞;`]);
cases.push(['non-ASCII BMP identifiers do not alias unrelated keys', `globalThis.é=1;globalThis.é=2;globalThis['\uFFFD']=3;var result=é+':'+é;delete globalThis.é;result+=':'+typeof é+':'+é+':'+globalThis['\uFFFD'];`]);
cases.push(['global reads observe data-to-accessor redefinition and original receiver', `globalThis.arrayLengthProbe=1;var first=arrayLengthProbe,log='';Object.defineProperty(globalThis,'arrayLengthProbe',{get:function(){'use strict';log+=(this===globalThis);return 2;},configurable:true});var result=first+':'+arrayLengthProbe+':'+log;delete globalThis.arrayLengthProbe;`]);
cases.push(['global accessor can yield then revert to current data', `var log='';Object.defineProperty(globalThis,'arrayLengthProbe',{get:function(){for(var i=0;i<1500;i++){}log+='G';Object.defineProperty(globalThis,'arrayLengthProbe',{value:7,writable:true,configurable:true});return 3;},configurable:true});var result=arrayLengthProbe+':'+arrayLengthProbe+':'+log;delete globalThis.arrayLengthProbe;`]);
cases.push(['inherited global getter retains original receiver', `var old=Object.getPrototypeOf(globalThis),p=Object.create(old),log='',result;Object.defineProperty(p,'arrayLengthInherited',{get:function(){'use strict';log+=(this===globalThis);return 8;},configurable:true});try{Object.setPrototypeOf(globalThis,p);result=arrayLengthInherited+':'+log;}finally{Object.setPrototypeOf(globalThis,old);}`]);
cases.push(['lexical binding shadows own global data without replacing it', `globalThis.arrayLengthShadow=9;let arrayLengthShadow=11;function read(arrayLengthShadow){return arrayLengthShadow;}var result=arrayLengthShadow+':'+globalThis.arrayLengthShadow+':'+read(13);delete globalThis.arrayLengthShadow;`]);
cases.push(['symbol expando does not alias the same-spelled global identifier', `var symbol=Symbol('arrayLengthProbe');globalThis[symbol]=7;globalThis.arrayLengthProbe=3;var result=arrayLengthProbe+':'+globalThis[symbol];delete globalThis.arrayLengthProbe;result+=':'+typeof arrayLengthProbe+':'+globalThis[symbol];delete globalThis[symbol];`]);
for (const identifier of ['a'.repeat(64), 'b'.repeat(65), '𝒜'.repeat(33)]) {
  cases.push([`global identifier length ${identifier.length} UTF16 units uses fresh descriptor lookup`, `globalThis[${JSON.stringify(identifier)}]=1;var first=${identifier};Object.defineProperty(globalThis,${JSON.stringify(identifier)},{value:2,writable:true,configurable:true});var result=first+':'+${identifier};delete globalThis[${JSON.stringify(identifier)}];result+=':'+typeof ${identifier};`]);
}


// The trusted helpers' internal argument Lists are not guest Arrays: omitted
// positions must be undefined even when Array.prototype numeric keys are poisoned.
for (const [method, omitted, explicit, inspect] of [
  ['join', 'Array.prototype.join.call(o)', 'Array.prototype.join.call(o,undefined)', 'value'],
  ['slice', 'Array.prototype.slice.call(o)', 'Array.prototype.slice.call(o,undefined,undefined)', "value.length+':'+value[0]+':'+value[1]"],
  ['splice', 'Array.prototype.splice.call(o)', 'Array.prototype.splice.call(o,undefined,undefined)', "value.length+':'+o.length+':'+o[0]+':'+o[1]"],
  ['includes', 'Array.prototype.includes.call(o)', 'Array.prototype.includes.call(o,undefined,undefined)', 'value'],
  ['apply', 'Function.prototype.apply.call(f)', 'Function.prototype.apply.call(f,undefined,undefined)', 'value'],
]) {
  for (const [presence, expression] of [['omitted', omitted], ['explicit undefined', explicit]]) {
    for (const poison of ['counter', 'throwing']) {
      const effect = poison === 'throwing' ? 'throw marker;' : "return 'poison';";
      cases.push([`${method} ${presence} arguments ignore ${poison} Array prototype indices`, `var hits='',marker={},o={0:'a',1:'b',length:2},value,result;function f(){'use strict';return (this===undefined)+':'+arguments.length;}Object.defineProperty(Array.prototype,'0',{get:function(){hits+='0';${effect}},configurable:true});Object.defineProperty(Array.prototype,'1',{get:function(){hits+='1';${effect}},configurable:true});try{value=${expression};}finally{delete Array.prototype[0];delete Array.prototype[1];}result=(${inspect})+':'+hits;`]);
    }
  }
}


// Array.toString -> dynamic join -> per-element ToString is now resumable.
// Edition16 §§19.2.5, 7.1.17, 23.1.3.36, 23.1.3.18 and 7.1.1 require
// nested @@toPrimitive calls with string hint; this is no longer a sync guard.
cases.push(['nested parseInt array conversion invokes string-hint hook once', `var inner=[1],calls=0,log='';inner[Symbol.toPrimitive]=function(hint){calls++;log+=hint+':'+(this===inner);return '42';};var value=parseInt([inner]);var result=value+':'+calls+':'+log;`]);
cases.push(['nested parser hook getter and call precede radix number-hint conversion', `var inner=[1],log='',radix={[Symbol.toPrimitive]:function(hint){log+='R'+hint+':'+(this===radix)+';';return 16;}};Object.defineProperty(inner,Symbol.toPrimitive,{get:function(){log+='G'+(this===inner)+';';return function(hint){log+='H'+hint+':'+(this===inner)+';';return '2a';};}});var result=Number.parseInt([inner],radix)+':'+log;`]);
cases.push(['nested parser hook getter throw skips radix and preserves thrown identity', `var inner=[1],marker={},log='',radix={valueOf:function(){log+='R';return 10;}},result;Object.defineProperty(inner,Symbol.toPrimitive,{get:function(){log+='G';throw marker;}});try{parseInt([inner],radix);}catch(e){result=e===marker;}finally{log+='F';}result+=':'+log;`]);
cases.push(['nested parser hook call throw preserves finally order without fallback', `var inner=[1],marker={},log='',radix={valueOf:function(){log+='R';return 10;}},result;inner[Symbol.toPrimitive]=function(hint){log+='H'+hint;throw marker;};inner.toString=function(){log+='T';return '42';};inner.valueOf=function(){log+='V';return '42';};try{try{parseInt([inner],radix);}finally{log+='F';}}catch(e){result=e===marker;}result+=':'+log;`]);
cases.push(['yielding nested parser hook can reenter array conversion', `var inner=[1],calls=0,log='';inner[Symbol.toPrimitive]=function(hint){calls++;log+='A'+hint;for(var i=0;i<1500;i++){}var nested=parseInt([['2']]);log+='B'+nested;return '4'+nested;};var value=parseInt([[inner]]);var result=value+':'+calls+':'+log;`]);
cases.push(['nested parser nonprimitive hook result throws without ordinary fallback', `var inner=[1],log='',radix={valueOf:function(){log+='R';return 10;}},result;inner[Symbol.toPrimitive]=function(hint){log+='H'+hint;return {};};inner.toString=function(){log+='T';return '42';};inner.valueOf=function(){log+='V';return '42';};try{parseInt([inner],radix);}catch(e){result=e.name;}result+=':'+log;`]);

function normalized(value) {
  if (value === null) return {type: 'null'};
  if (typeof value === 'string') return {type: 'string', units: Array.from({length: value.length}, (_, i) => value.charCodeAt(i))};
  if (typeof value === 'number') return Number.isFinite(value) ? {type: 'number', value: value === 0 ? 0 : value, negativeZero: Object.is(value, -0)} : {type: 'number', special: String(value)};
  if (typeof value === 'boolean') return {type: 'boolean', value};
  return {type: typeof value};
}
function canonicalNumberTransport(result) {
  return result.type === 'number' && result.value === 0 ? {...result, value: 0} : result;
}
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
  test(`JS array-like lengths [Node differential]: ${tapSafeName(name)}`, {skip: !existsSync(binary) ? 'Build rustscript-js eval example first' : false}, () => {
    const reference = referenceResult(source);
    assert.equal(reference.error, undefined);
    assert.equal(reference.status, 0, reference.stdout + reference.stderr);
    assert.deepEqual(mantleResult(source), canonicalNumberTransport(JSON.parse(reference.stdout).result));
  });
}
