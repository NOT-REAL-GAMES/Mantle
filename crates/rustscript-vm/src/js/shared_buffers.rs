//! SharedArrayBuffer objects and the Atomics namespace (ECMA-262 2025 §25.2
//! and §25.4).
//!
//! A SharedArrayBuffer is the ordinary buffer object with shared backing, so
//! typed arrays and DataViews reach it through the same bounded accessors as
//! a nonshared buffer. Argument conversions, species lookups and construction
//! run in bytecode helpers; storage access is native and never yields while
//! it holds a view of the block.
//!
//! `Atomics` exists in every realm. `SharedArrayBuffer` exists only after the
//! embedding joins the realm to an agent cluster with `enable_shared_memory`.
use super::*;
use JsBinaryOp as B;
use JsInstruction as I;
use helper_asm::Asm;
use shared_cluster::{Expected, JsSharedBufferHandle, JsSharedCluster, SharedBuffer, WaitTicket};
use shared_memory::{MAX_BYTE_LENGTH, MemoryError, RmwOp};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use typed_arrays::{Element, TypedView};

pub(super) const PRIVATE: &str = "[[sharedMemory]]";
const EXPORT: &str = "sharedMemory.export";
const CONSTRUCTOR: &str = "SharedArrayBuffer";
const SPECIES: &str = "SharedArrayBuffer.get [Symbol.species]";
const GETTERS: [&str; 3] = ["byteLength", "growable", "maxByteLength"];
const METHODS: [&str; 2] = ["grow", "slice"];
const ATOMICS: [&str; 13] = [
    "add",
    "and",
    "compareExchange",
    "exchange",
    "isLockFree",
    "load",
    "notify",
    "or",
    "store",
    "sub",
    "wait",
    "waitAsync",
    "xor",
];
const MAX_INDEX: f64 = 9_007_199_254_740_991.0;
/// The longest one `run` call stays blocked for a parked agent, so the
/// embedding can always cancel a wait.
const PARK_SLICE: Duration = Duration::from_millis(20);

struct SyncWait {
    ticket: WaitTicket,
    deadline: Option<Instant>,
}
struct AsyncWait {
    ticket: WaitTicket,
    deadline: Option<Instant>,
    resolve: JsValue,
    root: u64,
}
#[derive(Default)]
pub(super) struct SharedState {
    cluster: Option<JsSharedCluster>,
    /// The cluster's allowance is this runtime's heap limit, so its local
    /// heap and the cluster's bytes are admitted together.
    owner: bool,
    can_block: bool,
    prototype: u64,
    constructor: u64,
    intrinsic: u64,
    helpers: Vec<(&'static str, JsValue)>,
    sync_wait: Option<SyncWait>,
    async_waits: VecDeque<AsyncWait>,
    /// Set when the running helper parked; ends the current run slice.
    pub(super) parked: bool,
}
impl SharedState {
    /// Exchanges what belongs to one realm. The cluster, the waits and the
    /// agent's [[CanBlock]] belong to the agent.
    pub(super) fn swap_realm(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.prototype, &mut other.prototype);
        std::mem::swap(&mut self.constructor, &mut other.constructor);
        std::mem::swap(&mut self.intrinsic, &mut other.intrinsic);
        std::mem::swap(&mut self.helpers, &mut other.helpers);
    }
    pub(super) fn realm_roots(&self, trace: &mut GcTrace) {
        trace.extend(
            [self.prototype, self.constructor, self.intrinsic]
                .into_iter()
                .filter(|id| *id != 0),
        );
        for (_, helper) in &self.helpers {
            trace.value(helper);
        }
    }
    /// The identity `other` holds where this realm holds `id`.
    pub(super) fn realm_counterpart(&self, other: &Self, id: u64) -> Option<u64> {
        [
            (self.prototype, other.prototype),
            (self.constructor, other.constructor),
        ]
        .into_iter()
        .find_map(|(own, theirs)| (own == id).then_some(theirs))
    }
    pub(super) fn has_cluster(&self) -> bool {
        self.cluster.is_some()
    }
    pub(super) fn bytes(&self) -> usize {
        self.helpers.capacity() * std::mem::size_of::<(&str, JsValue)>()
            + self.async_waits.capacity() * std::mem::size_of::<AsyncWait>()
    }
    /// Bytes the rest of the cluster holds against this runtime's heap limit.
    pub(super) fn cluster_bytes(&self) -> usize {
        match &self.cluster {
            Some(cluster) if self.owner => cluster.shared_bytes(),
            _ => 0,
        }
    }
    /// Tells the cluster how large the owner's local heap is now.
    pub(super) fn publish_heap(&self, bytes: usize) {
        if let Some(cluster) = &self.cluster
            && self.owner
        {
            cluster.set_owner_heap(bytes);
        }
    }
    pub(super) fn cancel(&mut self) {
        self.sync_wait = None;
        self.async_waits.clear();
        self.parked = false;
    }
}
impl Drop for SharedState {
    fn drop(&mut self) {
        self.publish_heap(0);
    }
}

fn invalid() -> JsError {
    JsError::Verification("invalid shared memory intrinsic arguments".into())
}
fn type_error(message: &str) -> Fault {
    JsException::type_error(message).into()
}
fn range_error(message: &str) -> Fault {
    JsException::new("RangeError", message).into()
}
fn memory(error: MemoryError) -> Fault {
    match error {
        MemoryError::AccountingLimit | MemoryError::Allocation => {
            JsError::Resource("shared memory exhausted".into()).into()
        }
        MemoryError::Incomplete => {
            JsError::Resource("shared memory contention bound exceeded".into()).into()
        }
        MemoryError::AddressSpace => {
            range_error("shared backing block exceeds backend addressability")
        }
        _ => invalid().into(),
    }
}
fn object_id(value: &JsValue) -> Result<u64, Fault> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(invalid().into()),
    }
}
fn number(value: &JsValue) -> Result<f64, Fault> {
    match value {
        JsValue::Number(number) => Ok(*number),
        _ => Err(invalid().into()),
    }
}
fn text(value: &JsValue) -> Result<String, Fault> {
    match value {
        JsValue::String(units) => String::from_utf16(units).map_err(|_| invalid().into()),
        _ => Err(invalid().into()),
    }
}
/// ToIntegerOrInfinity of a Number, with -0 and NaN as +0.
fn integer(value: f64) -> f64 {
    let integer = number_builtins::to_integer_or_infinity(value);
    if integer == 0.0 { 0.0 } else { integer }
}
/// ToIndex of a Number.
fn index(value: f64) -> Result<u64, Fault> {
    let integer = integer(value);
    if (0.0..=MAX_INDEX).contains(&integer) {
        Ok(integer as u64)
    } else {
        Err(range_error("index is out of range"))
    }
}
/// The numeric value of an element from its bytes in platform order.
fn bits_of(bytes: &[u8; 8], width: usize) -> u64 {
    match width {
        1 => u64::from(bytes[0]),
        2 => u64::from(u16::from_ne_bytes([bytes[0], bytes[1]])),
        4 => u64::from(u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        _ => u64::from_ne_bytes(*bytes),
    }
}
fn bytes_of(bits: u64, width: usize) -> [u8; 8] {
    let mut bytes = [0; 8];
    match width {
        1 => bytes[0] = bits as u8,
        2 => bytes[..2].copy_from_slice(&(bits as u16).to_ne_bytes()),
        4 => bytes[..4].copy_from_slice(&(bits as u32).to_ne_bytes()),
        _ => bytes = bits.to_ne_bytes(),
    }
    bytes
}
fn mask(width: usize) -> u64 {
    u64::MAX >> ((8 - width) * 8)
}
fn rmw(name: &str) -> Option<RmwOp> {
    Some(match name {
        "add" => RmwOp::Add,
        "sub" => RmwOp::Sub,
        "and" => RmwOp::And,
        "or" => RmwOp::Or,
        "xor" => RmwOp::Xor,
        "exchange" => RmwOp::Exchange,
        _ => return None,
    })
}
fn apply(operation: RmwOp, old: u64, operand: u64) -> u64 {
    match operation {
        RmwOp::Add => old.wrapping_add(operand),
        RmwOp::Sub => old.wrapping_sub(operand),
        RmwOp::And => old & operand,
        RmwOp::Or => old | operand,
        RmwOp::Xor => old ^ operand,
        RmwOp::Exchange => operand,
    }
}
/// The timeout of a wait: None is forever.
fn timeout(milliseconds: f64) -> Option<Duration> {
    if milliseconds.is_nan() || milliseconds == f64::INFINITY {
        None
    } else {
        // Durations beyond a century are forever for every practical agent.
        Some(Duration::try_from_secs_f64(milliseconds.max(0.0) / 1000.0).unwrap_or(Duration::MAX))
    }
}

pub(super) fn is_shared_builtin(name: &str) -> bool {
    name == PRIVATE
        || name == EXPORT
        || name == CONSTRUCTOR
        || name == SPECIES
        || name
            .strip_prefix("SharedArrayBuffer.prototype.")
            .is_some_and(|method| {
                METHODS.contains(&method)
                    || method
                        .strip_prefix("get ")
                        .is_some_and(|getter| GETTERS.contains(&getter))
            })
        || name
            .strip_prefix("Atomics.")
            .is_some_and(|method| ATOMICS.contains(&method))
}

/// Location of one typed array element in its buffer.
struct Slot {
    buffer: u64,
    offset: u64,
    element: Element,
}

impl JsRuntime {
    // ---- Embedding interface ---------------------------------------------------

    /// Joins this realm to an agent cluster and defines `SharedArrayBuffer`.
    /// `owner` is true for the agent whose heap limit is the cluster's
    /// allowance. `can_block` is the agent's [[CanBlock]]: whether
    /// `Atomics.wait` may suspend it.
    pub fn enable_shared_memory(
        &mut self,
        cluster: JsSharedCluster,
        owner: bool,
        can_block: bool,
    ) -> Result<(), JsError> {
        if self.shared.cluster.is_some() {
            return Err(JsError::Verification(
                "shared memory is already enabled for this realm".into(),
            ));
        }
        self.install_shared_buffer()?;
        self.shared.cluster = Some(cluster);
        self.shared.owner = owner;
        self.shared.can_block = can_block;
        Ok(())
    }
    /// Defines `SharedArrayBuffer` in the running realm.
    pub(super) fn install_shared_buffer(&mut self) -> Result<(), JsError> {
        let JsValue::Object(prototype) = self.ordinary()? else {
            return Err(invalid());
        };
        let constructor = self.builtin(CONSTRUCTOR)?;
        let JsValue::Object(id) = constructor else {
            return Err(invalid());
        };
        self.intrinsic_property(id, "prototype", JsValue::Object(prototype), false, false)?;
        self.hidden(prototype, "constructor", constructor.clone())?;
        let species = self.builtin(SPECIES)?;
        self.binary_accessor(
            id,
            Key::Symbol(JsWellKnownSymbol::Species.symbol()),
            species,
        )?;
        for name in GETTERS {
            let getter = self.builtin(&format!("SharedArrayBuffer.prototype.get {name}"))?;
            self.binary_accessor(prototype, pkey(name), getter)?;
        }
        for name in METHODS {
            self.method(
                prototype,
                name,
                &format!("SharedArrayBuffer.prototype.{name}"),
            )?;
        }
        let tag = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
        self.own_set(prototype, tag.clone(), JsValue::string(CONSTRUCTOR))?;
        let property = self
            .get_object_mut(prototype)?
            .properties
            .iter_mut()
            .find(|property| property.key == tag)
            .ok_or_else(invalid)?;
        property.writable = false;
        property.enumerable = false;
        self.hidden(self.global_object, CONSTRUCTOR, constructor.clone())?;
        self.retain(constructor);
        self.retain(JsValue::Object(prototype));
        self.shared.prototype = prototype;
        self.shared.constructor = id;
        Ok(())
    }
    /// A callable that takes a SharedArrayBuffer and returns a one-time token
    /// for `JsSharedCluster::take_exported`. This is how an embedding's own
    /// host functions pass a block to another agent. For trusted embedding
    /// setup, never a page global.
    pub fn create_shared_buffer_exporter(&mut self) -> Result<JsValue, JsError> {
        self.builtin(EXPORT)
    }
    /// The cluster this realm belongs to, if shared memory is enabled.
    pub fn shared_cluster(&self) -> Option<JsSharedCluster> {
        self.shared.cluster.clone()
    }
    /// The shared block behind a SharedArrayBuffer, to hand to another agent
    /// of the same cluster. None for any other value.
    pub fn shared_buffer_handle(&self, value: &JsValue) -> Option<JsSharedBufferHandle> {
        let JsValue::Object(id) = value else {
            return None;
        };
        match &self.get_object(*id).ok()?.kind {
            ObjectKind::ArrayBuffer(buffer) => buffer.shared.clone().map(JsSharedBufferHandle),
            _ => None,
        }
    }
    /// A SharedArrayBuffer object of this realm over a block another agent
    /// of the same cluster created.
    pub fn adopt_shared_buffer(
        &mut self,
        handle: JsSharedBufferHandle,
    ) -> Result<JsValue, JsError> {
        if self.shared.cluster.is_none() {
            return Err(JsError::Verification(
                "shared memory is not enabled for this realm".into(),
            ));
        }
        self.shared_object(handle.0, None, self.shared.prototype)
    }
    /// Promises of `Atomics.waitAsync` that are still waiting.
    pub fn pending_async_waits(&self) -> usize {
        self.shared.async_waits.len()
    }
    /// When the earliest pending `Atomics.waitAsync` timeout expires. None
    /// when every pending wait is unbounded or there is none.
    pub fn next_wait_deadline(&self) -> Option<Instant> {
        self.shared
            .async_waits
            .iter()
            .filter_map(|wait| wait.deadline)
            .min()
    }
    /// True while `Atomics.wait` has this agent suspended.
    pub fn is_parked(&self) -> bool {
        self.shared.sync_wait.is_some()
    }

    // ---- Installation ----------------------------------------------------------

    pub(super) fn initialize_atomics(&mut self) -> Result<(), JsError> {
        let JsValue::Object(atomics) = self.ordinary()? else {
            return Err(invalid());
        };
        for name in ATOMICS {
            self.method(atomics, name, &format!("Atomics.{name}"))?;
        }
        let tag = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
        self.own_set(atomics, tag.clone(), JsValue::string("Atomics"))?;
        let property = self
            .get_object_mut(atomics)?
            .properties
            .iter_mut()
            .find(|property| property.key == tag)
            .ok_or_else(invalid)?;
        property.writable = false;
        property.enumerable = false;
        self.define_global("Atomics", JsValue::Object(atomics));
        Ok(())
    }
    fn shared_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.shared.intrinsic == 0 {
            let value = self.builtin(PRIVATE)?;
            let JsValue::Object(id) = value else {
                return Err(invalid());
            };
            self.shared.intrinsic = id;
            self.retain(value);
        }
        Ok(JsValue::Object(self.shared.intrinsic))
    }
    fn shared_object(
        &mut self,
        store: Arc<SharedBuffer>,
        pending: Option<u64>,
        prototype: u64,
    ) -> Result<JsValue, JsError> {
        self.object(
            ObjectKind::ArrayBuffer(Box::new(binary_data::Buffer {
                data: None,
                max: store.is_growable().then(|| store.max_byte_length()),
                pending,
                shared: Some(store),
            })),
            Some(prototype),
        )
    }
    fn shared_store(&self, value: &JsValue) -> Result<Arc<SharedBuffer>, Fault> {
        if let JsValue::Object(id) = value
            && let ObjectKind::ArrayBuffer(buffer) = &self.get_object(*id)?.kind
            && let Some(store) = &buffer.shared
        {
            return Ok(store.clone());
        }
        Err(type_error("receiver is not a SharedArrayBuffer"))
    }

    // ---- Waiting ---------------------------------------------------------------

    /// Settles `Atomics.waitAsync` promises whose waiter was notified or
    /// timed out. Each settlement is a job of this agent.
    pub(super) fn settle_async_waits(&mut self) -> Result<(), JsError> {
        if self.shared.async_waits.is_empty() {
            return Ok(());
        }
        let now = Instant::now();
        let mut index = 0;
        while index < self.shared.async_waits.len() {
            let wait = &self.shared.async_waits[index];
            let result = if wait.ticket.notified() {
                Some("ok")
            } else if wait.deadline.is_some_and(|deadline| now >= deadline) {
                Some(if wait.ticket.expire() {
                    "timed-out"
                } else {
                    "ok"
                })
            } else {
                None
            };
            let Some(result) = result else {
                index += 1;
                continue;
            };
            let wait = self.shared.async_waits.remove(index).ok_or_else(invalid)?;
            self.release(wait.root);
            self.enqueue_call(
                wait.resolve,
                JsValue::Undefined,
                vec![JsValue::string(result)],
            )?;
        }
        Ok(())
    }
    fn typed_slot(&self, value: &JsValue, at: u64) -> Result<Slot, Fault> {
        let view = self.atomics_view(value)?;
        let length = self
            .typed_length(view)?
            .ok_or_else(|| type_error("typed array is detached or out of bounds"))?;
        if at >= length {
            return Err(range_error("index is outside the typed array"));
        }
        let width = view.element.width() as u64;
        Ok(Slot {
            buffer: view.buffer,
            offset: view.offset + at * width,
            element: view.element,
        })
    }
    fn atomics_view(&self, value: &JsValue) -> Result<TypedView, Fault> {
        if let JsValue::Object(id) = value
            && let Some(view) = self.typed_view(*id)?
        {
            return Ok(view);
        }
        Err(type_error("Atomics operand is not a typed array"))
    }
    /// The converted operand as the element's bits.
    fn element_bits(element: Element, value: &JsValue) -> Result<u64, Fault> {
        let codec = element.codec();
        let (bytes, width) = codec
            .write_value(value, cfg!(target_endian = "little"))
            .ok_or_else(invalid)?;
        Ok(bits_of(&bytes, width))
    }
    fn element_value(element: Element, bits: u64) -> JsValue {
        let width = element.width();
        element.read(&bytes_of(bits & mask(width), width)[..width])
    }
    /// One atomic read-modify-write, compare-exchange, store or load.
    fn atomics_access(
        &mut self,
        slot: &Slot,
        operation: Option<RmwOp>,
        operand: u64,
        compare: Option<u64>,
        store: bool,
    ) -> Result<u64, Fault> {
        let width = slot.element.width();
        self.charge(8)?;
        let buffer = self.buffer(slot.buffer)?;
        if let Some(shared) = &buffer.shared {
            let shared = shared.clone();
            return if let Some(expected) = compare {
                shared.atomic_compare_exchange(slot.offset, width, expected, operand)
            } else if store {
                shared.atomic_store(slot.offset, width, operand)
            } else if let Some(operation) = operation {
                shared.atomic_rmw(slot.offset, width, operation, operand)
            } else {
                shared.atomic_load(slot.offset, width)
            }
            .map_err(memory);
        }
        // One agent owns a nonshared buffer, so the sequence is already atomic.
        let bytes = buffer.read_scalar(slot.offset, width).ok_or_else(invalid)?;
        let old = bits_of(&bytes, width);
        let next = if let Some(expected) = compare {
            (old == expected & mask(width)).then_some(operand)
        } else if store {
            Some(operand)
        } else {
            operation.map(|operation| apply(operation, old, operand))
        };
        if let Some(next) = next {
            self.buffer_mut(slot.buffer)?
                .write_scalar(slot.offset, &bytes_of(next & mask(width), width)[..width])
                .ok_or_else(invalid)?;
        }
        Ok(old)
    }
    /// DoWait up to the point where the agent is in the waiter list.
    fn atomics_wait(
        &mut self,
        array: &JsValue,
        at: u64,
        value: &JsValue,
        milliseconds: f64,
    ) -> Result<Result<(WaitTicket, Option<Instant>), &'static str>, Fault> {
        let slot = self.typed_slot(array, at)?;
        let expected = Expected {
            bits: Self::element_bits(slot.element, value)?,
            width: slot.element.width(),
        };
        let store = self
            .buffer(slot.buffer)?
            .shared
            .clone()
            .ok_or_else(|| type_error("Atomics.wait requires a shared typed array"))?;
        self.charge(16)?;
        let Some(ticket) = store.wait(slot.offset, expected).map_err(memory)? else {
            return Ok(Err("not-equal"));
        };
        let limit = timeout(milliseconds);
        if limit == Some(Duration::ZERO) {
            return Ok(Err("timed-out"));
        }
        let deadline = limit.and_then(|limit| Instant::now().checked_add(limit));
        Ok(Ok((ticket, deadline)))
    }

    // ---- Builtins --------------------------------------------------------------

    pub(super) fn construct_shared_buffer(
        &mut self,
        args: Vec<JsValue>,
        new_target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(target) = new_target else {
            return Err(type_error("SharedArrayBuffer constructor requires new"));
        };
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        self.shared_helper_call("construct", vec![arg(0), arg(1), target], destination, host)
    }
    pub(super) fn call_shared_builtin(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        if name == PRIVATE {
            return self.shared_operation(args);
        }
        if name == SPECIES {
            return Ok(InvocationResult::Value(this.clone()));
        }
        if name == EXPORT {
            let store = self.shared_store(&arg(0))?;
            let cluster = self.shared.cluster.clone().ok_or_else(invalid)?;
            let token = cluster
                .export(store)
                .ok_or_else(|| JsError::Resource("too many exported shared buffers".into()))?;
            return Ok(InvocationResult::Value(JsValue::Number(token as f64)));
        }
        if name == CONSTRUCTOR {
            return Err(type_error("SharedArrayBuffer constructor requires new"));
        }
        if let Some(getter) = name.strip_prefix("SharedArrayBuffer.prototype.get ") {
            let store = self.shared_store(this)?;
            return Ok(InvocationResult::Value(match getter {
                "byteLength" => JsValue::Number(store.byte_length() as f64),
                "growable" => JsValue::Boolean(store.is_growable()),
                _ => JsValue::Number(if store.is_growable() {
                    store.max_byte_length()
                } else {
                    store.byte_length()
                } as f64),
            }));
        }
        let (helper, inputs) = match name {
            "SharedArrayBuffer.prototype.grow" => ("grow", vec![this.clone(), arg(0)]),
            "SharedArrayBuffer.prototype.slice" => ("slice", vec![this.clone(), arg(0), arg(1)]),
            "Atomics.load" => ("load", vec![arg(0), arg(1)]),
            "Atomics.store" => ("store", vec![arg(0), arg(1), arg(2)]),
            "Atomics.compareExchange" => ("compareExchange", vec![arg(0), arg(1), arg(2), arg(3)]),
            "Atomics.isLockFree" => ("isLockFree", vec![arg(0)]),
            "Atomics.notify" => ("notify", vec![arg(0), arg(1), arg(2)]),
            "Atomics.wait" => ("wait", vec![arg(0), arg(1), arg(2), arg(3)]),
            "Atomics.waitAsync" => ("waitAsync", vec![arg(0), arg(1), arg(2), arg(3)]),
            "Atomics.add" => ("add", vec![arg(0), arg(1), arg(2)]),
            "Atomics.sub" => ("sub", vec![arg(0), arg(1), arg(2)]),
            "Atomics.and" => ("and", vec![arg(0), arg(1), arg(2)]),
            "Atomics.or" => ("or", vec![arg(0), arg(1), arg(2)]),
            "Atomics.xor" => ("xor", vec![arg(0), arg(1), arg(2)]),
            "Atomics.exchange" => ("exchange", vec![arg(0), arg(1), arg(2)]),
            _ => return Err(invalid().into()),
        };
        self.shared_helper_call(helper, inputs, destination, host)
    }
    fn shared_helper_call(
        &mut self,
        name: &'static str,
        mut inputs: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.shared_helper(name)?;
        inputs.push(self.shared_intrinsic()?);
        self.invoke(helper, JsValue::Undefined, inputs, destination, false, host)
    }

    fn shared_operation(&mut self, args: &[JsValue]) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let operation = text(&arg(0))?;
        let (a, b, c, d) = (arg(1), arg(2), arg(3), arg(4));
        let value = match operation.as_str() {
            "index" => JsValue::Number(index(number(&a)?)? as f64),
            "integer" => JsValue::Number(integer(number(&a)?)),
            "isObject" => JsValue::Boolean(is_object(&a)),
            "isConstructor" => JsValue::Boolean(self.array_from_is_constructor(a)?),
            "default" => JsValue::Object(self.shared.constructor),
            "checkMax" => {
                if !matches!(b, JsValue::Undefined) && number(&a)? > number(&b)? {
                    return Err(range_error("byteLength exceeds maxByteLength"));
                }
                JsValue::Undefined
            }
            // AllocateSharedArrayBuffer: the block exists, with no pages yet.
            "allocate" => {
                let length = number(&a)? as u64;
                let max = match &b {
                    JsValue::Undefined => None,
                    value => Some(number(value)? as u64),
                };
                if length > MAX_BYTE_LENGTH || max.is_some_and(|max| max > MAX_BYTE_LENGTH) {
                    return Err(range_error(
                        "shared backing block exceeds backend addressability",
                    ));
                }
                let prototype = self.binary_prototype(c, &d, self.shared.prototype)?;
                let cluster = self.shared.cluster.clone().ok_or_else(invalid)?;
                let store = cluster
                    .buffer(max.unwrap_or(length), max.is_some())
                    .map_err(memory)?;
                self.shared_object(store, Some(length), prototype)?
            }
            // Zeroes one page toward the pending length, then publishes it.
            "fill" => {
                let id = object_id(&a)?;
                let buffer = self.buffer(id)?;
                let (Some(store), Some(pending)) = (buffer.shared.clone(), buffer.pending) else {
                    return Err(invalid().into());
                };
                if self.shared.owner
                    && self
                        .stats
                        .owned_heap_bytes
                        .saturating_add(self.shared.cluster_bytes())
                        .saturating_add(shared_cluster::PAGE_BYTES as usize)
                        > self.limits.heap_bytes
                    && store.byte_length() < pending
                {
                    return Err(JsError::Resource("accounted heap exhausted".into()).into());
                }
                let (zeroed, covered) = store.reserve_step(pending).map_err(memory)?;
                self.charge(zeroed as u64 + 1)?;
                if covered {
                    if !store.publish(pending).map_err(memory)? && store.byte_length() != pending {
                        return Err(range_error("new length is below the current length"));
                    }
                    self.buffer_mut(id)?.pending = None;
                }
                JsValue::Boolean(covered)
            }
            "growable" => {
                if !self.shared_store(&a)?.is_growable() {
                    return Err(type_error("SharedArrayBuffer is not growable"));
                }
                JsValue::Undefined
            }
            // True when the buffer already has the requested length.
            "growStart" => {
                let store = self.shared_store(&a)?;
                let length = number(&b)? as u64;
                let current = store.byte_length();
                if length == current {
                    JsValue::Boolean(true)
                } else if length < current || length > store.max_byte_length() {
                    return Err(range_error("invalid SharedArrayBuffer length"));
                } else {
                    self.buffer_mut(object_id(&a)?)?.pending = Some(length);
                    JsValue::Boolean(false)
                }
            }
            "byteLength" => JsValue::Number(self.shared_store(&a)?.byte_length() as f64),
            "clamp" => {
                let (length, relative) = (number(&a)?, number(&b)?);
                JsValue::Number(if relative < 0.0 {
                    (length + relative).max(0.0)
                } else {
                    relative.min(length)
                })
            }
            // The species result must be a different, large enough shared block.
            "sliceCheck" => {
                let source = self.shared_store(&a)?;
                let target = self.shared_store(&b)?;
                if Arc::ptr_eq(&source, &target) {
                    return Err(type_error("SharedArrayBuffer species returned its source"));
                }
                if (target.byte_length() as f64) < number(&c)? {
                    return Err(type_error("SharedArrayBuffer species result is too short"));
                }
                JsValue::Undefined
            }
            "copy" => JsValue::Number(self.copy_buffer_chunk(
                object_id(&a)?,
                object_id(&b)?,
                number(&c)? as u64,
                number(&d)? as u64,
                number(&arg(5))? as u64,
            )? as f64),
            // ValidateIntegerTypedArray: returns the length the access is
            // validated against.
            "validate" | "validateWait" => {
                let view = self.atomics_view(&a)?;
                let length = self
                    .typed_length(view)?
                    .ok_or_else(|| type_error("typed array is detached or out of bounds"))?;
                let allowed = if operation == "validateWait" {
                    matches!(view.element, Element::Int32 | Element::BigInt64)
                } else {
                    !matches!(
                        view.element,
                        Element::Float16
                            | Element::Float32
                            | Element::Float64
                            | Element::Uint8Clamped
                    )
                };
                if !allowed {
                    return Err(type_error("typed array type is not valid for Atomics"));
                }
                JsValue::Number(length as f64)
            }
            "shared" => {
                let view = self.atomics_view(&a)?;
                JsValue::Boolean(self.buffer(view.buffer)?.shared.is_some())
            }
            "requireShared" => {
                let view = self.atomics_view(&a)?;
                if self.buffer(view.buffer)?.shared.is_none() {
                    return Err(type_error("Atomics.wait requires a shared typed array"));
                }
                JsValue::Undefined
            }
            // ValidateAtomicAccess against the length read before conversion.
            "access" => {
                let at = index(number(&b)?)?;
                if at as f64 >= number(&a)? {
                    return Err(range_error("index is outside the typed array"));
                }
                JsValue::Number(at as f64)
            }
            "bigint" => JsValue::Boolean(self.atomics_view(&a)?.element.is_bigint()),
            "load" => {
                let slot = self.typed_slot(&a, number(&b)? as u64)?;
                let bits = self.atomics_access(&slot, None, 0, None, false)?;
                Self::element_value(slot.element, bits)
            }
            "store" => {
                let slot = self.typed_slot(&a, number(&b)? as u64)?;
                let bits = Self::element_bits(slot.element, &c)?;
                self.atomics_access(&slot, None, bits, None, true)?;
                c
            }
            "compareExchange" => {
                let slot = self.typed_slot(&a, number(&b)? as u64)?;
                let expected = Self::element_bits(slot.element, &c)?;
                let replacement = Self::element_bits(slot.element, &d)?;
                let bits = self.atomics_access(&slot, None, replacement, Some(expected), false)?;
                Self::element_value(slot.element, bits)
            }
            "add" | "sub" | "and" | "or" | "xor" | "exchange" => {
                let slot = self.typed_slot(&a, number(&b)? as u64)?;
                let operand = Self::element_bits(slot.element, &c)?;
                let bits = self.atomics_access(&slot, rmw(&operation), operand, None, false)?;
                Self::element_value(slot.element, bits)
            }
            // The storage uses native 64-bit atomic cells for every width.
            "isLockFree" => JsValue::Boolean(matches!(number(&a)?, 1.0 | 2.0 | 4.0 | 8.0)),
            "count" => JsValue::Number(match &a {
                JsValue::Undefined => f64::INFINITY,
                value => number(value)?.max(0.0),
            }),
            "notify" => {
                // Only a shared block has waiters, and one never detaches or
                // shrinks, so a nonshared array needs no second validation.
                let view = self.atomics_view(&a)?;
                if self.buffer(view.buffer)?.shared.is_none() {
                    return Ok(InvocationResult::Value(JsValue::Number(0.0)));
                }
                let slot = self.typed_slot(&a, number(&b)? as u64)?;
                let count = number(&c)?;
                let count = if count >= u64::MAX as f64 {
                    u64::MAX
                } else {
                    count as u64
                };
                self.charge(16)?;
                match self.buffer(slot.buffer)?.shared.clone() {
                    Some(store) => JsValue::Number(store.notify(slot.offset, count) as f64),
                    None => JsValue::Number(0.0),
                }
            }
            "canBlock" => {
                if !self.shared.can_block {
                    return Err(type_error("this agent cannot suspend in Atomics.wait"));
                }
                JsValue::Undefined
            }
            // Undefined means the agent is now parked; poll until it is not.
            "waitStart" => match self.atomics_wait(&a, number(&b)? as u64, &c, number(&d)?)? {
                Err(result) => JsValue::string(result),
                Ok((ticket, deadline)) => {
                    self.shared.sync_wait = Some(SyncWait { ticket, deadline });
                    JsValue::Undefined
                }
            },
            "waitPoll" => {
                let wait = self.shared.sync_wait.as_ref().ok_or_else(invalid)?;
                let now = Instant::now();
                let result = if wait.ticket.notified() {
                    Some("ok")
                } else if wait.deadline.is_some_and(|deadline| now >= deadline) {
                    Some(if wait.ticket.expire() {
                        "timed-out"
                    } else {
                        "ok"
                    })
                } else {
                    None
                };
                match result {
                    Some(result) => {
                        self.shared.sync_wait = None;
                        JsValue::string(result)
                    }
                    None => {
                        let slice = wait
                            .deadline
                            .map_or(PARK_SLICE, |deadline| PARK_SLICE.min(deadline - now));
                        wait.ticket.park(slice);
                        self.shared.parked = true;
                        self.charge(1)?;
                        JsValue::Undefined
                    }
                }
            }
            "waitAsync" => {
                let waited = self.atomics_wait(&a, number(&b)? as u64, &c, number(&d)?)?;
                let JsValue::Object(result) = self.ordinary()? else {
                    return Err(invalid().into());
                };
                let (asynchronous, value) = match waited {
                    Err(outcome) => (false, JsValue::string(outcome)),
                    Ok((ticket, deadline)) => {
                        let promise = self.new_intrinsic_promise()?;
                        let capability = self.resolving_capability(promise)?;
                        let (_, resolve, _) =
                            self.promise_capability_parts(&JsValue::Object(capability))?;
                        self.charge_bytes(std::mem::size_of::<AsyncWait>())?;
                        let root = self.retain(resolve.clone());
                        self.shared.async_waits.push_back(AsyncWait {
                            ticket,
                            deadline,
                            resolve,
                            root,
                        });
                        (true, JsValue::Object(promise))
                    }
                };
                self.own_set(result, key("async"), JsValue::Boolean(asynchronous))?;
                self.own_set(result, key("value"), value)?;
                JsValue::Object(result)
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    // ---- Bytecode helpers ------------------------------------------------------

    fn shared_helper(&mut self, name: &'static str) -> Result<JsValue, JsError> {
        if let Some((_, helper)) = self.shared.helpers.iter().find(|(key, _)| *key == name) {
            return Ok(helper.clone());
        }
        let (params, a) = Self::shared_helper_code(name)?;
        let parameters: Vec<String> = params.iter().map(|name| (*name).into()).collect();
        self.charge_bytes(std::mem::size_of::<(&str, JsValue)>())?;
        let helper = self.save_execution_helper(
            format!("[[SharedMemory:{name}]]"),
            parameters,
            a.code,
            a.next + 1,
            false,
        )?;
        self.shared.helpers.push((name, helper.clone()));
        Ok(helper)
    }
    fn shared_helper_code(name: &str) -> Result<(Vec<&'static str>, Asm), JsError> {
        fn plus(a: &mut Asm, value: u16) -> u16 {
            let dst = a.reg();
            a.code.push(I::Unary {
                dst,
                op: JsUnaryOp::Plus,
                value,
            });
            dst
        }
        fn is_undefined(a: &mut Asm, value: u16) -> u16 {
            let undefined = a.undefined;
            a.binary(B::StrictEqual, value, undefined)
        }
        /// ToIndex.
        fn to_index(a: &mut Asm, value: u16) -> u16 {
            let number = plus(a, value);
            a.op("index", &[number])
        }
        /// The operand for the array's content type: ToBigInt, or
        /// ToIntegerOrInfinity when `integral`, or ToNumber.
        fn operand(a: &mut Asm, array: u16, value: u16, integral: bool) -> u16 {
            let result = a.reg();
            let big = a.op("bigint", &[array]);
            let numeric = a.unless(big);
            a.code.push(I::Unary {
                dst: result,
                op: JsUnaryOp::ToBigInt,
                value,
            });
            let done = a.jump();
            a.land(numeric);
            let number = plus(a, value);
            if integral {
                a.op_into(result, "integer", &[number]);
            } else {
                a.mov(result, number);
            }
            a.land(done);
            result
        }
        let (params, code): (Vec<&'static str>, _) = match name {
            // SharedArrayBuffer ( length [ , options ] ), §25.2.3.1.
            "construct" => {
                let mut a = Asm::new(&["length", "options", "newTarget", "intrinsic"]);
                let length = to_index(&mut a, 0);
                let max = a.reg();
                a.mov(max, a.undefined);
                let object = a.op("isObject", &[1]);
                let no_options = a.unless(object);
                let option = a.get_named(1, "maxByteLength");
                let absent = is_undefined(&mut a, option);
                let present = a.unless(absent);
                let skip = a.jump();
                a.land(present);
                let converted = to_index(&mut a, option);
                a.mov(max, converted);
                a.land(skip);
                a.land(no_options);
                a.op("checkMax", &[length, max]);
                let prototype = a.get_named(2, "prototype");
                let buffer = a.op("allocate", &[length, max, prototype, 2]);
                let start = a.at();
                let done = a.op("fill", &[buffer]);
                let more = a.unless(done);
                a.ret(buffer);
                a.land(more);
                a.jump_to(start);
                (vec!["length", "options", "newTarget", "intrinsic"], a)
            }
            // SharedArrayBuffer.prototype.grow ( newLength ), §25.2.5.3.
            "grow" => {
                let mut a = Asm::new(&["buffer", "length", "intrinsic"]);
                a.op("growable", &[0]);
                let length = to_index(&mut a, 1);
                let same = a.op("growStart", &[0, length]);
                let grow = a.unless(same);
                a.ret(a.undefined);
                a.land(grow);
                let start = a.at();
                let done = a.op("fill", &[0]);
                let more = a.unless(done);
                a.ret(a.undefined);
                a.land(more);
                a.jump_to(start);
                (vec!["buffer", "length", "intrinsic"], a)
            }
            // SharedArrayBuffer.prototype.slice ( start, end ), §25.2.5.6.
            "slice" => {
                let mut a = Asm::new(&["buffer", "start", "end", "intrinsic"]);
                let length = a.op("byteLength", &[0]);
                let start = plus(&mut a, 1);
                let start = a.op("integer", &[start]);
                let first = a.op("clamp", &[length, start]);
                let last = a.reg();
                a.mov(last, length);
                let absent = is_undefined(&mut a, 2);
                let given = a.unless(absent);
                let skip = a.jump();
                a.land(given);
                let end = plus(&mut a, 2);
                let end = a.op("integer", &[end]);
                a.op_into(last, "clamp", &[length, end]);
                a.land(skip);
                let count = a.binary(B::Subtract, last, first);
                let zero = a.number(0.0);
                let negative = a.binary(B::Less, count, zero);
                let positive = a.unless(negative);
                a.mov(count, zero);
                a.land(positive);
                // SpeciesConstructor(O, %SharedArrayBuffer%).
                let constructor = a.reg();
                a.op_into(constructor, "default", &[]);
                let own = a.get_named(0, "constructor");
                let absent = is_undefined(&mut a, own);
                let custom = a.unless(absent);
                let use_default = a.jump();
                a.land(custom);
                let object = a.op("isObject", &[own]);
                let bad_object = a.unless(object);
                let symbol = a.reg();
                a.code.push(I::WellKnownSymbol {
                    dst: symbol,
                    symbol: JsWellKnownSymbol::Species,
                });
                let species = a.get(own, symbol);
                let null = a.constant(JsConstant::Null);
                let nullish = a.binary(B::Equal, species, null);
                let chosen = a.unless(nullish);
                let null_default = a.jump();
                a.land(chosen);
                let constructs = a.op("isConstructor", &[species]);
                let bad_constructor = a.unless(constructs);
                a.mov(constructor, species);
                a.land(use_default);
                a.land(null_default);
                let created = a.reg();
                a.code.push(I::Construct {
                    dst: created,
                    callee: constructor,
                    args: vec![count],
                });
                a.op("sliceCheck", &[0, created, count]);
                let cursor = a.number(0.0);
                let head = a.at();
                let more = a.binary(B::Less, cursor, count);
                let done = a.unless(more);
                a.op_into(cursor, "copy", &[0, created, first, count, cursor]);
                a.jump_to(head);
                a.land(done);
                a.ret(created);
                a.land(bad_object);
                a.land(bad_constructor);
                a.throw("SharedArrayBuffer species is not a constructor");
                (vec!["buffer", "start", "end", "intrinsic"], a)
            }
            // Atomics.load ( typedArray, index ), §25.4.9.
            "load" => {
                let mut a = Asm::new(&["array", "index", "intrinsic"]);
                let length = a.op("validate", &[0]);
                let number = plus(&mut a, 1);
                let at = a.op("access", &[length, number]);
                let value = a.op("load", &[0, at]);
                a.ret(value);
                (vec!["array", "index", "intrinsic"], a)
            }
            // AtomicReadModifyWrite, §25.4.3.12, and Atomics.store, §25.4.12.
            "add" | "sub" | "and" | "or" | "xor" | "exchange" | "store" => {
                let mut a = Asm::new(&["array", "index", "value", "intrinsic"]);
                let length = a.op("validate", &[0]);
                let number = plus(&mut a, 1);
                let at = a.op("access", &[length, number]);
                let value = operand(&mut a, 0, 2, true);
                let result = a.op(name, &[0, at, value]);
                a.ret(result);
                (vec!["array", "index", "value", "intrinsic"], a)
            }
            // Atomics.compareExchange, §25.4.6.
            "compareExchange" => {
                let mut a = Asm::new(&["array", "index", "expected", "replacement", "intrinsic"]);
                let length = a.op("validate", &[0]);
                let number = plus(&mut a, 1);
                let at = a.op("access", &[length, number]);
                let expected = operand(&mut a, 0, 2, true);
                let replacement = operand(&mut a, 0, 3, true);
                let result = a.op("compareExchange", &[0, at, expected, replacement]);
                a.ret(result);
                (
                    vec!["array", "index", "expected", "replacement", "intrinsic"],
                    a,
                )
            }
            // Atomics.isLockFree ( size ), §25.4.8.
            "isLockFree" => {
                let mut a = Asm::new(&["size", "intrinsic"]);
                let number = plus(&mut a, 0);
                let size = a.op("integer", &[number]);
                let result = a.op("isLockFree", &[size]);
                a.ret(result);
                (vec!["size", "intrinsic"], a)
            }
            // Atomics.notify ( typedArray, index, count ), §25.4.15.
            "notify" => {
                let mut a = Asm::new(&["array", "index", "count", "intrinsic"]);
                let length = a.op("validateWait", &[0]);
                let number = plus(&mut a, 1);
                let at = a.op("access", &[length, number]);
                let count = a.reg();
                a.mov(count, a.undefined);
                let absent = is_undefined(&mut a, 2);
                let given = a.unless(absent);
                let skip = a.jump();
                a.land(given);
                let number = plus(&mut a, 2);
                a.op_into(count, "integer", &[number]);
                a.land(skip);
                let count = a.op("count", &[count]);
                let result = a.op("notify", &[0, at, count]);
                a.ret(result);
                (vec!["array", "index", "count", "intrinsic"], a)
            }
            // DoWait, §25.4.3.14, for Atomics.wait and Atomics.waitAsync.
            "wait" | "waitAsync" => {
                let mut a = Asm::new(&["array", "index", "value", "timeout", "intrinsic"]);
                let length = a.op("validateWait", &[0]);
                a.op("requireShared", &[0]);
                let number = plus(&mut a, 1);
                let at = a.op("access", &[length, number]);
                let value = operand(&mut a, 0, 2, false);
                let timeout = plus(&mut a, 3);
                if name == "wait" {
                    a.op("canBlock", &[]);
                    let result = a.reg();
                    a.op_into(result, "waitStart", &[0, at, value, timeout]);
                    let head = a.at();
                    let parked = is_undefined(&mut a, result);
                    let settled = a.unless(parked);
                    a.op_into(result, "waitPoll", &[]);
                    a.jump_to(head);
                    a.land(settled);
                    a.ret(result);
                } else {
                    let result = a.op("waitAsync", &[0, at, value, timeout]);
                    a.ret(result);
                }
                (vec!["array", "index", "value", "timeout", "intrinsic"], a)
            }
            _ => return Err(invalid()),
        };
        Ok((params, code))
    }
}
