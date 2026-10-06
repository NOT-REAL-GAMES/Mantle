use crate::{bytecode::*, verify};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Limits {
    pub fuel: u64,
    pub quantum: usize,
    /// Maximum live guest frames across all tasks.
    pub max_frames: usize,
    /// CLI: total tasks created. Document mode: retained live task slots.
    pub max_tasks: usize,
    pub max_heap_bytes: usize,
    /// Maximum live register slots across all guest frames.
    pub max_registers: usize,
    pub max_wall_time: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 10_000_000,
            quantum: 1024,
            max_frames: 256,
            max_tasks: 1024,
            max_heap_bytes: 16 * 1024 * 1024,
            max_registers: 100_000,
            max_wall_time: Duration::from_secs(30),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeError {
    pub span: Span,
    pub message: String,
}
impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} at {}..{}",
            self.message, self.span.start, self.span.end
        )
    }
}
impl std::error::Error for RuntimeError {}
fn error(span: Span, message: impl Into<String>) -> RuntimeError {
    RuntimeError {
        span,
        message: message.into(),
    }
}

/// Typed values crossing the host boundary. Records use canonical sorted field
/// names and exact shapes. Guest heap handles never escape.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    Number(f64),
    Boolean(bool),
    String(String),
    Record(Vec<(String, HostValue)>),
    Void,
}
/// IDs are globally scoped to a VM invocation and cannot be forged by source code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CompletionId {
    invocation: u64,
    sequence: u64,
}
pub enum HostResult {
    Ready(HostValue),
    Pending,
}

/// The host object owns trusted embedding context; no authority argument is
/// accepted from the script. Implementations must revalidate their own authority
/// when performing operations and delivering completions. Calls and polling must
/// return promptly: a guest deadline cannot interrupt blocking native host code.
/// One host operation queue serves one active VM; route completions by invocation
/// when an embedding multiplexes several VMs.
pub trait Host {
    fn signatures(&self) -> Vec<HostSignature>;
    /// Borrowing hosts can compare registrations without cloning metadata for
    /// every short invocation. This remains a trusted embedding operation.
    fn matches_signatures(&self, expected: &[HostSignature]) -> bool {
        self.signatures() == expected
    }
    fn call(
        &mut self,
        signature: &HostSignature,
        args: &[HostValue],
        completion: CompletionId,
    ) -> Result<HostResult, String>;
    fn poll(&mut self) -> Vec<(CompletionId, Result<HostValue, String>)> {
        Vec::new()
    }
    fn cancel(&mut self, _completion: CompletionId) {}
}

/// A CLI-only host: bounded console capture, monotonic timers, and an opt-in
/// diagnostic. Its permission switch is not browser/document authority.
pub struct StandardHost {
    diagnostics: bool,
    output: Vec<String>,
    output_bytes: usize,
    max_output_bytes: usize,
    timers: HashMap<CompletionId, Instant>,
}
impl Default for StandardHost {
    fn default() -> Self {
        Self::new()
    }
}
impl StandardHost {
    pub fn new() -> Self {
        Self {
            diagnostics: false,
            output: Vec::new(),
            output_bytes: 0,
            max_output_bytes: 1024 * 1024,
            timers: HashMap::new(),
        }
    }
    pub fn allow_diagnostics(&mut self, allow: bool) {
        self.diagnostics = allow;
    }
    pub fn set_max_output_bytes(&mut self, bytes: usize) {
        self.max_output_bytes = bytes;
    }
    pub fn output(&self) -> &[String] {
        &self.output
    }
    fn write(&mut self, text: String) -> Result<HostResult, String> {
        let size = text.len().saturating_add(std::mem::size_of::<String>() + 1);
        if self.output_bytes.saturating_add(size) > self.max_output_bytes {
            return Err("console output limit exceeded".into());
        }
        self.output_bytes += size;
        self.output.push(text);
        Ok(HostResult::Ready(HostValue::Void))
    }
}
impl Host for StandardHost {
    fn signatures(&self) -> Vec<HostSignature> {
        standard_hosts()
    }
    fn call(
        &mut self,
        signature: &HostSignature,
        args: &[HostValue],
        completion: CompletionId,
    ) -> Result<HostResult, String> {
        match (signature.name.as_str(), args) {
            ("console.log", [HostValue::Number(value)]) => self.write(value.to_string()),
            ("console.write", [HostValue::String(value)]) => self.write(value.clone()),
            ("sleep", [HostValue::Number(ms)]) => {
                if !ms.is_finite() || !(0.0..=30_000.0).contains(ms) {
                    return Err(
                        "sleep duration must be finite and between 0 and 30000 milliseconds".into(),
                    );
                }
                self.timers.insert(
                    completion,
                    Instant::now() + Duration::from_secs_f64(ms / 1000.0),
                );
                Ok(HostResult::Pending)
            }
            ("diagnostic.probeAdd", [HostValue::Number(a), HostValue::Number(b)]) => {
                if !self.diagnostics {
                    return Err("diagnostic capability denied by host".into());
                }
                let integer = |n: f64| {
                    n.is_finite()
                        && n.fract() == 0.0
                        && n >= f64::from(i32::MIN)
                        && n <= f64::from(i32::MAX)
                };
                if !integer(*a) || !integer(*b) {
                    return Err("probeAdd requires signed 32-bit integer arguments".into());
                }
                Ok(HostResult::Ready(HostValue::Number(f64::from(
                    (*a as i32).wrapping_add(*b as i32),
                ))))
            }
            _ => Err("unknown host function or invalid arguments".into()),
        }
    }
    fn poll(&mut self) -> Vec<(CompletionId, Result<HostValue, String>)> {
        let now = Instant::now();
        let mut ready = Vec::new();
        self.timers.retain(|id, due| {
            if *due <= now {
                ready.push((*id, Ok(HostValue::Void)));
                false
            } else {
                true
            }
        });
        ready
    }
    fn cancel(&mut self, completion: CompletionId) {
        self.timers.remove(&completion);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Number(f64),
    Boolean(bool),
    Ref(usize),
    Task(TaskId),
    Void,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TaskId {
    index: usize,
    generation: u64,
}
enum Object {
    String(String),
    Array(Vec<Value>),
    Record(Vec<Value>),
}
impl Object {
    fn size(&self) -> usize {
        let payload = match self {
            Self::String(value) => value.capacity(),
            Self::Array(values) | Self::Record(values) => values
                .capacity()
                .saturating_mul(std::mem::size_of::<Value>()),
        };
        payload.saturating_add(std::mem::size_of::<Cell>() + 2 * std::mem::size_of::<usize>())
    }
}
struct Cell {
    object: Object,
    marked: bool,
    size: usize,
}
#[derive(Default)]
struct Heap {
    cells: Vec<Option<Cell>>,
    free: Vec<usize>,
    bytes: usize,
    peak: usize,
    collections: usize,
    threshold: usize,
}
impl Heap {
    fn collect(&mut self, roots: Vec<Value>) {
        let mut pending = roots;
        while let Some(value) = pending.pop() {
            if let Value::Ref(index) = value
                && let Some(cell) = &mut self.cells[index]
            {
                if cell.marked {
                    continue;
                }
                cell.marked = true;
                if let Object::Array(values) | Object::Record(values) = &cell.object {
                    pending.extend(values);
                }
            }
        }
        for (index, slot) in self.cells.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|cell| !cell.marked) {
                self.bytes -= slot.as_ref().expect("checked cell").size;
                *slot = None;
                self.free.push(index);
            } else if let Some(cell) = slot {
                cell.marked = false;
            }
        }
        self.collections += 1;
        self.threshold = self.bytes.saturating_mul(2).max(1024);
    }
    fn insert(&mut self, object: Object) -> Value {
        let size = object.size();
        let cell = Some(Cell {
            object,
            marked: false,
            size,
        });
        let index = if let Some(index) = self.free.pop() {
            self.cells[index] = cell;
            index
        } else {
            self.cells.push(cell);
            self.cells.len() - 1
        };
        self.bytes += size;
        self.peak = self.peak.max(self.bytes);
        Value::Ref(index)
    }
    fn object(&self, value: Value) -> &Object {
        let Value::Ref(index) = value else {
            unreachable!("verified heap value")
        };
        &self.cells[index]
            .as_ref()
            .expect("rooted heap value")
            .object
    }
    fn object_mut(&mut self, value: Value) -> &mut Object {
        let Value::Ref(index) = value else {
            unreachable!("verified heap value")
        };
        &mut self.cells[index]
            .as_mut()
            .expect("rooted heap value")
            .object
    }
}
struct Frame {
    function: usize,
    pc: usize,
    registers: Vec<Value>,
    result_dst: Option<usize>,
}
enum TaskState {
    Runnable,
    Waiting(TaskId),
    HostPending,
    Complete(Value),
}
struct Task {
    frames: Vec<Frame>,
    state: TaskState,
}
impl Task {
    fn roots(&self, roots: &mut Vec<Value>) {
        for frame in &self.frames {
            roots.extend(&frame.registers);
        }
        if let TaskState::Complete(value) = self.state {
            roots.push(value);
        }
    }
}
struct Pending {
    task: TaskId,
    result: Type,
    span: Span,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResult {
    pub instructions: u64,
    pub collections: usize,
    pub peak_heap_bytes: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Runnable,
    Waiting,
    Finished(RunResult),
}

static NEXT_INVOCATION: AtomicU64 = AtomicU64::new(1);

/// An immutable bytecode image whose verifier proof cannot be invalidated.
/// Repeated pure invocations share code while retaining independent guest state.
#[derive(Clone, Debug)]
pub struct VerifiedProgram(Arc<Program>);
impl VerifiedProgram {
    pub fn new(program: Program) -> Result<Self, crate::VerificationError> {
        verify(&program)?;
        Ok(Self(Arc::new(program)))
    }
}
impl std::ops::Deref for VerifiedProgram {
    type Target = Program;
    fn deref(&self) -> &Program {
        &self.0
    }
}

pub struct Vm {
    program: Arc<Program>,
    limits: Limits,
    heap: Heap,
    tasks: Vec<Option<Task>>,
    task_generations: Vec<u64>,
    free_tasks: Vec<usize>,
    runnable: VecDeque<TaskId>,
    pending: HashMap<CompletionId, Pending>,
    invocation: u64,
    next_completion: u64,
    instructions: u64,
    activation_instructions: u64,
    frames: usize,
    registers: usize,
    started: Instant,
    stopped: bool,
    failure: Option<RuntimeError>,
    host_checked: bool,
    document: bool,
    quiescent: bool,
    import_roots: Vec<Value>,
}
impl Vm {
    pub fn new(program: &Program, limits: Limits) -> Result<Self, RuntimeError> {
        Self::new_mode(program, limits, false)
    }
    /// Embed a long-lived document. Idle time is excluded; a native completion
    /// that wakes a fully quiescent document starts a new execution budget.
    pub fn new_document(program: &Program, limits: Limits) -> Result<Self, RuntimeError> {
        Self::new_mode(program, limits, true)
    }
    fn new_mode(program: &Program, limits: Limits, document: bool) -> Result<Self, RuntimeError> {
        verify(program).map_err(|e| error(e.span, e.message))?;
        Self::from_verified(Arc::new(program.clone()), limits, document)
    }
    /// Start fresh state from a verified immutable image. Host signature matching
    /// and every runtime resource limit still apply to each invocation.
    pub fn new_verified(program: &VerifiedProgram, limits: Limits) -> Result<Self, RuntimeError> {
        Self::from_verified(program.0.clone(), limits, false)
    }
    fn from_verified(
        program: Arc<Program>,
        limits: Limits,
        document: bool,
    ) -> Result<Self, RuntimeError> {
        if limits.quantum == 0 || limits.max_tasks == 0 {
            return Err(error(
                Span::default(),
                "quantum and task limits must be positive",
            ));
        }
        let invocation = NEXT_INVOCATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| error(Span::default(), "VM invocation identifiers exhausted"))?;
        let mut vm = Self {
            program,
            limits,
            heap: Heap::default(),
            tasks: Vec::new(),
            task_generations: vec![0],
            free_tasks: Vec::new(),
            runnable: VecDeque::new(),
            pending: HashMap::new(),
            invocation,
            next_completion: 0,
            instructions: 0,
            activation_instructions: 0,
            frames: 0,
            registers: 0,
            started: Instant::now(),
            stopped: false,
            failure: None,
            host_checked: false,
            document,
            quiescent: false,
            import_roots: Vec::new(),
        };
        let frame = vm.frame(vm.program.entry, &[], None, Span::default())?;
        vm.tasks.push(Some(Task {
            frames: vec![frame],
            state: TaskState::Runnable,
        }));
        vm.runnable.push_back(TaskId {
            index: 0,
            generation: 0,
        });
        Ok(vm)
    }
    fn frame(
        &mut self,
        function: usize,
        args: &[Value],
        result_dst: Option<usize>,
        span: Span,
    ) -> Result<Frame, RuntimeError> {
        let count = self.program.functions[function].registers.len();
        if self.frames >= self.limits.max_frames {
            return Err(error(span, "frame limit exceeded"));
        }
        if self.registers.saturating_add(count) > self.limits.max_registers {
            return Err(error(span, "register limit exceeded"));
        }
        let mut registers = vec![Value::Void; count];
        registers[..args.len()].copy_from_slice(args);
        self.frames += 1;
        self.registers += count;
        Ok(Frame {
            function,
            pc: 0,
            registers,
            result_dst,
        })
    }
    fn roots(&self, current: Option<&Task>) -> Vec<Value> {
        let mut roots = self.import_roots.clone();
        for task in self.tasks.iter().flatten() {
            task.roots(&mut roots);
        }
        if let Some(task) = current {
            task.roots(&mut roots);
        }
        roots
    }
    fn allocate(
        &mut self,
        object: Object,
        current: Option<&Task>,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        let size = object.size();
        if self.heap.bytes.saturating_add(size)
            > self.heap.threshold.min(self.limits.max_heap_bytes)
        {
            self.reclaim_tasks(current);
            let mut roots = self.roots(current);
            if let Object::Array(values) | Object::Record(values) = &object {
                roots.extend(values);
            }
            self.heap.collect(roots);
        }
        if self.heap.bytes.saturating_add(size) > self.limits.max_heap_bytes {
            return Err(error(span, "heap allocation limit exceeded"));
        }
        Ok(self.heap.insert(object))
    }
    fn export_size(
        &self,
        value: Value,
        ty: &Type,
        bytes: &mut usize,
        span: Span,
    ) -> Result<(), RuntimeError> {
        *bytes = bytes.saturating_add(std::mem::size_of::<HostValue>());
        match (value, ty) {
            (Value::Ref(_), Type::String) => {
                let Object::String(text) = self.heap.object(value) else {
                    unreachable!("verified host string")
                };
                *bytes = bytes.saturating_add(text.len());
            }
            (Value::Ref(_), Type::Record(types)) => {
                let Object::Record(values) = self.heap.object(value) else {
                    unreachable!("verified host record")
                };
                for (value, (name, ty)) in values.iter().zip(types) {
                    *bytes = bytes.saturating_add(name.len() + std::mem::size_of::<String>());
                    self.export_size(*value, ty, bytes, span)?;
                }
            }
            _ => {}
        }
        if *bytes > self.limits.max_heap_bytes {
            return Err(error(span, "host argument allocation limit exceeded"));
        }
        Ok(())
    }
    fn export(&self, value: Value, ty: &Type) -> HostValue {
        match (value, ty) {
            (Value::Number(value), _) => HostValue::Number(value),
            (Value::Boolean(value), _) => HostValue::Boolean(value),
            (Value::Void, _) => HostValue::Void,
            (Value::Ref(_), Type::String) => {
                let Object::String(text) = self.heap.object(value) else {
                    unreachable!("verified host string")
                };
                HostValue::String(text.clone())
            }
            (Value::Ref(_), Type::Record(types)) => {
                let Object::Record(values) = self.heap.object(value) else {
                    unreachable!("verified host record")
                };
                HostValue::Record(
                    values
                        .iter()
                        .zip(types)
                        .map(|(value, (name, ty))| (name.clone(), self.export(*value, ty)))
                        .collect(),
                )
            }
            _ => unreachable!("verified host value"),
        }
    }
    fn import(
        &mut self,
        value: HostValue,
        ty: &Type,
        current: Option<&Task>,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        validate_host_value(&value, ty, self.limits.max_heap_bytes, span)?;
        let root_start = self.import_roots.len();
        let result = self.import_validated(value, ty, current, span);
        self.import_roots.truncate(root_start);
        result
    }
    fn import_validated(
        &mut self,
        value: HostValue,
        ty: &Type,
        current: Option<&Task>,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        match value {
            HostValue::Number(value) => Ok(Value::Number(value)),
            HostValue::Boolean(value) => Ok(Value::Boolean(value)),
            HostValue::Void => Ok(Value::Void),
            HostValue::String(value) => {
                let value = self.allocate(Object::String(value), current, span)?;
                self.import_roots.push(value);
                Ok(value)
            }
            HostValue::Record(fields) => {
                let Type::Record(types) = ty else {
                    unreachable!("validated host record")
                };
                let mut values = Vec::with_capacity(fields.len());
                for ((_, value), (_, ty)) in fields.into_iter().zip(types) {
                    values.push(self.import_validated(value, ty, current, span)?);
                }
                let value = self.allocate(Object::Record(values), current, span)?;
                self.import_roots.push(value);
                Ok(value)
            }
        }
    }
    fn task(&self, id: TaskId) -> Option<&Task> {
        if self.task_generations.get(id.index) != Some(&id.generation) {
            return None;
        }
        self.tasks.get(id.index).and_then(Option::as_ref)
    }
    /// Trace heap-to-task and task-to-heap edges before reclaiming completed
    /// tasks. Active tasks are roots even if their handles have been dropped.
    fn reclaim_tasks(&mut self, current: Option<&Task>) {
        if !self.document {
            return;
        }
        let mut values = self.import_roots.clone();
        let mut marked_tasks = vec![false; self.tasks.len()];
        let mut marked_heap = vec![false; self.heap.cells.len()];
        for (index, task) in self.tasks.iter().enumerate() {
            if let Some(task) = task
                && !matches!(task.state, TaskState::Complete(_))
            {
                marked_tasks[index] = true;
                task.roots(&mut values);
            }
        }
        if let Some(task) = current {
            task.roots(&mut values);
        }
        while let Some(value) = values.pop() {
            match value {
                Value::Task(id) => {
                    if let Some(task) = self.task(id)
                        && !marked_tasks[id.index]
                    {
                        marked_tasks[id.index] = true;
                        task.roots(&mut values);
                    }
                }
                Value::Ref(index) if !marked_heap[index] => {
                    marked_heap[index] = true;
                    if let Some(cell) = &self.heap.cells[index]
                        && let Object::Array(items) | Object::Record(items) = &cell.object
                    {
                        values.extend(items);
                    }
                }
                _ => {}
            }
        }
        for (index, task) in self.tasks.iter_mut().enumerate() {
            if !marked_tasks[index]
                && task
                    .as_ref()
                    .is_some_and(|task| matches!(task.state, TaskState::Complete(_)))
            {
                *task = None;
                self.free_tasks.push(index);
            }
        }
    }
    fn ensure_task_capacity(
        &mut self,
        current: Option<&Task>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        if self.tasks.len() >= self.limits.max_tasks && self.free_tasks.is_empty() {
            self.reclaim_tasks(current);
        }
        if self.tasks.len() >= self.limits.max_tasks && self.free_tasks.is_empty() {
            return Err(error(span, "task creation limit exceeded"));
        }
        Ok(())
    }
    fn new_task(&mut self, task: Task, span: Span) -> Result<TaskId, RuntimeError> {
        let index = if let Some(index) = self.free_tasks.pop() {
            self.task_generations[index] = self.task_generations[index]
                .checked_add(1)
                .ok_or_else(|| error(span, "task generation identifiers exhausted"))?;
            self.tasks[index] = Some(task);
            index
        } else {
            if self.tasks.len() >= self.limits.max_tasks {
                return Err(error(span, "task creation limit exceeded"));
            }
            self.tasks.push(Some(task));
            self.task_generations.push(0);
            self.tasks.len() - 1
        };
        let id = TaskId {
            index,
            generation: self.task_generations[index],
        };
        let task = self.tasks[index].as_ref().expect("new task");
        if matches!(task.state, TaskState::Runnable) {
            self.runnable.push_back(id);
        }
        Ok(id)
    }
    fn wake(&mut self, completed: TaskId) {
        for (id, task) in self.tasks.iter_mut().enumerate() {
            if let Some(task) = task
                && matches!(task.state, TaskState::Waiting(id) if id == completed)
            {
                task.state = TaskState::Runnable;
                self.runnable.push_back(TaskId {
                    index: id,
                    generation: self.task_generations[id],
                });
            }
        }
    }
    /// Deliver a host result exactly once. Completion IDs from other invocations,
    /// already consumed IDs, and deliveries after cancellation are rejected.
    /// An invalid result for a live operation fails the VM; the next `step`
    /// cancels remaining operations. Embedders may call `cancel` immediately.
    pub fn complete(
        &mut self,
        id: CompletionId,
        result: Result<HostValue, String>,
    ) -> Result<(), RuntimeError> {
        if self.stopped || self.failure.is_some() {
            return Err(error(Span::default(), "VM is stopped; completion rejected"));
        }
        let pending = self
            .pending
            .remove(&id)
            .ok_or_else(|| error(Span::default(), "unknown or expired host completion"))?;
        let result = result
            .map_err(|m| error(pending.span, m))
            .and_then(|value| self.import(value, &pending.result, None, pending.span));
        let value = match result {
            Ok(value) => value,
            Err(failure) => {
                self.failure = Some(failure.clone());
                return Err(failure);
            }
        };
        self.tasks[pending.task.index]
            .as_mut()
            .expect("pending task exists")
            .state = TaskState::Complete(value);
        self.wake(pending.task);
        if self.document && self.quiescent && !self.runnable.is_empty() {
            self.started = Instant::now();
            self.activation_instructions = 0;
            self.quiescent = false;
        }
        Ok(())
    }
    /// Cancel all pending host operations and discard guest execution state.
    /// Embedders must call this before abandoning a VM with outstanding work;
    /// dropping a VM does not own or cancel the external host's operation queue.
    pub fn cancel(&mut self, host: &mut impl Host) {
        for id in self.pending.keys() {
            host.cancel(*id);
        }
        self.pending.clear();
        self.runnable.clear();
        self.tasks.clear();
        self.free_tasks.clear();
        self.task_generations.clear();
        self.import_roots.clear();
        self.heap = Heap::default();
        self.frames = 0;
        self.registers = 0;
        self.stopped = true;
    }
    pub fn step(&mut self, host: &mut impl Host) -> Result<Step, RuntimeError> {
        let result = self.step_inner(host);
        if result.is_err() {
            self.cancel(host);
        }
        result
    }
    /// Whether a guest quantum can run without waiting for a native completion.
    pub fn is_runnable(&self) -> bool {
        !self.stopped && self.failure.is_none() && !self.runnable.is_empty()
    }
    fn step_inner(&mut self, host: &mut impl Host) -> Result<Step, RuntimeError> {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        if self.stopped {
            return Err(error(Span::default(), "VM is stopped"));
        }
        if !self.host_checked {
            if !host.matches_signatures(&self.program.hosts) {
                return Err(error(
                    Span::default(),
                    "host registration does not match program signatures",
                ));
            }
            self.host_checked = true;
        }
        if !(self.document && self.quiescent) && self.started.elapsed() >= self.limits.max_wall_time
        {
            return Err(error(Span::default(), "execution wall time limit exceeded"));
        }
        for (id, value) in host.poll() {
            self.complete(id, value)?;
        }
        if self
            .tasks
            .iter()
            .flatten()
            .all(|task| matches!(task.state, TaskState::Complete(_)))
        {
            let result = RunResult {
                instructions: self.instructions,
                collections: self.heap.collections,
                peak_heap_bytes: self.heap.peak,
            };
            self.stopped = true;
            return Ok(Step::Finished(result));
        }
        let Some(task_id) = self.runnable.pop_front() else {
            if self.pending.is_empty() {
                return Err(error(Span::default(), "tasks are deadlocked"));
            }
            self.quiescent = self.document;
            return Ok(Step::Waiting);
        };
        let mut task = self.tasks[task_id.index]
            .take()
            .expect("queued task exists");
        let result = self.execute(&mut task, task_id, host);
        if matches!(task.state, TaskState::Runnable) {
            self.runnable.push_back(task_id);
        }
        let completed = matches!(task.state, TaskState::Complete(_));
        self.tasks[task_id.index] = Some(task);
        result?;
        if completed {
            self.wake(task_id);
        }
        if self.document && self.runnable.is_empty() && !self.pending.is_empty() {
            self.quiescent = true;
            return Ok(Step::Waiting);
        }
        Ok(Step::Runnable)
    }
    fn execute(
        &mut self,
        task: &mut Task,
        current_id: TaskId,
        host: &mut impl Host,
    ) -> Result<(), RuntimeError> {
        let program = Arc::clone(&self.program);
        for _ in 0..self.limits.quantum {
            let frame = task.frames.last().expect("runnable guest task has frame");
            let instruction = &program.functions[frame.function].code[frame.pc];
            let span = instruction.span;
            if self.activation_instructions >= self.limits.fuel {
                return Err(error(span, "instruction fuel exhausted"));
            }
            if self.started.elapsed() >= self.limits.max_wall_time {
                return Err(error(span, "execution wall time limit exceeded"));
            }
            self.instructions = self.instructions.saturating_add(1);
            self.activation_instructions += 1;
            let registers = &frame.registers;
            let mut write = None;
            let mut next = frame.pc + 1;
            match &instruction.op {
                Op::Constant { dst, value } => {
                    let value = match value {
                        Constant::Number(value) => Value::Number(*value),
                        Constant::Boolean(value) => Value::Boolean(*value),
                        Constant::Void => Value::Void,
                        Constant::String(value) => {
                            if value.len() > self.limits.max_heap_bytes {
                                return Err(error(span, "heap allocation limit exceeded"));
                            }
                            self.allocate(Object::String(value.clone()), Some(task), span)?
                        }
                    };
                    write = Some((*dst, value));
                }
                Op::Move { dst, src } => write = Some((*dst, registers[*src])),
                Op::Unary { dst, op, src } => {
                    let value = match (op, registers[*src]) {
                        (Unary::Neg, Value::Number(n)) => Value::Number(-n),
                        (Unary::Not, Value::Boolean(b)) => Value::Boolean(!b),
                        _ => unreachable!("verified unary"),
                    };
                    write = Some((*dst, value));
                }
                Op::Binary {
                    dst,
                    op,
                    left,
                    right,
                } => {
                    let left = registers[*left];
                    let right = registers[*right];
                    let value = match op {
                        Binary::Eq | Binary::Ne => {
                            let equal = match (left, right) {
                                (Value::Ref(_), Value::Ref(_)) => {
                                    let (Object::String(a), Object::String(b)) =
                                        (self.heap.object(left), self.heap.object(right))
                                    else {
                                        unreachable!("verified scalar equality")
                                    };
                                    a == b
                                }
                                _ => left == right,
                            };
                            Value::Boolean(if *op == Binary::Eq { equal } else { !equal })
                        }
                        _ => {
                            let (Value::Number(a), Value::Number(b)) = (left, right) else {
                                unreachable!("verified numeric")
                            };
                            match op {
                                Binary::Add => Value::Number(a + b),
                                Binary::Sub => Value::Number(a - b),
                                Binary::Mul => Value::Number(a * b),
                                Binary::Div => Value::Number(a / b),
                                Binary::Rem => Value::Number(a % b),
                                Binary::Lt => Value::Boolean(a < b),
                                Binary::Le => Value::Boolean(a <= b),
                                Binary::Gt => Value::Boolean(a > b),
                                Binary::Ge => Value::Boolean(a >= b),
                                _ => unreachable!(),
                            }
                        }
                    };
                    write = Some((*dst, value));
                }
                Op::Jump { target } => next = *target,
                Op::JumpIfFalse { condition, target } => {
                    if registers[*condition] == Value::Boolean(false) {
                        next = *target;
                    }
                }
                Op::Call {
                    dst,
                    function,
                    args,
                } => {
                    let args: Vec<Value> = args.iter().map(|index| registers[*index]).collect();
                    if self.program.functions[*function].is_async {
                        self.ensure_task_capacity(Some(task), span)?;
                        let frame = self.frame(*function, &args, None, span)?;
                        let id = self.new_task(
                            Task {
                                frames: vec![frame],
                                state: TaskState::Runnable,
                            },
                            span,
                        )?;
                        write = Some((*dst, Value::Task(id)));
                    } else {
                        let frame = self.frame(*function, &args, Some(*dst), span)?;
                        task.frames.last_mut().expect("current frame").pc = next;
                        task.frames.push(frame);
                        continue;
                    }
                }
                Op::HostCall {
                    dst,
                    host: index,
                    args,
                } => {
                    let signature = &program.hosts[*index];
                    let mut argument_bytes = 0usize;
                    for (index, ty) in args.iter().zip(&signature.params) {
                        self.export_size(registers[*index], ty, &mut argument_bytes, span)?;
                    }
                    let args: Vec<HostValue> = args
                        .iter()
                        .zip(&signature.params)
                        .map(|(index, ty)| self.export(registers[*index], ty))
                        .collect();
                    if signature.is_async {
                        self.ensure_task_capacity(Some(task), span)?;
                    }
                    let id = CompletionId {
                        invocation: self.invocation,
                        sequence: self.next_completion,
                    };
                    self.next_completion = self
                        .next_completion
                        .checked_add(1)
                        .ok_or_else(|| error(span, "completion identifiers exhausted"))?;
                    let result = match host.call(signature, &args, id) {
                        Ok(result) => result,
                        Err(message) => {
                            host.cancel(id);
                            return Err(error(span, message));
                        }
                    };
                    match result {
                        HostResult::Ready(value) => {
                            let value = self.import(value, &signature.result, Some(task), span)?;
                            let value = if signature.is_async {
                                Value::Task(self.new_task(
                                    Task {
                                        frames: Vec::new(),
                                        state: TaskState::Complete(value),
                                    },
                                    span,
                                )?)
                            } else {
                                value
                            };
                            write = Some((*dst, value));
                        }
                        HostResult::Pending => {
                            if !signature.is_async {
                                host.cancel(id);
                                return Err(error(
                                    span,
                                    "synchronous host function returned pending",
                                ));
                            }
                            let pending_task = self.new_task(
                                Task {
                                    frames: Vec::new(),
                                    state: TaskState::HostPending,
                                },
                                span,
                            )?;
                            self.pending.insert(
                                id,
                                Pending {
                                    task: pending_task,
                                    result: signature.result.clone(),
                                    span,
                                },
                            );
                            write = Some((*dst, Value::Task(pending_task)));
                        }
                    }
                }
                Op::Return { src } => {
                    let value = registers[*src];
                    let popped = task.frames.pop().expect("current frame");
                    self.frames -= 1;
                    self.registers -= popped.registers.len();
                    if let Some(parent) = task.frames.last_mut() {
                        parent.registers[popped.result_dst.expect("callee destination")] = value;
                        continue;
                    }
                    task.state = TaskState::Complete(value);
                    return Ok(());
                }
                Op::Array { dst, items } | Op::Record { dst, fields: items } => {
                    if items.len().saturating_mul(std::mem::size_of::<Value>())
                        > self.limits.max_heap_bytes
                    {
                        return Err(error(span, "heap allocation limit exceeded"));
                    }
                    let values = items.iter().map(|index| registers[*index]).collect();
                    let object = if matches!(instruction.op, Op::Array { .. }) {
                        Object::Array(values)
                    } else {
                        Object::Record(values)
                    };
                    write = Some((*dst, self.allocate(object, Some(task), span)?));
                }
                Op::GetIndex { dst, array, index } => {
                    let Object::Array(values) = self.heap.object(registers[*array]) else {
                        unreachable!("verified array")
                    };
                    let index = array_index(registers[*index], values.len(), span)?;
                    write = Some((*dst, values[index]));
                }
                Op::SetIndex { array, index, src } => {
                    let Object::Array(values) = self.heap.object_mut(registers[*array]) else {
                        unreachable!("verified array")
                    };
                    let index = array_index(registers[*index], values.len(), span)?;
                    values[index] = registers[*src];
                }
                Op::GetField { dst, object, field } => {
                    let Object::Record(values) = self.heap.object(registers[*object]) else {
                        unreachable!("verified record")
                    };
                    write = Some((*dst, values[*field]));
                }
                Op::SetField { object, field, src } => {
                    let Object::Record(values) = self.heap.object_mut(registers[*object]) else {
                        unreachable!("verified record")
                    };
                    values[*field] = registers[*src];
                }
                Op::Length { dst, array } => {
                    let Object::Array(values) = self.heap.object(registers[*array]) else {
                        unreachable!("verified array")
                    };
                    write = Some((*dst, Value::Number(values.len() as f64)));
                }
                Op::Await {
                    dst,
                    task: dependency,
                } => {
                    let Value::Task(id) = registers[*dependency] else {
                        unreachable!("verified task")
                    };
                    if self.task_generations.get(id.index) != Some(&id.generation)
                        || (self.task(id).is_none() && id != current_id)
                    {
                        return Err(error(span, "expired task handle"));
                    }
                    match self.task(id).map(|task| &task.state) {
                        Some(TaskState::Complete(value)) => write = Some((*dst, *value)),
                        _ => {
                            task.state = TaskState::Waiting(id);
                            return Ok(());
                        }
                    }
                }
            }
            let frame = task.frames.last_mut().expect("current frame");
            if let Some((dst, value)) = write {
                frame.registers[dst] = value;
            }
            frame.pc = next;
        }
        Ok(())
    }
}
fn array_index(value: Value, len: usize, span: Span) -> Result<usize, RuntimeError> {
    let Value::Number(value) = value else {
        unreachable!("verified index")
    };
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value >= len as f64 {
        return Err(error(span, "array index out of bounds or not an integer"));
    }
    Ok(value as usize)
}

fn validate_host_value(
    value: &HostValue,
    ty: &Type,
    limit: usize,
    span: Span,
) -> Result<(), RuntimeError> {
    let mut pending = vec![(value, ty, 0usize)];
    let mut bytes = 0usize;
    let mut nodes = 0usize;
    while let Some((value, ty, depth)) = pending.pop() {
        nodes += 1;
        if depth > 128 || nodes > 100_000 {
            return Err(error(span, "host result complexity limit exceeded"));
        }
        match (value, ty) {
            (HostValue::Number(_), Type::Number)
            | (HostValue::Boolean(_), Type::Boolean)
            | (HostValue::Void, Type::Void) => {}
            (HostValue::String(text), Type::String) => {
                bytes = bytes
                    .saturating_add(text.capacity())
                    .saturating_add(std::mem::size_of::<Cell>() + 2 * std::mem::size_of::<usize>());
            }
            (HostValue::Record(fields), Type::Record(types)) => {
                if fields.len() != types.len() {
                    return Err(error(span, "host record shape mismatch"));
                }
                bytes = bytes
                    .saturating_add(fields.len().saturating_mul(std::mem::size_of::<Value>()))
                    .saturating_add(std::mem::size_of::<Cell>() + 2 * std::mem::size_of::<usize>());
                for ((name, value), (expected, ty)) in fields.iter().zip(types) {
                    if name != expected {
                        return Err(error(span, "host record shape mismatch"));
                    }
                    pending.push((value, ty, depth + 1));
                }
            }
            _ => return Err(error(span, "host result type mismatch")),
        }
        if bytes > limit {
            return Err(error(span, "heap allocation limit exceeded"));
        }
    }
    Ok(())
}

pub fn run(
    program: &Program,
    host: &mut impl Host,
    limits: Limits,
) -> Result<RunResult, RuntimeError> {
    let mut vm = Vm::new(program, limits)?;
    loop {
        match vm.step(host)? {
            Step::Finished(result) => return Ok(result),
            Step::Runnable => {}
            Step::Waiting => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

#[cfg(test)]
mod heap_tests {
    use super::*;

    #[test]
    fn tracing_collects_unreachable_cycles_and_keeps_rooted_cycles() {
        let mut heap = Heap::default();
        let first = heap.insert(Object::Array(vec![Value::Void]));
        let second = heap.insert(Object::Record(vec![first]));
        let Object::Array(values) = heap.object_mut(first) else {
            panic!()
        };
        values[0] = second;
        heap.collect(vec![first]);
        assert!(heap.cells.iter().all(Option::is_some));
        heap.collect(vec![]);
        assert_eq!(heap.bytes, 0);
        assert!(heap.cells.iter().all(Option::is_none));
        let reused = heap.insert(Object::String("reused".into()));
        assert!(matches!(heap.object(reused), Object::String(s) if s == "reused"));
        assert_eq!(heap.cells.len(), 2);
    }

    #[test]
    fn document_task_tracing_follows_heap_and_result_edges_and_guards_reused_slots() {
        let program = Program {
            hosts: standard_hosts(),
            entry: 0,
            functions: vec![Function {
                name: "entry".into(),
                params: 0,
                result: Type::Void,
                is_async: true,
                registers: vec![Type::Void],
                code: vec![
                    Instruction {
                        op: Op::Constant {
                            dst: 0,
                            value: Constant::Void,
                        },
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return { src: 0 },
                        span: Span::default(),
                    },
                ],
            }],
        };
        let mut vm = Vm::new_document(
            &program,
            Limits {
                max_tasks: 3,
                ..Limits::default()
            },
        )
        .unwrap();
        let payload = vm
            .heap
            .insert(Object::String("kept through task result".into()));
        let child = vm
            .new_task(
                Task {
                    frames: vec![],
                    state: TaskState::Complete(payload),
                },
                Span::default(),
            )
            .unwrap();
        let array = vm.heap.insert(Object::Array(vec![Value::Task(child)]));
        let record = vm.heap.insert(Object::Record(vec![array]));
        let parent = vm
            .new_task(
                Task {
                    frames: vec![],
                    state: TaskState::Complete(record),
                },
                Span::default(),
            )
            .unwrap();
        vm.tasks[0].as_mut().unwrap().frames[0].registers[0] = Value::Task(parent);
        vm.reclaim_tasks(None);
        assert!(vm.task(child).is_some());
        assert!(vm.task(parent).is_some());
        vm.heap.collect(vm.roots(None));
        assert!(
            matches!(vm.heap.object(payload), Object::String(value) if value == "kept through task result")
        );
        // Reusing a slot never makes an old handle refer to its replacement.
        vm.tasks[0].as_mut().unwrap().frames[0].registers[0] = Value::Void;
        vm.reclaim_tasks(None);
        assert!(vm.task(child).is_none());
        assert!(vm.task(parent).is_none());
        let replacement = vm
            .new_task(
                Task {
                    frames: vec![],
                    state: TaskState::Complete(Value::Void),
                },
                Span::default(),
            )
            .unwrap();
        assert_eq!(replacement.index, parent.index);
        assert_ne!(replacement.generation, parent.generation);
        assert!(vm.task(parent).is_none());
        assert!(vm.task(replacement).is_some());
        vm.heap.collect(vm.roots(None));
        assert_eq!(vm.heap.bytes, 0);
    }
}
