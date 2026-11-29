//! Test262 agents (`$262.agent`). Each started agent is a separate runtime on
//! its own native thread, joined to the test agent's cluster. Only shared
//! block handles and bounded copied messages cross threads.
//!
//! The cluster shares one allowance. An agent's local heap is reserved from
//! the cluster's bytes, and the fuel and CPU time agents use are charged to
//! the test agent's running job through its host accounting. Every agent is
//! stopped and joined before the case reports.
use super::*;
use crate::test262::compile_script;
use rustscript_vm::js::{JsBigInt, JsSharedBufferHandle};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

pub(super) const MAX_AGENTS: usize = 8;
/// Local heap of one agent, reserved from the cluster's allowance.
const AGENT_HEAP_BYTES: usize = 2 * 1024 * 1024;
const MAX_REPORTS: usize = 1024;
const MAX_REPORT_UNITS: usize = 4096;
/// The longest single sleep. The pinned corpus stays well under it.
const MAX_SLEEP: Duration = Duration::from_secs(10);
/// How long the test agent waits for an agent to start or take a broadcast.
const MAX_HANDSHAKE: Duration = Duration::from_secs(5);
/// How long a thread blocks before it looks at the stop flag again.
const SLICE: Duration = Duration::from_millis(5);
const AGENT_URL: &str = "test262:agent-setup";
const AGENT_SOURCE: &str = r#"
Object.defineProperty(globalThis, '$262', {value:{agent:(function(receive, report, sleep, leaving, now, S) {
  return {
    receiveBroadcast: function(callback) { receive(callback); },
    report: function(message) { report(S(message)); },
    sleep: function(milliseconds) { sleep(+milliseconds); },
    leaving: function() { leaving(); },
    monotonicNow: function() { return now(); }
  };
})(__mantle262AgentReceive, __mantle262AgentReport, __mantle262AgentSleep, __mantle262AgentLeaving,
   __mantle262AgentNow, String)}, writable:true, configurable:true});
delete globalThis.__mantle262AgentReceive;
delete globalThis.__mantle262AgentReport;
delete globalThis.__mantle262AgentSleep;
delete globalThis.__mantle262AgentLeaving;
delete globalThis.__mantle262AgentNow;
"#;

/// The second argument of a broadcast.
#[derive(Clone)]
pub(super) enum Payload {
    Undefined,
    Number(f64),
    BigInt(JsBigInt),
}
impl Payload {
    pub(super) fn from_value(value: Option<&JsValue>) -> Result<Self, JsException> {
        match value {
            None | Some(JsValue::Undefined) => Ok(Self::Undefined),
            Some(JsValue::Number(number)) => Ok(Self::Number(*number)),
            Some(JsValue::BigInt(value)) => Ok(Self::BigInt(value.clone())),
            _ => Err(JsException::type_error(
                "a broadcast carries a Number or a BigInt",
            )),
        }
    }
    fn value(self) -> JsValue {
        match self {
            Self::Undefined => JsValue::Undefined,
            Self::Number(number) => JsValue::Number(number),
            Self::BigInt(value) => JsValue::BigInt(value),
        }
    }
}

#[derive(Default)]
struct State {
    /// Agents that acknowledged they are running.
    running: usize,
    start_failure: Option<String>,
    /// Running agents that have not finished.
    alive: usize,
    sequence: u64,
    broadcast: Option<(u64, JsSharedBufferHandle, Payload)>,
    retrieved: usize,
    reports: VecDeque<Vec<u16>>,
    /// Category and message of every agent that ended in an error.
    failures: Vec<(&'static str, String)>,
}
pub(super) struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicBool,
    /// Fuel and CPU microseconds agents used since the test agent last drained.
    units: AtomicU64,
    micros: AtomicU64,
    epoch: Instant,
}
impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, SLICE)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }
    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.0
    }
    /// Sleeps in slices; an agent told to stop returns early. A sleep longer
    /// than the limit is refused instead of being shortened.
    fn sleep(&self, milliseconds: f64, stoppable: bool) -> Result<(), JsException> {
        let duration = Duration::try_from_secs_f64(milliseconds.max(0.0) / 1000.0)
            .ok()
            .filter(|duration| *duration <= MAX_SLEEP)
            .ok_or_else(|| JsException::resource("Test262 agent sleep limit exceeded"))?;
        let deadline = Instant::now() + duration;
        loop {
            let now = Instant::now();
            if now >= deadline || stoppable && self.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            std::thread::sleep(SLICE.min(deadline - now));
        }
    }
}

/// The test agent's side: starts, feeds and finally joins the agents.
pub(super) struct Agents {
    cluster: JsSharedCluster,
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}
impl Agents {
    pub(super) fn new(cluster: JsSharedCluster) -> Self {
        Self {
            cluster,
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
                stop: AtomicBool::new(false),
                units: AtomicU64::new(0),
                micros: AtomicU64::new(0),
                epoch: Instant::now(),
            }),
            threads: Vec::new(),
        }
    }
    pub(super) fn cluster(&self) -> &JsSharedCluster {
        &self.cluster
    }
    /// Starts an agent and blocks until it is running.
    pub(super) fn start(&mut self, source: String) -> Result<(), JsException> {
        if self.threads.len() >= MAX_AGENTS {
            return Err(JsException::resource("Test262 agent limit exceeded"));
        }
        if !self.cluster.try_reserve(AGENT_HEAP_BYTES) {
            return Err(JsException::resource(
                "the cluster's heap allowance cannot hold another agent",
            ));
        }
        let before = self.shared.state().running;
        let (cluster, shared) = (self.cluster.clone(), self.shared.clone());
        let thread = std::thread::Builder::new()
            .name("test262-agent".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || agent_thread(&source, &cluster, &shared));
        match thread {
            Ok(thread) => self.threads.push(thread),
            Err(_) => {
                self.cluster.release(AGENT_HEAP_BYTES);
                return Err(JsException::resource("could not start an agent thread"));
            }
        }
        let deadline = Instant::now() + MAX_HANDSHAKE;
        let mut state = self.shared.state();
        loop {
            if let Some(message) = state.start_failure.take() {
                return Err(JsException::resource(format!(
                    "Test262 agent did not start: {message}"
                )));
            }
            if state.running > before {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(JsException::resource("Test262 agent did not start in time"));
            }
            state = self.shared.wait(state);
        }
    }
    /// Delivers a broadcast and blocks until every running agent took it.
    pub(super) fn broadcast(
        &mut self,
        handle: JsSharedBufferHandle,
        payload: Payload,
    ) -> Result<(), JsException> {
        let deadline = Instant::now() + MAX_HANDSHAKE;
        let mut state = self.shared.state();
        state.sequence += 1;
        state.retrieved = 0;
        state.broadcast = Some((state.sequence, handle, payload));
        self.shared.changed.notify_all();
        while state.retrieved < state.alive && Instant::now() < deadline {
            state = self.shared.wait(state);
        }
        state.broadcast = None;
        if state.retrieved < state.alive {
            return Err(JsException::resource(
                "a Test262 agent did not take the broadcast in time",
            ));
        }
        Ok(())
    }
    pub(super) fn report(&self) -> Option<Vec<u16>> {
        self.shared.state().reports.pop_front()
    }
    pub(super) fn sleep(&self, milliseconds: f64) -> Result<(), JsException> {
        self.shared.sleep(milliseconds, false)
    }
    pub(super) fn now(&self) -> f64 {
        self.shared.now()
    }
    /// True while an agent could still notify, report or finish.
    pub(super) fn any_alive(&self) -> bool {
        self.shared.state().alive != 0
    }
    /// Fuel agents used since the last call.
    pub(super) fn take_units(&self) -> u64 {
        self.shared.units.swap(0, Ordering::SeqCst)
    }
    /// CPU time agents used since the last call.
    pub(super) fn take_time(&self) -> Duration {
        Duration::from_micros(self.shared.micros.swap(0, Ordering::SeqCst))
    }
    /// Stops and joins every agent, and returns how many ran and the errors
    /// they ended with.
    pub(super) fn finish(&mut self) -> (usize, Vec<(&'static str, String)>) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.changed.notify_all();
        self.cluster.signal();
        let started = self.threads.len();
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                self.shared
                    .state()
                    .failures
                    .push(("internal", "a Test262 agent thread panicked".into()));
            }
        }
        (started, std::mem::take(&mut self.shared.state().failures))
    }
}
impl Drop for Agents {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An agent's side of the same state, owned by its host.
pub(super) struct AgentSide {
    shared: Arc<Shared>,
    pub(super) receive: Option<JsValue>,
    leaving: bool,
}
impl AgentSide {
    pub(super) fn call(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue, JsException> {
        match name {
            "test262.agent.receive" => {
                self.receive = args.first().cloned();
                Ok(JsValue::Undefined)
            }
            "test262.agent.report" => {
                let Some(JsValue::String(text)) = args.first() else {
                    return Err(JsException::resource("invalid Test262 agent report"));
                };
                let mut state = self.shared.state();
                if state.reports.len() >= MAX_REPORTS || text.len() > MAX_REPORT_UNITS {
                    return Err(JsException::resource("Test262 agent report limit exceeded"));
                }
                state.reports.push_back(text.to_vec());
                self.shared.changed.notify_all();
                Ok(JsValue::Undefined)
            }
            "test262.agent.sleep" => {
                let Some(JsValue::Number(milliseconds)) = args.first() else {
                    return Err(JsException::resource("invalid Test262 agent sleep"));
                };
                self.shared.sleep(*milliseconds, true)?;
                Ok(JsValue::Undefined)
            }
            "test262.agent.leaving" => {
                self.leaving = true;
                Ok(JsValue::Undefined)
            }
            "test262.agent.monotonicNow" => Ok(JsValue::Number(self.shared.now())),
            _ => Err(JsException::resource("unknown Test262 agent host callback")),
        }
    }
}

fn agent_thread(source: &str, cluster: &JsSharedCluster, shared: &Arc<Shared>) {
    let mut acknowledged = false;
    let outcome = run_agent(source, cluster, shared, &mut acknowledged);
    let mut state = shared.state();
    if acknowledged {
        state.alive -= 1;
    }
    if let Err((category, message)) = outcome {
        if !acknowledged {
            state.start_failure = Some(message.clone());
        }
        state.failures.push((category, message));
    }
    shared.changed.notify_all();
    drop(state);
    cluster.release(AGENT_HEAP_BYTES);
    cluster.signal();
}
fn failure(runtime: &JsRuntime, error: &JsError) -> (&'static str, String) {
    let category = match error {
        JsError::Resource(_) => "resource",
        JsError::Unsupported(_) => "unsupported",
        JsError::Exception { .. } => "runtime",
        _ => "internal",
    };
    (category, bounded(&runtime.describe_error(error), 1024))
}
fn run_agent(
    source: &str,
    cluster: &JsSharedCluster,
    shared: &Arc<Shared>,
    acknowledged: &mut bool,
) -> Result<(), (&'static str, String)> {
    let mut host = ModernHost {
        agent: Some(AgentSide {
            shared: shared.clone(),
            receive: None,
            leaving: false,
        }),
        ..ModernHost::default()
    };
    let limits = JsLimits {
        heap_bytes: AGENT_HEAP_BYTES,
        ..JsLimits::default()
    };
    let mut runtime = JsRuntime::new(limits);
    runtime
        .enable_shared_memory(cluster.clone(), false, true)
        .map_err(|error| failure(&runtime, &error))?;
    for (global, callback) in [
        ("__mantle262AgentReceive", "test262.agent.receive"),
        ("__mantle262AgentReport", "test262.agent.report"),
        ("__mantle262AgentSleep", "test262.agent.sleep"),
        ("__mantle262AgentLeaving", "test262.agent.leaving"),
        ("__mantle262AgentNow", "test262.agent.monotonicNow"),
    ] {
        runtime.define_global(global, JsValue::HostFunction(callback.into()));
    }
    let mut used = (0, 0);
    let mut seen = 0;
    let mut pending = vec![(AGENT_URL, AGENT_SOURCE), ("test262:agent", source)];
    pending.reverse();
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            runtime.cancel();
            return Ok(());
        }
        let result = runtime.run(&mut host);
        let stats = runtime.stats();
        let now = (stats.charged_units, stats.active_micros);
        shared
            .units
            .fetch_add(now.0.saturating_sub(used.0), Ordering::SeqCst);
        shared
            .micros
            .fetch_add(now.1.saturating_sub(used.1), Ordering::SeqCst);
        used = now;
        if let Some((_, message)) = host.missing.take() {
            return Err(("unsupported", message));
        }
        if let Some(error) = host.compiler.dynamic_failure.take() {
            let report = error.report("test_runtime");
            return Err((
                "unsupported",
                report["message"].as_str().unwrap_or("").to_owned(),
            ));
        }
        match result {
            Err(error) => return Err(failure(&runtime, &error)),
            Ok(JsRunResult::Yielded) => continue,
            Ok(JsRunResult::Idle) => {}
        }
        if let Some(report) = unsupported_evidence(&runtime, "test_runtime") {
            return Err((
                "unsupported",
                report["message"].as_str().unwrap_or("").to_owned(),
            ));
        }
        // The setup script, then the agent's own script, then broadcasts.
        if let Some((url, text)) = pending.pop() {
            let (program, compile_time) = compile_script(url, text);
            shared.micros.fetch_add(
                u64::try_from(compile_time.as_micros()).unwrap_or(u64::MAX),
                Ordering::SeqCst,
            );
            let program =
                program.map_err(|error| ("runtime", bounded(&error.diagnostic.message, 1024)))?;
            if pending.is_empty() {
                let mut state = shared.state();
                state.running += 1;
                state.alive += 1;
                seen = state.sequence;
                *acknowledged = true;
                shared.changed.notify_all();
            }
            runtime
                .install(program)
                .map_err(|error| failure(&runtime, &error))?;
            continue;
        }
        let side = host.agent.as_ref().expect("agent host");
        if side.leaving {
            return Ok(());
        }
        let mut state = shared.state();
        let delivery = match &state.broadcast {
            Some((sequence, handle, payload)) if *sequence > seen => {
                Some((*sequence, handle.clone(), payload.clone()))
            }
            _ => None,
        };
        let Some((sequence, handle, payload)) = delivery else {
            // Nothing to run: wait for a broadcast, a notification or the stop.
            drop(shared.wait(state));
            continue;
        };
        seen = sequence;
        state.retrieved += 1;
        shared.changed.notify_all();
        drop(state);
        if let Some(callback) = side.receive.clone() {
            let buffer = runtime
                .adopt_shared_buffer(handle)
                .map_err(|error| failure(&runtime, &error))?;
            runtime
                .enqueue_call(callback, JsValue::Undefined, vec![buffer, payload.value()])
                .map_err(|error| failure(&runtime, &error))?;
        }
    }
}
