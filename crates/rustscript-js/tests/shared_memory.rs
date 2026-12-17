//! SharedArrayBuffer and Atomics (ECMA-262 2025 §25.2 and §25.4): shared
//! blocks in an agent cluster, the atomic operations, and wait, notify and
//! waitAsync across real threads.
#![cfg(target_has_atomic = "64")]
use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{
    JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsSharedCluster, JsValue,
};
use std::time::{Duration, Instant};

const CLUSTER_BYTES: usize = 16 * 1024 * 1024;

fn install(vm: &mut JsRuntime, source: &str) {
    let program = compile("fixture:shared.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}"));
    vm.install(program).unwrap();
}
fn drain(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn finish(vm: &mut JsRuntime) {
    if let Err(error) = drain(vm) {
        panic!("{}", vm.describe_error(&error));
    }
}
/// A realm that owns a new cluster.
fn owner(can_block: bool) -> (JsRuntime, JsSharedCluster) {
    let cluster = JsSharedCluster::new(CLUSTER_BYTES);
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.enable_shared_memory(cluster.clone(), true, can_block)
        .unwrap();
    (vm, cluster)
}
fn result(source: &str, expected: JsValue) {
    let (mut vm, _) = owner(true);
    install(&mut vm, source);
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), expected);
    assert_eq!(vm.unsupported_operations(), 0);
}
fn passes(source: &str) {
    result(source, JsValue::Boolean(true));
}

#[test]
fn shared_memory_is_granted_by_the_embedding() {
    // Atomics is an ordinary ES2025 global. SharedArrayBuffer exists only in
    // a realm the embedding joined to a cluster.
    let mut vm = JsRuntime::new(JsLimits::default());
    install(
        &mut vm,
        r#"var view = new Int32Array(4);
        var result = typeof SharedArrayBuffer === 'undefined' && typeof Atomics === 'object' &&
            Atomics.add(view, 1, 5) === 0 && Atomics.load(view, 1) === 5 &&
            Atomics.notify(view, 1) === 0 &&
            Object.prototype.toString.call(Atomics) === '[object Atomics]';
        var threw = false;
        try { Atomics.wait(view, 0, 0, 0); } catch (error) { threw = error instanceof TypeError; }
        result = result && threw;"#,
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
    assert!(vm.shared_cluster().is_none());

    let (mut vm, cluster) = owner(true);
    assert!(vm.enable_shared_memory(cluster, true, true).is_err());
}

#[test]
fn shared_array_buffers_grow_slice_and_keep_their_brand() {
    passes(
        r#"var fixed = new SharedArrayBuffer(8);
        var growable = new SharedArrayBuffer(4, { maxByteLength: 10000 });
        var ok = fixed.byteLength === 8 && !fixed.growable && fixed.maxByteLength === 8 &&
            growable.growable && growable.maxByteLength === 10000 &&
            Object.prototype.toString.call(fixed) === '[object SharedArrayBuffer]' &&
            SharedArrayBuffer[Symbol.species] === SharedArrayBuffer;
        var tracking = new Uint8Array(growable), bytes = new Uint8Array(fixed);
        tracking[3] = 9;
        growable.grow(9000);
        ok = ok && growable.byteLength === 9000 && tracking.length === 9000 &&
            tracking[3] === 9 && tracking[8999] === 0;
        tracking[8999] = 7;
        function throws(type, action) {
            try { action(); } catch (error) { return error instanceof type; }
            return false;
        }
        ok = ok && throws(RangeError, function () { growable.grow(8999); }) &&
            throws(RangeError, function () { growable.grow(10001); }) &&
            throws(TypeError, function () { fixed.grow(8); }) &&
            throws(TypeError, function () { SharedArrayBuffer(8); }) &&
            throws(RangeError, function () { new SharedArrayBuffer(9, { maxByteLength: 8 }); });
        bytes.set([1, 2, 3, 4, 5, 6, 7, 8]);
        var part = fixed.slice(2, -2);
        ok = ok && part instanceof SharedArrayBuffer && part !== fixed && part.byteLength === 4 &&
            new Uint8Array(part).join() === '3,4,5,6';
        // The two buffer kinds do not answer each other's methods.
        ok = ok && throws(TypeError, function () { ArrayBuffer.prototype.slice.call(fixed, 0); }) &&
            throws(TypeError, function () {
                Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'byteLength').get.call(fixed);
            }) &&
            throws(TypeError, function () { SharedArrayBuffer.prototype.slice.call(new ArrayBuffer(4), 0); }) &&
            throws(TypeError, function () { fixed.resize; fixed.transfer(); });
        var result = ok && new DataView(fixed).getUint8(7) === 8;"#,
    );
}

#[test]
fn atomics_operate_on_every_integer_element_type() {
    passes(
        r#"var ok = true;
        [Int8Array, Uint8Array, Int16Array, Uint16Array, Int32Array, Uint32Array].forEach(function (TA) {
            var view = new TA(new SharedArrayBuffer(TA.BYTES_PER_ELEMENT * 4));
            ok = ok && Atomics.store(view, 1, 5) === 5 && Atomics.add(view, 1, 3) === 5 &&
                Atomics.sub(view, 1, 1) === 8 && Atomics.and(view, 1, 6) === 7 &&
                Atomics.or(view, 1, 9) === 6 && Atomics.xor(view, 1, 1) === 15 &&
                Atomics.exchange(view, 1, 2) === 14 &&
                Atomics.compareExchange(view, 1, 3, 4) === 2 && Atomics.load(view, 1) === 2 &&
                Atomics.compareExchange(view, 1, 2, 4) === 2 && Atomics.load(view, 1) === 4 &&
                view[0] === 0 && view[2] === 0;
            // Values wrap to the element type.
            Atomics.store(view, 0, -1);
            ok = ok && Atomics.load(view, 0) === new TA([-1])[0];
        });
        [BigInt64Array, BigUint64Array].forEach(function (TA) {
            var view = new TA(new SharedArrayBuffer(16));
            ok = ok && Atomics.store(view, 1, 5n) === 5n && Atomics.add(view, 1, 3n) === 5n &&
                Atomics.compareExchange(view, 1, 8n, -1n) === 8n &&
                Atomics.load(view, 1) === new TA([-1n])[0];
        });
        function throws(type, action) {
            try { action(); } catch (error) { return error instanceof type; }
            return false;
        }
        var ints = new Int32Array(new SharedArrayBuffer(8));
        ok = ok && throws(TypeError, function () { Atomics.load(new Float64Array(2), 0); }) &&
            throws(TypeError, function () { Atomics.add(new Uint8ClampedArray(2), 0, 1); }) &&
            throws(RangeError, function () { Atomics.load(ints, 2); }) &&
            throws(TypeError, function () { Atomics.store(ints, 0, 1n); }) &&
            throws(TypeError, function () { Atomics.load({}, 0); });
        var result = ok && Atomics.isLockFree(4) === true && Atomics.isLockFree(3) === false &&
            typeof Atomics.isLockFree(8) === 'boolean';"#,
    );
}

#[test]
fn wait_checks_its_array_value_and_timeout_before_it_suspends() {
    passes(
        r#"function throws(type, action) {
            try { action(); } catch (error) { return error instanceof type; }
            return false;
        }
        var ints = new Int32Array(new SharedArrayBuffer(8));
        var bigs = new BigInt64Array(new SharedArrayBuffer(8));
        var result = Atomics.wait(ints, 0, 1) === 'not-equal' &&
            Atomics.wait(ints, 0, 0, 0) === 'timed-out' &&
            Atomics.wait(ints, 1, 0, 2) === 'timed-out' &&
            Atomics.wait(bigs, 0, 0n, 0) === 'timed-out' &&
            Atomics.wait(bigs, 0, 1n) === 'not-equal' &&
            throws(TypeError, function () { Atomics.wait(new Int32Array(2), 0, 0, 0); }) &&
            throws(TypeError, function () { Atomics.wait(new Int16Array(new SharedArrayBuffer(8)), 0, 0, 0); }) &&
            throws(RangeError, function () { Atomics.wait(ints, 2, 0, 0); }) &&
            Atomics.notify(ints, 0) === 0 && Atomics.notify(ints, 0, 0) === 0;"#,
    );
    // An agent whose [[CanBlock]] is false cannot wait at all, but it can
    // still wait asynchronously.
    let (mut vm, _) = owner(false);
    install(
        &mut vm,
        r#"var ints = new Int32Array(new SharedArrayBuffer(8)), result = false;
        try { Atomics.wait(ints, 0, 0, 0); } catch (error) { result = error instanceof TypeError; }
        result = result && Atomics.waitAsync(ints, 0, 0, 0).value === 'timed-out';"#,
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true));
}

#[test]
fn wait_async_promises_settle_as_jobs_of_the_waiting_agent() {
    let (mut vm, cluster) = owner(true);
    install(
        &mut vm,
        r#"var ints = new Int32Array(new SharedArrayBuffer(8)), log = [];
        var mismatch = Atomics.waitAsync(ints, 0, 1), expired = Atomics.waitAsync(ints, 0, 0, 0);
        var first = Atomics.waitAsync(ints, 0, 0), second = Atomics.waitAsync(ints, 0, 0);
        var timed = Atomics.waitAsync(ints, 1, 0, 5);
        first.value.then(function (value) { log.push('first:' + value); });
        second.value.then(function (value) { log.push('second:' + value); });
        timed.value.then(function (value) { log.push('timed:' + value); });
        var shape = mismatch.async === false && mismatch.value === 'not-equal' &&
            expired.async === false && expired.value === 'timed-out' &&
            first.async === true && first.value instanceof Promise;
        // Waiters wake in the order they started to wait.
        var woken = Atomics.notify(ints, 0, 1);
        log.push('sync');"#,
    );
    // A run ends idle only once no settled waiter has a job left to run.
    finish(&mut vm);
    assert_eq!(vm.get_global("shape"), JsValue::Boolean(true));
    assert_eq!(vm.get_global("woken"), JsValue::Number(1.0));
    assert_eq!(vm.pending_async_waits(), 2);
    assert_eq!(cluster.waiting(), 2);
    let deadline = vm.next_wait_deadline().expect("a timed wait is pending");
    std::thread::sleep(
        deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(2),
    );
    finish(&mut vm);
    assert_eq!(vm.pending_async_waits(), 1);
    assert!(vm.next_wait_deadline().is_none());
    install(
        &mut vm,
        "woken = Atomics.notify(ints, 0); var result = log.join();",
    );
    finish(&mut vm);
    assert_eq!(vm.get_global("woken"), JsValue::Number(1.0));
    install(&mut vm, "result = log.join();");
    finish(&mut vm);
    assert_eq!(
        vm.get_global("result"),
        JsValue::string("sync,first:ok,timed:timed-out,second:ok")
    );
    assert_eq!((vm.pending_async_waits(), cluster.waiting()), (0, 0));
}

/// Runs `source` in a second agent of the cluster on its own thread, with
/// the shared block as the global `buffer`.
fn agent(
    cluster: &JsSharedCluster,
    vm: &JsRuntime,
    source: &'static str,
) -> std::thread::JoinHandle<JsValue> {
    let handle = vm
        .shared_buffer_handle(&vm.get_global("buffer"))
        .expect("a shared buffer");
    let cluster = cluster.clone();
    std::thread::spawn(move || {
        let mut vm = JsRuntime::new(JsLimits::default());
        vm.enable_shared_memory(cluster, false, true).unwrap();
        let buffer = vm.adopt_shared_buffer(handle).unwrap();
        vm.define_global("buffer", buffer);
        install(&mut vm, source);
        finish(&mut vm);
        vm.get_global("result")
    })
}

#[test]
fn agents_on_other_threads_see_the_same_bytes_and_wake_each_other() {
    let (mut vm, cluster) = owner(true);
    install(
        &mut vm,
        "var buffer = new SharedArrayBuffer(16), ints = new Int32Array(buffer);",
    );
    finish(&mut vm);
    assert!(vm.shared_buffer_handle(&JsValue::Number(1.0)).is_none());
    let waiter = agent(
        &cluster,
        &vm,
        r#"var ints = new Int32Array(buffer);
        Atomics.store(ints, 1, 41);
        var result = Atomics.wait(ints, 0, 0) + ':' + Atomics.load(ints, 2);"#,
    );
    // The wait is atomic with the notification: a waiter is either listed or
    // has not compared the value yet, so this loop cannot lose a wakeup.
    while cluster.waiting() == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    install(
        &mut vm,
        "Atomics.store(ints, 2, 7); var woken = Atomics.notify(ints, 0), seen = Atomics.load(ints, 1);",
    );
    finish(&mut vm);
    assert_eq!(waiter.join().unwrap(), JsValue::string("ok:7"));
    assert_eq!(vm.get_global("woken"), JsValue::Number(1.0));
    assert_eq!(vm.get_global("seen"), JsValue::Number(41.0));

    // Read-modify-write operations from two threads lose no update.
    let count = "for (var i = 0; i < 20000; i++) Atomics.add(ints, 3, 1); var result = true;";
    let other = agent(
        &cluster,
        &vm,
        "var ints = new Int32Array(buffer); for (var i = 0; i < 20000; i++) Atomics.add(ints, 3, 1); var result = true;",
    );
    install(&mut vm, count);
    finish(&mut vm);
    assert_eq!(other.join().unwrap(), JsValue::Boolean(true));
    install(&mut vm, "var total = Atomics.load(ints, 3);");
    finish(&mut vm);
    assert_eq!(vm.get_global("total"), JsValue::Number(40000.0));
}

#[test]
fn a_parked_agent_ends_its_run_slice_so_the_embedding_can_cancel() {
    let (mut vm, cluster) = owner(true);
    install(
        &mut vm,
        "var ints = new Int32Array(new SharedArrayBuffer(8)); var result = Atomics.wait(ints, 0, 0);",
    );
    let started = Instant::now();
    for _ in 0..3 {
        assert_eq!(vm.run(&mut JsEmptyHost).unwrap(), JsRunResult::Yielded);
        assert!(vm.is_parked());
    }
    // Each slice blocks briefly instead of spinning or blocking forever.
    assert!(started.elapsed() >= Duration::from_millis(20));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(cluster.waiting(), 1);
    vm.cancel();
    assert!(!vm.is_parked());
    assert_eq!(cluster.waiting(), 0);
}

#[test]
fn shared_blocks_draw_on_the_cluster_allowance() {
    let (mut vm, cluster) = owner(true);
    assert_eq!(cluster.shared_bytes(), 0);
    install(
        &mut vm,
        r#"var small = new SharedArrayBuffer(100);
        var growable = new SharedArrayBuffer(0, { maxByteLength: 8 * 1024 * 1024 });"#,
    );
    finish(&mut vm);
    // A growable block reserves pages as it grows, not its maximum.
    let before = cluster.shared_bytes();
    assert!((100..64 * 1024).contains(&before), "{before}");
    install(&mut vm, "growable.grow(1024 * 1024);");
    finish(&mut vm);
    let grown = cluster.shared_bytes();
    assert!(grown >= before + 1024 * 1024, "{grown}");
    // Local heap and shared blocks are admitted together: the cluster's
    // allowance is the owner's heap limit.
    install(
        &mut vm,
        "var huge = new SharedArrayBuffer(15 * 1024 * 1024);",
    );
    let error = drain(&mut vm).unwrap_err();
    assert!(matches!(error, JsError::Resource(_)), "{error:?}");
    drop(vm);
    assert_eq!(cluster.shared_bytes(), 0);

    // An embedding reserves an agent's local heap from the same allowance,
    // which also covers the owner's local heap.
    let (mut vm, cluster) = owner(true);
    install(&mut vm, "var local = new ArrayBuffer(8 * 1024 * 1024);");
    finish(&mut vm);
    assert!(!cluster.try_reserve(9 * 1024 * 1024));
    assert!(cluster.try_reserve(1024 * 1024));
    cluster.release(1024 * 1024);
    drop(vm);
    assert!(cluster.try_reserve(CLUSTER_BYTES));
    assert!(!cluster.try_reserve(1));
    cluster.release(CLUSTER_BYTES);
    assert_eq!(cluster.shared_bytes(), 0);
}
