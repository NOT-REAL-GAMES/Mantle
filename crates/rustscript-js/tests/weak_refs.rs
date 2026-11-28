use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn install(source: &str) -> JsRuntime {
    let program = compile("fixture:weak-refs.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    vm
}
fn check(source: &str) -> JsRuntime {
    let vm = install(source);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    vm
}
fn call(vm: &mut JsRuntime, name: &str) {
    let function = vm.get_global(name);
    vm.enqueue_call(function, JsValue::Undefined, Vec::new())
        .unwrap();
    finish(vm).unwrap_or_else(|error| panic!("{}", vm.describe_error(&error)));
}

#[test]
fn weak_ref_validates_its_target_and_reads_the_new_target_prototype() {
    check(
        r#"
var target={};
var reference=new WeakRef(target);
var symbol=Symbol('s');
var order=[];
function Custom(){}
var bound=Custom.bind();
Object.defineProperty(bound,'prototype',{get(){order.push('prototype');return Custom.prototype;}});
var custom=Reflect.construct(WeakRef,[target],bound);
var result=reference.deref()===target && new WeakRef(symbol).deref()===symbol &&
 Object.getPrototypeOf(reference)===WeakRef.prototype && Object.isExtensible(reference) &&
 Object.getPrototypeOf(custom)===Custom.prototype && order.join()==='prototype' &&
 WeakRef.prototype.deref.call(custom)===target &&
 WeakRef.length===1 && WeakRef.name==='WeakRef' && WeakRef.prototype.deref.length===0 &&
 WeakRef.prototype[Symbol.toStringTag]==='WeakRef' &&
 Object.prototype.toString.call(reference)==='[object WeakRef]';
var invalid=[undefined,null,1,'s',true,1n,Symbol.for('registered')];
for (var i=0;i<invalid.length;i++) {
 try { new WeakRef(invalid[i]); result=false; } catch (e) { result=result && e instanceof TypeError; }
}
order.length=0;
try { Reflect.construct(WeakRef,[1],bound); result=false; }
catch (e) { result=result && e instanceof TypeError && order.length===0; }
try { WeakRef(target); result=false; } catch (e) { result=result && e instanceof TypeError; }
try { WeakRef.prototype.deref.call({}); result=false; } catch (e) { result=result && e instanceof TypeError; }
try { WeakRef.prototype.deref.call(new FinalizationRegistry(function(){})); result=false; }
catch (e) { result=result && e instanceof TypeError; }
"#,
    );
}

#[test]
fn finalization_registry_validates_registration_and_unregisters_by_token() {
    check(
        r#"
var registry=new FinalizationRegistry(function(){});
var target={},token={},symbol=Symbol('token');
var result=registry.register(target,'held')===undefined &&
 registry.register(target,'held',token)===undefined && registry.register(target,'again',token)===undefined &&
 registry.register(target,target===1,symbol)===undefined && registry.register(symbol,1,target)===undefined &&
 registry.register(target,'self',target)===undefined &&
 registry.unregister(token)===true && registry.unregister(token)===false &&
 registry.unregister(symbol)===true && registry.unregister(target)===true && registry.unregister({})===false &&
 FinalizationRegistry.length===1 && FinalizationRegistry.prototype.register.length===2 &&
 FinalizationRegistry.prototype.unregister.length===1 &&
 FinalizationRegistry.prototype[Symbol.toStringTag]==='FinalizationRegistry' &&
 !('cleanupSome' in FinalizationRegistry.prototype);
function throws(action){ try { action(); return false; } catch (e) { return e instanceof TypeError; } }
result=result && throws(function(){ registry.register(target,target); }) &&
 throws(function(){ registry.register(1,'held'); }) &&
 throws(function(){ registry.register(Symbol.for('r'),'held'); }) &&
 throws(function(){ registry.register(target,'held',1); }) &&
 throws(function(){ registry.register(target,'held',null); }) &&
 throws(function(){ registry.unregister(undefined); }) && throws(function(){ registry.unregister(1); }) &&
 throws(function(){ FinalizationRegistry.prototype.register.call({},target,1); }) &&
 throws(function(){ FinalizationRegistry.prototype.unregister.call(new WeakRef(target),token); }) &&
 throws(function(){ new FinalizationRegistry(); }) && throws(function(){ new FinalizationRegistry({}); }) &&
 throws(function(){ FinalizationRegistry(function(){}); });
"#,
    );
}

#[test]
fn collection_clears_references_and_runs_cleanup_after_the_job() {
    let mut vm = install(
        r#"
var cleaned=[],during=-1,result=false;
var registry=new FinalizationRegistry(function(held){ cleaned.push(held); });
var kept={};
var reference,keptReference=new WeakRef(kept),unregistered={};
(function(){
 for (var i=0;i<4;i++) registry.register({},'held'+i);
 registry.register({},'never',unregistered);
 registry.unregister(unregistered);
 registry.register(kept,'kept');
 reference=new WeakRef({});
})();
function allocate(){ for (var i=0;i<6000;i++) { var garbage={index:i,list:[i,i,i,i]}; } }
function churnReading(){
 var first=reference.deref();
 allocate();
 // Read once in this job, so the target must survive every collection in it.
 during=(first!==undefined && reference.deref()===first) ? cleaned.length : -2;
}
function churnBlind(){ allocate(); }
function verify(){
 cleaned.sort();
 result=during===0 && cleaned.join()==='held0,held1,held2,held3' &&
  reference.deref()===undefined && keptReference.deref()===kept;
}
"#,
    );
    // This job reads the target, which keeps it for the whole job.
    call(&mut vm, "churnReading");
    // No job has read it since, so this job's collections clear it.
    call(&mut vm, "churnBlind");
    call(&mut vm, "verify");
    assert_eq!(vm.get_global("during"), JsValue::Number(0.0));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}
