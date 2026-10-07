import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import vm from 'node:vm';
import test from 'node:test';
const binary=process.env.MANTLE_JS_EVAL ?? fileURLToPath(new URL('../target/debug/examples/eval',import.meta.url));
const names=['anchor','big','blink','bold','fixed','fontcolor','fontsize','italics','link','small','strike','sub','sup'];
const cases=names.map(name=>[name+' exact output', 'var result=String.prototype.'+name+'.call(\'<&"\', \'"<>&\');']);
cases.push(
 ['intrinsic descriptors, arities and names','var names='+JSON.stringify(names)+',result="";for(var i=0;i<names.length;i++){var name=names[i],f=String.prototype[name],d=Object.getOwnPropertyDescriptor(String.prototype,name),l=Object.getOwnPropertyDescriptor(f,"length"),n=Object.getOwnPropertyDescriptor(f,"name");result+=name+":"+f.name+":"+f.length+":"+d.writable+":"+d.enumerable+":"+d.configurable+":"+l.writable+":"+l.enumerable+":"+l.configurable+":"+n.writable+":"+n.enumerable+":"+n.configurable+":"+f.hasOwnProperty("prototype")+";";}'],
 ['all methods are nonconstructors','var names='+JSON.stringify(names)+',result=0;for(var i=0;i<names.length;i++){var f=String.prototype[names[i]];try{new f();}catch(e){if(e instanceof TypeError)result++;}}'],
 ['nullish receiver is rejected before attribute conversion','var touched=false,result=0,attr={toString:function(){touched=true;throw 1;}};try{String.prototype.anchor.call(null,attr);}catch(e){if(e instanceof TypeError)result++;}try{String.prototype.link.call(undefined,attr);}catch(e){if(e instanceof TypeError)result++;}result+=":"+touched;'],
 ['string hint, getters and ordered receiver fallback','var log="",body={get toString(){log+="B";return function(){log+="b";return {};};},get valueOf(){log+="V";return function(){log+="v";return "body";};}},attr={get toString(){log+="A";return function(){log+="a";return "attr";};}};var result=String.prototype.anchor.call(body,attr)+":"+log;'],
 ['yielding receiver and attribute','var n=0,body={toString:function(){for(var i=0;i<3000;i++)n++;return "body";}},attr={toString:function(){for(var i=0;i<3000;i++)n++;return "attr";}};var result=String.prototype.fontcolor.call(body,attr)+":"+n;'],
 ['receiver conversion mutates later attribute getter','var attr={toString:function(){return "old";}},body={toString:function(){attr.toString=function(){return "new";};return "body";}};var result=String.prototype.link.call(body,attr);'],
 ['receiver string captured before attribute conversion','var body={toString:function(){return "old";}},attr={toString:function(){body.toString=function(){return "new";};return "attribute";}};var result=String.prototype.link.call(body,attr);'],
 ['global String replacement is not consulted','var f=String.prototype.anchor;String=function(){throw "wrong";};var result=f.call({toString:function(){return "body";}},{toString:function(){return "attr";}});'],
 ['throwing receiver getter retains identity and skips attribute','var marker={},touched=false,result=false;try{String.prototype.anchor.call({get toString(){throw marker;}},{toString:function(){touched=true;return "";}});}catch(e){result=e===marker && !touched;}'],
 ['throwing attribute getter retains identity','var marker={},result=false;try{"body".fontcolor({get toString(){throw marker;}});}catch(e){result=e===marker;}'],
 ['failed receiver conversion skips attribute','var touched=false,result=false;try{String.prototype.anchor.call({toString:function(){return {};},valueOf:function(){return {};}},{toString:function(){touched=true;return "";}});}catch(e){result=e instanceof TypeError && !touched;}'],
 ['failed attribute conversion throws','var result=false;try{"body".link({toString:function(){return {};},valueOf:function(){return {};}});}catch(e){result=e instanceof TypeError;}'],
 ['omitted attributes become undefined','var result=["body".anchor(),"body".fontcolor(),"body".fontsize(),"body".link()].join("|");'],
 ['unused arguments never converted','var bad={toString:function(){throw 1;}};var result="x".bold(bad)+"x".anchor(7,bad);'],
 ['primitive and boxed receivers','var result=String.prototype.bold.call(false)+String.prototype.fixed.call(-0)+String.prototype.small.call(new String("boxed"))+String.prototype.big.call(42);'],
 ['UTF16 lone surrogates and control units','var result="\\uD800<&\\\"\\uDFFF\\0".anchor("\\uD801\\\"\\uDFFE&\'<>\\n");'],
 ['all quotes and no other escaping','var result="<>&\\\"".anchor("\\\"\\\"&quot;&<>\'");'],
 ['nested calls have independent state','var result=String.prototype.anchor.call({toString:function(){return "body".bold();}},{toString:function(){return "inner".link("\\\"");}});'],
 ['empty body and attribute','var result="".anchor("")+"|"+"".bold()+"|"+"".link("");'],
 ['large bounded chunks preserve every unit','var body="\\uD800".repeat(30000),attr="\\\"".repeat(20000);var value=body.anchor(attr);var result=value.length+":"+(value===\'<a name="\'+"&quot;".repeat(20000)+\'">\'+body+"</a>");'],
 ['extracted method retains strict receiver','var f=String.prototype.bold,result=false;try{f();}catch(e){result=e instanceof TypeError;}'],
);
function normalized(value){
 if(value===null)return {type:'null'};
 if(typeof value==='string')return {type:'string',units:Array.from({length:value.length},(_,i)=>value.charCodeAt(i))};
 if(typeof value==='number')return Number.isFinite(value)?{type:'number',value,negativeZero:Object.is(value,-0)}:{type:'number',special:String(value)};
 if(typeof value==='boolean')return {type:'boolean',value};
 return {type:typeof value};
}
for(const [name,source] of cases){
 test('JS String CreateHTML: '+name,{skip:!existsSync(binary)?'Build rustscript-js eval example first':false},()=>{
  const context=vm.createContext(Object.create(null));new vm.Script(source).runInContext(context,{timeout:1000});
  const actual=spawnSync(binary,['--stdin'],{input:source,encoding:'utf8',timeout:10000,maxBuffer:65536});
  assert.equal(actual.error,undefined);assert.equal(actual.status,0,actual.stdout+actual.stderr);
  assert.deepEqual(JSON.parse(actual.stdout),normalized(context.result));
 });
}
