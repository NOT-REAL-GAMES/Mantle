//! Several realms in one agent (ECMA-262 2025 §9.3).
//!
//! A runtime starts with one realm. An embedding may hand guest code the
//! capability to create more; each has its own global object and intrinsics,
//! while the heap, the job queues, the symbol registry and every limit stay
//! shared, because the realms belong to one agent.
//!
//! Only the running realm's intrinsics live in the runtime's own fields.
//! Every other realm is parked in a `RealmRecord`, and entering a realm swaps
//! the two. Object identities carry the namespace of the realm that created
//! them, so the realm of a function is the namespace of its identity, and a
//! frame runs in the realm of the function it executes.
use super::*;

/// The realm bits of an object identity.
pub(super) const NAMESPACE_MASK: u64 = 0x7fff_ffff_0000_0000;
/// Realms one agent may hold, the first one included.
const MAX_REALMS: usize = 16;
/// Fuel for creating a realm's intrinsics, which no instruction pays for.
const CREATE_FUEL: u64 = 20_000;
const CREATE: &str = "realm.create";
const EVALUATE: &str = "realm.evalScript";

pub(super) fn is_realm_builtin(name: &str) -> bool {
    name == CREATE || name == EVALUATE
}

/// One realm-owned field: an intrinsic identity or a table of them.
pub(super) trait Slot: Sized {
    fn empty() -> Self;
    fn roots(&self, trace: &mut GcTrace);
    /// The identity `other` holds where `self` holds `id`.
    fn counterpart(&self, other: &Self, id: u64) -> Option<u64>;
}
impl Slot for u64 {
    fn empty() -> Self {
        0
    }
    fn roots(&self, trace: &mut GcTrace) {
        if *self != 0 {
            trace.push(*self);
        }
    }
    fn counterpart(&self, other: &Self, id: u64) -> Option<u64> {
        (*self == id).then_some(*other)
    }
}
impl<const N: usize> Slot for [u64; N] {
    fn empty() -> Self {
        [0; N]
    }
    fn roots(&self, trace: &mut GcTrace) {
        trace.extend(self.iter().copied().filter(|id| *id != 0));
    }
    fn counterpart(&self, other: &Self, id: u64) -> Option<u64> {
        self.iter()
            .position(|own| *own == id)
            .map(|index| other[index])
    }
}
impl Slot for Option<u64> {
    fn empty() -> Self {
        None
    }
    fn roots(&self, trace: &mut GcTrace) {
        trace.extend(*self);
    }
    fn counterpart(&self, other: &Self, id: u64) -> Option<u64> {
        (*self == Some(id)).then_some(*other).flatten()
    }
}
impl Slot for BTreeMap<String, u64> {
    fn empty() -> Self {
        BTreeMap::new()
    }
    fn roots(&self, trace: &mut GcTrace) {
        trace.extend(self.values().copied());
    }
    fn counterpart(&self, other: &Self, id: u64) -> Option<u64> {
        let (name, _) = self.iter().find(|(_, own)| **own == id)?;
        other.get(name).copied()
    }
}

macro_rules! realm_record {
    ($($field:ident: $kind:ty,)*) => {
        /// The parked state of a realm that is not running.
        pub(super) struct RealmRecord {
            pub(super) namespace: u64,
            $($field: $kind,)*
            proxies: proxy::ProxyState,
            regexp_protocol: regexp_protocol::RegExpProtocolState,
            modules: modules::ModuleState,
            shared: shared_buffers::SharedState,
        }
        impl RealmRecord {
            fn empty() -> Self {
                Self {
                    namespace: 0,
                    $($field: Slot::empty(),)*
                    proxies: Default::default(),
                    regexp_protocol: Default::default(),
                    modules: Default::default(),
                    shared: Default::default(),
                }
            }
            pub(super) fn roots(&self, trace: &mut GcTrace) {
                $(self.$field.roots(trace);)*
                self.proxies.realm_roots(trace);
                self.regexp_protocol.realm_roots(trace);
                self.modules.realm_roots(trace);
                self.shared.realm_roots(trace);
            }
        }
        impl JsRuntime {
            /// Exchanges the running realm's fields with a parked record.
            fn swap_realm_fields(&mut self, record: &mut RealmRecord) {
                $(std::mem::swap(&mut self.$field, &mut record.$field);)*
                self.proxies.swap_realm(&mut record.proxies);
                self.regexp_protocol.swap_realm(&mut record.regexp_protocol);
                self.modules.swap_realm(&mut record.modules);
                self.shared.swap_realm(&mut record.shared);
            }
            /// The intrinsic of a parked realm that corresponds to `id`, an
            /// intrinsic of the running realm.
            fn counterpart(&self, record: &RealmRecord, id: u64) -> Option<u64> {
                $(if let Some(found) = self.$field.counterpart(&record.$field, id) {
                    return Some(found);
                })*
                self.shared
                    .realm_counterpart(&record.shared, id)
                    .or_else(|| self.regexp_protocol.realm_counterpart(&record.regexp_protocol, id))
            }
        }
    };
}
realm_record! {
    global_env: u64,
    global_object: u64,
    object_prototype: u64,
    function_prototype: u64,
    generator_constructor: u64,
    generator_function_prototype: u64,
    generator_prototype: u64,
    promise_constructor: u64,
    promise_prototype: u64,
    async_function_constructor: u64,
    async_function_prototype: u64,
    promise_intrinsic: u64,
    promise_combinator_intrinsic: u64,
    async_generator_function_constructor: u64,
    async_generator_function_prototype: u64,
    async_generator_prototype: u64,
    async_iterator_prototype: u64,
    async_from_sync_iterator_prototype: u64,
    async_generator_intrinsic: u64,
    async_iterator_intrinsic: u64,
    array_prototype: u64,
    iterator_prototype: u64,
    array_iterator_prototype: u64,
    string_iterator_prototype: u64,
    array_values_function: u64,
    iterator_intrinsics: [u64; 9],
    collection_intrinsics: [u64; 7],
    weak_collection_intrinsics: [u64; 5],
    weak_ref_intrinsics: [u64; 5],
    iterator_constructor: u64,
    iterator_helper_prototype: u64,
    iterator_wrapper_prototype: u64,
    iterator_helper_intrinsic: u64,
    spread_intrinsics: [u64; 3],
    object_utility_intrinsics: [u64; 4],
    string_prototype: u64,
    number_prototype: u64,
    bigint_prototype: u64,
    bigint_intrinsic: u64,
    boolean_prototype: u64,
    symbol_prototype: u64,
    date_prototype: u64,
    regex_prototype: u64,
    regexp_to_string_join: u64,
    number_parse_intrinsics: [u64; 2],
    function_bind_intrinsics: [u64; 2],
    array_like_intrinsic: u64,
    array_copy_intrinsic: u64,
    array_generic_intrinsic: u64,
    array_species_intrinsic: u64,
    array_constructor: u64,
    buffer_prototype: u64,
    view_prototype: u64,
    typed_intrinsics: [u64; typed_arrays::TYPED_INTRINSIC_COUNT],
    buffer_constructor: u64,
    view_constructor: u64,
    binary_intrinsic: u64,
    reflect_construct_intrinsic: u64,
    reflect_property_intrinsic: u64,
    reflect_operations_intrinsic: u64,
    error_prototypes: BTreeMap<String, u64>,
    restricted_thrower: Option<u64>,
    class_elements_intrinsic: u64,
}

/// The realms of an agent other than the running one.
#[derive(Default)]
pub(super) struct Realms {
    /// The agent's first realm: where scripts, modules and host calls run.
    pub(super) main: u64,
    parked: Vec<RealmRecord>,
}
impl Realms {
    pub(super) fn bytes(&self) -> usize {
        self.parked.capacity() * std::mem::size_of::<RealmRecord>()
            + self
                .parked
                .iter()
                .map(|record| record.modules.bytes() + record.shared.bytes())
                .sum::<usize>()
    }
    pub(super) fn roots(&self, trace: &mut GcTrace) {
        for record in &self.parked {
            record.roots(trace);
        }
    }
}

impl JsRuntime {
    // ---- Embedding interface ---------------------------------------------------

    /// A callable that creates a new realm in this agent and returns that
    /// realm's script evaluator. This is a trusted capability for a test
    /// host: nothing installs it as a global.
    pub fn create_realm_creator(&mut self) -> Result<JsValue, JsError> {
        self.builtin(CREATE)
    }
    /// A callable that evaluates its string argument as a Script in the
    /// running realm and returns its completion value. A trusted capability,
    /// like the realm creator.
    pub fn create_script_evaluator(&mut self) -> Result<JsValue, JsError> {
        self.builtin(EVALUATE)
    }
    /// Realms this agent holds.
    pub fn realm_count(&self) -> usize {
        self.realms.parked.len() + 1
    }

    // ---- Switching -------------------------------------------------------------

    /// True for a function, builtin or bound function of another realm. A
    /// proxy is not one: its internal methods run in the caller's realm.
    pub(super) fn is_foreign_function(&self, id: u64) -> bool {
        id & NAMESPACE_MASK != self.realm
            && !self.realms.parked.is_empty()
            && self.get_object(id).is_ok_and(|object| {
                matches!(
                    object.kind,
                    ObjectKind::Function { .. }
                        | ObjectKind::Builtin(_)
                        | ObjectKind::PromiseFunction(_)
                )
            })
    }

    /// Makes the realm with this namespace the running one. An unknown
    /// namespace (an identity that is not a realm's) changes nothing.
    pub(super) fn enter_realm(&mut self, namespace: u64) {
        if namespace == self.realm {
            return;
        }
        let Some(index) = self
            .realms
            .parked
            .iter()
            .position(|record| record.namespace == namespace)
        else {
            return;
        };
        let mut record = std::mem::replace(&mut self.realms.parked[index], RealmRecord::empty());
        self.swap_realm_fields(&mut record);
        record.namespace = std::mem::replace(&mut self.realm, namespace);
        self.realms.parked[index] = record;
    }
    /// Enters the realm that created the object with this identity.
    pub(super) fn enter_realm_of(&mut self, id: u64) {
        self.enter_realm(id & NAMESPACE_MASK);
    }
    /// Enters the realm of the frame on top, or the first realm without one.
    pub(super) fn enter_caller_realm(&mut self) {
        match self.frames.last() {
            Some(frame) => self.enter_realm(frame.realm),
            None => self.enter_main_realm(),
        }
    }
    pub(super) fn enter_main_realm(&mut self) {
        if self.realms.main != 0 {
            self.enter_realm(self.realms.main);
        }
    }

    /// IsConstructor for a function or builtin object.
    pub(super) fn is_constructor_object(&self, id: u64) -> bool {
        self.get_object(id).is_ok_and(|object| match &object.kind {
            ObjectKind::Function { constructible, .. } => *constructible,
            ObjectKind::Builtin(name) => builtin_metadata::is_constructor(name),
            ObjectKind::PromiseFunction(_) => false,
            _ => true,
        })
    }

    // ---- Cross-realm queries ---------------------------------------------------

    /// GetFunctionRealm ( obj ), §7.3.24, as a realm namespace.
    pub(super) fn function_realm(&self, value: &JsValue) -> Result<u64, Fault> {
        let mut current = value.clone();
        // A bound function or proxy chain is finite; the bound is defensive.
        for _ in 0..1024 {
            let JsValue::Object(id) = current else {
                return Ok(self.realm);
            };
            match &self.get_object(id)?.kind {
                ObjectKind::Bound { target, .. } => current = target.clone(),
                ObjectKind::Proxy(data) => match data.pair {
                    Some((target, _)) => current = JsValue::Object(target),
                    None => {
                        return Err(JsException::type_error("proxy has been revoked").into());
                    }
                },
                _ => return Ok(id & NAMESPACE_MASK),
            }
        }
        Ok(self.realm)
    }
    /// The intrinsic of the realm `namespace` that corresponds to `id`, an
    /// intrinsic of the running realm. Unknown realms and identities that
    /// are not intrinsics give `id` back.
    pub(super) fn intrinsic_in(&self, namespace: u64, id: u64) -> u64 {
        if namespace == self.realm || id == 0 {
            return id;
        }
        self.realms
            .parked
            .iter()
            .find(|record| record.namespace == namespace)
            .and_then(|record| self.counterpart(record, id))
            .filter(|found| *found != 0)
            .unwrap_or(id)
    }
    /// The fallback prototype GetPrototypeFromConstructor uses: the running
    /// realm's `fallback` intrinsic, taken from the constructor's realm.
    pub(super) fn fallback_prototype(
        &self,
        constructor: &JsValue,
        fallback: u64,
    ) -> Result<u64, Fault> {
        if self.realms.parked.is_empty() {
            return Ok(fallback);
        }
        Ok(self.intrinsic_in(self.function_realm(constructor)?, fallback))
    }
    /// True for `id` when it is the running realm's intrinsic, or the same
    /// intrinsic of another realm.
    pub(super) fn is_intrinsic_of_any_realm(&self, intrinsic: u64, id: u64) -> bool {
        id == intrinsic
            || self
                .realms
                .parked
                .iter()
                .any(|record| self.counterpart(record, intrinsic) == Some(id))
    }

    // ---- Creation --------------------------------------------------------------

    /// CreateRealm and its intrinsics, §9.3.1. Returns the new realm's
    /// namespace; the running realm is unchanged.
    fn create_realm(&mut self) -> Result<u64, Fault> {
        if self.realm_count() >= MAX_REALMS {
            return Err(JsError::Resource("realm count exceeded".into()).into());
        }
        let namespace = NEXT_REALM
            .try_update(Ordering::Relaxed, Ordering::Relaxed, next_realm_namespace)
            .map_err(|_| JsError::Resource("realm identity exhausted".into()))?
            << 32;
        self.charge(CREATE_FUEL)?;
        self.charge_bytes(std::mem::size_of::<RealmRecord>())?;
        if self.realms.parked.try_reserve(1).is_err() {
            return Err(JsError::Resource("realm storage exhausted".into()).into());
        }
        if self.realms.main == 0 {
            self.realms.main = self.realm;
        }
        // Park the running realm and initialize the new one in its place.
        let mut record = RealmRecord::empty();
        self.swap_realm_fields(&mut record);
        let previous = std::mem::replace(&mut self.realm, namespace);
        record.namespace = previous;
        self.realms.parked.push(record);
        let result = self.initialize().and_then(|()| {
            if self.shared.has_cluster() {
                self.install_shared_buffer()
            } else {
                Ok(())
            }
        });
        self.enter_realm(previous);
        result?;
        Ok(namespace)
    }

    pub(super) fn call_realm_builtin(
        &mut self,
        name: &str,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == CREATE {
            let previous = self.realm;
            let namespace = self.create_realm()?;
            self.enter_realm(namespace);
            let evaluator = self.builtin(EVALUATE);
            self.enter_realm(previous);
            return Ok(InvocationResult::Value(evaluator?));
        }
        // ScriptEvaluation in the running realm, which is this builtin's.
        let Some(JsValue::String(source)) = args.first() else {
            return Err(JsException::type_error("script source is not a string").into());
        };
        self.charge(source.len() as u64)?;
        let result = host.compile(source, "<evalScript>");
        let program = self.finish_host(host, result)?;
        let id = self.add_program(program)?;
        let function = self.programs[id as usize].entry;
        self.push_frame(
            id,
            function,
            self.global_env,
            JsValue::Object(self.global_object),
            Vec::new(),
            destination,
            None,
            FrameKind::Script,
        )?;
        Ok(InvocationResult::Frame)
    }
}
