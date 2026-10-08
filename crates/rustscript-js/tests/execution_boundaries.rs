use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsActiveClock, JsError, JsException, JsHost, JsLimits, JsRunResult, JsRuntime, JsValue,
};
use std::time::Duration;

struct CpuHost {
    duration: Duration,
    calls: usize,
}
impl JsHost for CpuHost {
    fn call(&mut self, name: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        assert_eq!(name, "burn");
        self.calls += 1;
        let clock = JsActiveClock::start();
        while clock.elapsed() < self.duration {
            std::hint::spin_loop();
        }
        Ok(JsValue::Undefined)
    }
}
fn runtime(milliseconds: u64, source: &str) -> JsRuntime {
    let mut vm = JsRuntime::new(JsLimits {
        active_time: Duration::from_millis(milliseconds),
        ..JsLimits::default()
    });
    vm.define_global("burn", JsValue::HostFunction("burn".into()));
    install(&mut vm, source);
    vm
}
fn install(vm: &mut JsRuntime, source: &str) {
    let program = compile("fixture:boundaries.js", source, SourceTrust::TrustedFixture).unwrap();
    vm.install(program).unwrap();
}
fn finish(vm: &mut JsRuntime, host: &mut CpuHost) -> Result<(), JsError> {
    while vm.run(host)? != JsRunResult::Idle {}
    Ok(())
}
fn assert_active_limit(error: JsError) {
    match error {
        JsError::Resource(message) => {
            assert!(message.contains("active execution time"), "{message}")
        }
        error => panic!("unexpected {error:?}"),
    }
}

#[test]
fn active_expiry_stops_before_next_guest_instruction_and_bypasses_cleanup() {
    let mut vm = runtime(
        20,
        "var after=false,caught=false,finalized=false;try{burn();after=true;}catch(e){caught=true;}finally{finalized=true;}",
    );
    let mut host = CpuHost {
        duration: Duration::from_millis(30),
        calls: 0,
    };
    assert_active_limit(finish(&mut vm, &mut host).unwrap_err());
    assert_eq!(host.calls, 1);
    for name in ["after", "caught", "finalized"] {
        assert_eq!(vm.get_global(name), JsValue::Boolean(false));
    }
}

#[test]
fn quantum_expiry_yields_before_the_following_guest_statement() {
    let mut vm = runtime(100, "var after=false;burn();after=true;");
    let mut host = CpuHost {
        duration: Duration::from_millis(6),
        calls: 0,
    };
    // Setup may itself yield on a busy test host; stop at the first burn call.
    while host.calls == 0 {
        assert_eq!(vm.run(&mut host).unwrap(), JsRunResult::Yielded);
    }
    assert_eq!(vm.get_global("after"), JsValue::Boolean(false));
    finish(&mut vm, &mut host).unwrap();
    assert_eq!(vm.get_global("after"), JsValue::Boolean(true));
    assert_eq!(host.calls, 1);
}

#[test]
fn microtask_checkpoint_retains_the_jobs_active_budget_across_yields() {
    let mut vm = runtime(
        25,
        "var mainDone=false,microtaskDone=false;queueMicrotask(function(){burn();microtaskDone=true;});burn();mainDone=true;",
    );
    let mut host = CpuHost {
        duration: Duration::from_millis(15),
        calls: 0,
    };
    assert_active_limit(finish(&mut vm, &mut host).unwrap_err());
    assert_eq!(host.calls, 2);
    assert_eq!(vm.get_global("mainDone"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("microtaskDone"), JsValue::Boolean(false));
}

#[test]
fn separate_jobs_receive_separate_active_budgets() {
    let mut vm = runtime(25, "var done=0;burn();done++;");
    install(&mut vm, "burn();done++;");
    let mut host = CpuHost {
        duration: Duration::from_millis(15),
        calls: 0,
    };
    finish(&mut vm, &mut host).unwrap();
    assert_eq!(host.calls, 2);
    assert_eq!(vm.get_global("done"), JsValue::Number(2.0));
    assert_eq!(vm.stats().jobs_completed, 2);
}
