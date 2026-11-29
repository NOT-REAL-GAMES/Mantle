use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::regexp::{JsRegExpLimits, Match, Regex};
use super::value::IS_HTML_DDA_BIT;
use super::*;

#[path = "annex_b.rs"]
mod annex_b;
#[path = "arguments_list.rs"]
mod arguments_list;
#[path = "array_copying.rs"]
mod array_copying;
#[path = "array_from.rs"]
mod array_from;
#[path = "array_generic.rs"]
mod array_generic;
#[path = "array_like.rs"]
mod array_like;
#[path = "array_methods.rs"]
mod array_methods;
#[path = "array_species.rs"]
mod array_species;
#[path = "arrays.rs"]
mod arrays;
#[path = "async_functions.rs"]
mod async_functions;
#[path = "async_generator_intrinsics.rs"]
mod async_generator_intrinsics;
#[path = "async_generators.rs"]
mod async_generators;
#[path = "async_iterators.rs"]
mod async_iterators;
#[path = "bigint_builtins.rs"]
mod bigint_builtins;
#[path = "bigint_operations.rs"]
mod bigint_operations;
#[path = "bigint_string_coercion.rs"]
mod bigint_string_coercion;
use bigint_operations::BigIntRequest;
#[path = "binary_data.rs"]
mod binary_data;
#[cfg(test)]
#[path = "binary_storage_tests.rs"]
mod binary_storage_tests;
#[path = "builtin_metadata.rs"]
mod builtin_metadata;
#[path = "builtins_content.rs"]
mod builtins_content;
#[path = "class_elements.rs"]
mod class_elements;
#[path = "classes.rs"]
mod classes;
#[path = "collections.rs"]
mod collections;
#[path = "date_coercion.rs"]
mod date_coercion;
#[path = "descriptors.rs"]
mod descriptors;
#[path = "dynamic_function.rs"]
mod dynamic_function;
#[path = "function_bind.rs"]
mod function_bind;
#[path = "gc_heap.rs"]
mod gc_heap;
use gc_heap::{GcTrace, TraceKey};
#[path = "generator_intrinsics.rs"]
mod generator_intrinsics;
#[path = "generators.rs"]
mod generators;
#[cfg(test)]
#[path = "generators_tests.rs"]
mod generators_tests;
#[path = "helper_asm.rs"]
mod helper_asm;
#[path = "inspection.rs"]
mod inspection;
#[cfg(test)]
#[path = "is_html_dda_tests.rs"]
mod is_html_dda_tests;
#[path = "iterator_helpers.rs"]
mod iterator_helpers;
#[path = "iterators.rs"]
mod iterators;
#[path = "json.rs"]
mod json;
#[path = "legacy_builtins.rs"]
mod legacy_builtins;
#[path = "math_coercion.rs"]
mod math_coercion;
#[path = "modules.rs"]
mod modules;
#[path = "name_references.rs"]
mod name_references;
#[path = "number_arguments.rs"]
mod number_arguments;
#[path = "number_builtins.rs"]
mod number_builtins;
#[path = "number_format.rs"]
mod number_format;
#[path = "object_builtins.rs"]
mod object_builtins;
#[path = "object_legacy.rs"]
mod object_legacy;
#[path = "object_spread.rs"]
mod object_spread;
#[path = "parameters.rs"]
mod parameters;
#[path = "private_names.rs"]
mod private_names;
#[path = "promise_combinators.rs"]
mod promise_combinators;
#[path = "promise_intrinsics.rs"]
mod promise_intrinsics;
#[path = "promises.rs"]
mod promises;
#[path = "proxy.rs"]
mod proxy;
#[path = "realms.rs"]
mod realms;
#[path = "reflect_construct.rs"]
mod reflect_construct;
#[path = "reflect_operations.rs"]
mod reflect_operations;
#[path = "reflect_properties.rs"]
mod reflect_properties;
#[path = "regexp_compile.rs"]
mod regexp_compile;
#[path = "regexp_properties.rs"]
mod regexp_properties;
#[path = "regexp_protocol.rs"]
mod regexp_protocol;
#[path = "regexp_results.rs"]
mod regexp_results;
#[path = "shared_buffers.rs"]
mod shared_buffers;
#[path = "string_html.rs"]
mod string_html;
#[path = "strings_exotic.rs"]
mod strings_exotic;
#[path = "symbol_coercion.rs"]
mod symbol_coercion;
#[path = "symbols.rs"]
mod symbols;
#[path = "typed_array_algorithms.rs"]
mod typed_array_algorithms;
#[path = "typed_array_methods.rs"]
mod typed_array_methods;
#[path = "typed_arrays.rs"]
mod typed_arrays;
#[path = "weak_collections.rs"]
mod weak_collections;
#[path = "weak_gc.rs"]
mod weak_gc;
#[path = "weak_refs.rs"]
mod weak_refs;
pub use inspection::JsExceptionInfo;

// The most an embedding may ask for: the conformance profile below. A page
// realm keeps the defaults, which are a small fraction of these ceilings.
const MAX_FUEL: u64 = 400_000_000;
const MAX_ACTIVE_TIME: Duration = Duration::from_secs(40);
const MAX_HEAP: usize = 128 * 1024 * 1024;
const MAX_PROGRAMS: usize = 131_072;
const DEFAULT_PROGRAMS: usize = 256;
static NEXT_REALM: AtomicU64 = AtomicU64::new(1);
// 31 realm bits and 32 local bits leave the high identity bit to IsHTMLDDA.
// Keep the terminal sentinel rather than wrapping/reusing a realm namespace.
fn next_realm_namespace(next: u64) -> Option<u64> {
    (next != 0 && next < (1 << 31)).then(|| next + 1)
}
type Key = JsPropertyKey;

#[derive(Clone, Debug)]
pub struct JsLimits {
    pub fuel: u64,
    pub active_time: Duration,
    pub heap_bytes: usize,
    pub frames: usize,
    pub registers: usize,
    pub pending_jobs: usize,
    /// Compiled programs one runtime may hold, the VM's own helpers included.
    /// Every `eval`, `Function` and module source adds one and none is
    /// released, so their storage also counts toward `heap_bytes`.
    pub programs: usize,
    /// Structural bounds of a RegExp built at run time and of every search.
    pub regexp: JsRegExpLimits,
}
impl JsLimits {
    /// The budget of a conformance run, for a test harness and never a page:
    /// the pinned Test262 ES2025 corpus has tests that build strings over
    /// every code point, or compile a program for each of 65,536 characters,
    /// in one job. Measured peaks over the complete corpus: 326.0M units/job
    /// (`Array.prototype.concat` of a large typed array), 18.9 s active/job in
    /// the cloud (`decodeURIComponent` over all four-byte sequences), 81.2 MiB
    /// accounted heap and 65,543 programs (`eval` once for each BMP code unit).
    /// These values are also the ceilings that `JsRuntime::new` clamps to.
    pub fn conformance() -> Self {
        Self {
            fuel: MAX_FUEL,
            active_time: MAX_ACTIVE_TIME,
            heap_bytes: MAX_HEAP,
            programs: MAX_PROGRAMS,
            regexp: JsRegExpLimits::conformance(),
            ..Self::default()
        }
    }
}
impl Default for JsLimits {
    fn default() -> Self {
        Self {
            // Global compatibility profile: the complete pinned checklist measured
            // 8.53M units/job, 0.434s active/job and 8.15MB peak retained VM data.
            // Authored typed Rustscript retains its separate, unchanged profile.
            fuel: 10_000_000,
            active_time: Duration::from_secs(2),
            heap_bytes: 16 * 1024 * 1024,
            frames: 128,
            registers: 20_000,
            pending_jobs: 128,
            programs: DEFAULT_PROGRAMS,
            regexp: JsRegExpLimits::default(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct JsStats {
    pub instructions: u64,
    pub charged_units: u64,
    pub argument_charged_units: u64,
    pub string_charged_units: u64,
    pub regex_charged_units: u64,
    pub host_charged_units: u64,
    pub jobs_completed: u64,
    pub max_job_charged_units: u64,
    pub max_job_active_micros: u64,
    pub uses_thread_cpu_time: bool,
    pub external_active_micros: u64,
    pub yields: u64,
    pub active_micros: u64,
    pub owned_heap_bytes: usize,
    pub peak_heap_bytes: usize,
    pub collections: u64,
    pub gc_active_micros: u64,
    pub gc_entries_visited: u64,
    pub gc_mark_metadata_bytes: usize,
    /// The largest capture group count, term count and nesting of any RegExp
    /// built at run time, and the most backtracking states one search held.
    pub peak_regexp_groups: usize,
    pub peak_regexp_terms: usize,
    pub peak_regexp_nesting: usize,
    pub peak_regexp_states: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsRunResult {
    Idle,
    Yielded,
}

/// Native values are opaque handles, never pointers. Hosts must expose every
/// retained JS callback through `roots`, or pin it using `JsRuntime::retain`.
/// Syntactic capabilities inherited by direct eval; no realm authority is added.
#[derive(Clone, Debug, Default)]
pub struct JsEvalContext {
    pub strict: bool,
    pub private_names: Vec<String>,
    pub allow_super_property: bool,
    pub allow_super_call: bool,
    pub allow_new_target: bool,
    pub in_class_initializer: bool,
    /// The eval call is lexically inside a `with` statement, so identifier
    /// references in the evaluated code must consult its binding object.
    pub in_with: bool,
}
pub trait JsHost {
    /// Work done since the last drain, excluding fixed dispatch cost. Hosts
    /// accumulate bytes processed/nodes visited even when an operation fails.
    fn take_charged_units(&mut self) -> u64 {
        0
    }
    /// CPU work performed off the current VM thread (for example compilation).
    /// Main-thread host work is already measured by the VM's active clock.
    fn take_external_active_time(&mut self) -> Duration {
        Duration::ZERO
    }
    fn call(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsException>;
    fn construct(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue, JsException> {
        self.call(name, &JsValue::Undefined, args)
    }
    fn get(&mut self, _object: u64, _key: &[u16]) -> Result<JsValue, JsException> {
        Ok(JsValue::Undefined)
    }
    fn set(&mut self, _object: u64, _key: &[u16], _value: JsValue) -> Result<(), JsException> {
        Err(JsException::type_error(
            "native object property is read-only",
        ))
    }
    fn delete(&mut self, _object: u64, _key: &[u16]) -> Result<bool, JsException> {
        Ok(true)
    }
    fn keys(&mut self, _object: u64) -> Result<Vec<Vec<u16>>, JsException> {
        Ok(Vec::new())
    }
    fn get_key(&mut self, object: u64, key: &JsPropertyKey) -> Result<JsValue, JsException> {
        match key.as_string() {
            Some(name) => self.get(object, name),
            None => Err(JsException::unsupported(
                "native host Symbol properties are unavailable",
            )),
        }
    }
    fn set_key(
        &mut self,
        object: u64,
        key: &JsPropertyKey,
        value: JsValue,
    ) -> Result<(), JsException> {
        match key.as_string() {
            Some(name) => self.set(object, name, value),
            None => Err(JsException::unsupported(
                "native host Symbol properties are unavailable",
            )),
        }
    }
    fn delete_key(&mut self, object: u64, key: &JsPropertyKey) -> Result<bool, JsException> {
        match key.as_string() {
            Some(name) => self.delete(object, name),
            None => Err(JsException::unsupported(
                "native host Symbol properties are unavailable",
            )),
        }
    }
    fn own_keys(&mut self, object: u64) -> Result<Vec<JsPropertyKey>, JsException> {
        self.keys(object)
            .map(|keys| keys.into_iter().map(JsPropertyKey::String).collect())
    }
    fn roots(&self) -> Vec<JsValue> {
        Vec::new()
    }
    /// Resolve an import specifier against the URL of the importing script
    /// or module. Equal results name the same module.
    fn resolve_module(
        &mut self,
        _referrer: &str,
        _specifier: &[u16],
    ) -> Result<String, JsException> {
        Err(JsException::type_error("module loading is unavailable"))
    }
    /// Fetch and compile the module at a resolved URL. `kind` is the value of
    /// the request's `type` import attribute, empty when there is none. The
    /// same bounded frontend policy as externally loaded scripts applies.
    fn load_module(&mut self, _url: &str, _kind: &[u16]) -> Result<JsModuleSource, JsException> {
        Err(JsException::type_error("module loading is unavailable"))
    }
    /// Compiler callback for eval: implementations must apply exactly
    /// the same bounded frontend policy as externally loaded scripts.
    fn compile(&mut self, _source: &[u16], _url: &str) -> Result<JsProgram, JsException> {
        Err(JsException::syntax_error(
            "dynamic compilation is unavailable",
        ))
    }
    /// Direct eval inherits its caller's strictness during parsing/semantic
    /// validation, before bytecode is generated. Function constructors do not.
    fn compile_eval(
        &mut self,
        source: &[u16],
        url: &str,
        inherited_strict: bool,
    ) -> Result<JsProgram, JsException> {
        if inherited_strict {
            return Err(JsException::syntax_error(
                "host compiler does not support inherited strict eval",
            ));
        }
        self.compile(source, url)
    }
    fn compile_eval_context(
        &mut self,
        source: &[u16],
        url: &str,
        context: &JsEvalContext,
    ) -> Result<JsProgram, JsException> {
        if !context.private_names.is_empty()
            || context.allow_super_property
            || context.allow_super_call
            || context.allow_new_target
            || context.in_class_initializer
            || context.in_with
        {
            return Err(JsException::unsupported(
                "host compiler does not support lexical eval context",
            ));
        }
        self.compile_eval(source, url, context.strict)
    }
    /// Parameters and body require separate grammar admission before combined
    /// early-error validation. A generic Script compiler is not sufficient.
    fn compile_generator_function(
        &mut self,
        _parameters: &[Arc<[u16]>],
        _body: &[u16],
        _url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        Err(JsException::unsupported(
            "bounded GeneratorFunction compilation is unavailable",
        ))
    }
    fn compile_async_generator_function(
        &mut self,
        _parameters: &[Arc<[u16]>],
        _body: &[u16],
        _url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        Err(JsException::unsupported(
            "bounded AsyncGeneratorFunction compilation is unavailable",
        ))
    }
    fn compile_async_function(
        &mut self,
        _parameters: &[Arc<[u16]>],
        _body: &[u16],
        _url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        Err(JsException::unsupported(
            "bounded AsyncFunction compilation is unavailable",
        ))
    }
    fn compile_function(
        &mut self,
        _parameters: &[Arc<[u16]>],
        _body: &[u16],
        _url: &str,
    ) -> Result<JsDynamicFunction, JsException> {
        Err(JsException::unsupported(
            "bounded Function constructor compilation is unavailable",
        ))
    }
}
#[derive(Default)]
pub struct JsEmptyHost;
impl JsHost for JsEmptyHost {
    fn call(
        &mut self,
        name: &str,
        _this: &JsValue,
        _args: &[JsValue],
    ) -> Result<JsValue, JsException> {
        Err(JsException::type_error(format!(
            "unknown host function {name}"
        )))
    }
}

#[derive(Clone, Debug)]
struct Property {
    key: Key,
    value: JsValue,
    getter: Option<JsValue>,
    setter: Option<JsValue>,
    accessor: bool,
    writable: bool,
    enumerable: bool,
    configurable: bool,
}
#[derive(Clone, Debug)]
enum ObjectKind {
    Ordinary,
    IsHtmlDda,
    Generator(Box<generators::Generator>),
    AsyncGenerator(Box<async_generators::AsyncGenerator>),
    AsyncFromSyncIterator(Box<async_iterators::AsyncFromSyncIterator>),
    Promise(Box<promises::Promise>),
    PromiseCapability(Box<promises::Capability>),
    PromiseFunction(Box<promises::Function>),
    PromiseCombinator(Box<promise_combinators::CombinatorState>),
    IteratorRecord(Box<iterators::IteratorRecord>),
    IteratorHelper(Box<iterator_helpers::IteratorHelper>),
    IteratorWrapper(u64),
    /// The private state array `[R, S, global, fullUnicode, done]`.
    RegExpStringIterator(u64),
    Collection(Box<collections::Collection>),
    WeakCollection(Box<weak_collections::WeakCollection>),
    /// None once the collector found the target unreachable.
    WeakRef(Option<weak_refs::WeakTarget>),
    FinalizationRegistry(Box<weak_refs::FinalizationRegistry>),
    Proxy(Box<proxy::ProxyData>),
    CollectionIterator(Box<collections::CollectionIterator>),
    ArgumentList(Box<arguments_list::ArgumentList>),
    ObjectSpread(Box<object_spread::SpreadState>),
    NameReference(Box<name_references::NameReference>),
    NativeIterator(Box<iterators::NativeIterator>),
    Json(Box<json::JsonState>),
    LegacyString(Box<legacy_builtins::StringTransform>),
    HtmlString(Box<string_html::HtmlString>),
    DynamicFunction(Box<dynamic_function::DynamicFunctionState>),
    Error,
    Array(u32),
    Arguments {
        environment: u64,
        mapped: BTreeMap<u32, String>,
    },
    Function {
        program: u32,
        function: u32,
        environment: u64,
        lexical_context: Option<u64>,
        home_object: Option<u64>,
        constructible: bool,
        class_derived: Option<bool>,
    },
    Builtin(String),
    Bound {
        target: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
    },
    Boxed(JsValue),
    Date(f64),
    RegExp(Regex),
    ArrayBuffer(Box<binary_data::Buffer>),
    DataView(binary_data::View),
    TypedArray(typed_arrays::TypedView),
    BigIntOperation(Box<bigint_operations::BigIntOperation>),
    TypedMethodScratch(Box<typed_array_methods::TypedMethodScratch>),
    ArrayCopyScratch(Box<array_copying::ArrayCopyScratch>),
}
#[derive(Clone, Debug)]
struct Object {
    prototype: Option<u64>,
    properties: Vec<Property>,
    kind: ObjectKind,
    extensible: bool,
    class_data: Option<Box<class_elements::ObjectData>>,
}
#[derive(Clone, Debug)]
struct Binding {
    value: Option<JsValue>,
    mutable: bool,
    lexical: bool,
    deletable: bool,
    /// An import binding: the module record and the name of the binding in
    /// that module's environment this one reads through.
    alias: Option<Box<(u32, String)>>,
}
impl Binding {
    fn variable(value: JsValue, deletable: bool) -> Self {
        Self {
            value: Some(value),
            mutable: true,
            lexical: false,
            deletable,
            alias: None,
        }
    }
    fn lexical(mutable: bool) -> Self {
        Self {
            value: None,
            mutable,
            lexical: true,
            deletable: false,
            alias: None,
        }
    }
}
#[derive(Clone, Debug)]
enum HeapEntry {
    Object(Object),
    PrivateName(String),
    PromiseResolved(bool),
    AsyncState(Box<async_functions::AsyncState>),
    ClassElements(class_elements::Elements),
    Environment {
        parent: Option<u64>,
        bindings: BTreeMap<String, Binding>,
        // Ordinary environments retain only one empty pointer-sized slot.
        private_names: Option<Box<private_names::PrivateNames>>,
    },
    FunctionContext {
        this: Option<JsValue>,
        new_target: JsValue,
        function: Option<u64>,
        home_object: Option<u64>,
        class_initializer: bool,
    },
}
#[derive(Clone, Debug)]
enum Completion {
    Normal {
        resume: usize,
    },
    Return(JsValue),
    GeneratorReturn(JsValue),
    Throw {
        value: JsValue,
        source_url: String,
        location: JsLocation,
    },
    Jump {
        target: usize,
        handler_depth: usize,
        scope_depth: usize,
    },
}
#[derive(Clone, Debug)]
enum HandlerKind {
    Catch {
        target: usize,
        register: u16,
    },
    Finally {
        target: usize,
    },
    /// A running finally remains on the stack. Inner catches/loop exits leave
    /// it intact; an abrupt completion crossing it replaces its pending value.
    ActiveFinally(Completion),
}
#[derive(Clone, Debug)]
struct Handler {
    kind: HandlerKind,
    environment: u64,
    scope_depth: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameKind {
    Script,
    Function,
    Arrow,
    Module,
    Eval { variable: u64 },
}
#[derive(Clone, Debug)]
struct Frame {
    program: u32,
    function: u32,
    pc: usize,
    registers: Vec<JsValue>,
    environment: u64,
    variable_environment: u64,
    this: JsValue,
    context: u64,
    class_derived: Option<bool>,
    super_return: Option<u64>,
    pending_class_init: Option<(u64, u64)>,
    destination: Option<u16>,
    constructed: Option<JsValue>,
    handlers: Vec<Handler>,
    scopes: Vec<u64>,
    arguments: Option<u64>,
    incoming_arguments: Option<Vec<JsValue>>,
    parameters: Option<Box<parameters::ParameterState>>,
    generator: Option<u64>,
    async_state: Option<u64>,
    kind: FrameKind,
    typeof_return: bool,
    caught_origin: Option<(String, JsLocation)>,
    /// Native ownership cleanup, independent of catchable guest completion.
    spread_state: Option<u64>,
    /// Unpublished binary backing, released on every abrupt frame exit.
    binary_scratch: Option<u64>,
    /// Constructor-owned iterator List, released even when fatal cleanup skips finally.
    typed_list: Option<u64>,
    bigint_scratch: Option<u64>,
    typed_method_scratch: Option<u64>,
    array_copy_scratch: Option<u64>,
    promise_combinator_finish: Option<u64>,
    /// Keep a lazy helper executing across yielded callbacks; abandon it on unwind.
    iterator_helper_active: Option<u64>,
    /// The namespace of the realm this frame's function belongs to.
    realm: u64,
}
#[derive(Clone, Debug)]
struct Invocation {
    callee: JsValue,
    this: JsValue,
    args: Vec<JsValue>,
    args_payload_bytes: usize,
    program: Option<u32>,
    module: bool,
}
#[derive(Debug)]
enum Fault {
    Exception(JsValue),
    Native(JsException),
    Fatal(JsError),
}
impl From<JsError> for Fault {
    fn from(value: JsError) -> Self {
        Self::Fatal(value)
    }
}
impl From<JsException> for Fault {
    fn from(value: JsException) -> Self {
        Self::Native(value)
    }
}
type ResultValue = Result<JsValue, Fault>;

enum ChargeKind {
    Arguments,
    String,
    Regex,
    Host,
}

enum InvocationResult {
    Value(JsValue),
    Frame,
}

/// One document's JavaScript agent: its first realm and any realm the
/// embedding let it create. Bytecode calls use explicit frames and yield
/// without exposing a partially completed JS job to another JS job.
pub struct JsRuntime {
    realm: u64,
    next_id: u32,
    heap: gc_heap::Heap,
    programs: Vec<JsProgram>,
    // Per program and function: no code can observe an arguments object for
    // a call of it, so a call does not build one.
    arguments_unused: Vec<Vec<bool>>,
    // Only private helper admission sets these bits. Source URLs and function
    // names are guest-controlled and must never identify internal frames.
    // One bit for each program the limits admit; 32 bytes under the defaults.
    helper_programs: Box<[u64]>,
    // Installed bytecode is immutable and retained for the lifetime of the realm.
    // Count its storage once at admission, not on every heap collection.
    program_owned_bytes: usize,
    global_env: u64,
    global_object: u64,
    module_environments: Vec<u64>,
    // Template site objects live as long as their realm: (program, site) -> array.
    template_objects: BTreeMap<(u32, u32), u64>,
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
    promise_unhandled: Vec<u64>,
    async_states: Vec<u64>,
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
    /// WeakRef and FinalizationRegistry constructors, prototypes and operation.
    weak_ref_intrinsics: [u64; 5],
    /// Proxy creation count, private intrinsic and cached trap helpers.
    proxies: proxy::ProxyState,
    /// RegExp symbol protocol intrinsics and cached helpers.
    regexp_protocol: regexp_protocol::RegExpProtocolState,
    /// Module records, their link state and the cached evaluation helpers.
    modules: modules::ModuleState,
    shared: shared_buffers::SharedState,
    /// The agent's other realms, parked while this one runs.
    realms: realms::Realms,
    /// Every live WeakRef and FinalizationRegistry object; not a root.
    weak_cells: BTreeSet<u64>,
    /// KeptObjects of the running job: strong roots until it ends.
    kept_objects: BTreeSet<u64>,
    /// A collection moved held values to a registry's ready queue.
    finalization_pending: bool,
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
    symbol_agent: symbols::SymbolAgent,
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
    frames: Vec<Frame>,
    jobs: VecDeque<Invocation>,
    microtasks: VecDeque<Invocation>,
    retained: BTreeMap<u64, JsValue>,
    next_retained: u64,
    host_roots: Vec<JsValue>,
    limits: JsLimits,
    stats: JsStats,
    job_fuel: u64,
    job_time: Duration,
    job_active: bool,
    last_result: JsValue,
    random: u64,
    deferred_fault: Option<JsError>,
    bytes_since_collection: usize,
    // Synchronous argument-buffer admissions expire before the next GC
    // safepoint. Retained buffers are promoted by their exact allocation.
    argument_scratch: Vec<arguments_list::ScratchAdmission>,
    // Sticky capability evidence is fixed-size, independent of guest mutations,
    // catches and collection. Repeated optional probes do not retain a queue.
    unsupported_operations: u64,
    unsupported_reason: [u8; 1024],
    unsupported_reason_len: usize,
}

impl JsRuntime {
    pub fn new(mut limits: JsLimits) -> Self {
        limits.fuel = limits.fuel.clamp(1, MAX_FUEL);
        limits.active_time = limits
            .active_time
            .clamp(Duration::from_micros(1), MAX_ACTIVE_TIME);
        limits.heap_bytes = limits.heap_bytes.clamp(64 * 1024, MAX_HEAP);
        limits.programs = limits.programs.clamp(1, MAX_PROGRAMS);
        limits.regexp = limits.regexp.clamped();
        limits.frames = limits.frames.clamp(1, 128);
        limits.registers = limits.registers.clamp(1, 100_000);
        limits.pending_jobs = limits.pending_jobs.clamp(1, 1024);
        let realm = NEXT_REALM
            .try_update(Ordering::Relaxed, Ordering::Relaxed, next_realm_namespace)
            .ok()
            .map(|realm| realm << 32);
        let mut runtime = Self {
            realm: realm.unwrap_or(0),
            next_id: 1,
            heap: gc_heap::Heap::default(),
            programs: Vec::new(),
            arguments_unused: Vec::new(),
            helper_programs: vec![0; limits.programs.div_ceil(64)].into_boxed_slice(),
            program_owned_bytes: 0,
            global_env: 0,
            global_object: 0,
            module_environments: Vec::new(),
            template_objects: BTreeMap::new(),
            object_prototype: 0,
            function_prototype: 0,
            generator_constructor: 0,
            generator_function_prototype: 0,
            generator_prototype: 0,
            promise_constructor: 0,
            promise_prototype: 0,
            async_function_constructor: 0,
            async_function_prototype: 0,
            promise_intrinsic: 0,
            promise_combinator_intrinsic: 0,
            promise_unhandled: Vec::new(),
            async_states: Vec::new(),
            async_generator_function_constructor: 0,
            async_generator_function_prototype: 0,
            async_generator_prototype: 0,
            async_iterator_prototype: 0,
            async_from_sync_iterator_prototype: 0,
            async_generator_intrinsic: 0,
            async_iterator_intrinsic: 0,

            array_prototype: 0,
            iterator_prototype: 0,
            array_iterator_prototype: 0,
            string_iterator_prototype: 0,
            array_values_function: 0,
            iterator_intrinsics: [0; 9],
            collection_intrinsics: [0; 7],
            weak_collection_intrinsics: [0; 5],
            weak_ref_intrinsics: [0; 5],
            proxies: proxy::ProxyState::default(),
            regexp_protocol: regexp_protocol::RegExpProtocolState::default(),
            modules: modules::ModuleState::default(),
            shared: shared_buffers::SharedState::default(),
            realms: realms::Realms::default(),
            weak_cells: BTreeSet::new(),
            kept_objects: BTreeSet::new(),
            finalization_pending: false,
            iterator_constructor: 0,
            iterator_helper_prototype: 0,
            iterator_wrapper_prototype: 0,
            iterator_helper_intrinsic: 0,
            spread_intrinsics: [0; 3],
            object_utility_intrinsics: [0; 4],
            string_prototype: 0,
            number_prototype: 0,
            bigint_prototype: 0,
            bigint_intrinsic: 0,
            boolean_prototype: 0,
            symbol_prototype: 0,
            symbol_agent: symbols::SymbolAgent::default(),
            date_prototype: 0,
            regex_prototype: 0,
            regexp_to_string_join: 0,
            number_parse_intrinsics: [0; 2],
            function_bind_intrinsics: [0; 2],
            array_like_intrinsic: 0,
            array_copy_intrinsic: 0,
            array_generic_intrinsic: 0,
            array_species_intrinsic: 0,
            array_constructor: 0,
            buffer_prototype: 0,
            view_prototype: 0,
            typed_intrinsics: [0; typed_arrays::TYPED_INTRINSIC_COUNT],
            buffer_constructor: 0,
            view_constructor: 0,
            binary_intrinsic: 0,
            reflect_construct_intrinsic: 0,
            reflect_property_intrinsic: 0,
            reflect_operations_intrinsic: 0,
            error_prototypes: BTreeMap::new(),
            restricted_thrower: None,
            class_elements_intrinsic: 0,
            frames: Vec::new(),
            jobs: VecDeque::new(),
            microtasks: VecDeque::new(),
            retained: BTreeMap::new(),
            next_retained: 1,
            host_roots: Vec::new(),
            limits,
            stats: JsStats::default(),
            job_fuel: 0,
            job_time: Duration::ZERO,
            job_active: false,
            last_result: JsValue::Undefined,
            random: 0x4d616e746c65564d,
            deferred_fault: None,
            bytes_since_collection: 0,
            argument_scratch: Vec::new(),
            unsupported_operations: 0,
            unsupported_reason: [0; 1024],
            unsupported_reason_len: 0,
        };
        if realm.is_none() {
            runtime.deferred_fault = Some(JsError::Resource("realm identity exhausted".into()));
        } else if let Err(error) = runtime.initialize() {
            runtime.deferred_fault = Some(error);
        }
        runtime
    }
    /// Create the callable Annex B IsHTMLDDA test-host object. It has ordinary
    /// properties and a guest-unforgeable identity brand; this is not a DOM
    /// document.all/HTMLAllCollection implementation. No global is installed.
    pub fn create_is_html_dda(&mut self) -> Result<JsValue, JsError> {
        self.object(ObjectKind::IsHtmlDda, Some(self.function_prototype))
    }
    pub fn stats(&self) -> &JsStats {
        &self.stats
    }
    /// Number of missing capabilities encountered in this realm, including
    /// operations whose UnsupportedError the guest caught successfully.
    pub fn unsupported_operations(&self) -> u64 {
        self.unsupported_operations
    }
    pub fn first_unsupported_reason(&self) -> Option<&str> {
        (self.unsupported_operations != 0).then(|| {
            std::str::from_utf8(&self.unsupported_reason[..self.unsupported_reason_len])
                .expect("unsupported reason is truncated at a UTF-8 boundary")
        })
    }
    fn record_unsupported(&mut self, reason: &str) {
        if self.unsupported_operations == 0 {
            let mut length = reason.len().min(self.unsupported_reason.len());
            while !reason.is_char_boundary(length) {
                length -= 1;
            }
            self.unsupported_reason[..length].copy_from_slice(&reason.as_bytes()[..length]);
            self.unsupported_reason_len = length;
        }
        self.unsupported_operations = self.unsupported_operations.saturating_add(1);
    }
    pub fn limits(&self) -> &JsLimits {
        &self.limits
    }
    /// Compiled programs this runtime holds, the VM's own helpers included.
    pub fn program_count(&self) -> usize {
        self.programs.len()
    }
    pub fn last_result(&self) -> &JsValue {
        &self.last_result
    }
    /// Format an uncaught value without invoking guest getters or conversion
    /// hooks. Call before the next collection if the error contains an object.
    pub fn describe_error(&self, error: &JsError) -> String {
        let JsError::Exception {
            value,
            source_url,
            location,
        } = error
        else {
            return error.to_string();
        };
        let description = if let JsValue::Object(id) = value {
            if let Ok(object) = self.get_object(*id) {
                let _ = object;
                let field = |name: &str| {
                    self.descriptor(*id, &pkey(name))
                        .ok()
                        .flatten()
                        .and_then(|property| property.value.as_string())
                };
                match (field("name"), field("message")) {
                    (Some(name), Some(message)) => format!("{name}: {message}"),
                    (_, Some(message)) => message,
                    (Some(name), _) => name,
                    _ => "uncaught object".into(),
                }
            } else {
                "uncaught stale object".into()
            }
        } else {
            match value {
                JsValue::Undefined => "undefined".into(),
                JsValue::Null => "null".into(),
                JsValue::Boolean(value) => value.to_string(),
                JsValue::Number(value) => number_string(*value),
                JsValue::String(value) => String::from_utf16_lossy(value),
                _ => format!("{value:?}"),
            }
        };
        format!(
            "JavaScript {description} at {source_url}:{}:{}",
            location.line, location.column
        )
    }
    pub fn is_idle(&self) -> bool {
        !self.job_active && self.jobs.is_empty() && self.microtasks.is_empty()
    }
    pub fn retain(&mut self, value: JsValue) -> u64 {
        let id = self.next_retained;
        self.next_retained += 1;
        self.retained.insert(id, value);
        id
    }
    pub fn release(&mut self, token: u64) {
        self.retained.remove(&token);
    }
    pub fn define_global(&mut self, name: &str, value: JsValue) {
        if let Err(error) = self.own_set(self.global_object, key(name), value) {
            self.deferred_fault = Some(error);
        }
    }
    /// Inspect a global data property without executing guest accessors.
    /// Guest identifier reads use the stackless accessor path instead.
    pub fn get_global(&self, name: &str) -> JsValue {
        self.name(self.global_env, name)
            .unwrap_or(JsValue::Undefined)
    }
    /// Read the global object record without confusing a lexical declaration
    /// with a window property or executing a guest getter in the native shell.
    pub fn inspect_global_property(&self, name: &str) -> JsValue {
        self.descriptor(self.global_object, &pkey(name))
            .ok()
            .flatten()
            .map_or(JsValue::Undefined, |property| property.value)
    }
    pub fn install(&mut self, program: JsProgram) -> Result<u32, JsError> {
        self.install_kind(program, false)
    }
    pub fn install_module(&mut self, mut program: JsProgram) -> Result<u32, JsError> {
        if let Some(entry) = program.functions.get_mut(program.entry as usize) {
            entry.strict = true;
        }
        if program.module.is_some() {
            return self.install_module_program(program);
        }
        self.install_kind(program, true)
    }
    fn install_kind(&mut self, program: JsProgram, module: bool) -> Result<u32, JsError> {
        let id = self.add_program(program)?;
        self.queue(
            Invocation {
                callee: JsValue::Undefined,
                this: JsValue::Object(self.global_object),
                args: Vec::new(),
                args_payload_bytes: 0,
                program: Some(id),
                module,
            },
            false,
        )?;
        Ok(id)
    }
    fn add_program(&mut self, program: JsProgram) -> Result<u32, JsError> {
        // Reject impossible payloads before verification scans literal contents.
        // This also bounds direct trusted-embedding installs, which do not pass
        // through the JavaScript frontend's parser/source budgets.
        let bytes = program_bytes(&program);
        if bytes > self.limits.heap_bytes {
            return Err(JsError::Resource(
                "program storage exceeds accounted heap".into(),
            ));
        }
        verify_js(&program)?;
        if self.programs.len() >= self.limits.programs {
            return Err(JsError::Resource("program count exceeded".into()));
        }
        self.charge_bytes(bytes)?;
        let id = self.programs.len() as u32;
        self.arguments_unused.push(arguments_unused(&program));
        self.programs.push(program);
        self.program_owned_bytes = self.program_owned_bytes.saturating_add(bytes);
        Ok(id)
    }
    fn add_helper_program(&mut self, program: JsProgram) -> Result<u32, JsError> {
        // Every realm needs its own closures over the same private helpers.
        // Their bytecode is immutable, so realms after the first share it.
        if self.realm_count() > 1
            && let [function] = program.functions.as_slice()
            && let Some(id) = self.programs.iter().position(|existing| {
                matches!(existing.functions.as_slice(), [other]
                    if other.name == function.name
                        && other.params == function.params
                        && other.register_count == function.register_count
                        && other.async_function == function.async_function
                        && other.code.len() == function.code.len())
            })
            && self.helper_programs[id / 64] & (1 << (id % 64)) != 0
            && format!("{:?}", self.programs[id].functions[0].code)
                == format!("{:?}", function.code)
        {
            return Ok(id as u32);
        }
        // Helpers are assembled without source text, so their instructions
        // say whether one of them could reach an arguments object.
        let unused = !program
            .functions
            .iter()
            .any(|function| names_arguments(&function.code));
        debug_assert!(
            !unused
                || program.functions.iter().all(|function| {
                    let code = format!("{:?}", function.code);
                    !code.contains("\"arguments\"") && !code.contains("DirectEval")
                })
        );
        let id = self.add_program(program)?;
        self.helper_programs[id as usize / 64] |= 1 << (id % 64);
        if unused {
            self.arguments_unused[id as usize].fill(true);
        }
        Ok(id)
    }
    pub fn enqueue_call(
        &mut self,
        callee: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
    ) -> Result<(), JsError> {
        self.queue(
            Invocation {
                callee,
                this,
                args,
                args_payload_bytes: 0,
                program: None,
                module: false,
            },
            false,
        )
    }
    pub fn enqueue_microtask(
        &mut self,
        callee: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
    ) -> Result<(), JsError> {
        self.queue(
            Invocation {
                callee,
                this,
                args,
                args_payload_bytes: 0,
                program: None,
                module: false,
            },
            true,
        )
    }
    fn queue(&mut self, mut invocation: Invocation, microtask: bool) -> Result<(), JsError> {
        if self.jobs.len() + self.microtasks.len() >= self.limits.pending_jobs {
            return Err(JsError::Resource("pending job limit exceeded".into()));
        }
        invocation.args_payload_bytes =
            invocation.args.iter().try_fold(0usize, |bytes, value| {
                bytes
                    .checked_add(value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>()))
                    .ok_or_else(|| JsError::Resource("queued argument storage exhausted".into()))
            })?;
        let bytes = invocation
            .args
            .capacity()
            .checked_mul(std::mem::size_of::<JsValue>())
            .and_then(|n| n.checked_add(invocation.args_payload_bytes))
            .and_then(|n| n.checked_add(128 + std::mem::size_of::<usize>()))
            .ok_or_else(|| JsError::Resource("queued argument storage exhausted".into()))?;
        self.charge_bytes(bytes)?;
        if microtask {
            self.microtasks.push_back(invocation);
        } else {
            self.jobs.push_back(invocation);
        }
        Ok(())
    }
    pub fn cancel(&mut self) {
        while let Some(mut frame) = self.frames.pop() {
            self.release_frame_owners(&mut frame);
        }
        self.cancel_async_states();
        self.promise_unhandled.clear();
        self.jobs.clear();
        self.microtasks.clear();
        self.retained.clear();
        self.cancel_weak_job();
        self.shared.cancel();
        self.job_active = false;
    }
    pub fn run(&mut self, host: &mut impl JsHost) -> Result<JsRunResult, JsError> {
        if let Some(error) = self.deferred_fault.take() {
            self.cancel();
            return Err(error);
        }
        if let Err(error) = self.settle_async_waits() {
            self.cancel();
            return Err(error);
        }
        if self.is_idle() {
            return Ok(JsRunResult::Idle);
        }
        let started = JsActiveClock::start();
        self.stats.uses_thread_cpu_time = started.uses_thread_cpu();
        let was_active = self.job_active;
        let completed_before = self.stats.jobs_completed;
        let result = self.run_quantum(host, started);
        // Between slices the embedding always sees the agent's first realm.
        self.enter_main_realm();
        let result = match self.release_argument_scratch() {
            Ok(()) => result,
            Err(error) => Err(error),
        };
        // A job may have notified this agent's own asynchronous waiters.
        let result = match result {
            Ok(JsRunResult::Idle) => match self.settle_async_waits() {
                Ok(()) if self.is_idle() => Ok(JsRunResult::Idle),
                Ok(()) => Ok(JsRunResult::Yielded),
                Err(error) => Err(error),
            },
            result => result,
        };
        let elapsed = started.elapsed();
        self.stats.active_micros = self
            .stats
            .active_micros
            .saturating_add(elapsed.as_micros() as u64);
        if was_active || self.job_active || self.stats.jobs_completed != completed_before {
            self.job_time += elapsed;
            self.stats.max_job_active_micros = self
                .stats
                .max_job_active_micros
                .max(self.job_time.as_micros() as u64);
        }
        if self.job_time > self.limits.active_time {
            let error =
                self.resource_location(JsError::Resource("active execution time exceeded".into()));
            self.cancel();
            return Err(error);
        }
        let result = result.map_err(|error| self.resource_location(error));
        if result.is_err() {
            self.cancel();
        }
        result
    }
    fn resource_location(&self, error: JsError) -> JsError {
        match (error, self.diagnostic_origin()) {
            (error @ (JsError::Resource(_) | JsError::Unsupported(_)), Some((url, location))) => {
                let (message, unsupported) = match error {
                    JsError::Resource(message) => (message, false),
                    JsError::Unsupported(message) => (message, true),
                    _ => unreachable!(),
                };
                let message = format!("{message} at {url}:{}:{}", location.line, location.column);
                if unsupported {
                    JsError::Unsupported(message)
                } else {
                    JsError::Resource(message)
                }
            }
            (error, _) => error,
        }
    }
    fn diagnostic_origin(&self) -> Option<(&str, JsLocation)> {
        // The frame limit bounds this walk. An authored getter/callback above a
        // helper wins; a helper's own failure uses its nearest authored caller.
        // A native-only invocation has no authored frame, so retain its helper
        // origin rather than inventing an unrelated source location.
        let frame = self
            .frames
            .iter()
            .rev()
            .find(|frame| {
                self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64)) == 0
            })
            .or_else(|| self.frames.last())?;
        let program = &self.programs[frame.program as usize];
        let function = &program.functions[frame.function as usize];
        Some((
            &program.source_url,
            function
                .locations
                .get(frame.pc.saturating_sub(1))
                .copied()
                .unwrap_or_default(),
        ))
    }
    fn run_quantum(
        &mut self,
        host: &mut impl JsHost,
        started: JsActiveClock,
    ) -> Result<JsRunResult, JsError> {
        for _ in 0..1024 {
            // A parked agent runs nothing else; return so the embedding can
            // cancel it or let it keep waiting.
            if std::mem::take(&mut self.shared.parked) {
                self.stats.yields += 1;
                return Ok(JsRunResult::Yielded);
            }
            // Collection occurs only between instructions, when all temporary
            // guest values are back in registers/frames or host roots.
            if self.bytes_since_collection >= 256 * 1024
                || (self.stats.owned_heap_bytes > self.limits.heap_bytes * 3 / 4
                    && self.bytes_since_collection >= 16 * 1024)
            {
                self.host_roots = host.roots();
                self.collect();
                if let Some(error) = self.deferred_fault.take() {
                    return Err(error);
                }
            }
            // One precise sample covers both deadlines when either can have
            // elapsed. Apple's raw-uptime bound can prove a sample unnecessary;
            // the remaining budget includes external worker CPU added by hosts.
            // This covers preceding instructions, GC and job setup. run() also
            // always samples the final boundary when this loop returns/faults.
            let quantum = Duration::from_millis(4);
            let deadline = if self.job_active {
                quantum.min(self.limits.active_time.saturating_sub(self.job_time))
            } else {
                quantum
            };
            if let Some(elapsed) = started.elapsed_if_may_reach(deadline) {
                if self.job_active && self.job_time + elapsed > self.limits.active_time {
                    return Err(JsError::Resource("active execution time exceeded".into()));
                }
                if elapsed >= quantum {
                    self.stats.yields += 1;
                    return Ok(JsRunResult::Yielded);
                }
            }
            if self.frames.is_empty() {
                // Jobs start in the agent's first realm; a callee of another
                // realm switches when it is invoked.
                self.enter_main_realm();
                let invocation = if self.job_active {
                    if let Some(task) = self.microtasks.pop_front() {
                        Some(task)
                    } else {
                        self.finish_weak_job()?;
                        self.job_active = false;
                        self.stats.jobs_completed += 1;
                        return Ok(if self.jobs.is_empty() {
                            JsRunResult::Idle
                        } else {
                            JsRunResult::Yielded
                        });
                    }
                } else {
                    self.jobs
                        .pop_front()
                        .or_else(|| self.microtasks.pop_front())
                };
                let Some(invocation) = invocation else {
                    return Ok(JsRunResult::Idle);
                };
                if !self.job_active {
                    self.job_active = true;
                    self.job_fuel = 0;
                    self.job_time = Duration::ZERO;
                }
                // Queue admission already owns this exact Vec and payload,
                // possibly across a GC. Transfer without a per-value rescan.
                if let Err(error) =
                    self.register_owned_arguments(&invocation.args, invocation.args_payload_bytes)
                {
                    let bytes = invocation.args.capacity() * std::mem::size_of::<JsValue>()
                        + invocation.args_payload_bytes;
                    self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(bytes);
                    return Err(error);
                }
                let result = if let Some(program) = invocation.program {
                    let function = self.programs[program as usize].entry;
                    self.push_frame(
                        program,
                        function,
                        self.global_env,
                        if invocation.module {
                            JsValue::Undefined
                        } else {
                            invocation.this
                        },
                        invocation.args,
                        None,
                        None,
                        if invocation.module {
                            FrameKind::Module
                        } else {
                            FrameKind::Script
                        },
                    )
                    .map(|()| InvocationResult::Frame)
                } else {
                    self.invoke(
                        invocation.callee,
                        invocation.this,
                        invocation.args,
                        None,
                        false,
                        host,
                    )
                };
                // Release dead transient storage before admitting the result's
                // retained payload. No GC occurs inside this handoff, and a
                // failed result admission leaves no argument receipt behind.
                self.release_argument_scratch()?;
                match result {
                    Ok(InvocationResult::Value(value)) => {
                        // Like put(), publishing a result establishes its own
                        // payload ownership, including an early native return
                        // that aliases one of the now-released arguments.
                        self.charge_bytes(
                            value_bytes(&value).saturating_sub(std::mem::size_of::<JsValue>()),
                        )?;
                        self.last_result = value;
                    }
                    Ok(InvocationResult::Frame) => {}
                    Err(fault) => self.handle_fault(fault)?,
                }
                continue;
            }
            let realm = self.frames.last().expect("frame checked").realm;
            if realm != self.realm {
                self.enter_realm(realm);
            }
            if self
                .frames
                .last()
                .is_some_and(|frame| frame.pending_class_init.is_some())
            {
                self.charge(1)?;
                let result = self.start_pending_class_initialization(host);
                self.release_argument_scratch()?;
                if let Err(fault) = result {
                    self.handle_fault(fault)?;
                }
                continue;
            }
            self.charge(1)?;
            self.stats.instructions += 1;
            let frame = self.frames.last_mut().expect("frame checked");
            let function =
                &self.programs[frame.program as usize].functions[frame.function as usize];
            let Some(instruction) = function.code.get(frame.pc).cloned() else {
                self.resume_completion(Completion::Return(JsValue::Undefined))?;
                continue;
            };
            frame.pc += 1;
            let result = self.execute(instruction, host);
            self.release_argument_scratch()?;
            if let Err(fault) = result {
                self.handle_fault(fault)?;
            }
        }
        self.stats.yields += 1;
        Ok(JsRunResult::Yielded)
    }
    fn charge_category(&mut self, units: u64, category: ChargeKind) -> Result<(), JsError> {
        let counter = match category {
            ChargeKind::Arguments => &mut self.stats.argument_charged_units,
            ChargeKind::String => &mut self.stats.string_charged_units,
            ChargeKind::Regex => &mut self.stats.regex_charged_units,
            ChargeKind::Host => &mut self.stats.host_charged_units,
        };
        *counter = counter.saturating_add(units);
        self.charge(units)
    }
    fn charge(&mut self, units: u64) -> Result<(), JsError> {
        self.job_fuel = self.job_fuel.saturating_add(units);
        self.stats.charged_units = self.stats.charged_units.saturating_add(units);
        self.stats.max_job_charged_units = self.stats.max_job_charged_units.max(self.job_fuel);
        if self.job_fuel > self.limits.fuel {
            Err(JsError::Resource("execution fuel exhausted".into()))
        } else {
            Ok(())
        }
    }
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), JsError> {
        self.bytes_since_collection = self.bytes_since_collection.saturating_add(bytes);
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_add(bytes);
        self.stats.peak_heap_bytes = self.stats.peak_heap_bytes.max(self.stats.owned_heap_bytes);
        self.shared.publish_heap(self.stats.owned_heap_bytes);
        if self
            .stats
            .owned_heap_bytes
            .saturating_add(self.shared.cluster_bytes())
            > self.limits.heap_bytes
        {
            Err(JsError::Resource("accounted heap exhausted".into()))
        } else {
            Ok(())
        }
    }
    fn allocate(&mut self, entry: HeapEntry) -> Result<u64, JsError> {
        if self.realm == 0 {
            return Err(JsError::Resource("realm identity exhausted".into()));
        }
        self.charge_bytes(entry_bytes(&entry))?;
        let brand = if matches!(&entry, HeapEntry::Object(object) if matches!(object.kind, ObjectKind::IsHtmlDda))
        {
            IS_HTML_DDA_BIT
        } else {
            0
        };
        let id = self.realm | u64::from(self.next_id) | brand;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| JsError::Resource("object identity exhausted".into()))?;
        self.heap.insert(id, entry);
        self.stats.gc_mark_metadata_bytes = self.heap.mark_bytes();
        Ok(id)
    }
    fn object(&mut self, kind: ObjectKind, prototype: Option<u64>) -> Result<JsValue, JsError> {
        let length = match &kind {
            ObjectKind::Array(length) => Some((f64::from(*length), true)),
            ObjectKind::Boxed(JsValue::String(text)) => Some((text.len() as f64, false)),
            _ => None,
        };
        let properties = if let Some((length, writable)) = length {
            vec![Property {
                key: pkey("length"),
                value: JsValue::Number(length),
                getter: None,
                setter: None,
                accessor: false,
                writable,
                enumerable: false,
                configurable: false,
            }]
        } else {
            Vec::new()
        };
        self.allocate(HeapEntry::Object(Object {
            prototype,
            properties,
            kind,
            extensible: true,
            class_data: None,
        }))
        .map(JsValue::Object)
    }
    fn ordinary(&mut self) -> Result<JsValue, JsError> {
        self.object(ObjectKind::Ordinary, Some(self.object_prototype))
    }
    fn array(&mut self, items: Vec<Option<JsValue>>) -> Result<JsValue, JsError> {
        self.charge_category(items.len() as u64, ChargeKind::Arguments)?;
        let present = items.iter().filter(|item| item.is_some()).count();
        self.fresh_array_properties(items.into_iter(), present)
    }
    fn get_object(&self, id: u64) -> Result<&Object, JsError> {
        match self.heap.get(&id) {
            Some(HeapEntry::Object(object)) => Ok(object),
            _ => Err(JsError::Internal("stale or foreign object identity".into())),
        }
    }
    fn get_object_mut(&mut self, id: u64) -> Result<&mut Object, JsError> {
        match self.heap.get_mut(&id) {
            Some(HeapEntry::Object(object)) => Ok(object),
            _ => Err(JsError::Internal("stale or foreign object identity".into())),
        }
    }
    fn own_set(&mut self, id: u64, name: impl Into<Key>, value: JsValue) -> Result<(), JsError> {
        let name = name.into();
        self.charge_bytes(name.owned_bytes() + value_bytes(&value) + 96)?;
        let object = self.get_object_mut(id)?;
        if matches!(object.kind, ObjectKind::TypedArray(_))
            && typed_arrays::canonical_index(&name).is_some()
        {
            return Err(JsError::Verification(
                "typed-array elements require integer-indexed definition".into(),
            ));
        }
        if let Some(slot) = Self::object_property_slot(object, &name) {
            object.properties[slot].value = value;
        } else {
            object.properties.push(Property {
                key: name.clone(),
                value,
                getter: None,
                setter: None,
                accessor: false,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        if let ObjectKind::Array(length) = &mut object.kind
            && let Some(index) = property_index(&name)
        {
            *length = (*length).max(index + 1);
            let value = JsValue::Number(f64::from(*length));
            object
                .properties
                .iter_mut()
                .find(|p| key_is(&p.key, "length"))
                .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))?
                .value = value;
        }
        Ok(())
    }
    fn hidden(&mut self, id: u64, name: &str, value: JsValue) -> Result<(), JsError> {
        self.own_set(id, key(name), value)?;
        if let Some(property) = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|p| key_is(&p.key, name))
        {
            property.enumerable = false;
        }
        Ok(())
    }
    fn builtin(&mut self, name: &str) -> Result<JsValue, JsError> {
        if name == "ThrowTypeError"
            && let Some(id) = self.restricted_thrower
        {
            return Ok(JsValue::Object(id));
        }
        let value = self.object(
            ObjectKind::Builtin(name.to_owned()),
            Some(self.function_prototype),
        )?;
        let JsValue::Object(id) = value else {
            unreachable!()
        };
        self.initialize_builtin_metadata(id, name)?;
        if name == "ThrowTypeError" {
            self.restricted_thrower = Some(id);
        }
        Ok(value)
    }
    fn method(&mut self, object: u64, name: &str, builtin: &str) -> Result<(), JsError> {
        let function = self.builtin(builtin)?;
        self.hidden(object, name, function)
    }
    /// The global environment's object record is authoritative. Local and catch
    /// bindings shadow it even when their value is undefined.
    fn lexical_binding(&self, mut environment: u64, name: &str) -> Option<(u64, Binding)> {
        loop {
            match self.heap.get(&environment) {
                Some(HeapEntry::Environment {
                    parent, bindings, ..
                }) => {
                    if let Some(value) = bindings.get(name) {
                        let mut binding = value.clone();
                        if let Some(alias) = &value.alias {
                            binding.value = self.module_binding(alias.0, &alias.1);
                        }
                        return Some((environment, binding));
                    }
                    environment = (*parent)?;
                }
                _ => return None,
            }
        }
    }
    fn name(&self, environment: u64, name: &str) -> Option<JsValue> {
        if let Some((_, binding)) = self.lexical_binding(environment, name) {
            return binding.value;
        }
        self.descriptor(self.global_object, &pkey(name))
            .ok()
            .flatten()
            .map(|property| property.value)
    }
    /// Internal writes are used only for declared function/catch bindings.
    /// Guest writes at the global boundary instead use ordinary property Set.
    fn set_name(&mut self, environment: u64, name: String, value: JsValue) -> Result<(), Fault> {
        let Some((environment, binding)) = self.lexical_binding(environment, &name) else {
            return Err(JsError::Internal("missing local binding".into()).into());
        };
        if binding.alias.is_some() {
            return Err(JsException::type_error(format!("assignment to import {name}")).into());
        }
        if binding.value.is_none() {
            return Err(
                JsException::new("ReferenceError", format!("{name} is not initialized")).into(),
            );
        }
        if !binding.mutable {
            let strict = self.frames.last().is_none_or(|frame| {
                self.programs[frame.program as usize].functions[frame.function as usize].strict
            });
            // Named function expressions use CreateImmutableBinding(false);
            // const/class bindings use its strict variant even in sloppy code.
            if binding.lexical || strict {
                return Err(
                    JsException::type_error(format!("assignment to constant {name}")).into(),
                );
            }
            return Ok(());
        }
        self.charge_bytes(name.len() + value_bytes(&value))?;
        if let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment) {
            bindings.get_mut(&name).expect("resolved binding").value = Some(value);
        }
        Ok(())
    }
    fn declare_lexicals(
        &mut self,
        environment: u64,
        definitions: &[JsLexicalBinding],
    ) -> Result<(), Fault> {
        let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment) else {
            return Err(JsError::Internal("missing lexical environment".into()).into());
        };
        let mut seen = BTreeSet::new();
        for definition in definitions {
            if !seen.insert(&definition.name) || bindings.contains_key(&definition.name) {
                return Err(JsException::syntax_error(format!(
                    "{} is already declared",
                    definition.name
                ))
                .into());
            }
            if environment == self.global_env
                && self
                    .get_object(self.global_object)?
                    .properties
                    .iter()
                    .any(|property| {
                        key_is(&property.key, &definition.name) && !property.configurable
                    })
            {
                return Err(JsException::syntax_error(format!(
                    "{} conflicts with a restricted global",
                    definition.name
                ))
                .into());
            }
        }
        self.charge_bytes(
            definitions
                .iter()
                .map(|binding| binding.name.len() + 96)
                .sum(),
        )?;
        let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment) else {
            unreachable!()
        };
        for definition in definitions {
            bindings.insert(
                definition.name.clone(),
                Binding::lexical(definition.mutable),
            );
        }
        Ok(())
    }
    fn initialize_name(
        &mut self,
        environment: u64,
        name: String,
        value: JsValue,
    ) -> Result<(), Fault> {
        let Some((environment, binding)) = self.lexical_binding(environment, &name) else {
            return Err(
                JsError::Verification("initialization without a lexical binding".into()).into(),
            );
        };
        if binding.value.is_some() {
            return Err(
                JsError::Verification("lexical binding initialized more than once".into()).into(),
            );
        }
        self.charge_bytes(value_bytes(&value))?;
        if let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment) {
            bindings.get_mut(&name).expect("resolved lexical").value = Some(value);
        }
        Ok(())
    }
    fn declare(&mut self, environment: u64, name: String, configurable: bool) -> Result<(), Fault> {
        self.charge_bytes(name.len() + 32)?;
        if let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment)
            && bindings.get(&name).is_some_and(|binding| binding.lexical)
        {
            return Err(
                JsException::syntax_error(format!("{name} is already a lexical binding")).into(),
            );
        }
        if environment == self.global_env {
            let name = key(&name);
            let global = self.get_object(self.global_object)?;
            if !global
                .properties
                .iter()
                .any(|property| property.key == name)
            {
                if !global.extensible {
                    return Err(JsException::type_error("global object is not extensible").into());
                }
                self.own_set(self.global_object, name.clone(), JsValue::Undefined)?;
                self.get_object_mut(self.global_object)?
                    .properties
                    .iter_mut()
                    .find(|property| property.key == name)
                    .expect("declared property")
                    .configurable = configurable;
            }
        } else if let Some(HeapEntry::Environment { bindings, .. }) =
            self.heap.get_mut(&environment)
        {
            bindings
                .entry(name)
                .or_insert_with(|| Binding::variable(JsValue::Undefined, configurable));
        }
        Ok(())
    }
    fn closure(
        &mut self,
        program: u32,
        function: u32,
        environment: u64,
    ) -> Result<JsValue, JsError> {
        let function_value = self.object(
            ObjectKind::Function {
                program,
                function,
                environment,
                lexical_context: if self.programs[program as usize].functions[function as usize]
                    .arrow
                {
                    self.frames.last().map(|frame| frame.context)
                } else {
                    None
                },
                home_object: None,
                constructible: !self.programs[program as usize].functions[function as usize].arrow
                    && !self.programs[program as usize].functions[function as usize].generator
                    && !self.programs[program as usize].functions[function as usize].async_function,
                class_derived: None,
            },
            Some(
                if self.programs[program as usize].functions[function as usize].generator {
                    if self.programs[program as usize].functions[function as usize].async_function {
                        self.async_generator_function_prototype
                    } else {
                        self.generator_function_prototype
                    }
                } else if self.programs[program as usize].functions[function as usize]
                    .async_function
                {
                    self.async_function_prototype
                } else {
                    self.function_prototype
                },
            ),
        )?;
        if let JsValue::Object(id) = &function_value {
            // Own keys follow creation order: length, name, then prototype.
            let definition = &self.programs[program as usize].functions[function as usize];
            let name = definition.name.clone();
            let length = definition.expected_length();
            self.hidden(*id, "length", JsValue::Number(length as f64))?;
            self.hidden(*id, "name", JsValue::string(name))?;
            if !self.programs[program as usize].functions[function as usize].arrow
                && (!self.programs[program as usize].functions[function as usize].async_function
                    || self.programs[program as usize].functions[function as usize].generator)
            {
                let generator =
                    self.programs[program as usize].functions[function as usize].generator;
                let prototype = self.object(
                    ObjectKind::Ordinary,
                    Some(if generator {
                        if self.programs[program as usize].functions[function as usize]
                            .async_function
                        {
                            self.async_generator_prototype
                        } else {
                            self.generator_prototype
                        }
                    } else {
                        self.object_prototype
                    }),
                )?;
                self.hidden(*id, "prototype", prototype.clone())?;
                let JsValue::Object(prototype_id) = prototype else {
                    unreachable!()
                };
                if !generator {
                    self.hidden(prototype_id, "constructor", function_value.clone())?;
                }
            }
            let definition = &self.programs[program as usize].functions[function as usize];
            let legacy = !definition.strict
                && !definition.arrow
                && !definition.generator
                && !definition.async_function;
            // Permitted legacy policy for ordinary sloppy functions: fixed
            // undefined data properties, never live stack/argument reflection.
            // MakeMethod removes them before a method is published; modern and
            // strict functions inherit the realm's restricted accessors.
            if legacy {
                self.hidden(*id, "caller", JsValue::Undefined)?;
                self.hidden(*id, "arguments", JsValue::Undefined)?;
            }
            // SetFunctionName/SetFunctionLength use readonly configurable data.
            // MakeConstructor's own prototype is writable but nonconfigurable.
            // Keeping this invariant also prevents impossible accessor-valued
            // ordinary constructor prototypes from entering construction.
            for property in &mut self.get_object_mut(*id)?.properties {
                if key_is(&property.key, "name") || key_is(&property.key, "length") {
                    property.writable = false;
                } else if key_is(&property.key, "prototype") {
                    property.configurable = false;
                } else if legacy
                    && (key_is(&property.key, "caller") || key_is(&property.key, "arguments"))
                {
                    property.writable = false;
                    property.configurable = false;
                }
            }
        }
        Ok(function_value)
    }
    // Frame construction keeps the invocation state explicit at its few call sites.
    #[allow(clippy::too_many_arguments)]
    fn push_frame(
        &mut self,
        program: u32,
        function: u32,
        parent: u64,
        mut this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        constructed: Option<JsValue>,
        kind: FrameKind,
    ) -> Result<(), Fault> {
        // A function runs in the realm that created its environment, so the
        // objects set up below are that realm's.
        self.enter_realm_of(parent);
        // A linked module body runs in the environment its record already owns.
        let linked = if kind == FrameKind::Module {
            self.modules.entering.take()
        } else {
            None
        };
        let definition = &self.programs[program as usize].functions[function as usize];
        let strict = definition.strict;
        let forward_arguments = matches!(
            definition.code.first(),
            Some(JsInstruction::ForwardSuper { .. })
        );
        let locals = definition.locals.clone();
        let lexicals = definition.lexicals.clone();
        let params = definition.params.clone();
        let non_simple = definition.parameter_plan.is_some();
        let parameter_expressions = definition
            .parameter_plan
            .as_ref()
            .is_some_and(|plan| plan.has_expressions);
        let parameter_body_function_count = definition
            .parameter_plan
            .as_ref()
            .map_or(0, |plan| plan.body_functions.len());
        let register_count = definition.register_count;
        if self.frames.len() >= self.limits.frames {
            return Err(JsError::Resource("call frame limit exceeded".into()).into());
        }
        let registers = usize::from(register_count);
        if self
            .frames
            .iter()
            .map(|frame| frame.registers.len())
            .sum::<usize>()
            + registers
            > self.limits.registers
        {
            return Err(JsError::Resource("register limit exceeded".into()).into());
        }
        self.reserve_active_frames(self.frames.len() + 1)?;
        if parameter_body_function_count != 0 {
            self.charge((parameter_body_function_count as u64).saturating_mul(10))?;
        }
        let parameter_body_arguments = self.programs[program as usize].functions[function as usize]
            .parameter_plan
            .as_ref()
            .is_some_and(|plan| plan.body_functions.iter().any(|name| name == "arguments"));
        if !strict && kind != FrameKind::Arrow {
            this = match this {
                JsValue::Undefined | JsValue::Null => JsValue::Object(self.global_object),
                JsValue::String(_)
                | JsValue::Number(_)
                | JsValue::Boolean(_)
                | JsValue::Symbol(_) => self.box_value(this)?,
                value => value,
            };
        }
        if non_simple && !matches!(kind, FrameKind::Function | FrameKind::Arrow) {
            return Err(JsError::Verification("parameter plan on a script entry".into()).into());
        }
        let mut environment = if kind == FrameKind::Script {
            parent
        } else if let Some(environment) = linked {
            environment
        } else {
            self.allocate(HeapEntry::Environment {
                private_names: None,
                parent: Some(parent),
                bindings: BTreeMap::new(),
            })?
        };
        let variable_environment = if let FrameKind::Eval { variable } = kind {
            if strict { environment } else { variable }
        } else {
            environment
        };
        if !strict && parameter_expressions {
            environment = self.allocate(HeapEntry::Environment {
                private_names: None,
                parent: Some(environment),
                bindings: BTreeMap::new(),
            })?;
        }
        if let FrameKind::Eval { variable } = kind
            && !strict
        {
            for name in &locals {
                let mut current = parent;
                while let Some(HeapEntry::Environment {
                    parent, bindings, ..
                }) = self.heap.get(&current)
                {
                    // Annex B lets eval-declared names reuse the name of a
                    // simple catch parameter, and of nothing else in between.
                    if bindings.get(name).is_some_and(|binding| {
                        binding.lexical
                            || current != variable && !bindings.contains_key(CATCH_SCOPE)
                    }) {
                        return Err(JsException::syntax_error(format!(
                            "eval var conflicts with lexical {name}"
                        ))
                        .into());
                    }
                    if current == variable {
                        break;
                    }
                    let Some(parent) = parent else { break };
                    current = *parent;
                }
            }
        }
        // Validate all global var declarations before creating any lexical
        // cells or object properties. A later conflicting declaration must not
        // leave earlier declarations from the rejected script in the realm.
        if variable_environment == self.global_env {
            let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&self.global_env)
            else {
                return Err(JsError::Internal("missing global environment".into()).into());
            };
            let global = self.get_object(self.global_object)?;
            for name in &locals {
                if bindings.get(name).is_some_and(|binding| binding.lexical) {
                    return Err(JsException::syntax_error(format!(
                        "{name} is already a lexical binding"
                    ))
                    .into());
                }
                if !global.extensible
                    && !global
                        .properties
                        .iter()
                        .any(|property| key_is(&property.key, name))
                {
                    return Err(JsException::type_error("global object is not extensible").into());
                }
            }
            // CanDeclareGlobalFunction: a function declaration may replace a
            // configurable property or assign a writable, enumerable data
            // property, and nothing else.
            for instruction in &self.programs[program as usize].functions[function as usize].code {
                let JsInstruction::DeclareFunction { name, .. } = instruction else {
                    continue;
                };
                let units = key(name);
                let admitted = global
                    .properties
                    .iter()
                    .find(|property| property.key == units)
                    .is_none_or(|property| {
                        property.configurable
                            || !property.accessor && property.writable && property.enumerable
                    });
                if !admitted {
                    return Err(JsException::type_error(format!(
                        "{name} cannot be declared as a global function"
                    ))
                    .into());
                }
            }
        }
        if !non_simple && linked.is_none() {
            self.declare_lexicals(environment, &lexicals)?;
            for name in locals {
                self.declare(
                    variable_environment,
                    name,
                    matches!(kind, FrameKind::Eval { .. }),
                )?;
            }
        }
        if kind == FrameKind::Module && linked.is_none() {
            self.charge_bytes(std::mem::size_of::<u64>())?;
            self.module_environments.push(environment);
        }
        if non_simple {
            self.declare_parameters(environment, &params)?;
        } else {
            let global_env = self.global_env;
            for (index, name) in params.iter().enumerate() {
                let value = args.get(index).cloned().unwrap_or(JsValue::Undefined);
                // A name that is new to the function's own environment gets
                // its binding and its value in one step, with the same
                // charges as the declaration and the assignment below.
                let value_bytes = value_bytes(&value);
                if environment != global_env
                    && let Some(HeapEntry::Environment { bindings, .. }) =
                        self.heap.get_mut(&environment)
                    && !bindings.contains_key(name)
                {
                    bindings.insert(name.clone(), Binding::variable(value, false));
                    self.charge_bytes(name.len() + 32)?;
                    self.charge_bytes(name.len() + value_bytes)?;
                    continue;
                }
                self.declare(environment, name.clone(), false)?;
                self.set_name(environment, name.clone(), value)?;
            }
        }
        let arguments = if kind == FrameKind::Function
            && !self.arguments_unused[program as usize][function as usize]
            && !params.iter().any(|name| name == "arguments")
            && (parameter_expressions
                || (!lexicals.iter().any(|binding| binding.name == "arguments")
                    && !parameter_body_arguments))
        {
            let mut mapped = BTreeMap::new();
            let mut names = BTreeSet::new();
            if !strict && !non_simple {
                for (index, name) in params.iter().enumerate().rev() {
                    if names.insert(name.clone()) && index < args.len() {
                        mapped.insert(index as u32, name.clone());
                    }
                }
            }
            let value = self.object(
                ObjectKind::Arguments {
                    environment,
                    mapped,
                },
                Some(self.object_prototype),
            )?;
            let JsValue::Object(id) = value else {
                unreachable!()
            };
            let length = args.len();
            self.fresh_arguments_properties(id, &args)?;
            self.hidden(id, "length", JsValue::Number(length as f64))?;
            self.initialize_arguments_iterator(id)?;
            if strict || non_simple {
                let poison = self.builtin("ThrowTypeError")?;
                self.define_accessor(id, key("callee"), Some(poison.clone()), Some(poison))?;
                // CreateUnmappedArgumentsObject uses the realm's shared
                // %ThrowTypeError% for a hidden, nonconfigurable callee pair.
                // Enumeration must inspect these real attributes; ordinary
                // callee reads and writes still invoke the throwing accessor.
                let callee = self
                    .get_object_mut(id)?
                    .properties
                    .iter_mut()
                    .find(|property| key_is(&property.key, "callee"))
                    .expect("strict arguments callee");
                callee.enumerable = false;
                callee.configurable = false;
            }
            self.declare(environment, "arguments".into(), false)?;
            self.set_name(environment, "arguments".into(), value)?;
            Some(id)
        } else {
            None
        };
        self.charge_bytes(
            registers * std::mem::size_of::<JsValue>()
                + std::mem::size_of::<Option<(String, JsLocation)>>()
                + 10 * std::mem::size_of::<Option<u64>>()
                + std::mem::size_of::<Option<Box<parameters::ParameterState>>>()
                + std::mem::size_of::<Option<Vec<JsValue>>>()
                + std::mem::size_of::<Option<(u64, u64)>>(),
        )?;
        let context = self.allocate(HeapEntry::FunctionContext {
            this: Some(this.clone()),
            new_target: JsValue::Undefined,
            function: None,
            home_object: None,
            class_initializer: false,
        })?;
        let (incoming_arguments, parameters) = if non_simple {
            (None, Some(self.new_parameter_state(environment, args)?))
        } else {
            if forward_arguments {
                self.promote_argument_scratch(&args)?;
            }
            (forward_arguments.then_some(args), None)
        };
        self.frames.push(Frame {
            program,
            function,
            pc: 0,
            registers: vec![JsValue::Undefined; registers],
            environment,
            variable_environment,
            this,
            context,
            class_derived: None,
            super_return: None,
            pending_class_init: None,
            destination,
            constructed,
            handlers: Vec::new(),
            scopes: Vec::new(),
            arguments,
            incoming_arguments,
            parameters,
            generator: None,
            async_state: None,
            kind,
            typeof_return: false,
            caught_origin: None,
            spread_state: None,
            binary_scratch: None,
            typed_list: None,
            bigint_scratch: None,
            typed_method_scratch: None,
            array_copy_scratch: None,
            promise_combinator_finish: None,
            iterator_helper_active: None,
            realm: self.realm,
        });
        Ok(())
    }
    fn reg(&self, register: u16) -> JsValue {
        self.frames.last().expect("executing frame").registers[usize::from(register)].clone()
    }
    fn put(&mut self, register: u16, value: JsValue) -> Result<(), JsError> {
        self.charge_bytes(value_bytes(&value).saturating_sub(std::mem::size_of::<JsValue>()))?;
        self.frames.last_mut().expect("executing frame").registers[usize::from(register)] = value;
        Ok(())
    }
    fn execute(&mut self, instruction: JsInstruction, host: &mut impl JsHost) -> Result<(), Fault> {
        match instruction {
            JsInstruction::GeneratorStart => self.generator_start()?,
            JsInstruction::Await { dst, value } => self.await_value(dst, self.reg(value), host)?,
            JsInstruction::Yield { dst, value } => self.generator_yield(
                self.reg(value),
                generators::ResumePoint::Value(dst),
                false,
                host,
            )?,
            JsInstruction::YieldResult {
                mode,
                value,
                result,
            } => self.generator_yield(
                self.reg(result),
                generators::ResumePoint::Result { mode, value },
                true,
                host,
            )?,
            JsInstruction::YieldDelegate { dst, value } => {
                self.generator_delegate(self.reg(value), dst, host)?
            }
            JsInstruction::GeneratorReturn { value } => {
                self.generator_return(self.reg(value))?;
            }
            JsInstruction::Constant { dst, value } => self.put(dst, value.into())?,
            JsInstruction::BigIntLiteral { dst, value } => {
                match self.bigint_operation(
                    BigIntRequest::Parse {
                        source: value,
                        invalid_is_undefined: false,
                    },
                    Some(dst),
                    host,
                )? {
                    InvocationResult::Value(value) => self.put(dst, value)?,
                    InvocationResult::Frame => {}
                }
            }
            JsInstruction::RegExp { dst, source, flags } => {
                let value = self.new_regex(source, flags)?;
                self.put(dst, value)?;
            }
            JsInstruction::TemplateObject {
                dst,
                site,
                cooked,
                raw,
            } => {
                let value = self.template_object(site, cooked, raw)?;
                self.put(dst, value)?;
            }
            JsInstruction::Move { dst, src } => self.put(dst, self.reg(src))?,
            JsInstruction::GetArgument { dst, index } => self.parameter_argument(dst, index)?,
            JsInstruction::RestArguments { dst, start } => self.parameter_rest(dst, start)?,
            JsInstruction::EnterFunctionBody => self.enter_function_body()?,
            JsInstruction::ToString { dst, value } => {
                let operand = self.reg(value);
                if is_object(&operand) {
                    let converter = self.primitive_function()?;
                    let function = self.coercion_function(None, None, true, false)?;
                    match self.invoke(
                        function,
                        JsValue::Undefined,
                        vec![
                            operand,
                            JsValue::Undefined,
                            converter,
                            JsValue::string("string"),
                            JsValue::Undefined,
                        ],
                        Some(dst),
                        false,
                        host,
                    )? {
                        InvocationResult::Value(value) => self.put(dst, value)?,
                        InvocationResult::Frame => {}
                    }
                } else {
                    if let JsValue::BigInt(value) = operand {
                        if let InvocationResult::Value(value) = self.bigint_operation(
                            BigIntRequest::Format { value, radix: 10 },
                            Some(dst),
                            host,
                        )? {
                            self.put(dst, value)?;
                        }
                    } else {
                        let text = self.coerce_units(&operand)?;
                        self.put(dst, JsValue::String(text))?;
                    }
                }
            }
            JsInstruction::RequireObjectCoercible { value } => {
                if matches!(self.reg(value), JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot read a property of null or undefined",
                    )
                    .into());
                }
            }
            JsInstruction::WellKnownSymbol { dst, symbol } => {
                self.put(dst, JsValue::Symbol(symbol.symbol()))?;
            }
            JsInstruction::ToPropertyKey { dst, value } => {
                let operand = self.reg(value);
                if is_object(&operand) {
                    let converter = self.primitive_function()?;
                    let function = self.property_key_function()?;
                    match self.invoke(
                        function,
                        JsValue::Undefined,
                        vec![operand, converter],
                        Some(dst),
                        false,
                        host,
                    )? {
                        InvocationResult::Value(value) => self.put(dst, value)?,
                        InvocationResult::Frame => {}
                    }
                } else {
                    if let JsValue::BigInt(value) = operand {
                        if let InvocationResult::Value(value) = self.bigint_operation(
                            BigIntRequest::Format { value, radix: 10 },
                            Some(dst),
                            host,
                        )? {
                            self.put(dst, value)?;
                        }
                    } else {
                        let value = self.coerce_property_key(&operand)?.to_value();
                        self.put(dst, value)?;
                    }
                }
            }
            JsInstruction::PrimitiveToPropertyKey { dst, value } => {
                let input = self.reg(value);
                if is_object(&input) {
                    return Err(JsException::unsupported(
                        "primitive property-key instruction received an object",
                    )
                    .into());
                }
                if let JsValue::BigInt(value) = input {
                    if let InvocationResult::Value(value) = self.bigint_operation(
                        BigIntRequest::Format { value, radix: 10 },
                        Some(dst),
                        host,
                    )? {
                        self.put(dst, value)?;
                    }
                } else {
                    let value = self.coerce_property_key(&input)?.to_value();
                    self.put(dst, value)?;
                }
            }
            JsInstruction::ThrowReferenceError { message } => {
                return Err(JsException::new("ReferenceError", message).into());
            }
            JsInstruction::PrimitiveToString { dst, value } => {
                let input = self.reg(value);
                if is_object(&input) {
                    return Err(JsException::unsupported(
                        "primitive string instruction received an object",
                    )
                    .into());
                }
                if let JsValue::BigInt(value) = input {
                    if let InvocationResult::Value(value) = self.bigint_operation(
                        BigIntRequest::Format { value, radix: 10 },
                        Some(dst),
                        host,
                    )? {
                        self.put(dst, value)?;
                    }
                } else {
                    let text = self.coerce_string_key(&input)?;
                    self.put(dst, JsValue::utf16(text))?;
                }
            }
            JsInstruction::PrimitiveHint {
                dst,
                value: _,
                hint,
            } => {
                self.put(dst, self.reg(hint))?;
            }
            JsInstruction::ThrowTypeError { message } => {
                return Err(JsException::type_error(message).into());
            }
            JsInstruction::ResolveNameReference { dst, name } => {
                self.resolve_name_reference(dst, name)?;
            }
            JsInstruction::StoreNameReference { reference, src } => {
                self.store_name_reference(self.reg(reference), self.reg(src), host)?;
            }
            JsInstruction::GetName { dst, name } => {
                self.read_name(dst, &name, false, host)?;
            }
            JsInstruction::TypeOfName { dst, name } => {
                self.read_name(dst, &name, true, host)?;
            }
            JsInstruction::ProbeUnresolvableName { dst, name } => {
                let environment = self.frames.last().expect("frame").environment;
                // The same resolution a strict SetName performs.
                let unresolvable = self.lexical_binding(environment, &name).is_none()
                    && self.descriptor(self.global_object, &pkey(&name))?.is_none();
                self.put(dst, JsValue::Boolean(unresolvable))?;
            }
            JsInstruction::DeleteName { dst, name } => {
                let removed = self.delete_name(&name, host)?;
                self.put(dst, JsValue::Boolean(removed))?;
            }
            JsInstruction::DeclareFunction { name, src } => {
                let frame = self.frames.last().expect("frame");
                let variable_environment = frame.variable_environment;
                if variable_environment != self.global_env {
                    // The binding lives in the variable environment even when
                    // a catch parameter of the same name is nearer.
                    if self.lexical_binding(variable_environment, &name).is_some() {
                        let value = self.reg(src);
                        return self.set_name(variable_environment, name, value);
                    }
                    return self.execute(JsInstruction::SetName { name, src }, host);
                }
                let configurable = matches!(frame.kind, FrameKind::Eval { .. });
                let value = self.reg(src);
                let key = pkey(&name);
                self.charge(1)?;
                self.charge_bytes(key.owned_bytes() + value_bytes(&value) + 96)?;
                let global = self.global_object;
                let existing = self
                    .get_object(global)?
                    .properties
                    .iter()
                    .position(|property| property.key == key);
                match existing {
                    // Frame entry admitted this name, so a property that is
                    // not configurable is writable data and keeps its attributes.
                    Some(index) if !self.get_object(global)?.properties[index].configurable => {
                        self.get_object_mut(global)?.properties[index].value = value;
                    }
                    Some(index) => {
                        let property = &mut self.get_object_mut(global)?.properties[index];
                        property.value = value;
                        property.getter = None;
                        property.setter = None;
                        property.accessor = false;
                        property.writable = true;
                        property.enumerable = true;
                        property.configurable = configurable;
                    }
                    None => {
                        self.own_set(global, key.clone(), value)?;
                        self.get_object_mut(global)?
                            .properties
                            .iter_mut()
                            .find(|property| property.key == key)
                            .expect("declared property")
                            .configurable = configurable;
                    }
                }
            }
            JsInstruction::SetName { name, src } => {
                let frame = self.frames.last().expect("frame");
                let strict =
                    self.programs[frame.program as usize].functions[frame.function as usize].strict;
                let environment = frame.environment;
                let value = self.reg(src);
                if self.lexical_binding(environment, &name).is_some() {
                    self.set_name(environment, name, value)?;
                } else {
                    let key = pkey(&name);
                    // The global object is ordinary. Existing writable data
                    // properties need neither prototype lookup nor descriptor
                    // cloning, and remain writable when it is nonextensible.
                    // Keep the original Set/own_set charges before mutation.
                    let own_data = self.global_data_index(&key)?.filter(|index| {
                        self.get_object(self.global_object)
                            .is_ok_and(|object| object.properties[*index].writable)
                    });
                    if let Some(index) = own_data {
                        self.charge(1)?;
                        self.charge_bytes(key.owned_bytes() + value_bytes(&value) + 96)?;
                        self.get_object_mut(self.global_object)?.properties[index].value = value;
                        return Ok(());
                    }
                    let property = self.descriptor(self.global_object, &key)?;
                    if property.is_none() && strict {
                        return Err(JsException::new(
                            "ReferenceError",
                            format!("{name} is not defined"),
                        )
                        .into());
                    }
                    let global = JsValue::Object(self.global_object);
                    if let Some(setter) = property.and_then(|property| property.setter) {
                        self.invoke(setter, global, vec![value], None, false, host)?;
                    } else {
                        self.set(&global, key, value, host)?;
                    }
                }
            }
            JsInstruction::DeclareAnnexB { dst, name } => {
                let enabled = self.declare_annex_b(name)?;
                self.put(dst, JsValue::Boolean(enabled))?;
            }
            JsInstruction::SetAnnexB { name, src, enabled } => match self.reg(enabled) {
                JsValue::Boolean(true) => self.set_annex_b(name, self.reg(src), host)?,
                JsValue::Boolean(false) => {}
                _ => {
                    return Err(
                        JsError::Verification("invalid Annex B admission flag".into()).into(),
                    );
                }
            },
            JsInstruction::InitializeName { name, src } => {
                self.initialize_name(
                    self.frames.last().expect("frame").environment,
                    name,
                    self.reg(src),
                )?;
            }
            JsInstruction::EnterLexicalScope { bindings } => {
                if self.frames.last().expect("frame").scopes.len() >= 256 {
                    return Err(JsError::Resource("lexical scope depth exceeded".into()).into());
                }
                let parent = self.frames.last().expect("frame").environment;
                let environment = self.allocate(HeapEntry::Environment {
                    private_names: None,
                    parent: Some(parent),
                    bindings: BTreeMap::new(),
                })?;
                self.declare_lexicals(environment, &bindings)?;
                self.charge_bytes(std::mem::size_of::<u64>())?;
                let frame = self.frames.last_mut().expect("frame");
                frame.scopes.push(parent);
                frame.environment = environment;
            }
            JsInstruction::CloneScope { names } => {
                let frame = self.frames.last().expect("frame");
                if frame.scopes.is_empty() {
                    return Err(JsError::Verification(
                        "iteration scope has no enclosing scope".into(),
                    )
                    .into());
                }
                let Some(HeapEntry::Environment {
                    parent, bindings, ..
                }) = self.heap.get(&frame.environment)
                else {
                    return Err(JsError::Internal("missing iteration environment".into()).into());
                };
                let parent = *parent;
                let mut copied = BTreeMap::new();
                for name in names {
                    let Some(binding) = bindings.get(&name) else {
                        return Err(
                            JsError::Verification("iteration binding is missing".into()).into()
                        );
                    };
                    if !binding.lexical || binding.value.is_none() {
                        return Err(
                            JsError::Verification("invalid iteration binding".into()).into()
                        );
                    }
                    copied.insert(name, binding.clone());
                }
                let environment = self.allocate(HeapEntry::Environment {
                    private_names: None,
                    parent,
                    bindings: copied,
                })?;
                self.frames.last_mut().expect("frame").environment = environment;
            }
            JsInstruction::DeclareName { name } => {
                let frame = self.frames.last().expect("frame");
                self.declare(
                    frame.variable_environment,
                    name,
                    matches!(frame.kind, FrameKind::Eval { .. }),
                )?
            }
            JsInstruction::EnterScope { names } => {
                if self.frames.last().expect("frame").scopes.len() >= 256 {
                    return Err(JsError::Resource("lexical scope depth exceeded".into()).into());
                }
                let parent = self.frames.last().expect("frame").environment;
                // The marker identifies a simple catch parameter scope to
                // direct eval, whose declarations may reuse the parameter name.
                let bindings = names
                    .into_iter()
                    .chain([CATCH_SCOPE.to_owned()])
                    .map(|name| (name, Binding::variable(JsValue::Undefined, false)))
                    .collect();
                self.charge_bytes(CATCH_SCOPE.len() + 32)?;
                let env = self.allocate(HeapEntry::Environment {
                    private_names: None,
                    parent: Some(parent),
                    bindings,
                })?;
                self.charge_bytes(std::mem::size_of::<u64>())?;
                let frame = self.frames.last_mut().expect("frame");
                frame.scopes.push(parent);
                frame.environment = env;
            }
            JsInstruction::EnterWith { object } => self.enter_with(self.reg(object))?,
            JsInstruction::WithObject { dst, depth, name } => {
                let value = self.with_object(&self.reg(depth), &name)?;
                self.put(dst, value)?;
            }
            JsInstruction::WithReference { dst, base, name } => {
                self.with_reference(dst, self.reg(base), name)?;
            }
            JsInstruction::ExitScope => {
                let frame = self.frames.last_mut().expect("frame");
                frame.environment = frame
                    .scopes
                    .pop()
                    .ok_or_else(|| JsError::Verification("scope underflow".into()))?;
            }
            JsInstruction::This { dst } => {
                let value = self.current_this()?;
                self.put(dst, value)?;
            }
            JsInstruction::NewTarget { dst } => {
                let context = self.frames.last().expect("frame").context;
                let Some(HeapEntry::FunctionContext { new_target, .. }) = self.heap.get(&context)
                else {
                    return Err(JsError::Internal("missing function context".into()).into());
                };
                self.put(dst, new_target.clone())?;
            }
            JsInstruction::Class {
                dst,
                constructor,
                name,
                superclass,
            } => {
                let value =
                    self.create_class(constructor, &name, superclass.map(|r| self.reg(r)), host)?;
                self.put(dst, value)?;
            }
            JsInstruction::ValidateClassHeritage { superclass } => {
                self.validate_class_heritage(self.reg(superclass))?
            }
            JsInstruction::ClassWithPrototype {
                dst,
                constructor,
                name,
                superclass,
                prototype,
            } => {
                let value = self.create_class_with_prototype(
                    constructor,
                    &name,
                    self.reg(superclass),
                    self.reg(prototype),
                )?;
                self.put(dst, value)?;
            }
            JsInstruction::EnterPrivateScope { names } => self.enter_private_scope(names)?,
            JsInstruction::ClassField {
                class,
                key,
                initializer,
                is_static,
                is_private,
            } => self.class_field(
                self.reg(class),
                self.reg(key),
                initializer,
                is_static,
                is_private,
            )?,
            JsInstruction::ClassPrivateMethod {
                class,
                name,
                function,
                kind,
                is_static,
            } => self.class_private_method(self.reg(class), &name, function, kind, is_static)?,
            JsInstruction::ClassStaticBlock { class, function } => {
                self.class_static_block(self.reg(class), function)?
            }
            JsInstruction::ClassInitialize { class } => {
                self.class_initialize(self.reg(class), host)?
            }
            JsInstruction::PrivateGet { dst, object, name } => {
                self.private_get(self.reg(object), &name, dst, host)?
            }
            JsInstruction::PrivateSet {
                object,
                name,
                value,
            } => self.private_set(self.reg(object), &name, self.reg(value), host)?,
            JsInstruction::PrivateIn { dst, object, name } => {
                let value = self.private_in(self.reg(object), &name)?;
                self.put(dst, value)?;
            }
            JsInstruction::ClassMethod {
                class,
                key,
                function,
                kind,
                is_static,
            } => {
                self.class_method(self.reg(class), self.reg(key), function, kind, is_static)?;
            }
            JsInstruction::SuperReference { base, receiver } => {
                let (base_value, receiver_value) = self.super_base()?;
                self.put(base, base_value)?;
                self.put(receiver, receiver_value)?;
            }
            JsInstruction::SuperConstructor { dst } => {
                let constructor = self.super_constructor()?;
                self.put(dst, constructor)?;
            }
            JsInstruction::SuperGet {
                dst,
                base,
                receiver,
                key,
            } => self.super_get(dst, self.reg(base), self.reg(receiver), self.reg(key), host)?,
            JsInstruction::SuperSet {
                base,
                receiver,
                key,
                value,
            } => self.super_set(
                self.reg(base),
                self.reg(receiver),
                self.reg(key),
                self.reg(value),
                host,
            )?,
            JsInstruction::SuperCall { dst, callee, args } => {
                let args = self.fixed_arguments(&args)?;
                self.super_call(dst, self.reg(callee), args, host)?;
            }
            JsInstruction::ForwardSuper { dst } => {
                // The default derived constructor forwards the original List,
                // independent of any guest Arguments/Array iterator property.
                let args = self.take_forward_arguments()?;
                let constructor = self.super_constructor()?;
                self.super_call(dst, constructor, args, host)?;
            }
            JsInstruction::Object { dst } => {
                let value = self.ordinary()?;
                self.put(dst, value)?;
            }
            JsInstruction::Array { dst, items } => {
                let items = items.into_iter().map(|r| r.map(|r| self.reg(r))).collect();
                let value = self.array(items)?;
                self.put(dst, value)?;
            }
            JsInstruction::Closure { dst, function } => {
                let frame = self.frames.last().expect("frame");
                let value = self.closure(frame.program, function, frame.environment)?;
                self.put(dst, value)?;
            }
            JsInstruction::NamedClosure {
                dst,
                function,
                name,
            } => {
                let frame = self.frames.last().expect("frame");
                let parent = frame.environment;
                let program = frame.program;
                let environment = self.allocate(HeapEntry::Environment {
                    private_names: None,
                    parent: Some(parent),
                    bindings: BTreeMap::new(),
                })?;
                self.declare(environment, name.clone(), false)?;
                let value = self.closure(program, function, environment)?;
                self.charge_bytes(name.len())?;
                self.set_name(environment, name.clone(), value.clone())?;
                let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment)
                else {
                    unreachable!("named closure environment")
                };
                bindings
                    .get_mut(&name)
                    .expect("named closure self binding")
                    .mutable = false;
                self.put(dst, value)?;
            }
            JsInstruction::MakeMethod { function, home } => {
                self.make_method(self.reg(function), self.reg(home))?;
            }
            JsInstruction::LiteralPrototype { object, value } => {
                let prototype = self.reg(value);
                if let (JsValue::Object(id), true) = (
                    self.reg(object),
                    matches!(
                        prototype,
                        JsValue::Object(_)
                            | JsValue::Null
                            | JsValue::HostObject(_)
                            | JsValue::HostFunction(_)
                    ),
                ) {
                    self.set_prototype_internal(id, prototype)?;
                }
            }
            JsInstruction::SetFunctionName {
                function,
                key,
                kind,
            } => {
                let function = self.reg(function);
                let key = self.coerce_property_key(&self.reg(key))?;
                self.set_literal_function_name(function, key, kind)?;
            }
            JsInstruction::DefineAccessor {
                object,
                key: property,
                getter,
                setter,
            } => {
                let JsValue::Object(object) = self.reg(object) else {
                    return Err(JsException::type_error("accessor target must be an object").into());
                };
                let key = self.coerce_property_key(&self.reg(property))?;
                let getter = getter.map(|r| self.reg(r));
                let setter = setter.map(|r| self.reg(r));
                self.define_accessor(object, key, getter, setter)?;
            }
            JsInstruction::GetProperty { dst, object, key } => {
                let object = self.reg(object);
                let key = self.coerce_property_key(&self.reg(key))?;
                if self.proxies_exist()
                    && let Some(proxy) = self.proxy_on_lookup(&object, &key)?
                {
                    if let InvocationResult::Value(value) = self.proxy_run(
                        "get",
                        vec![JsValue::Object(proxy), key.to_value(), object],
                        Some(dst),
                        host,
                    )? {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                if let Some(getter) = self.property_accessor(&object, &key, true, host)? {
                    match self.invoke(getter, object, Vec::new(), Some(dst), false, host)? {
                        InvocationResult::Value(value) => self.put(dst, value)?,
                        InvocationResult::Frame => {}
                    }
                } else {
                    let value = self.get(&object, &key, host)?;
                    self.put(dst, value)?;
                }
            }
            JsInstruction::DefineDataProperty { object, key, value } => {
                let JsValue::Object(id) = self.reg(object) else {
                    return Err(JsException::type_error("literal target is not object").into());
                };
                let name = self.coerce_property_key(&self.reg(key))?;
                let value = self.reg(value);
                if self
                    .typed_create_data(JsValue::Object(id), &name, value.clone(), None, host)?
                    .is_none()
                {
                    self.literal_data(id, name, value, true)?;
                }
            }
            JsInstruction::CopyDataProperties { target, source } => {
                self.copy_data_properties(self.reg(target), self.reg(source), host)?;
            }
            JsInstruction::CopyDataPropertiesExcept {
                target,
                source,
                excluded,
            } => {
                self.copy_data_properties_except(
                    self.reg(target),
                    self.reg(source),
                    &excluded,
                    host,
                )?;
            }
            JsInstruction::SetProperty { object, key, value } => {
                let object = self.reg(object);
                let key = self.coerce_property_key(&self.reg(key))?;
                let value = self.reg(value);
                if self.proxies_exist()
                    && let Some(proxy) = self.proxy_on_lookup(&object, &key)?
                {
                    let strict = self.frames.last().is_some_and(|frame| {
                        self.programs[frame.program as usize].functions[frame.function as usize]
                            .strict
                    });
                    self.proxy_run(
                        "assign",
                        vec![
                            JsValue::Object(proxy),
                            key.to_value(),
                            value,
                            object,
                            JsValue::Boolean(strict),
                        ],
                        None,
                        host,
                    )?;
                    return Ok(());
                }
                if let Some((id, index)) = self.typed_numeric(&object, &key)? {
                    self.typed_set_call(id, index, value, None, host)?;
                } else if self.array_length_needs_frame(&object, &key, &value)? {
                    // ArraySetLength converts the value twice, and either
                    // conversion may call guest code.
                    let strict = self.frames.last().is_some_and(|frame| {
                        self.programs[frame.program as usize].functions[frame.function as usize]
                            .strict
                    });
                    self.receiver_set(object.clone(), object, key, value, strict, host)?;
                } else if let Some(setter) = self.property_accessor(&object, &key, false, host)? {
                    self.invoke(setter, object, vec![value], None, false, host)?;
                } else {
                    self.set(&object, key, value, host)?;
                }
            }
            JsInstruction::DeleteProperty { dst, object, key } => {
                let key = self.coerce_property_key(&self.reg(key))?;
                if self.is_proxy(&self.reg(object)) {
                    let frame = self.frames.last().expect("frame");
                    let strict = self.programs[frame.program as usize].functions
                        [frame.function as usize]
                        .strict;
                    if let InvocationResult::Value(value) = self.proxy_run(
                        "remove",
                        vec![self.reg(object), key.to_value(), JsValue::Boolean(strict)],
                        Some(dst),
                        host,
                    )? {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                let value = self.delete(&self.reg(object), &key, host)?;
                let frame = self.frames.last().expect("frame");
                if !value
                    && self.programs[frame.program as usize].functions[frame.function as usize]
                        .strict
                {
                    return Err(JsException::type_error("property is not configurable").into());
                }
                self.put(dst, JsValue::Boolean(value))?;
            }
            JsInstruction::Unary { dst, op, value } => {
                let value = self.reg(value);
                if is_object(&value)
                    && matches!(
                        op,
                        JsUnaryOp::Plus
                            | JsUnaryOp::Negate
                            | JsUnaryOp::BitNot
                            | JsUnaryOp::ToNumeric
                            | JsUnaryOp::ToBigInt
                            | JsUnaryOp::BigIntConvert
                            | JsUnaryOp::NumberConvert
                            | JsUnaryOp::Increment
                            | JsUnaryOp::Decrement
                    )
                {
                    let converter = self.primitive_function()?;
                    let function = self.coercion_function(None, Some(op), false, false)?;
                    self.invoke(
                        function,
                        JsValue::Undefined,
                        vec![
                            value,
                            JsValue::Undefined,
                            converter,
                            JsValue::string("number"),
                        ],
                        Some(dst),
                        false,
                        host,
                    )?;
                    return Ok(());
                }
                if matches!(op, JsUnaryOp::ToBigInt | JsUnaryOp::BigIntConvert) {
                    if let InvocationResult::Value(value) = self.bigint_convert(
                        value,
                        matches!(op, JsUnaryOp::BigIntConvert),
                        Some(dst),
                        host,
                    )? {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                if matches!(op, JsUnaryOp::ParseBigIntOrUndefined) {
                    let JsValue::String(source) = value else {
                        return Err(JsError::Verification(
                            "StringToBigInt requires a string".into(),
                        )
                        .into());
                    };
                    if let InvocationResult::Value(value) = self.bigint_operation(
                        BigIntRequest::Parse {
                            source,
                            invalid_is_undefined: true,
                        },
                        Some(dst),
                        host,
                    )? {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                if let JsValue::BigInt(integer) = &value {
                    let result = match op {
                        JsUnaryOp::ToNumeric => Some(value.clone()),
                        JsUnaryOp::NumberConvert => {
                            Some(JsValue::Number(self.bigint_to_number(integer)?))
                        }
                        JsUnaryOp::Negate
                        | JsUnaryOp::BitNot
                        | JsUnaryOp::Increment
                        | JsUnaryOp::Decrement => {
                            if let InvocationResult::Value(value) = self.bigint_operation(
                                BigIntRequest::Unary {
                                    op,
                                    value: integer.clone(),
                                },
                                Some(dst),
                                host,
                            )? {
                                self.put(dst, value)?;
                            }
                            return Ok(());
                        }
                        _ => None,
                    };
                    if let Some(value) = result {
                        self.put(dst, value)?;
                        return Ok(());
                    }
                }
                let result = match op {
                    JsUnaryOp::BigIntIndex => {
                        let n = number_builtins::to_integer_or_infinity(self.number_value(&value)?);
                        if !(0.0..=number_builtins::MAX_SAFE_INTEGER).contains(&n) {
                            return Err(
                                JsException::new("RangeError", "invalid BigInt bit count").into()
                            );
                        }
                        JsValue::Number(n)
                    }
                    JsUnaryOp::ToNumeric | JsUnaryOp::NumberConvert => {
                        JsValue::Number(self.number_value(&value)?)
                    }
                    JsUnaryOp::Increment => JsValue::Number(self.number_value(&value)? + 1.0),
                    JsUnaryOp::Decrement => JsValue::Number(self.number_value(&value)? - 1.0),
                    JsUnaryOp::ToBigInt
                    | JsUnaryOp::BigIntConvert
                    | JsUnaryOp::ParseBigIntOrUndefined => unreachable!(),
                    JsUnaryOp::Not => JsValue::Boolean(!value.is_truthy()),
                    JsUnaryOp::Negate => JsValue::Number(-self.number_value(&value)?),
                    JsUnaryOp::Plus => JsValue::Number(self.number_value(&value)?),
                    JsUnaryOp::BitNot => {
                        JsValue::Number(f64::from(!to_i32(self.number_value(&value)?)))
                    }
                    JsUnaryOp::TypeOf => JsValue::string(self.type_of(&value)),
                    JsUnaryOp::IsCallable => JsValue::Boolean(self.is_callable(&value)),
                    JsUnaryOp::IsObject => JsValue::Boolean(is_object(&value)),
                    JsUnaryOp::Void => JsValue::Undefined,
                };
                self.put(dst, result)?;
            }
            JsInstruction::Binary {
                dst,
                op,
                left,
                right,
            } => {
                let left = self.reg(left);
                let right = self.reg(right);
                if matches!(op, JsBinaryOp::In)
                    && matches!(right, JsValue::Object(_))
                    && self.chain_has_proxy(&right)
                {
                    if let InvocationResult::Value(value) =
                        self.proxy_run("in", vec![left, right], Some(dst), host)?
                    {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                if matches!(op, JsBinaryOp::In)
                    && (is_object(&left) || matches!(left, JsValue::BigInt(_)))
                {
                    match self.in_property_conversion(left, right, dst, host)? {
                        InvocationResult::Value(value) => self.put(dst, value)?,
                        InvocationResult::Frame => {}
                    }
                    return Ok(());
                }
                if matches!(op, JsBinaryOp::InstanceOf)
                    && (!self.instance_of_is_ordinary(&right)? || self.chain_has_proxy(&left))
                {
                    if let InvocationResult::Value(value) =
                        self.instance_of(left, right, true, Some(dst), host)?
                    {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                let convert = match op {
                    JsBinaryOp::StrictEqual
                    | JsBinaryOp::StrictNotEqual
                    | JsBinaryOp::In
                    | JsBinaryOp::InstanceOf => false,
                    JsBinaryOp::Equal | JsBinaryOp::NotEqual => {
                        is_object(&left) != is_object(&right)
                            && !matches!(left, JsValue::Null | JsValue::Undefined)
                            && !matches!(right, JsValue::Null | JsValue::Undefined)
                    }
                    _ => is_object(&left) || is_object(&right),
                };
                if convert {
                    let converter = self.primitive_function()?;
                    let function = self.coercion_function(Some(op), None, false, false)?;
                    let hint = if matches!(
                        op,
                        JsBinaryOp::Add | JsBinaryOp::Equal | JsBinaryOp::NotEqual
                    ) {
                        "default"
                    } else {
                        "number"
                    };
                    self.invoke(
                        function,
                        JsValue::Undefined,
                        vec![left, right, converter, JsValue::string(hint)],
                        Some(dst),
                        false,
                        host,
                    )?;
                } else if !matches!(op, JsBinaryOp::In | JsBinaryOp::InstanceOf)
                    && (matches!(left, JsValue::BigInt(_)) || matches!(right, JsValue::BigInt(_)))
                {
                    if let InvocationResult::Value(value) =
                        self.bigint_binary(op, left, right, Some(dst), host)?
                    {
                        self.put(dst, value)?;
                    }
                } else {
                    let value = self.binary(op, left, right, host)?;
                    self.put(dst, value)?;
                }
            }
            JsInstruction::Jump { target } => self.frames.last_mut().expect("frame").pc = target,
            JsInstruction::AbruptJump {
                target,
                handler_depth,
                scope_depth,
            } => {
                self.resume_completion(Completion::Jump {
                    target,
                    handler_depth: usize::from(handler_depth),
                    scope_depth: usize::from(scope_depth),
                })?;
            }
            JsInstruction::JumpIfFalse { condition, target } => {
                if !self.reg(condition).is_truthy() {
                    self.frames.last_mut().expect("frame").pc = target;
                }
            }
            JsInstruction::Call {
                dst,
                callee,
                this,
                args,
            } => {
                let args = self.fixed_arguments(&args)?;
                self.call_or_tail_call(dst, self.reg(callee), self.reg(this), args, host)?;
            }
            JsInstruction::DirectEval { dst, callee, args } => {
                let args = self.fixed_arguments(&args)?;
                self.direct_eval_arguments(self.reg(callee), args, dst, host)?;
            }
            JsInstruction::ArgumentsNew { dst } => {
                let value = self.arguments_new()?;
                self.put(dst, value)?;
            }
            JsInstruction::ArgumentsAppend { list, value } => {
                self.arguments_append(&self.reg(list), self.reg(value))?;
            }
            JsInstruction::ArgumentsDrop { list } => self.arguments_drop(&self.reg(list))?,
            JsInstruction::CallArguments {
                dst,
                callee,
                this,
                list,
            } => {
                let args = self.arguments_take_for_call(&self.reg(list))?;
                self.call_or_tail_call(dst, self.reg(callee), self.reg(this), args, host)?;
            }
            JsInstruction::ConstructArguments { dst, callee, list } => {
                let args = self.arguments_take_for_call(&self.reg(list))?;
                match self.invoke(
                    self.reg(callee),
                    JsValue::Undefined,
                    args,
                    Some(dst),
                    true,
                    host,
                )? {
                    InvocationResult::Value(value) => self.put(dst, value)?,
                    InvocationResult::Frame => {}
                }
            }
            JsInstruction::DirectEvalArguments { dst, callee, list } => {
                let args = self.arguments_take_for_call(&self.reg(list))?;
                self.direct_eval_arguments(self.reg(callee), args, dst, host)?;
            }
            JsInstruction::SuperCallArguments { dst, callee, list } => {
                let args = self.arguments_take_for_call(&self.reg(list))?;
                // The caller's function context keeps immutable newTarget while
                // arguments run; SuperConstructor already captured the base.
                self.super_call(dst, self.reg(callee), args, host)?;
            }
            JsInstruction::Construct { dst, callee, args } => {
                let args = self.fixed_arguments(&args)?;
                match self.invoke(
                    self.reg(callee),
                    JsValue::Undefined,
                    args,
                    Some(dst),
                    true,
                    host,
                )? {
                    InvocationResult::Value(value) => self.put(dst, value)?,
                    InvocationResult::Frame => {}
                }
            }
            JsInstruction::Return { value } => {
                let value = self.reg(value);
                self.resume_completion(Completion::Return(value))?;
            }
            JsInstruction::Throw { value } => return Err(Fault::Exception(self.reg(value))),
            JsInstruction::Rethrow { value } => {
                let frame = self.frames.last_mut().expect("frame");
                if self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64))
                    == 0
                {
                    return Err(
                        JsError::Verification("rethrow outside a trusted helper".into()).into(),
                    );
                }
                let (source_url, location) = frame.caught_origin.take().ok_or_else(|| {
                    JsError::Verification("rethrow without intercepted origin".into())
                })?;
                let value = self.reg(value);
                self.resume_completion(Completion::Throw {
                    value,
                    source_url,
                    location,
                })?;
            }
            JsInstruction::PushCatch { target, register } => {
                self.push_handler(HandlerKind::Catch { target, register })?;
            }
            JsInstruction::PopCatch => {
                if !matches!(
                    self.frames.last_mut().expect("frame").handlers.pop(),
                    Some(Handler {
                        kind: HandlerKind::Catch { .. },
                        ..
                    })
                ) {
                    return Err(
                        JsError::Verification("catch handler mismatch/underflow".into()).into(),
                    );
                }
            }
            JsInstruction::PushFinally { target } => {
                self.push_handler(HandlerKind::Finally { target })?;
            }
            JsInstruction::RunFinally { resume } => {
                let handler = self
                    .frames
                    .last_mut()
                    .expect("frame")
                    .handlers
                    .pop()
                    .ok_or_else(|| JsError::Verification("finally handler underflow".into()))?;
                self.enter_finally(handler, Completion::Normal { resume })?;
            }
            JsInstruction::EndFinally => {
                let handler = self
                    .frames
                    .last_mut()
                    .expect("frame")
                    .handlers
                    .pop()
                    .ok_or_else(|| JsError::Verification("active finally underflow".into()))?;
                let HandlerKind::ActiveFinally(completion) = handler.kind else {
                    return Err(
                        JsError::Verification("active finally handler mismatch".into()).into(),
                    );
                };
                self.restore_handler_scope(handler.environment, handler.scope_depth)?;
                self.resume_completion(completion)?;
            }
            JsInstruction::PopFinally => {
                if !matches!(
                    self.frames.last_mut().expect("frame").handlers.pop(),
                    Some(Handler {
                        kind: HandlerKind::Finally { .. },
                        ..
                    })
                ) {
                    return Err(
                        JsError::Verification("pending finally mismatch/underflow".into()).into(),
                    );
                }
            }
            JsInstruction::GetAsyncIterator { dst, value } => {
                self.async_iterator_get(self.reg(value), dst, host)?;
            }
            JsInstruction::AsyncIteratorStep { dst, iterator } => {
                self.async_iterator_step(self.reg(iterator), dst, host)?;
            }
            JsInstruction::AsyncIteratorClose { iterator } => {
                self.async_iterator_close(self.reg(iterator), host)?;
            }
            JsInstruction::GetIterator { dst, value } => {
                self.iterator_get(self.reg(value), dst, host)?;
            }
            JsInstruction::GetIteratorFromMethod { dst, value, method } => {
                self.iterator_from_method(self.reg(value), self.reg(method), dst, host)?;
            }
            JsInstruction::IteratorStep { dst, iterator } => {
                self.iterator_step(self.reg(iterator), dst, host)?;
            }
            JsInstruction::IteratorSkip { dst, iterator } => {
                self.iterator_skip(self.reg(iterator), dst, host)?;
            }
            JsInstruction::IteratorValue { dst, iterator } => {
                let value = self.iterator_value(&self.reg(iterator))?;
                // iterator_value has admitted this payload before cloning it.
                self.frames.last_mut().expect("executing frame").registers[usize::from(dst)] =
                    value;
            }
            JsInstruction::IteratorClose { iterator } => {
                self.iterator_close(self.reg(iterator), host)?;
            }
            JsInstruction::ImportCall {
                dst,
                specifier,
                options,
            } => self.import_call(dst, self.reg(specifier), self.reg(options), host)?,
            JsInstruction::ImportMeta { dst } => {
                let value = self.import_meta()?;
                self.put(dst, value)?;
            }
            JsInstruction::ForInPresent { dst, object, key } => {
                // Proxy chains keep the keys their traps reported: asking
                // again would run observable traps a second time.
                let present = match (self.reg(object), self.reg(key)) {
                    (JsValue::Object(id), JsValue::String(units))
                        if !self.chain_has_proxy(&JsValue::Object(id)) =>
                    {
                        self.charge(1)?;
                        self.descriptor(id, &Key::String(units.to_vec()))?.is_some()
                    }
                    _ => true,
                };
                self.put(dst, JsValue::Boolean(present))?;
            }
            JsInstruction::ForInKeys { dst, object } => {
                if self.chain_has_proxy(&self.reg(object)) {
                    let object = self.box_value(self.reg(object))?;
                    if let InvocationResult::Value(value) =
                        self.proxy_run("forIn", vec![object], Some(dst), host)?
                    {
                        self.put(dst, value)?;
                    }
                    return Ok(());
                }
                let keys = self.keys(&self.reg(object), true, host)?;
                let value = self.array(
                    keys.into_iter()
                        .map(|key| Some(JsValue::utf16(key)))
                        .collect(),
                )?;
                self.put(dst, value)?;
            }
        }
        Ok(())
    }
    fn delete_name(&mut self, name: &str, host: &mut impl JsHost) -> Result<bool, Fault> {
        let mut environment = self.frames.last().expect("frame").environment;
        loop {
            self.charge(1 + name.len() as u64)?;
            let Some(HeapEntry::Environment {
                parent, bindings, ..
            }) = self.heap.get(&environment)
            else {
                return Err(JsError::Internal("missing binding environment".into()).into());
            };
            if let Some(binding) = bindings.get(name) {
                if !binding.deletable {
                    return Ok(false);
                }
                let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment)
                else {
                    unreachable!()
                };
                bindings.remove(name);
                return Ok(true);
            }
            let Some(parent) = *parent else { break };
            environment = parent;
        }
        // An absent or inherited global property deletes successfully, without
        // invoking its getter. Declared script globals retain their attributes.
        let property = pkey(name);
        self.charge_bytes(property.owned_bytes())?;
        self.charge(
            (self.get_object(self.global_object)?.properties.len() as u64)
                .saturating_mul(1 + property.owned_bytes() as u64 / 2),
        )?;
        self.delete(&JsValue::Object(self.global_object), &property, host)
    }
    fn global_data_index(&self, key: &Key) -> Result<Option<usize>, JsError> {
        let object = self.get_object(self.global_object)?;
        if !matches!(object.kind, ObjectKind::Ordinary) {
            return Ok(None);
        }
        Ok(object
            .properties
            .iter()
            .position(|property| property.key == *key && !property.accessor))
    }
    fn global_data_value(&self, name: &str) -> Result<Option<JsValue>, JsError> {
        // Most identifiers fit in this fixed scratch buffer. Rebuilding an
        // owned UTF-16 property key on every read otherwise allocates in tight
        // guest loops. This only avoids temporary storage: the current object
        // and descriptor are still inspected on every lookup.
        let mut short_name = [0u16; 64];
        if name.len() <= short_name.len() {
            let object = self.get_object(self.global_object)?;
            if !matches!(object.kind, ObjectKind::Ordinary) {
                return Ok(None);
            }
            // A UTF-8 string contains no more UTF-16 units than bytes.
            let mut length = 0;
            for unit in name.encode_utf16() {
                short_name[length] = unit;
                length += 1;
            }
            let units = &short_name[..length];
            return Ok(object
                .properties
                .iter()
                .find(|property| !property.accessor && property.key.as_string() == Some(units))
                .map(|property| property.value.clone()));
        }
        let key = pkey(name);
        Ok(self.global_data_index(&key)?.map(|index| {
            self.get_object(self.global_object)
                .expect("validated global object")
                .properties[index]
                .value
                .clone()
        }))
    }
    fn read_name(
        &mut self,
        destination: u16,
        name: &str,
        type_of: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let environment = self.frames.last().expect("frame").environment;
        let value = if let Some((_, binding)) = self.lexical_binding(environment, name) {
            binding.value.ok_or_else(|| {
                JsException::new("ReferenceError", format!("{name} is not initialized"))
            })?
        } else if let Some(value) = self.global_data_value(name)? {
            value
        } else if let Some(property) = self.descriptor(self.global_object, &pkey(name))? {
            if let Some(getter) = property.getter {
                let invocation_root = self.frames.len();
                let caller = self.frames.last().expect("getter caller");
                let call_site = (caller.program, caller.function, caller.context, caller.pc);
                // Reserve the maximum typeof result before starting a suspended
                // getter; its continuation must not lose heap accounting.
                if type_of {
                    self.charge_bytes(18)?;
                }
                match self.invoke(
                    getter,
                    JsValue::Object(self.global_object),
                    Vec::new(),
                    Some(destination),
                    false,
                    host,
                )? {
                    InvocationResult::Value(value) => value,
                    InvocationResult::Frame => {
                        if let Some(frame) = self.frames.get_mut(invocation_root) {
                            frame.typeof_return = type_of;
                        } else if type_of
                            && self.frames.len() == invocation_root
                            && self.frames.last().is_some_and(|caller| {
                                (caller.program, caller.function, caller.context, caller.pc)
                                    == call_site
                            })
                        {
                            // A bound generator return may finish during native
                            // invocation and already publish into this register.
                            // A thrown resume can instead enter a caller handler;
                            // its changed continuation must remain untouched.
                            let value = JsValue::string(self.type_of(&self.reg(destination)));
                            self.put(destination, value)?;
                        }
                        return Ok(());
                    }
                }
            } else {
                property.value
            }
        } else if type_of {
            JsValue::Undefined
        } else {
            return Err(
                JsException::new("ReferenceError", format!("{name} is not defined")).into(),
            );
        };
        let value = if type_of {
            JsValue::string(self.type_of(&value))
        } else {
            value
        };
        self.put(destination, value)?;
        Ok(())
    }
    fn finish_return(&mut self, mut value: JsValue) -> Result<(), JsError> {
        if self
            .frames
            .last()
            .and_then(|f| f.generator)
            .is_some_and(|id| self.is_async_generator(id))
        {
            return self.finish_async_generator(value, false);
        }
        if self
            .frames
            .last()
            .is_some_and(|frame| frame.async_state.is_some())
        {
            return self.finish_async(value, false);
        }
        if let Some(mut frame) = self.frames.pop() {
            let generator = frame.generator;
            self.release_frame_owners(&mut frame);
            if generator.is_some() {
                value = self.generator_result(value, true)?;
            }
            // The callee's execution context is gone: what follows, a derived
            // constructor's result check included, belongs to the caller.
            self.enter_caller_realm();
            if let Some(derived) = frame.class_derived {
                if derived && !is_object(&value) && value != JsValue::Undefined {
                    return self.handle_fault(
                        JsException::type_error("derived constructor returned a non-object").into(),
                    );
                }
                if !is_object(&value) {
                    let Some(HeapEntry::FunctionContext {
                        this: Some(this), ..
                    }) = self.heap.get(&frame.context)
                    else {
                        return self.handle_fault(
                            JsException::new(
                                "ReferenceError",
                                "derived constructor did not initialize this",
                            )
                            .into(),
                        );
                    };
                    value = this.clone();
                }
            }
            if frame.typeof_return {
                value = JsValue::string(self.type_of(&value));
            }
            if let Some(constructed) = frame.constructed
                && !is_object(&value)
            {
                value = constructed;
            }
            if let Some(context) = frame.super_return {
                if let Err(error) = self.bind_super_this(context, value.clone()) {
                    return self.handle_fault(error.into());
                }
                if let Err(error) = self.mark_instance_initialization(context, &value) {
                    return self.handle_fault(error);
                }
            }
            if let (Some(parent), Some(destination)) = (self.frames.last_mut(), frame.destination) {
                parent.registers[usize::from(destination)] = value;
            } else if self.frames.is_empty() {
                self.last_result = value;
            }
        }
        Ok(())
    }
    fn push_handler(&mut self, kind: HandlerKind) -> Result<(), JsError> {
        if self.frames.last().expect("frame").handlers.len() >= 256 {
            return Err(JsError::Resource("exception handler depth exceeded".into()));
        }
        self.charge_bytes(std::mem::size_of::<Handler>())?;
        let frame = self.frames.last_mut().expect("frame");
        frame.handlers.push(Handler {
            kind,
            environment: frame.environment,
            scope_depth: frame.scopes.len(),
        });
        Ok(())
    }
    fn restore_handler_scope(&mut self, environment: u64, depth: usize) -> Result<(), JsError> {
        let frame = self.frames.last_mut().expect("frame");
        if depth > frame.scopes.len() {
            return Err(JsError::Verification(
                "handler scope exceeds current depth".into(),
            ));
        }
        frame.scopes.truncate(depth);
        frame.environment = environment;
        Ok(())
    }
    fn enter_finally(&mut self, handler: Handler, completion: Completion) -> Result<(), JsError> {
        let HandlerKind::Finally { target } = handler.kind else {
            return Err(JsError::Verification("finally handler mismatch".into()));
        };
        self.charge_bytes(completion_bytes(&completion))?;
        self.restore_handler_scope(handler.environment, handler.scope_depth)?;
        let frame = self.frames.last_mut().expect("frame");
        frame.pc = target;
        frame.handlers.push(Handler {
            kind: HandlerKind::ActiveFinally(completion),
            environment: handler.environment,
            scope_depth: handler.scope_depth,
        });
        Ok(())
    }
    /// Resume a source completion through the handlers it crosses. Catch and
    /// finally share one stack so a throw caught *inside* a running finally
    /// leaves its original completion untouched. Fatal faults never enter here.
    fn resume_completion(&mut self, completion: Completion) -> Result<(), JsError> {
        loop {
            let Some(frame) = self.frames.last() else {
                return match completion {
                    Completion::Throw {
                        value,
                        source_url,
                        location,
                    } => Err(JsError::Exception {
                        value,
                        source_url,
                        location,
                    }),
                    _ => Err(JsError::Verification("completion without a frame".into())),
                };
            };
            if let Completion::Normal { resume } = completion {
                self.frames.last_mut().expect("frame").pc = resume;
                return Ok(());
            }
            let keep = match &completion {
                Completion::Jump {
                    handler_depth,
                    scope_depth,
                    ..
                } => {
                    if *handler_depth > frame.handlers.len() || *scope_depth > frame.scopes.len() {
                        return Err(JsError::Verification(
                            "abrupt jump exceeds current depth".into(),
                        ));
                    }
                    *handler_depth
                }
                _ => 0,
            };
            if frame.handlers.len() > keep {
                self.charge(1)?;
                let handler = self
                    .frames
                    .last_mut()
                    .expect("frame")
                    .handlers
                    .pop()
                    .expect("handler checked");
                match (&handler.kind, &completion) {
                    (
                        HandlerKind::Catch { target, register },
                        Completion::Throw {
                            value,
                            source_url,
                            location,
                        },
                    ) => {
                        let (target, register, value) = (*target, *register, value.clone());
                        let frame = self.frames.last().expect("frame");
                        let origin = if self.helper_programs[frame.program as usize / 64]
                            & (1 << (frame.program % 64))
                            != 0
                        {
                            self.charge_bytes(source_url.len())?;
                            Some((source_url.clone(), *location))
                        } else {
                            None
                        };
                        self.restore_handler_scope(handler.environment, handler.scope_depth)?;
                        let frame = self.frames.last_mut().expect("frame");
                        frame.caught_origin = origin;
                        frame.pc = target;
                        frame.registers[usize::from(register)] = value;
                        return Ok(());
                    }
                    (HandlerKind::Finally { .. }, _) => {
                        return self.enter_finally(handler, completion);
                    }
                    // Crossing an active finally overrides its saved completion.
                    // Non-throw completions skip catch handlers.
                    _ => continue,
                }
            }
            match completion {
                Completion::Return(value) => {
                    self.finish_return(value)?;
                    return Ok(());
                }
                Completion::Throw { ref value, .. } => {
                    if self
                        .frames
                        .last()
                        .and_then(|f| f.generator)
                        .is_some_and(|id| self.is_async_generator(id))
                    {
                        return self.finish_async_generator(value.clone(), true);
                    }
                    if self
                        .frames
                        .last()
                        .is_some_and(|frame| frame.async_state.is_some())
                    {
                        return self.finish_async(value.clone(), true);
                    }
                    if let Some(mut frame) = self.frames.pop() {
                        self.release_frame_owners(&mut frame);
                    }
                }
                Completion::GeneratorReturn(ref value) => {
                    if self
                        .frames
                        .last()
                        .is_some_and(|frame| frame.generator.is_some())
                    {
                        self.finish_return(value.clone())?;
                        return Ok(());
                    }
                    if let Some(mut frame) = self.frames.pop() {
                        self.release_frame_owners(&mut frame);
                    }
                }
                Completion::Jump {
                    target,
                    scope_depth,
                    ..
                } => {
                    let frame = self.frames.last_mut().expect("frame");
                    while frame.scopes.len() > scope_depth {
                        frame.environment = frame.scopes.pop().expect("scope checked");
                    }
                    frame.pc = target;
                    return Ok(());
                }
                Completion::Normal { .. } => unreachable!("handled normal completion"),
            }
        }
    }
    fn fault_value(&mut self, fault: Fault) -> Result<JsValue, JsError> {
        Ok(match fault {
            Fault::Fatal(error) => return Err(error),
            Fault::Exception(value) => value,
            Fault::Native(error) if error.resource => return Err(JsError::Resource(error.message)),
            Fault::Native(error) if error.unsupported => {
                self.record_unsupported(&error.message);
                // Optional feature probes may catch this ordinary Error object.
                // Conformance embedders inspect the independent sticky evidence.
                let value = self.error_object("Error", &error.message)?;
                if let JsValue::Object(id) = value {
                    self.hidden(id, "name", JsValue::string("UnsupportedError"))?;
                }
                value
            }
            Fault::Native(error) => self.error_object(&error.name, &error.message)?,
        })
    }
    fn handle_fault(&mut self, fault: Fault) -> Result<(), JsError> {
        let value = self.fault_value(fault)?;
        let source = self
            .diagnostic_origin()
            .map(|(url, location)| (url.to_owned(), location))
            .unwrap_or_default();
        self.resume_completion(Completion::Throw {
            value,
            source_url: source.0,
            location: source.1,
        })
    }
    fn finish_host<T>(
        &mut self,
        host: &mut impl JsHost,
        result: Result<T, JsException>,
    ) -> Result<T, Fault> {
        let units = host.take_charged_units();
        let external = host.take_external_active_time();
        self.job_time = self.job_time.saturating_add(external);
        self.stats.external_active_micros = self
            .stats
            .external_active_micros
            .saturating_add(external.as_micros() as u64);
        self.stats.active_micros = self
            .stats
            .active_micros
            .saturating_add(external.as_micros() as u64);
        self.stats.max_job_active_micros = self
            .stats
            .max_job_active_micros
            .max(self.job_time.as_micros() as u64);
        self.charge_category(32u64.saturating_add(units), ChargeKind::Host)?;
        if self.job_time > self.limits.active_time {
            return Err(JsError::Resource("active execution time exceeded".into()).into());
        }
        result.map_err(Into::into)
    }
    /// Whether the call whose result goes to `dst` is a proper tail call
    /// (PrepareForTailCall): the next instruction returns that result, the
    /// running strict function has nothing left that a return would consult,
    /// and the callee is an ordinary function that runs in a frame of its
    /// own. No catch or pending finally may be open, because either would
    /// still see the callee's completion. A finally that is already running
    /// only holds a completion this return overrides.
    fn tail_call_ready(&self, dst: u16, callee: &JsValue) -> Result<bool, Fault> {
        let frame = self.frames.last().expect("frame");
        let function = &self.programs[frame.program as usize].functions[frame.function as usize];
        if !function.strict
            || function.generator
            || function.async_function
            || !matches!(
                function.code.get(frame.pc),
                Some(JsInstruction::Return { value }) if *value == dst
            )
            || !matches!(frame.kind, FrameKind::Function | FrameKind::Arrow)
            || self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64)) != 0
        {
            return Ok(false);
        }
        // A frame whose return is more than handing a value to its caller,
        // or which still owns native state, finishes in the ordinary way.
        if frame.class_derived.is_some()
            || frame.constructed.is_some()
            || frame.super_return.is_some()
            || frame.pending_class_init.is_some()
            || frame.typeof_return
            || frame.generator.is_some()
            || frame.async_state.is_some()
            || frame.parameters.is_some()
            || frame.caught_origin.is_some()
            || frame.spread_state.is_some()
            || frame.binary_scratch.is_some()
            || frame.typed_list.is_some()
            || frame.bigint_scratch.is_some()
            || frame.typed_method_scratch.is_some()
            || frame.array_copy_scratch.is_some()
            || frame.promise_combinator_finish.is_some()
            || frame.iterator_helper_active.is_some()
            || frame
                .handlers
                .iter()
                .any(|handler| !matches!(handler.kind, HandlerKind::ActiveFinally(_)))
        {
            return Ok(false);
        }
        let JsValue::Object(id) = callee else {
            return Ok(false);
        };
        let ObjectKind::Function {
            program,
            function,
            class_derived: None,
            ..
        } = &self.get_object(*id)?.kind
        else {
            return Ok(false);
        };
        let callee = &self.programs[*program as usize].functions[*function as usize];
        Ok(!callee.generator && !callee.async_function)
    }
    /// A call instruction of the running frame. In tail position the frame
    /// is finished first, so the callee returns to this frame's caller and
    /// a chain of tail calls never deepens the stack.
    fn call_or_tail_call(
        &mut self,
        dst: u16,
        callee: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        if !self.tail_call_ready(dst, &callee)? {
            if let InvocationResult::Value(value) =
                self.invoke(callee, this, args, Some(dst), false, host)?
            {
                self.put(dst, value)?;
            }
            return Ok(());
        }
        let mut frame = self.frames.pop().expect("frame");
        self.release_frame_owners(&mut frame);
        match self.invoke(callee, this, args, frame.destination, false, host)? {
            InvocationResult::Frame => Ok(()),
            InvocationResult::Value(_) => {
                Err(JsError::Internal("tail callee did not enter a frame".into()).into())
            }
        }
    }
    fn invoke(
        &mut self,
        callee: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let new_target = construct.then(|| callee.clone());
        self.invoke_target(callee, this, args, destination, new_target, host)
    }
    fn invoke_target(
        &mut self,
        callee: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        new_target: Option<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let previous = self.realm;
        if let JsValue::Object(id) = &callee
            && self.is_foreign_function(*id)
        {
            // A function runs in its own realm. A value comes back to the
            // caller's realm; a pushed frame carries its realm, and a fault
            // is materialized in the callee's. Whether the callee can be
            // constructed at all is the caller's check, and its TypeError.
            if new_target.is_some() && !self.is_constructor_object(*id) {
                return Err(JsException::type_error("value is not a constructor").into());
            }
            self.enter_realm_of(*id);
            let result = self.invoke_target_here(callee, this, args, destination, new_target, host);
            if matches!(result, Ok(InvocationResult::Value(_))) {
                self.enter_realm(previous);
            }
            return result;
        }
        self.invoke_target_here(callee, this, args, destination, new_target, host)
    }
    fn invoke_target_here(
        &mut self,
        callee: JsValue,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        new_target: Option<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let construct = new_target.is_some();
        match callee {
            JsValue::HostFunction(name) => {
                self.charge_category(args.len() as u64 + 1, ChargeKind::Arguments)?;
                let result = if construct {
                    host.construct(&name, &args)
                } else {
                    host.call(&name, &this, &args)
                };
                let value = self.finish_host(host, result)?;
                self.charge_bytes(value_bytes(&value))?;
                Ok(InvocationResult::Value(value))
            }
            JsValue::Object(id) => {
                // Most calls are unbound. Classify once and avoid allocating
                // bound-chain scratch or looking up the kind repeatedly.
                let builtin = match &self.get_object(id)?.kind {
                    ObjectKind::Function { .. } => None,
                    ObjectKind::IsHtmlDda => {
                        self.charge_category(args.len() as u64 + 1, ChargeKind::Arguments)?;
                        if construct {
                            return Err(
                                JsException::type_error("IsHTMLDDA is not a constructor").into()
                            );
                        }
                        let value = if args.is_empty()
                            || matches!(args.first(), Some(JsValue::String(text)) if text.is_empty())
                        {
                            JsValue::Null
                        } else {
                            JsValue::Undefined
                        };
                        return Ok(InvocationResult::Value(value));
                    }
                    ObjectKind::PromiseFunction(_) => {
                        if construct {
                            return Err(JsException::type_error(
                                "Promise function is not a constructor",
                            )
                            .into());
                        }
                        return self.call_promise_function(id, args, destination, host);
                    }
                    ObjectKind::Builtin(name) => Some(name.clone()),
                    ObjectKind::Proxy(data) => {
                        if !data.callable {
                            return Err(JsException::type_error("value is not callable").into());
                        }
                        if construct && !data.constructor {
                            return Err(JsException::type_error(
                                "Proxy target is not a constructor",
                            )
                            .into());
                        }
                        self.charge_category(args.len() as u64 + 1, ChargeKind::Arguments)?;
                        return self.proxy_invoke(id, this, args, destination, new_target, host);
                    }
                    ObjectKind::Bound { .. } => {
                        let (callee, this, args, new_target) = self.flatten_bound_arguments(
                            JsValue::Object(id),
                            this,
                            args,
                            new_target,
                        )?;
                        // Flatten consumes the whole bounded chain, so this
                        // dispatch re-entry cannot recurse through Bound kinds.
                        return self.invoke_target(
                            callee,
                            this,
                            args,
                            destination,
                            new_target,
                            host,
                        );
                    }
                    _ => return Err(JsException::type_error("value is not callable").into()),
                };
                self.charge_category(args.len() as u64 + 1, ChargeKind::Arguments)?;
                let Some(name) = builtin else {
                    return self.invoke_guest(id, this, args, destination, new_target, host);
                };
                if construct && !builtin_metadata::is_constructor(&name) {
                    return Err(JsException::type_error("builtin is not a constructor").into());
                }
                if (construct
                    && matches!(
                        name.as_str(),
                        "Object" | "Number" | "String" | "Boolean" | "Date"
                    ))
                    || matches!(
                        name.as_str(),
                        "RegExp"
                            | "Error"
                            | "AggregateError"
                            | "TypeError"
                            | "ReferenceError"
                            | "SyntaxError"
                            | "RangeError"
                            | "URIError"
                            | "EvalError"
                    )
                {
                    return self.call_reflected_builtin_constructor(
                        &name,
                        JsValue::Object(id),
                        new_target,
                        args,
                        destination,
                        host,
                    );
                }
                if name == "Array"
                    && let Some(target) = new_target.as_ref()
                    && *target != JsValue::Object(self.array_constructor)
                {
                    return self.construct_array_target(target.clone(), args, destination, host);
                }
                if construct && let Some(kind) = typed_arrays::Element::from_name(&name) {
                    return self.construct_typed_array(kind, args, new_target, destination, host);
                }
                if name == "SharedArrayBuffer" {
                    return self.construct_shared_buffer(args, new_target, destination, host);
                }
                if matches!(name.as_str(), "ArrayBuffer" | "DataView") {
                    return self.call_binary_constructor(
                        &name,
                        args,
                        new_target,
                        destination,
                        host,
                    );
                }
                if name == "Promise" {
                    return self.call_promise_constructor(args, new_target, destination, host);
                }
                if matches!(name.as_str(), "Map" | "Set") {
                    return self.construct_collection(&name, args, new_target, destination, host);
                }
                if matches!(name.as_str(), "WeakMap" | "WeakSet") {
                    return self.construct_weak_collection(
                        name == "WeakMap",
                        args,
                        new_target,
                        destination,
                        host,
                    );
                }
                if matches!(name.as_str(), "WeakRef" | "FinalizationRegistry") {
                    return self.construct_weak_ref(
                        name == "FinalizationRegistry",
                        args,
                        new_target,
                        destination,
                        host,
                    );
                }
                if name == "Iterator" {
                    return self.call_iterator_helper_builtin(
                        &name,
                        this,
                        args,
                        destination,
                        new_target,
                        host,
                    );
                }
                if name == "AsyncGeneratorFunction" {
                    return self.construct_dynamic_async_generator_function(
                        args,
                        new_target
                            .unwrap_or(JsValue::Object(self.async_generator_function_constructor)),
                        destination,
                        host,
                    );
                }
                if name == "AsyncFunction" {
                    return self.construct_dynamic_async_function(
                        args,
                        new_target.unwrap_or(JsValue::Object(self.async_function_constructor)),
                        destination,
                        host,
                    );
                }
                if name == "GeneratorFunction" {
                    return self.construct_dynamic_generator_function(
                        args,
                        new_target.unwrap_or(JsValue::Object(self.generator_constructor)),
                        destination,
                        host,
                    );
                }
                if name == "Function" {
                    return self.construct_dynamic_function(
                        args,
                        new_target.unwrap_or(JsValue::Object(id)),
                        destination,
                        host,
                    );
                }
                self.call_builtin(&name, this, args, destination, construct, host)
            }
            _ => Err(JsException::type_error("value is not callable").into()),
        }
    }
    /// Internal [[Call]] capability is independent from observable typeof.
    fn is_callable(&self, value: &JsValue) -> bool {
        match value {
            JsValue::HostFunction(_) => true,
            JsValue::Object(id) => self.get_object(*id).is_ok_and(|object| match &object.kind {
                ObjectKind::Function { .. }
                | ObjectKind::Builtin(_)
                | ObjectKind::Bound { .. }
                | ObjectKind::IsHtmlDda
                | ObjectKind::PromiseFunction(_) => true,
                ObjectKind::Proxy(data) => data.callable,
                _ => false,
            }),
            _ => false,
        }
    }
    fn type_of(&self, value: &JsValue) -> &'static str {
        if let JsValue::Object(id) = value
            && self.get_object(*id).is_ok_and(|object| match &object.kind {
                ObjectKind::Function { .. }
                | ObjectKind::Builtin(_)
                | ObjectKind::Bound { .. }
                | ObjectKind::PromiseFunction(_) => true,
                ObjectKind::Proxy(data) => data.callable,
                _ => false,
            })
        {
            return "function";
        }
        value.type_of()
    }
    fn primitive(&mut self, value: &JsValue) -> ResultValue {
        if let JsValue::Object(id) = value {
            self.guard_synchronous_primitive(value)?;
            let object = self.get_object(*id)?;
            match &object.kind {
                ObjectKind::Boxed(value) => return Ok(value.clone()),
                ObjectKind::Date(value) => return Ok(JsValue::Number(*value)),
                ObjectKind::Builtin(_)
                | ObjectKind::Bound { .. }
                | ObjectKind::IsHtmlDda
                | ObjectKind::PromiseFunction(_) => {
                    // These kinds use the same native-function representation
                    // as Function.prototype.toString. Guest source is not
                    // substituted; its conversion remains explicitly gated.
                    return Ok(JsValue::string("function () { [native code] }"));
                }
                _ => {}
            }
            if object
                .properties
                .iter()
                .any(|p| key_is(&p.key, "valueOf") || key_is(&p.key, "toString"))
            {
                return Err(JsException::unsupported("user-defined primitive conversion in this synchronous builtin requires yielding conversion").into());
            }
            if matches!(object.kind, ObjectKind::Array(_)) {
                return self.array_primitive(*id, &mut BTreeSet::new());
            }
            let fallback = if matches!(object.kind, ObjectKind::Arguments { .. }) {
                "Arguments"
            } else {
                "Object"
            };
            // The guard has admitted ordinary intrinsic conversion. A data
            // @@toStringTag needs no guest call; only String tags replace the
            // builtin tag, and setter-only accessors read as undefined.
            let tag = self.synchronous_conversion_descriptor(
                *id,
                &Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            )?;
            if let Some(property) = tag
                && !property.accessor
                && let JsValue::String(tag) = property.value
            {
                let length = tag.len().saturating_add(9);
                self.charge_category(length as u64, ChargeKind::String)?;
                self.charge_bytes(length.saturating_mul(2).saturating_add(32))?;
                let mut text = Vec::with_capacity(length);
                text.extend(key("[object "));
                text.extend_from_slice(&tag);
                text.push(93);
                return Ok(JsValue::utf16(text));
            }
            return Ok(JsValue::string(format!("[object {fallback}]")));
        }
        if matches!(value, JsValue::HostObject(_)) {
            return Err(
                JsException::unsupported("native object primitive conversion in this synchronous builtin requires yielding conversion").into(),
            );
        }
        Ok(value.clone())
    }
    fn array_primitive(&mut self, id: u64, visited: &mut BTreeSet<u64>) -> ResultValue {
        if !visited.insert(id) {
            return Ok(JsValue::utf16(Vec::new()));
        }
        if visited.len() > 64 {
            return Err(
                JsError::Resource("array primitive conversion nesting exceeded".into()).into(),
            );
        }
        let object = self.get_object(id)?;
        let ObjectKind::Array(length) = object.kind else {
            unreachable!()
        };
        if length as usize > self.limits.heap_bytes / 8 {
            return Err(JsError::Resource("array primitive length exceeded".into()).into());
        }
        let mut text = Vec::new();
        for index in 0..length {
            if index > 0 {
                text.push(44);
            }
            let property = self.descriptor(id, &pkey(&index.to_string()))?;
            if let Some(property) = property {
                if property.getter.is_some() {
                    return Err(JsException::type_error(
                        "array conversion invoking an accessor is not yet supported",
                    )
                    .into());
                }
                let value = property.value;
                if !matches!(value, JsValue::Null | JsValue::Undefined) {
                    let units = if let JsValue::Object(nested) = &value {
                        if matches!(self.get_object(*nested)?.kind, ObjectKind::Array(_)) {
                            self.guard_synchronous_primitive(&value)?;
                            match self.array_primitive(*nested, visited)? {
                                JsValue::String(units) => units.to_vec(),
                                _ => unreachable!(),
                            }
                        } else {
                            self.coerce_string_key(&value)?
                        }
                    } else {
                        self.coerce_string_key(&value)?
                    };
                    text.extend(units);
                    if text.len() * 2 > self.limits.heap_bytes / 2 {
                        return Err(JsError::Resource(
                            "array primitive string length exceeded".into(),
                        )
                        .into());
                    }
                }
            }
        }
        visited.remove(&id);
        Ok(JsValue::utf16(text))
    }
    fn number_value(&mut self, value: &JsValue) -> Result<f64, Fault> {
        Ok(match self.primitive(value)? {
            JsValue::Undefined => f64::NAN,
            JsValue::Null => 0.0,
            JsValue::Boolean(v) => {
                if v {
                    1.0
                } else {
                    0.0
                }
            }
            JsValue::BigInt(_) => {
                return Err(JsException::type_error("cannot convert a BigInt to a number").into());
            }
            JsValue::Number(v) => v,
            JsValue::Symbol(_) => {
                return Err(JsException::type_error("cannot convert a Symbol to a number").into());
            }
            JsValue::String(v) => self.string_numeric_value(&v)?,
            _ => f64::NAN,
        })
    }
    fn coerce_units(&mut self, value: &JsValue) -> Result<Arc<[u16]>, Fault> {
        Ok(match self.primitive(value)? {
            JsValue::Undefined => key("undefined").into(),
            JsValue::Null => key("null").into(),
            JsValue::Boolean(v) => key(if v { "true" } else { "false" }).into(),
            JsValue::Number(v) => key(&number_string(v)).into(),
            JsValue::BigInt(v) => self.bigint_small_units(&v)?,
            JsValue::String(v) => v,
            JsValue::Symbol(_) => {
                return Err(JsException::type_error("cannot convert a Symbol to a string").into());
            }
            JsValue::HostFunction(_) => key("function () { [native code] }").into(),
            _ => unreachable!(),
        })
    }
    fn coerce_string_key(&mut self, value: &JsValue) -> Result<Vec<u16>, Fault> {
        self.coerce_units(value).map(|text| text.to_vec())
    }
    fn coerce_property_key(&mut self, value: &JsValue) -> Result<Key, Fault> {
        match self.primitive(value)? {
            JsValue::Symbol(symbol) => Ok(Key::Symbol(symbol)),
            primitive => self.coerce_string_key(&primitive).map(Key::String),
        }
    }
    fn box_value(&mut self, value: JsValue) -> ResultValue {
        let prototype = match &value {
            JsValue::String(_) => self.string_prototype,
            JsValue::Number(_) => self.number_prototype,
            JsValue::BigInt(_) => self.bigint_prototype,
            JsValue::Boolean(_) => self.boolean_prototype,
            JsValue::Symbol(_) => self.symbol_prototype,
            _ => return Ok(value),
        };
        self.object(ObjectKind::Boxed(value), Some(prototype))
            .map_err(Into::into)
    }
    fn binary(
        &mut self,
        op: JsBinaryOp,
        left: JsValue,
        right: JsValue,
        host: &mut impl JsHost,
    ) -> ResultValue {
        use JsBinaryOp as O;
        let boolean = |v| Ok(JsValue::Boolean(v));
        match op {
            O::StrictEqual => return boolean(strict_equal(&left, &right)),
            O::StrictNotEqual => return boolean(!strict_equal(&left, &right)),
            O::Equal | O::NotEqual => {
                let equal = self.loose_equal(&left, &right)?;
                return boolean(if matches!(op, O::NotEqual) {
                    !equal
                } else {
                    equal
                });
            }
            O::In => {
                if !is_object(&right) {
                    return Err(JsException::type_error("right side of in is not an object").into());
                }
                let name = self.coerce_property_key(&left)?;
                return boolean(self.has(&right, &name, host)?);
            }
            O::InstanceOf => {
                // Reached only for targets instance_of_is_ordinary admitted.
                if !self.is_callable(&right) {
                    return Err(JsException::type_error(
                        "right side of instanceof is not callable",
                    )
                    .into());
                }
                if !is_object(&left) {
                    return boolean(false);
                }
                let JsValue::Object(prototype) = self.get(&right, &pkey("prototype"), host)? else {
                    return Err(
                        JsException::type_error("constructor prototype is not an object").into(),
                    );
                };
                let mut current = if let JsValue::Object(id) = left {
                    self.get_object(id)?.prototype
                } else {
                    None
                };
                for _ in 0..128 {
                    match current {
                        Some(id) if id == prototype => return boolean(true),
                        Some(id) => current = self.get_object(id)?.prototype,
                        None => return boolean(false),
                    }
                }
                return Err(JsError::Resource("prototype depth exceeded".into()).into());
            }
            _ => {}
        }
        let left = self.primitive(&left)?;
        let right = self.primitive(&right)?;
        if matches!(op, O::Add)
            && (matches!(left, JsValue::String(_)) || matches!(right, JsValue::String(_)))
        {
            let mut text = self.coerce_string_key(&left)?;
            let rhs = self.coerce_string_key(&right)?;
            self.charge_category((text.len() + rhs.len()) as u64, ChargeKind::String)?;
            self.charge_bytes((text.len() + rhs.len()) * 2)?;
            text.extend(rhs);
            return Ok(JsValue::utf16(text));
        }
        if matches!(op, O::Less | O::LessEqual | O::Greater | O::GreaterEqual)
            && let (JsValue::String(a), JsValue::String(b)) = (&left, &right)
        {
            return boolean(match op {
                O::Less => a < b,
                O::LessEqual => a <= b,
                O::Greater => a > b,
                _ => a >= b,
            });
        }
        let a = self.number_value(&left)?;
        let b = self.number_value(&right)?;
        Ok(match op {
            O::Add => JsValue::Number(a + b),
            O::Subtract => JsValue::Number(a - b),
            O::Multiply => JsValue::Number(a * b),
            O::Divide => JsValue::Number(a / b),
            O::Remainder => JsValue::Number(a % b),
            O::Exponent => JsValue::Number(number_format::exponentiate(a, b)),
            O::Less => JsValue::Boolean(a < b),
            O::LessEqual => JsValue::Boolean(a <= b),
            O::Greater => JsValue::Boolean(a > b),
            O::GreaterEqual => JsValue::Boolean(a >= b),
            O::BitAnd => JsValue::Number(f64::from(to_i32(a) & to_i32(b))),
            O::BitOr => JsValue::Number(f64::from(to_i32(a) | to_i32(b))),
            O::BitXor => JsValue::Number(f64::from(to_i32(a) ^ to_i32(b))),
            O::LeftShift => {
                JsValue::Number(f64::from(to_i32(a).wrapping_shl(to_i32(b) as u32 & 31)))
            }
            O::RightShift => {
                JsValue::Number(f64::from(to_i32(a).wrapping_shr(to_i32(b) as u32 & 31)))
            }
            O::UnsignedRightShift => JsValue::Number(f64::from(
                (to_i32(a) as u32).wrapping_shr(to_i32(b) as u32 & 31),
            )),
            _ => unreachable!(),
        })
    }
    fn loose_equal(&mut self, left: &JsValue, right: &JsValue) -> Result<bool, Fault> {
        if matches!(
            (left, right),
            (JsValue::Null, JsValue::Undefined) | (JsValue::Undefined, JsValue::Null)
        ) {
            return Ok(true);
        }
        if std::mem::discriminant(left) == std::mem::discriminant(right) {
            return Ok(strict_equal(left, right));
        }
        // Annex B pairs the branded Object with null/undefined without any
        // guest conversion. All other object comparisons retain normal rules.
        if (left.is_html_dda() && matches!(right, JsValue::Null | JsValue::Undefined))
            || (right.is_html_dda() && matches!(left, JsValue::Null | JsValue::Undefined))
        {
            return Ok(true);
        }
        // Boolean conversion must not coerce the other operand's null to zero.
        if matches!(left, JsValue::Null | JsValue::Undefined)
            || matches!(right, JsValue::Null | JsValue::Undefined)
        {
            return Ok(false);
        }
        match (left, right) {
            (JsValue::Symbol(_), JsValue::Boolean(_))
            | (JsValue::Boolean(_), JsValue::Symbol(_)) => Ok(false),
            (JsValue::Number(_), JsValue::String(_))
            | (JsValue::String(_), JsValue::Number(_))
            | (JsValue::Boolean(_), _)
            | (_, JsValue::Boolean(_)) => Ok(self.number_value(left)? == self.number_value(right)?),
            (JsValue::Object(_), JsValue::String(_) | JsValue::Number(_) | JsValue::Symbol(_)) => {
                let primitive = self.primitive(left)?;
                self.loose_equal(&primitive, right)
            }
            (JsValue::String(_) | JsValue::Number(_) | JsValue::Symbol(_), JsValue::Object(_)) => {
                let primitive = self.primitive(right)?;
                self.loose_equal(left, &primitive)
            }
            _ => Ok(false),
        }
    }
    fn descriptor(&self, mut id: u64, name: &Key) -> Result<Option<Property>, JsError> {
        for _ in 0..128 {
            let object = self.get_object(id)?;
            if let ObjectKind::TypedArray(view) = object.kind
                && let Some(index) = typed_arrays::canonical_index(name)
            {
                return self.typed_descriptor(view, name, index);
            }
            if matches!(object.kind, ObjectKind::Proxy(_)) {
                return Err(proxy::native_path());
            }
            if let Some(property) = Self::object_own_descriptor(object, name) {
                return Ok(Some(property));
            }
            let Some(parent) = object.prototype else {
                return Ok(None);
            };
            id = parent;
        }
        Err(JsError::Resource("prototype depth exceeded".into()))
    }
    fn accessor(
        &self,
        value: &JsValue,
        name: &Key,
        getter: bool,
    ) -> Result<Option<JsValue>, JsError> {
        if let JsValue::String(text) = value
            && (name == key("length")
                || property_index(name).is_some_and(|index| (index as usize) < text.len()))
        {
            return Ok(None);
        }
        let prototype = match value {
            JsValue::Object(id) => Some(*id),
            JsValue::String(_) => Some(self.string_prototype),
            JsValue::Number(_) => Some(self.number_prototype),
            JsValue::BigInt(_) => Some(self.bigint_prototype),
            JsValue::Boolean(_) => Some(self.boolean_prototype),
            JsValue::Symbol(_) => Some(self.symbol_prototype),
            JsValue::HostFunction(_) => Some(self.function_prototype),
            _ => None,
        };
        if let Some(id) = prototype
            && let Some(property) = self.descriptor(id, name)?
        {
            return Ok(if getter {
                property.getter
            } else {
                property.setter
            });
        }
        Ok(None)
    }
    fn define_accessor(
        &mut self,
        object: u64,
        name: impl Into<Key>,
        getter: Option<JsValue>,
        setter: Option<JsValue>,
    ) -> Result<(), JsError> {
        let name = name.into();
        self.charge_bytes(name.owned_bytes() + 128)?;
        let object = self.get_object_mut(object)?;
        if matches!(object.kind, ObjectKind::TypedArray(_))
            && typed_arrays::canonical_index(&name).is_some()
        {
            return Err(JsError::Verification(
                "typed-array elements cannot contain literal accessors".into(),
            ));
        }
        let index = property_index(&name);
        if let Some(property) = object
            .properties
            .iter_mut()
            .find(|property| property.key == name)
        {
            if getter.is_some() {
                property.getter = getter;
            }
            if setter.is_some() {
                property.setter = setter;
            }
            property.value = JsValue::Undefined;
            property.accessor = true;
            property.writable = false;
        } else {
            object.properties.push(Property {
                key: name,
                value: JsValue::Undefined,
                getter,
                setter,
                accessor: true,
                writable: false,
                enumerable: true,
                configurable: true,
            });
            // An Array's length stays above every index it owns, here as in
            // `own_set`: an absent index is recognized by the length alone.
            if let ObjectKind::Array(length) = &mut object.kind
                && let Some(index) = index
                && index >= *length
            {
                *length = index + 1;
                let value = JsValue::Number(f64::from(*length));
                object
                    .properties
                    .iter_mut()
                    .find(|p| key_is(&p.key, "length"))
                    .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))?
                    .value = value;
            }
        }
        Ok(())
    }
    fn get(&mut self, value: &JsValue, name: &Key, host: &mut impl JsHost) -> ResultValue {
        self.charge(1 + name.owned_bytes() as u64 / 32)?;
        match value {
            JsValue::Null | JsValue::Undefined => {
                Err(JsException::type_error("cannot read a property of null or undefined").into())
            }
            JsValue::HostObject(id) => {
                let result = host.get_key(*id, name);
                let value = self.finish_host(host, result)?;
                if matches!(value, JsValue::Undefined) {
                    let result = host.own_keys(*id);
                    let keys = self.finish_host(host, result)?;
                    self.charge(keys.len() as u64)?;
                    if keys.iter().any(|key| key == name) {
                        return Ok(value);
                    }
                    self.get(&JsValue::Object(self.object_prototype), name, host)
                } else {
                    Ok(value)
                }
            }
            JsValue::HostFunction(_) => {
                self.get(&JsValue::Object(self.function_prototype), name, host)
            }
            JsValue::Object(id) => {
                let object = self.get_object(*id)?;
                if let ObjectKind::Arguments {
                    environment,
                    mapped,
                } = &object.kind
                    && let Some(binding) = property_index(name).and_then(|index| mapped.get(&index))
                {
                    return Ok(self
                        .name(*environment, binding)
                        .unwrap_or(JsValue::Undefined));
                }
                if let ObjectKind::Array(length) = object.kind
                    && name == key("length")
                {
                    return Ok(JsValue::Number(f64::from(length)));
                }
                if let ObjectKind::Boxed(JsValue::String(text)) = &object.kind {
                    if name == key("length") {
                        return Ok(JsValue::Number(text.len() as f64));
                    }
                    if let Some(index) = property_index(name)
                        && let Some(unit) = text.get(index as usize)
                    {
                        return Ok(JsValue::utf16(vec![*unit]));
                    }
                }
                if let Some(property) = self.descriptor(*id, name)? {
                    if property.getter.is_some() {
                        return Err(JsException::unsupported(
                            "accessor invocation from this native builtin is not yet supported",
                        )
                        .into());
                    }
                    return Ok(property.value);
                }
                Ok(JsValue::Undefined)
            }
            JsValue::String(text) => {
                if name == key("length") {
                    return Ok(JsValue::Number(text.len() as f64));
                }
                if let Some(index) = property_index(name)
                    && let Some(unit) = text.get(index as usize)
                {
                    return Ok(JsValue::utf16(vec![*unit]));
                }
                self.get(&JsValue::Object(self.string_prototype), name, host)
            }
            JsValue::Number(_) => self.get(&JsValue::Object(self.number_prototype), name, host),
            JsValue::BigInt(_) => self.get(&JsValue::Object(self.bigint_prototype), name, host),
            JsValue::Boolean(_) => self.get(&JsValue::Object(self.boolean_prototype), name, host),
            JsValue::Symbol(_) => self.get(&JsValue::Object(self.symbol_prototype), name, host),
        }
    }
    fn has(&mut self, value: &JsValue, name: &Key, host: &mut impl JsHost) -> Result<bool, Fault> {
        match value {
            JsValue::Object(id) => {
                let object = self.get_object(*id)?;
                if matches!(object.kind, ObjectKind::Array(_)) && name == key("length") {
                    return Ok(true);
                }
                Ok(self.descriptor(*id, name)?.is_some())
            }
            JsValue::HostObject(id) => {
                // Host descriptors may expose a present property whose value is undefined.
                let result = host.own_keys(*id);
                let keys = self.finish_host(host, result)?;
                self.charge(keys.len() as u64)?;
                if keys.iter().any(|key| key == name) {
                    return Ok(true);
                }
                let result = host.get_key(*id, name);
                if !matches!(self.finish_host(host, result)?, JsValue::Undefined) {
                    return Ok(true);
                }
                Ok(matches!(name, Key::Symbol(_))
                    && self
                        .synchronous_conversion_descriptor(self.object_prototype, name)?
                        .is_some())
            }
            JsValue::HostFunction(_) => {
                Ok(self.descriptor(self.function_prototype, name)?.is_some())
            }
            _ => Ok(false),
        }
    }
    fn set(
        &mut self,
        value: &JsValue,
        name: impl Into<Key>,
        new_value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let strict = self.frames.last().is_some_and(|frame| {
            self.programs[frame.program as usize].functions[frame.function as usize].strict
        });
        self.set_with_throw(value, name, new_value, host, strict)
    }
    fn set_with_throw(
        &mut self,
        value: &JsValue,
        name: impl Into<Key>,
        new_value: JsValue,
        host: &mut impl JsHost,
        strict: bool,
    ) -> Result<(), Fault> {
        let name = name.into();
        self.charge(1)?;
        match value {
            JsValue::Object(id) => {
                if let Some((id, index)) = self.typed_numeric(value, &name)? {
                    let normalized = if self
                        .typed_view(id)?
                        .is_some_and(|view| view.element.is_bigint())
                    {
                        match new_value {
                            JsValue::BigInt(_) => new_value,
                            _ => {
                                return Err(JsException::unsupported(
                                    "synchronous typed-array write requires converted BigInt",
                                )
                                .into());
                            }
                        }
                    } else {
                        JsValue::Number(self.number_value(&new_value)?)
                    };
                    self.typed_write_value(id, index, &normalized)?;
                    return Ok(());
                }
                if self.typed_set_ignored(*id, &name)? {
                    return Ok(());
                }
                if let Some(property) = self.descriptor(*id, &name)?
                    && (!property.writable || property.accessor)
                {
                    if strict {
                        return Err(JsException::type_error("property is read-only").into());
                    }
                    return Ok(());
                }
                let object = self.get_object(*id)?;
                if !object.extensible
                    && !object
                        .properties
                        .iter()
                        .any(|property| property.key == name)
                {
                    if strict {
                        return Err(JsException::type_error("object is not extensible").into());
                    }
                    return Ok(());
                }
                if matches!(object.kind, ObjectKind::Array(_)) && name == key("length") {
                    return self.array_assign_length(*id, &new_value, strict);
                }
                if !self.array_index_writable(*id, &name, strict)? {
                    return Ok(());
                }
                let mapping = if let ObjectKind::Arguments {
                    environment,
                    mapped,
                } = &self.get_object(*id)?.kind
                {
                    property_index(&name)
                        .and_then(|index| mapped.get(&index))
                        .map(|binding| (*environment, binding.clone()))
                } else {
                    None
                };
                if let Some((environment, binding)) = mapping {
                    self.set_name(environment, binding, new_value.clone())?;
                }
                self.own_set(*id, name, new_value)?;
                Ok(())
            }
            JsValue::HostObject(id) => {
                if let Some(property) = self.host_symbol_inherited(*id, &name, host)?
                    && (property.accessor || !property.writable)
                {
                    if property.setter.is_some() {
                        return Err(JsException::unsupported(
                            "native builtin Symbol setter requires yielding invocation",
                        )
                        .into());
                    }
                    if strict {
                        return Err(JsException::type_error("property is read-only").into());
                    }
                    return Ok(());
                }
                let result = host.set_key(*id, &name, new_value);
                self.finish_host(host, result)
            }
            JsValue::Null | JsValue::Undefined => {
                Err(JsException::type_error("cannot write a property of null or undefined").into())
            }
            _ => {
                if strict {
                    Err(JsException::type_error("cannot create a property on a primitive").into())
                } else {
                    Ok(())
                }
            }
        }
    }
    fn delete(
        &mut self,
        value: &JsValue,
        name: &Key,
        host: &mut impl JsHost,
    ) -> Result<bool, Fault> {
        match value {
            JsValue::Object(id) => {
                if let Some((_, index)) = self.typed_numeric(value, name)? {
                    let view = self
                        .typed_view(*id)?
                        .ok_or_else(|| JsError::Verification("missing typed-array view".into()))?;
                    return Ok(!self.typed_valid(view, index)?);
                }
                if self
                    .own_descriptor(*id, name)?
                    .is_some_and(|p| !p.configurable)
                {
                    return Ok(false);
                }
                let object = self.get_object_mut(*id)?;
                object.properties.retain(|p| p.key != name);
                if let ObjectKind::Arguments { mapped, .. } = &mut object.kind
                    && let Some(index) = property_index(name)
                {
                    mapped.remove(&index);
                }
                Ok(true)
            }
            JsValue::HostObject(id) => {
                let result = host.delete_key(*id, name);
                self.finish_host(host, result)
            }
            JsValue::Null | JsValue::Undefined => {
                Err(JsException::type_error("cannot delete a property of null or undefined").into())
            }
            JsValue::String(text) => Ok(name != key("length")
                && !property_index(name).is_some_and(|index| (index as usize) < text.len())),
            _ => Ok(true),
        }
    }
    fn keys(
        &mut self,
        value: &JsValue,
        inherited: bool,
        host: &mut impl JsHost,
    ) -> Result<Vec<Vec<u16>>, Fault> {
        let mut result = Vec::new();
        let mut seen = BTreeSet::new();
        match value {
            JsValue::Object(start) => {
                let mut id = Some(*start);
                for _ in 0..128 {
                    let Some(current) = id else { break };
                    for (name, enumerable) in self.own_keys(current)? {
                        let Key::String(name) = name else { continue };
                        if seen.insert(name.clone()) && enumerable {
                            result.push(name);
                        }
                    }
                    id = if inherited {
                        self.get_object(current)?.prototype
                    } else {
                        None
                    };
                }
                if id.is_some() {
                    return Err(JsError::Resource("prototype depth exceeded".into()).into());
                }
            }
            JsValue::HostObject(id) => {
                let outcome = host.own_keys(*id);
                result = self
                    .finish_host(host, outcome)?
                    .into_iter()
                    .filter_map(|name| match name {
                        Key::String(text) => Some(text),
                        Key::Symbol(_) => None,
                    })
                    .collect();
            }
            JsValue::String(_) | JsValue::Number(_) | JsValue::Boolean(_) | JsValue::Symbol(_) => {
                let object = self.box_value(value.clone())?;
                return self.keys(&object, inherited, host);
            }
            _ => {}
        }
        self.charge(result.len() as u64)?;
        self.charge_bytes(result.iter().map(|k| k.len() * 2 + 24).sum())?;
        Ok(result)
    }
    pub fn read_property(
        &mut self,
        object: &JsValue,
        name: &str,
        host: &mut impl JsHost,
    ) -> Result<JsValue, JsError> {
        self.get(object, &pkey(name), host)
            .map_err(|fault| match fault {
                Fault::Fatal(error) => error,
                Fault::Native(error) => JsError::Internal(error.to_string()),
                Fault::Exception(value) => JsError::Exception {
                    value,
                    source_url: String::new(),
                    location: JsLocation::default(),
                },
            })
    }
    pub fn create_object(&mut self) -> Result<JsValue, JsError> {
        self.ordinary()
    }
    pub fn define_property(
        &mut self,
        object: &JsValue,
        name: &str,
        value: JsValue,
    ) -> Result<(), JsError> {
        if let JsValue::Object(id) = object {
            self.own_set(*id, key(name), value)
        } else {
            Err(JsError::Internal(
                "property target is not a realm object".into(),
            ))
        }
    }
    fn error_object(&mut self, name: &str, message: &str) -> Result<JsValue, JsError> {
        let prototype = self
            .error_prototypes
            .get(name)
            .copied()
            .unwrap_or(self.object_prototype);
        let object = self.object(ObjectKind::Error, Some(prototype))?;
        if let JsValue::Object(id) = object {
            if !self.error_prototypes.contains_key(name) {
                self.hidden(id, "name", JsValue::string(name))?;
            }
            self.hidden(id, "message", JsValue::string(message))?;
        }
        Ok(object)
    }
    fn initialize(&mut self) -> Result<(), JsError> {
        self.charge_bytes(16 * std::mem::size_of::<u64>() + 2 * std::mem::size_of::<Vec<u64>>())?;
        self.charge_bytes(std::mem::size_of_val(&self.spread_intrinsics))?;
        self.charge_bytes(std::mem::size_of_val(&self.object_utility_intrinsics))?;
        self.charge_bytes(std::mem::size_of_val(&self.regexp_to_string_join))?;
        self.charge_bytes(std::mem::size_of_val(&self.number_parse_intrinsics))?;
        self.charge_bytes(std::mem::size_of_val(&self.function_bind_intrinsics))?;
        self.charge_bytes(std::mem::size_of_val(&self.array_like_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.array_copy_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.array_generic_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.class_elements_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.array_species_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.array_constructor))?;
        self.charge_bytes(std::mem::size_of_val(&self.buffer_prototype))?;
        self.charge_bytes(std::mem::size_of_val(&self.view_prototype))?;
        self.charge_bytes(std::mem::size_of_val(&self.typed_intrinsics))?;
        self.charge_bytes(std::mem::size_of_val(&self.bigint_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.bigint_prototype))?;
        self.charge_bytes(std::mem::size_of_val(&self.buffer_constructor))?;
        self.charge_bytes(std::mem::size_of_val(&self.view_constructor))?;
        self.charge_bytes(std::mem::size_of_val(&self.binary_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.reflect_construct_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.reflect_property_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.reflect_operations_intrinsic))?;
        self.charge_bytes(std::mem::size_of_val(&self.argument_scratch))?;
        self.charge_bytes(std::mem::size_of_val(&*self.helper_programs))?;
        let as_id = |value| {
            if let JsValue::Object(id) = value {
                id
            } else {
                unreachable!()
            }
        };
        self.global_env = self.allocate(HeapEntry::Environment {
            private_names: None,
            parent: None,
            bindings: BTreeMap::new(),
        })?;
        self.object_prototype = as_id(self.object(ObjectKind::Ordinary, None)?);
        self.function_prototype = as_id(self.object(
            ObjectKind::Builtin("Function.prototype.empty".into()),
            Some(self.object_prototype),
        )?);
        // AddRestrictedFunctionProperties. These shared inherited accessors
        // also apply to nonconstructible generator functions and bound functions.
        let thrower = self.builtin("ThrowTypeError")?;
        for name in ["caller", "arguments"] {
            self.define_accessor(
                self.function_prototype,
                key(name),
                Some(thrower.clone()),
                Some(thrower.clone()),
            )?;
            let property = self
                .get_object_mut(self.function_prototype)?
                .properties
                .iter_mut()
                .find(|property| key_is(&property.key, name))
                .expect("restricted function property");
            property.enumerable = false;
            property.configurable = true;
        }
        self.array_prototype =
            as_id(self.object(ObjectKind::Array(0), Some(self.object_prototype))?);
        self.string_prototype = as_id(self.object(
            ObjectKind::Boxed(JsValue::utf16(Vec::new())),
            Some(self.object_prototype),
        )?);
        self.number_prototype = as_id(self.object(
            ObjectKind::Boxed(JsValue::Number(0.0)),
            Some(self.object_prototype),
        )?);
        self.boolean_prototype = as_id(self.object(
            ObjectKind::Boxed(JsValue::Boolean(false)),
            Some(self.object_prototype),
        )?);
        // Since ES2015, Date.prototype is an ordinary object without [[DateValue]].
        self.date_prototype =
            as_id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
        self.regex_prototype = as_id(self.ordinary()?);
        self.global_object = as_id(self.ordinary()?);
        for name in ["globalThis", "window", "self"] {
            self.define_global(name, JsValue::Object(self.global_object));
        }
        self.define_global("undefined", JsValue::Undefined);
        self.define_global("NaN", JsValue::Number(f64::NAN));
        self.define_global("Infinity", JsValue::Number(f64::INFINITY));
        for name in ["undefined", "NaN", "Infinity"] {
            if let Some(property) = self
                .get_object_mut(self.global_object)?
                .properties
                .iter_mut()
                .find(|property| key_is(&property.key, name))
            {
                property.writable = false;
                property.configurable = false;
            }
        }
        for (name, prototype) in [
            ("Object", self.object_prototype),
            ("Function", self.function_prototype),
            ("Array", self.array_prototype),
            ("String", self.string_prototype),
            ("Number", self.number_prototype),
            ("Boolean", self.boolean_prototype),
            ("Date", self.date_prototype),
            ("RegExp", self.regex_prototype),
        ] {
            let constructor = self.builtin(name)?;
            let id = as_id(constructor.clone());
            self.hidden(id, "prototype", JsValue::Object(prototype))?;
            self.hidden(prototype, "constructor", constructor.clone())?;
            self.define_global(name, constructor);
        }
        self.initialize_bigint()?;
        for name in [
            "Error",
            "TypeError",
            "ReferenceError",
            "SyntaxError",
            "RangeError",
            "URIError",
            "EvalError",
            "AggregateError",
            "parseInt",
            "parseFloat",
            "isNaN",
            "isFinite",
            "eval",
            "queueMicrotask",
            "encodeURI",
            "decodeURI",
            "encodeURIComponent",
            "decodeURIComponent",
        ] {
            let builtin = self.builtin(name)?;
            if name.ends_with("Error") {
                let parent = self
                    .error_prototypes
                    .get("Error")
                    .copied()
                    .unwrap_or(self.object_prototype);
                // Error prototype objects are ordinary objects without
                // [[ErrorData]]; only constructed instances carry that slot.
                let prototype = as_id(self.object(ObjectKind::Ordinary, Some(parent))?);
                self.hidden(prototype, "name", JsValue::string(name))?;
                self.hidden(prototype, "message", JsValue::string(""))?;
                self.hidden(prototype, "constructor", builtin.clone())?;
                self.hidden(
                    as_id(builtin.clone()),
                    "prototype",
                    JsValue::Object(prototype),
                )?;
                if name == "Error" {
                    self.method(prototype, "toString", "Error.prototype.toString")?;
                }
                if name != "Error" {
                    // Every other error constructor inherits from %Error%.
                    let JsValue::Object(error_constructor) = self.get_global("Error") else {
                        return Err(JsError::Verification("missing Error intrinsic".into()));
                    };
                    self.get_object_mut(as_id(builtin.clone()))?.prototype =
                        Some(error_constructor);
                }
                self.error_prototypes.insert(name.into(), prototype);
            }
            self.define_global(name, builtin);
        }
        for (prototype, methods, prefix) in [
            (
                self.object_prototype,
                &[
                    "toString",
                    "toLocaleString",
                    "valueOf",
                    "hasOwnProperty",
                    "propertyIsEnumerable",
                    "isPrototypeOf",
                ][..],
                "Object.prototype",
            ),
            (
                self.function_prototype,
                &["call", "apply", "bind", "toString"][..],
                "Function.prototype",
            ),
            (
                self.array_prototype,
                &[
                    "at",
                    "copyWithin",
                    "fill",
                    "find",
                    "findIndex",
                    "findLast",
                    "findLastIndex",
                    "toLocaleString",
                    "toReversed",
                    "toSorted",
                    "toSpliced",
                    "with",
                    "flat",
                    "flatMap",
                    "push",
                    "pop",
                    "shift",
                    "unshift",
                    "join",
                    "toString",
                    "slice",
                    "splice",
                    "concat",
                    "indexOf",
                    "lastIndexOf",
                    "includes",
                    "reverse",
                    "forEach",
                    "map",
                    "filter",
                    "every",
                    "some",
                    "reduce",
                    "reduceRight",
                    "sort",
                ][..],
                "Array.prototype",
            ),
            (
                self.string_prototype,
                &[
                    "toString",
                    "valueOf",
                    "charAt",
                    "charCodeAt",
                    "codePointAt",
                    "indexOf",
                    "lastIndexOf",
                    "substring",
                    "substr",
                    "slice",
                    "split",
                    "toLowerCase",
                    "toUpperCase",
                    "trim",
                    "trimStart",
                    "trimEnd",
                    "concat",
                    "startsWith",
                    "endsWith",
                    "includes",
                    "repeat",
                    "replace",
                    "replaceAll",
                    "padStart",
                    "padEnd",
                    "match",
                    "search",
                    "at",
                    "isWellFormed",
                    "toWellFormed",
                    "toLocaleLowerCase",
                    "toLocaleUpperCase",
                    "localeCompare",
                    "normalize",
                ][..],
                "String.prototype",
            ),
            (
                self.number_prototype,
                &[
                    "toString",
                    "valueOf",
                    "toFixed",
                    "toExponential",
                    "toPrecision",
                    "toLocaleString",
                ][..],
                "Number.prototype",
            ),
            (
                self.boolean_prototype,
                &["toString", "valueOf"][..],
                "Boolean.prototype",
            ),
            (
                self.date_prototype,
                &[
                    "getTime",
                    "valueOf",
                    "toString",
                    "toDateString",
                    "toTimeString",
                    "toLocaleString",
                    "toLocaleDateString",
                    "toLocaleTimeString",
                    "toISOString",
                    "getFullYear",
                    "getUTCFullYear",
                    "getMonth",
                    "getUTCMonth",
                    "getDate",
                    "getUTCDate",
                    "getDay",
                    "getUTCDay",
                    "getHours",
                    "getUTCHours",
                    "getMinutes",
                    "getUTCMinutes",
                    "getSeconds",
                    "getUTCSeconds",
                    "getMilliseconds",
                    "getUTCMilliseconds",
                    "getTimezoneOffset",
                    "getYear",
                    "setTime",
                    "setFullYear",
                    "setUTCFullYear",
                    "setMonth",
                    "setUTCMonth",
                    "setDate",
                    "setUTCDate",
                    "setHours",
                    "setUTCHours",
                    "setMinutes",
                    "setUTCMinutes",
                    "setSeconds",
                    "setUTCSeconds",
                    "setMilliseconds",
                    "setUTCMilliseconds",
                    "setYear",
                ][..],
                "Date.prototype",
            ),
            (
                self.regex_prototype,
                &["exec", "test", "toString", "compile"][..],
                "RegExp.prototype",
            ),
        ] {
            for method in methods {
                self.method(prototype, method, &format!("{prefix}.{method}"))?;
            }
        }
        for (constructor, methods) in [
            (
                "Object",
                &[
                    "keys",
                    "entries",
                    "values",
                    "assign",
                    "is",
                    "hasOwn",
                    "fromEntries",
                    "getOwnPropertyDescriptors",
                    "getOwnPropertyNames",
                    "getPrototypeOf",
                    "setPrototypeOf",
                    "create",
                    "defineProperty",
                    "defineProperties",
                    "getOwnPropertyDescriptor",
                    "preventExtensions",
                    "isExtensible",
                    "freeze",
                    "seal",
                    "isFrozen",
                    "isSealed",
                    "groupBy",
                ][..],
            ),
            ("Array", &["isArray", "from", "of"][..]),
            ("String", &["fromCharCode", "fromCodePoint", "raw"][..]),
            (
                "Number",
                &["isNaN", "isFinite", "isInteger", "isSafeInteger"][..],
            ),
            ("Date", &["now", "UTC", "parse"][..]),
            ("RegExp", &["escape"][..]),
        ] {
            let id = as_id(self.get_global(constructor));
            for method in methods {
                self.method(id, method, &format!("{constructor}.{method}"))?;
            }
        }
        let math = self.object(ObjectKind::Ordinary, Some(self.object_prototype))?;
        let math_id = as_id(math.clone());
        for name in [
            "abs", "floor", "ceil", "round", "trunc", "sqrt", "pow", "min", "max", "random", "sin",
            "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "log", "log10", "sign", "acosh",
            "asinh", "atanh", "cbrt", "clz32", "cosh", "expm1", "f16round", "fround", "hypot",
            "imul", "log1p", "log2", "sinh", "tanh",
        ] {
            self.method(math_id, name, &format!("Math.{name}"))?;
        }
        for (name, value) in [
            ("PI", std::f64::consts::PI),
            ("E", std::f64::consts::E),
            ("LN2", std::f64::consts::LN_2),
            ("LN10", std::f64::consts::LN_10),
            ("SQRT2", std::f64::consts::SQRT_2),
        ] {
            self.hidden(math_id, name, JsValue::Number(value))?;
        }
        self.define_global("Math", math);
        self.install_json()?;
        self.install_legacy_builtins()?;
        self.install_object_legacy()?;
        self.install_html_strings()?;
        self.install_content_prototype_accessors()?;
        self.initialize_regexp_properties()?;
        self.initialize_number_parsers()?;
        self.initialize_binary_data()?;
        self.initialize_typed_arrays()?;
        self.initialize_atomics()?;
        self.finish_intrinsic_metadata()?;
        self.initialize_symbols()?;
        self.initialize_symbol_protocols()?;
        self.initialize_iterators()?;
        self.initialize_iterator_helpers()?;
        self.initialize_collections()?;
        self.initialize_weak_collections()?;
        self.initialize_weak_refs()?;
        self.initialize_proxy()?;
        self.initialize_regexp_protocol()?;
        self.initialize_generators()?;
        self.initialize_promises()?;
        self.initialize_async_generators()?;
        self.initialize_array_species()?;
        self.initialize_array_unscopables()?;
        self.collect();
        Ok(())
    }
    fn call_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if Self::is_weak_collection_builtin(name) {
            return self.call_weak_collection_builtin(name, this, args, destination, host);
        }
        if Self::is_weak_ref_builtin(name) {
            return self.call_weak_ref_builtin(name, this, args);
        }
        if Self::is_proxy_builtin(name) {
            return self.call_proxy_builtin(name, this, args, destination, construct, host);
        }
        if self.proxies_exist()
            && let Some(result) = self.proxy_builtin(name, &this, &args, destination, host)?
        {
            return Ok(result);
        }
        if modules::is_module_builtin(name) {
            return self.call_module_builtin(name, &this, &args, destination, host);
        }
        if shared_buffers::is_shared_builtin(name) {
            return self.call_shared_builtin(name, &this, &args, destination, host);
        }
        if realms::is_realm_builtin(name) {
            return self.call_realm_builtin(name, &args, destination, host);
        }
        if Self::is_number_arguments_builtin(name) {
            return self.call_number_arguments_builtin(name, this, args, destination, host);
        }
        if let Some(result) =
            self.convert_number_arguments(name, &this, &args, destination, host)?
        {
            return Ok(result);
        }
        if Self::is_regexp_protocol_builtin(name)
            && let Some(result) =
                self.call_regexp_protocol(name, &this, &args, destination, host)?
        {
            return Ok(result);
        }
        if matches!(
            name,
            "Map.prototype.clear"
                | "Map.prototype.delete"
                | "Map.prototype.entries"
                | "Map.prototype.forEach"
                | "Map.prototype.get"
                | "Map.prototype.has"
                | "Map.prototype.keys"
                | "Map.prototype.set"
                | "Map.prototype.values"
                | "get Map.prototype.size"
                | "get Map[Symbol.species]"
                | "Map.groupBy"
                | "Object.groupBy"
                | "Set.prototype.add"
                | "Set.prototype.clear"
                | "Set.prototype.delete"
                | "Set.prototype.entries"
                | "Set.prototype.forEach"
                | "Set.prototype.has"
                | "Set.prototype.keys"
                | "Set.prototype.values"
                | "get Set.prototype.size"
                | "get Set[Symbol.species]"
                | "Set.prototype.union"
                | "Set.prototype.intersection"
                | "Set.prototype.difference"
                | "Set.prototype.symmetricDifference"
                | "Set.prototype.isSubsetOf"
                | "Set.prototype.isSupersetOf"
                | "Set.prototype.isDisjointFrom"
                | "MapIterator.prototype.next"
                | "SetIterator.prototype.next"
                | "[[collection]]"
        ) {
            return self.call_collection_builtin(name, this, args, destination, host);
        }
        if matches!(
            name,
            "Iterator.from"
                | "Iterator.prototype.map"
                | "Iterator.prototype.filter"
                | "Iterator.prototype.take"
                | "Iterator.prototype.drop"
                | "Iterator.prototype.flatMap"
                | "Iterator.prototype.reduce"
                | "Iterator.prototype.toArray"
                | "Iterator.prototype.forEach"
                | "Iterator.prototype.some"
                | "Iterator.prototype.every"
                | "Iterator.prototype.find"
                | "IteratorHelper.prototype.next"
                | "IteratorHelper.prototype.return"
                | "IteratorWrapper.prototype.next"
                | "IteratorWrapper.prototype.return"
                | "get Iterator.prototype.constructor"
                | "set Iterator.prototype.constructor"
                | "get Iterator.prototype.[Symbol.toStringTag]"
                | "set Iterator.prototype.[Symbol.toStringTag]"
                | "[[iteratorHelper]]"
        ) {
            return self.call_iterator_helper_builtin(name, this, args, destination, None, host);
        }
        if matches!(
            name,
            "AsyncGenerator.prototype.next"
                | "AsyncGenerator.prototype.return"
                | "AsyncGenerator.prototype.throw"
                | "[[asyncGenerator]]"
        ) {
            return self.call_async_generator_builtin(name, this, args, destination, host);
        }
        if matches!(
            name,
            "AsyncFromSyncIterator.prototype.next"
                | "AsyncFromSyncIterator.prototype.return"
                | "AsyncFromSyncIterator.prototype.throw"
                | "[[asyncIterator]]"
                | "[[asyncIterator.self]]"
        ) {
            return self.call_async_iterator_builtin(name, this, args, destination, host);
        }
        if matches!(
            name,
            "Generator.prototype.next" | "Generator.prototype.throw" | "Generator.prototype.return"
        ) {
            return self.call_generator_builtin(name, this, args, destination, host);
        }
        if matches!(
            name,
            "Promise.all"
                | "Promise.allSettled"
                | "Promise.any"
                | "Promise.race"
                | "Promise.prototype.finally"
                | "[[promiseCombinator]]"
        ) {
            return self.call_promise_combinator_builtin(name, this, args, destination, host);
        }
        if matches!(
            name,
            "Promise.resolve"
                | "Promise.reject"
                | "Promise.try"
                | "Promise.withResolvers"
                | "Promise.prototype.then"
                | "Promise.prototype.catch"
                | "get Promise[Symbol.species]"
                | "[[promise]]"
        ) {
            return self.call_promise_builtin(name, this, args, destination, host);
        }
        if self.needs_bigint_string_coercion(name, &this, &args)? {
            return self.call_bigint_string_coercion(name, this, args, destination, host);
        }
        if matches!(name, "Reflect.get" | "Reflect.set" | "[[Reflect.property]]") {
            return self.call_reflect_property(name, args, destination, host);
        }
        if name == "Reflect.construct" {
            return self.call_reflect_construct(args, destination, host);
        }
        if name == "[[reflectConstruct]]" {
            return self.call_reflect_construct_intrinsic(args, destination, host);
        }
        if name.starts_with("[[objectSpread.") {
            return self.call_object_spread_builtin(name, args);
        }
        if name == "[[arrayGeneric]]" {
            return self.call_array_generic_intrinsic(args, destination, host);
        }
        if name == "[[arrayCopy]]" {
            return self.call_array_copy_intrinsic(args, destination, host);
        }
        if matches!(
            name,
            "Array.of"
                | "Object.prototype.toLocaleString"
                | "Array.prototype.at"
                | "Array.prototype.copyWithin"
                | "Array.prototype.fill"
                | "Array.prototype.find"
                | "Array.prototype.findIndex"
                | "Array.prototype.findLast"
                | "Array.prototype.findLastIndex"
                | "Array.prototype.toLocaleString"
        ) {
            return self.call_array_generic(name, this, args, destination, host);
        }
        if matches!(
            name,
            "Array.prototype.toReversed"
                | "Array.prototype.toSorted"
                | "Array.prototype.toSpliced"
                | "Array.prototype.with"
                | "Array.prototype.flat"
                | "Array.prototype.flatMap"
        ) {
            return self.call_array_copying(name, this, args, destination, host);
        }
        if Self::is_array_from_builtin(name) {
            return self.call_array_from_builtin(name, this, args, destination, host);
        }
        if Self::is_iterator_builtin(name) {
            return self.call_iterator_builtin(name, this, args, destination, host);
        }
        if name == "[[bigint]]" {
            return self.call_bigint_operation_builtin(name, this, args, destination, host);
        }
        if Self::is_bigint_builtin(name) {
            return self.call_bigint_builtin(name, this, args, destination, construct, host);
        }
        if name == "[[typedAlgorithms]]" {
            return self.call_typed_algorithm_intrinsic(args, host);
        }
        if name == "[[typedMethods]]" {
            return self.call_typed_method_intrinsic(args, destination, host);
        }
        if matches!(name, "TypedArray.from" | "TypedArray.of") {
            return self.call_typed_static(name, this, args, destination, host);
        }
        if matches!(
            name,
            "TypedArray.prototype.at"
                | "TypedArray.prototype.copyWithin"
                | "TypedArray.prototype.every"
                | "TypedArray.prototype.fill"
                | "TypedArray.prototype.filter"
                | "TypedArray.prototype.find"
                | "TypedArray.prototype.findIndex"
                | "TypedArray.prototype.findLast"
                | "TypedArray.prototype.findLastIndex"
                | "TypedArray.prototype.forEach"
                | "TypedArray.prototype.includes"
                | "TypedArray.prototype.indexOf"
                | "TypedArray.prototype.join"
                | "TypedArray.prototype.lastIndexOf"
                | "TypedArray.prototype.map"
                | "TypedArray.prototype.reduce"
                | "TypedArray.prototype.reduceRight"
                | "TypedArray.prototype.reverse"
                | "TypedArray.prototype.set"
                | "TypedArray.prototype.slice"
                | "TypedArray.prototype.some"
                | "TypedArray.prototype.sort"
                | "TypedArray.prototype.subarray"
                | "TypedArray.prototype.toLocaleString"
                | "TypedArray.prototype.toReversed"
                | "TypedArray.prototype.toSorted"
                | "TypedArray.prototype.with"
        ) {
            return self.call_typed_method(name, this, args, destination, host);
        }
        if Self::is_math_builtin(name) {
            return self.call_math_builtin(name, args, destination, host);
        }
        if Self::is_symbol_builtin(name) {
            return self.call_symbol_builtin(name, this, args, destination, construct, host);
        }
        if name == "Date.prototype.[Symbol.toPrimitive]" {
            return self.call_date_primitive(this, args, destination, host);
        }
        if name == "Object.prototype.toString" {
            return self.object_to_string(this, destination, host);
        }
        if matches!(
            name,
            "Object.prototype.hasOwnProperty" | "Object.prototype.propertyIsEnumerable"
        ) && args
            .first()
            .is_some_and(|value| is_object(value) || matches!(value, JsValue::BigInt(_)))
        {
            return self.property_builtin_conversion(name, this, args, destination, host);
        }
        if Self::is_dynamic_function_builtin(name) {
            return self.call_dynamic_function_builtin(name, args, host);
        }
        if Self::is_date_setter_builtin(name) {
            return self.call_date_setter_builtin(name, this, args, destination, host);
        }
        if Self::is_html_string_builtin(name) {
            return self.call_html_string_builtin(name, this, args, destination, host);
        }
        if Self::is_regexp_compile_builtin(name) {
            return self.call_regexp_compile_builtin(name, this, args, destination, host);
        }
        if Self::is_legacy_builtin(name) {
            return self.call_legacy_builtin(name, this, args, destination, host);
        }
        if Self::is_object_legacy_builtin(name) {
            return self.call_object_legacy_builtin(name, this, args, destination, host);
        }
        if Self::is_json_builtin(name) {
            return self.call_json_builtin(name, this, args, destination, host);
        }
        if Self::is_descriptor_builtin(name) {
            return self.call_descriptor_builtin(name, args, destination, host);
        }
        if Self::is_array_algorithm(name) {
            return self.call_array_algorithm(name, this, args, destination, construct, host);
        }
        if Self::is_content_builtin(name) {
            return self.call_content_builtin(name, this, args, destination, construct, host);
        }
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        if (name == "String" || (!construct && name == "Number")) && is_object(&arg(0)) {
            let converter = self.primitive_function()?;
            let function = self.coercion_function(
                None,
                Some(JsUnaryOp::NumberConvert),
                name == "String",
                construct,
            )?;
            // Capture an intrinsic boxer rather than reading the mutable Object
            // global after guest conversion code has run.
            let boxer = if construct {
                self.builtin("Object")?
            } else {
                JsValue::Undefined
            };
            return self.invoke(
                function,
                JsValue::Undefined,
                vec![
                    arg(0),
                    JsValue::Undefined,
                    converter,
                    JsValue::string(if name == "String" { "string" } else { "number" }),
                    boxer,
                ],
                destination,
                false,
                host,
            );
        }
        if name == "String"
            && let JsValue::BigInt(value) = arg(0)
        {
            return self.bigint_operation(
                BigIntRequest::Format { value, radix: 10 },
                destination,
                host,
            );
        }
        let value = match name {
            "Int8Array" | "Uint8Array" | "Uint8ClampedArray" | "Int16Array" | "Uint16Array"
            | "Int32Array" | "Uint32Array" | "Float16Array" | "Float32Array" | "Float64Array"
            | "BigInt64Array" | "BigUint64Array" => {
                return Err(JsException::type_error("typed-array constructor requires new").into());
            }
            "TypedArray"
            | "TypedArray.get [Symbol.species]"
            | "TypedArray.prototype.get buffer"
            | "TypedArray.prototype.get byteLength"
            | "TypedArray.prototype.get byteOffset"
            | "TypedArray.prototype.get length"
            | "TypedArray.prototype.get [Symbol.toStringTag]"
            | "[[typedArray]]" => {
                return self.call_typed_builtin(name, this, args, destination, host);
            }
            "[[binaryData]]"
            | "test262.detachArrayBuffer"
            | "ArrayBuffer.get [Symbol.species]"
            | "ArrayBuffer.isView"
            | "ArrayBuffer.prototype.get byteLength"
            | "ArrayBuffer.prototype.get maxByteLength"
            | "ArrayBuffer.prototype.get resizable"
            | "ArrayBuffer.prototype.get detached"
            | "ArrayBuffer.prototype.slice"
            | "ArrayBuffer.prototype.resize"
            | "ArrayBuffer.prototype.transfer"
            | "ArrayBuffer.prototype.transferToFixedLength"
            | "DataView.prototype.get buffer"
            | "DataView.prototype.get byteLength"
            | "DataView.prototype.get byteOffset"
            | "DataView.prototype.getInt8"
            | "DataView.prototype.getUint8"
            | "DataView.prototype.getInt16"
            | "DataView.prototype.getUint16"
            | "DataView.prototype.getBigInt64"
            | "DataView.prototype.getBigUint64"
            | "DataView.prototype.setBigInt64"
            | "DataView.prototype.setBigUint64"
            | "DataView.prototype.getInt32"
            | "DataView.prototype.getUint32"
            | "DataView.prototype.getFloat16"
            | "DataView.prototype.getFloat32"
            | "DataView.prototype.getFloat64"
            | "DataView.prototype.setInt8"
            | "DataView.prototype.setUint8"
            | "DataView.prototype.setInt16"
            | "DataView.prototype.setUint16"
            | "DataView.prototype.setInt32"
            | "DataView.prototype.setUint32"
            | "DataView.prototype.setFloat16"
            | "DataView.prototype.setFloat32"
            | "DataView.prototype.setFloat64" => {
                return self.call_binary_builtin(name, this, args, destination, host);
            }
            "Function.prototype.empty" => JsValue::Undefined,
            "ThrowTypeError" => {
                return Err(JsException::type_error("restricted arguments property").into());
            }
            "Function.prototype.call" => {
                let values = self.copy_arguments(args.get(1..).unwrap_or_default())?;
                return self.invoke(this, arg(0), values, destination, false, host);
            }
            "Function.prototype.apply" => {
                return self.call_array_like(name, this, args, destination, host);
            }
            "Array.get [Symbol.species]" => this,
            "[[arraySpecies]]" => {
                return self.call_array_species_intrinsic(args, destination, host);
            }
            "[[arrayLike]]" => {
                return self.call_array_like_intrinsic(args, destination, host);
            }
            "Function.prototype.bind" => {
                return self.call_function_bind(this, args, destination, host);
            }
            "[[functionBind.length]]" | "[[functionBind.name]]" => {
                return self.call_function_bind_metadata(name, args);
            }
            "[[classElements]]" => return self.call_class_elements(args, destination, host),
            "Function.prototype.toString" => {
                if !self.is_callable(&this) {
                    return Err(JsException::type_error("receiver is not callable").into());
                }
                // Guest functions report the exact text that defined them.
                // Built-ins and programs assembled without source text use
                // the NativeFunction form instead.
                let retained = match &this {
                    JsValue::Object(id) => match &self.get_object(*id)?.kind {
                        ObjectKind::Function {
                            program, function, ..
                        } => self.programs[*program as usize]
                            .source
                            .as_ref()
                            .and_then(|source| {
                                let (start, end) = (*source.spans.get(*function as usize)?)?;
                                let text = source.text.get(start as usize..end as usize)?;
                                Some((text.to_owned(), source.lone_surrogates))
                            }),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((text, lone_surrogates)) = retained {
                    self.charge(1 + text.len() as u64 / 64)?;
                    self.charge_bytes(text.len() * 2)?;
                    if lone_surrogates {
                        // Each placeholder code point is one unpaired
                        // surrogate of the code units that were compiled.
                        let mut units = Vec::with_capacity(text.len());
                        for ch in text.chars() {
                            match (ch as u32).checked_sub(0xf_0000) {
                                Some(unit @ 0xd800..=0xdfff) => units.push(unit as u16),
                                _ => units.extend_from_slice(ch.encode_utf16(&mut [0; 2])),
                            }
                        }
                        JsValue::utf16(units)
                    } else {
                        JsValue::string(&text)
                    }
                } else {
                    JsValue::string("function () { [native code] }")
                }
            }
            "Object.is"
            | "Object.hasOwn"
            | "Object.fromEntries"
            | "Object.getOwnPropertyDescriptors"
            | "[[objectUtility.hasOwn]]"
            | "[[objectUtility.entry]]"
            | "[[objectUtility.define]]"
            | "[[objectUtility.descriptor]]" => {
                return self.call_object_utility(name, args, destination, host);
            }
            "Object" => {
                if matches!(arg(0), JsValue::Undefined | JsValue::Null) {
                    self.ordinary()?
                } else {
                    self.box_value(arg(0))?
                }
            }
            "Array" => {
                if args.len() == 1 {
                    if let JsValue::Number(length) = arg(0) {
                        if !length.is_finite()
                            || length < 0.0
                            || length > f64::from(u32::MAX)
                            || length.fract() != 0.0
                        {
                            return Err(
                                JsException::new("RangeError", "invalid array length").into()
                            );
                        }
                        self.object(ObjectKind::Array(length as u32), Some(self.array_prototype))?
                    } else {
                        self.fresh_array_values(args.into_iter().map(Some))?
                    }
                } else {
                    self.fresh_array_values(args.into_iter().map(Some))?
                }
            }
            "String" => {
                let value = if args.is_empty() {
                    JsValue::utf16(Vec::new())
                } else if let JsValue::Symbol(symbol) = arg(0)
                    && !construct
                {
                    self.symbol_descriptive_string(&symbol)?
                } else {
                    JsValue::utf16(self.coerce_units(&arg(0))?)
                };
                if construct {
                    self.box_value(value)?
                } else {
                    value
                }
            }
            "Number" => {
                let value = JsValue::Number(if args.is_empty() {
                    0.0
                } else if let JsValue::BigInt(value) = arg(0) {
                    self.bigint_to_number(&value)?
                } else {
                    self.number_value(&arg(0))?
                });
                if construct {
                    self.box_value(value)?
                } else {
                    value
                }
            }
            "Boolean" => {
                let value = JsValue::Boolean(arg(0).is_truthy());
                if construct {
                    self.box_value(value)?
                } else {
                    value
                }
            }
            "RegExp.prototype.exec" | "RegExp.prototype.test" => {
                let text = self.coerce_units(&arg(0))?;
                let matched = self.regex_exec(&this, &text)?;
                if name.ends_with("test") {
                    JsValue::Boolean(matched.is_some())
                } else {
                    self.match_array(matched, &text, &this)?
                }
            }
            "RegExp.prototype.toString"
            | "RegExp.prototype.get source"
            | "RegExp.prototype.get flags"
            | "RegExp.prototype.get global"
            | "RegExp.prototype.get ignoreCase"
            | "RegExp.prototype.get multiline"
            | "RegExp.prototype.get sticky"
            | "RegExp.prototype.get dotAll"
            | "RegExp.prototype.get hasIndices"
            | "RegExp.prototype.get unicode"
            | "RegExp.prototype.get unicodeSets"
            | "[[regexp.toStringJoin]]" => {
                return self.call_regexp_property(name, this, args, destination, host);
            }
            "encodeURI" | "encodeURIComponent" | "decodeURI" | "decodeURIComponent" => {
                let text = self.coerce_units(&arg(0))?;
                self.charge_category(text.len() as u64, ChargeKind::String)?;
                if matches!(name, "decodeURI" | "decodeURIComponent") && !text.contains(&37) {
                    JsValue::String(text)
                } else {
                    JsValue::utf16(uri_transform(&text, name)?)
                }
            }
            "Date" => {
                // Construction is handled by the resumable newTarget path; a
                // plain call ignores its arguments and formats the current time.
                let text = super::date::local(now_millis(), super::date::LocalPart::Both)?;
                self.charge_bytes(text.len() * 2)?;
                JsValue::string(text)
            }
            "Date.now" => JsValue::Number(now_millis()),
            "Date.UTC" => {
                let parts = args
                    .iter()
                    .take(7)
                    .map(|value| self.number_value(value))
                    .collect::<Result<Vec<_>, _>>()?;
                JsValue::Number(super::date::construct(&parts, false)?)
            }
            "Date.parse" => {
                let text = self.coerce_units(&arg(0))?;
                self.charge_category(text.len() as u64, ChargeKind::String)?;
                JsValue::Number(super::date::parse(&String::from_utf16_lossy(&text))?)
            }
            "Date.prototype.toISOString" => {
                let JsValue::Object(id) = this else {
                    return Err(JsException::type_error("Date receiver required").into());
                };
                let ObjectKind::Date(value) = self.get_object(id)?.kind else {
                    return Err(JsException::type_error("Date receiver required").into());
                };
                JsValue::string(super::date::iso(value)?)
            }
            "Date.prototype.toString"
            | "Date.prototype.toDateString"
            | "Date.prototype.toTimeString"
            | "Date.prototype.toLocaleString"
            | "Date.prototype.toLocaleDateString"
            | "Date.prototype.toLocaleTimeString" => {
                let JsValue::Object(id) = this else {
                    return Err(JsException::type_error("Date receiver required").into());
                };
                let ObjectKind::Date(value) = self.get_object(id)?.kind else {
                    return Err(JsException::type_error("Date receiver required").into());
                };
                // Without locale data the locale forms are the default forms.
                let part = if name.ends_with("DateString") {
                    super::date::LocalPart::Date
                } else if name.ends_with("TimeString") {
                    super::date::LocalPart::Time
                } else {
                    super::date::LocalPart::Both
                };
                let text = super::date::local(value, part)?;
                self.charge_bytes(text.len() * 2)?;
                JsValue::string(text)
            }
            "Date.prototype.getTime" | "Date.prototype.valueOf" => {
                if let JsValue::Object(id) = this {
                    if let ObjectKind::Date(value) = self.get_object(id)?.kind {
                        JsValue::Number(value)
                    } else {
                        return Err(JsException::type_error("Date method receiver").into());
                    }
                } else {
                    return Err(JsException::type_error("Date method receiver").into());
                }
            }
            method if method.starts_with("Date.prototype.get") => {
                let JsValue::Object(id) = this else {
                    return Err(JsException::type_error("Date method receiver").into());
                };
                let ObjectKind::Date(value) = self.get_object(id)?.kind else {
                    return Err(JsException::type_error("Date method receiver").into());
                };
                let field = method.strip_prefix("Date.prototype.").expect("Date method");
                JsValue::Number(super::date::get(value, field)?)
            }
            "isNaN" => JsValue::Boolean(self.number_value(&arg(0))?.is_nan()),
            "isFinite" => JsValue::Boolean(self.number_value(&arg(0))?.is_finite()),
            "Number.isNaN" => JsValue::Boolean(matches!(arg(0),JsValue::Number(n) if n.is_nan())),
            "Number.isFinite" => {
                JsValue::Boolean(matches!(arg(0),JsValue::Number(n) if n.is_finite()))
            }
            "Number.isInteger" => JsValue::Boolean(
                matches!(arg(0),JsValue::Number(n) if n.is_finite() && n.fract()==0.0),
            ),
            "Number.isSafeInteger" => JsValue::Boolean(
                matches!(arg(0), JsValue::Number(n) if n.is_finite() && n.fract() == 0.0 && n.abs() <= number_builtins::MAX_SAFE_INTEGER),
            ),
            "parseInt" | "parseFloat" | "[[number.parseInt]]" | "[[number.parseFloat]]" => {
                return self.call_number_parser(name, args, destination, host);
            }
            "eval" => {
                let JsValue::String(source) = arg(0) else {
                    return Ok(InvocationResult::Value(arg(0)));
                };
                self.charge(source.len() as u64)?;
                let result = host.compile_eval(&source, "<eval>", false);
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
                    FrameKind::Eval {
                        variable: self.global_env,
                    },
                )?;
                return Ok(InvocationResult::Frame);
            }
            "queueMicrotask" => {
                if !self.is_callable(&arg(0)) {
                    return Err(
                        JsException::type_error("microtask callback is not callable").into(),
                    );
                }
                self.enqueue_microtask(arg(0), JsValue::Undefined, Vec::new())?;
                JsValue::Undefined
            }
            "Error.prototype.toString" => {
                if !is_object(&this) {
                    return Err(JsException::type_error("Error receiver is not an object").into());
                }
                let name = self.get(&this, &pkey("name"), host)?;
                let message = self.get(&this, &pkey("message"), host)?;
                let mut name = if matches!(name, JsValue::Undefined) {
                    key("Error")
                } else {
                    self.coerce_string_key(&name)?
                };
                let message = if matches!(message, JsValue::Undefined) {
                    Vec::new()
                } else {
                    self.coerce_string_key(&message)?
                };
                if name.is_empty() {
                    JsValue::utf16(message)
                } else {
                    if !message.is_empty() {
                        name.extend(key(": "));
                        name.extend(message);
                    }
                    JsValue::utf16(name)
                }
            }
            "Object.prototype.valueOf" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to object",
                    )
                    .into());
                }
                self.box_value(this)?
            }
            "Object.prototype.hasOwnProperty" | "Object.prototype.propertyIsEnumerable" => {
                let property = self.coerce_property_key(&arg(0))?;
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to object",
                    )
                    .into());
                }
                let found = match &this {
                    JsValue::Object(id) => self
                        .own_descriptor(*id, &property)?
                        .is_some_and(|p| name.ends_with("hasOwnProperty") || p.enumerable),
                    JsValue::HostObject(id) => {
                        let result = host.own_keys(*id);
                        self.finish_host(host, result)?.contains(&property)
                    }
                    JsValue::String(text) => {
                        property_index(&property).is_some_and(|i| (i as usize) < text.len())
                            || property == key("length") && name.ends_with("hasOwnProperty")
                    }
                    _ => false,
                };
                JsValue::Boolean(found)
            }
            "Object.prototype.isPrototypeOf" => {
                let mut current = if let JsValue::Object(id) = arg(0) {
                    // The receiver is only converted for an object argument.
                    if matches!(this, JsValue::Null | JsValue::Undefined) {
                        return Err(JsException::type_error(
                            "cannot convert null or undefined to object",
                        )
                        .into());
                    }
                    self.get_object(id)?.prototype
                } else {
                    None
                };
                let mut found = false;
                for _ in 0..128 {
                    let Some(id) = current else { break };
                    if this == JsValue::Object(id) {
                        found = true;
                        break;
                    }
                    current = self.get_object(id)?.prototype;
                }
                JsValue::Boolean(found)
            }
            "Reflect.apply"
            | "Reflect.deleteProperty"
            | "Reflect.getOwnPropertyDescriptor"
            | "Object.getOwnPropertyDescriptor"
            | "Reflect.getPrototypeOf"
            | "Reflect.has"
            | "Reflect.isExtensible"
            | "Reflect.preventExtensions"
            | "Reflect.setPrototypeOf"
            | "[[reflectOperations]]" => {
                return self.call_reflect_operation(name, args, destination, host);
            }
            "Object.getOwnPropertySymbols" | "Reflect.ownKeys" => {
                self.symbol_own_keys(name, arg(0), host)?
            }
            "Object.keys" | "Object.getOwnPropertyNames" => {
                if matches!(arg(0), JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to object",
                    )
                    .into());
                }
                // A String primitive has the own keys of its wrapper,
                // which include the non-enumerable "length".
                let target = if name.ends_with("getOwnPropertyNames")
                    && matches!(arg(0), JsValue::String(_))
                {
                    self.box_value(arg(0))?
                } else {
                    arg(0)
                };
                let keys = if name.ends_with("getOwnPropertyNames")
                    && let JsValue::Object(id) = target
                {
                    self.own_keys(id)?
                        .into_iter()
                        .filter_map(|(key, _)| match key {
                            Key::String(text) => Some(text),
                            Key::Symbol(_) => None,
                        })
                        .collect()
                } else {
                    self.keys(&arg(0), false, host)?
                };
                self.content_array(keys.into_iter().map(|k| Some(JsValue::utf16(k))).collect())?
            }
            "Object.getPrototypeOf" => {
                let value = self.box_value(arg(0))?;
                if let JsValue::Object(id) = value {
                    self.get_object(id)?
                        .prototype
                        .map_or(JsValue::Null, JsValue::Object)
                } else {
                    return Err(JsException::type_error("object required").into());
                }
            }
            "Object.setPrototypeOf" => self.content_set_prototype(arg(0), arg(1))?,
            "Object.preventExtensions" | "Object.freeze" | "Object.seal" => {
                if let JsValue::Object(id) = arg(0) {
                    self.typed_integrity(id, name)?;
                    if name == "Object.freeze"
                        && let ObjectKind::Arguments {
                            environment,
                            mapped,
                        } = &self.get_object(id)?.kind
                    {
                        let environment = *environment;
                        let mapped = mapped.clone();
                        for (index, binding) in mapped {
                            let value = self
                                .name(environment, &binding)
                                .unwrap_or(JsValue::Undefined);
                            self.own_set(id, key(&index.to_string()), value)?;
                        }
                        if let ObjectKind::Arguments { mapped, .. } =
                            &mut self.get_object_mut(id)?.kind
                        {
                            mapped.clear();
                        }
                    }
                    let object = self.get_object_mut(id)?;
                    object.extensible = false;
                    if name != "Object.preventExtensions" {
                        for property in &mut object.properties {
                            property.configurable = false;
                            if name == "Object.freeze" {
                                property.writable = false;
                            }
                        }
                    }
                }
                arg(0)
            }
            "Object.isExtensible" | "Object.isFrozen" | "Object.isSealed" => {
                JsValue::Boolean(if let JsValue::Object(id) = arg(0) {
                    if let Some(result) = self.typed_integrity(id, name)? {
                        return Ok(InvocationResult::Value(JsValue::Boolean(result)));
                    }
                    let object = self.get_object(id)?;
                    match name {
                        "Object.isExtensible" => object.extensible,
                        "Object.isFrozen" => {
                            !object.extensible
                                && object
                                    .properties
                                    .iter()
                                    .all(|p| !p.configurable && !p.writable)
                        }
                        _ => {
                            !object.extensible && object.properties.iter().all(|p| !p.configurable)
                        }
                    }
                } else {
                    name != "Object.isExtensible"
                })
            }
            "Array.isArray" => JsValue::Boolean(if let JsValue::Object(id) = arg(0) {
                matches!(self.get_object(id)?.kind, ObjectKind::Array(_))
            } else {
                false
            }),
            "String.fromCharCode" => {
                let text = args
                    .iter()
                    .map(|a| self.number_value(a).map(|v| to_i32(v) as u16))
                    .collect::<Result<Vec<_>, _>>()?;
                JsValue::utf16(text)
            }
            "String.raw" => return self.call_string_raw(args, destination, host),
            "RegExp.escape" => {
                let JsValue::String(text) = arg(0) else {
                    return Err(JsException::type_error("RegExp.escape requires a string").into());
                };
                self.charge_category(text.len() as u64, ChargeKind::String)?;
                let escaped = regexp_escape(&text);
                self.charge_bytes(escaped.len() * 2)?;
                JsValue::utf16(escaped)
            }
            "String.fromCodePoint" => {
                let mut text = Vec::new();
                for arg in &args {
                    let number = self.number_value(arg)?;
                    if !number.is_finite()
                        || number < 0.0
                        || number > 0x10ffff as f64
                        || number.fract() != 0.0
                    {
                        return Err(JsException::new("RangeError", "invalid code point").into());
                    }
                    let cp = number as u32;
                    if cp <= 0xffff {
                        text.push(cp as u16)
                    } else {
                        text.push((((cp - 0x10000) >> 10) + 0xd800) as u16);
                        text.push((((cp - 0x10000) & 0x3ff) + 0xdc00) as u16)
                    }
                }
                JsValue::utf16(text)
            }
            _ if name.starts_with("Math.") => self.math(name, &args)?,
            _ if name.starts_with("Array.prototype.") => {
                return self.call_array_like(name, this, args, destination, host);
            }
            "String.prototype.replace" if self.is_callable(&arg(1)) => {
                return self.replace_callback(this, args, destination, host);
            }
            _ if name.starts_with("String.prototype.") => {
                self.string_builtin(name, this, args, host)?
            }
            "Number.prototype.valueOf" | "Boolean.prototype.valueOf" => {
                let value = if let JsValue::Object(id) = &this {
                    match &self.get_object(*id)?.kind {
                        ObjectKind::Boxed(value) => value.clone(),
                        _ => JsValue::Undefined,
                    }
                } else {
                    this
                };
                if (name.starts_with("Number") && matches!(value, JsValue::Number(_)))
                    || (name.starts_with("Boolean") && matches!(value, JsValue::Boolean(_)))
                {
                    value
                } else {
                    return Err(
                        JsException::type_error("incompatible primitive wrapper receiver").into(),
                    );
                }
            }
            "Number.prototype.toLocaleString" => {
                // Edition 16 §21.1.3.4 permits the decimal toString result in a
                // non-ECMA-402 implementation. Reserved locale/options arguments
                // are ignored; no locale or Intl support is claimed.
                let value = self
                    .branded_primitive(&this, "number")?
                    .as_number()
                    .expect("Number brand");
                JsValue::string(number_string(value))
            }
            "Number.prototype.toString" => {
                let value = self
                    .branded_primitive(&this, "number")?
                    .as_number()
                    .expect("Number brand");
                let radix = if matches!(arg(0), JsValue::Undefined) {
                    10
                } else {
                    self.number_value(&arg(0))? as i32
                };
                if !(2..=36).contains(&radix) {
                    return Err(JsException::new("RangeError", "radix must be 2 to 36").into());
                }
                if radix == 10 || !value.is_finite() {
                    JsValue::string(number_string(value))
                } else if value.abs() > 9_007_199_254_740_991.0 || value.fract() != 0.0 {
                    self.charge(1100)?;
                    JsValue::string(number_format::to_radix_string(value, radix as u32))
                } else if value.is_finite() {
                    let negative = value < 0.0;
                    let mut integer = value.abs() as u64;
                    let mut digits = Vec::new();
                    loop {
                        let digit = (integer % radix as u64) as u8;
                        digits.push(if digit < 10 {
                            b'0' + digit
                        } else {
                            b'a' + digit - 10
                        });
                        integer /= radix as u64;
                        if integer == 0 {
                            break;
                        }
                    }
                    if negative {
                        digits.push(b'-')
                    }
                    digits.reverse();
                    let mut fraction = value.abs().fract();
                    if fraction != 0.0 {
                        digits.push(b'.');
                        let max_digits = (54.0 / f64::from(radix).log2()).ceil() as usize;
                        for _ in 0..max_digits {
                            fraction *= f64::from(radix);
                            let digit = fraction.floor() as u8;
                            digits.push(if digit < 10 {
                                b'0' + digit
                            } else {
                                b'a' + digit - 10
                            });
                            fraction -= f64::from(digit);
                            if fraction == 0.0 {
                                break;
                            }
                        }
                    }
                    JsValue::string(String::from_utf8(digits).expect("digits"))
                } else {
                    return Err(
                        JsException::new("RangeError", "unsupported radix conversion").into(),
                    );
                }
            }
            "Number.prototype.toFixed" => {
                let value = self
                    .branded_primitive(&this, "number")?
                    .as_number()
                    .expect("Number brand");
                let digits = if matches!(arg(0), JsValue::Undefined) {
                    0
                } else {
                    self.number_value(&arg(0))? as i32
                };
                if !(0..=100).contains(&digits) {
                    return Err(JsException::new("RangeError", "invalid fraction digits").into());
                }
                if !value.is_finite() || value.abs() >= 1e21 {
                    JsValue::string(number_string(value))
                } else {
                    self.charge(1100)?;
                    JsValue::string(number_format::to_fixed(value, digits as usize))
                }
            }
            "Number.prototype.toExponential" => {
                let value = self
                    .branded_primitive(&this, "number")?
                    .as_number()
                    .expect("Number brand");
                let digits = number_builtins::to_integer_or_infinity(self.number_value(&arg(0))?);
                if !value.is_finite() {
                    JsValue::string(number_string(value))
                } else if !(0.0..=100.0).contains(&digits) {
                    return Err(JsException::new("RangeError", "invalid fraction digits").into());
                } else {
                    self.charge(1100)?;
                    let digits = (!matches!(arg(0), JsValue::Undefined)).then_some(digits as usize);
                    JsValue::string(number_format::to_exponential(value, digits))
                }
            }
            "Number.prototype.toPrecision" => {
                let value = self
                    .branded_primitive(&this, "number")?
                    .as_number()
                    .expect("Number brand");
                if matches!(arg(0), JsValue::Undefined) {
                    JsValue::string(number_string(value))
                } else {
                    let precision =
                        number_builtins::to_integer_or_infinity(self.number_value(&arg(0))?);
                    if !value.is_finite() {
                        JsValue::string(number_string(value))
                    } else if !(1.0..=100.0).contains(&precision) {
                        return Err(JsException::new("RangeError", "invalid precision").into());
                    } else {
                        self.charge(1100)?;
                        JsValue::string(number_format::to_precision(value, precision as usize))
                    }
                }
            }
            "Boolean.prototype.toString" => {
                JsValue::string(if self.branded_primitive(&this, "boolean")?.is_truthy() {
                    "true"
                } else {
                    "false"
                })
            }
            _ => return Err(JsException::type_error(format!("unsupported builtin {name}")).into()),
        };
        self.charge_bytes(value_bytes(&value))?;
        Ok(InvocationResult::Value(value))
    }
    fn define_descriptor(
        &mut self,
        target: JsValue,
        name: Key,
        descriptor: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        if self.define_descriptor_result(target, name, descriptor, host)? {
            Ok(())
        } else {
            Err(JsException::type_error("property definition was rejected").into())
        }
    }

    // Applies an already normalized descriptor; guest descriptor getters and
    // exotic numeric conversions run in descriptors.rs before reaching here.
    fn define_descriptor_result(
        &mut self,
        target: JsValue,
        name: Key,
        descriptor: JsValue,
        host: &mut impl JsHost,
    ) -> Result<bool, Fault> {
        let JsValue::Object(id) = target else {
            return Err(JsException::type_error("descriptor target is not object").into());
        };
        self.descriptor_definition_charge(id, &name)?;
        if !is_object(&descriptor) {
            return Err(JsException::type_error("property descriptor is not object").into());
        }
        let has_value = self.has(&descriptor, &pkey("value"), host)?;
        let has_writable = self.has(&descriptor, &pkey("writable"), host)?;
        let has_get = self.has(&descriptor, &pkey("get"), host)?;
        let has_set = self.has(&descriptor, &pkey("set"), host)?;
        if (has_get || has_set) && (has_value || has_writable) {
            return Err(JsException::type_error("mixed accessor and data descriptor").into());
        }
        let old = self.own_descriptor(id, &name)?;
        if old.is_none() && !self.get_object(id)?.extensible {
            return Ok(false);
        }
        let mut property = old.clone().unwrap_or_else(|| Property {
            key: name.clone(),
            value: JsValue::Undefined,
            getter: None,
            setter: None,
            accessor: has_get || has_set,
            writable: false,
            enumerable: false,
            configurable: false,
        });
        // A configurable descriptor can change kind; stale data or accessors
        // must not survive that transition, including {get: undefined}.
        if (has_get || has_set) && !property.accessor {
            property.accessor = true;
            property.value = JsValue::Undefined;
            property.writable = false;
        } else if (has_value || has_writable) && property.accessor {
            property.accessor = false;
            property.getter = None;
            property.setter = None;
            property.value = JsValue::Undefined;
            property.writable = false;
        }
        if has_value {
            property.value = self.get(&descriptor, &pkey("value"), host)?
        }
        if has_writable {
            property.writable = self.get(&descriptor, &pkey("writable"), host)?.is_truthy()
        }
        for (field, is_get) in [("get", true), ("set", false)] {
            if self.has(&descriptor, &pkey(field), host)? {
                let value = self.get(&descriptor, &pkey(field), host)?;
                let value = if matches!(value, JsValue::Undefined) {
                    None
                } else if self.is_callable(&value) {
                    Some(value)
                } else {
                    return Err(JsException::type_error("accessor must be a function").into());
                };
                if is_get {
                    property.getter = value
                } else {
                    property.setter = value
                }
            }
        }
        if self.has(&descriptor, &pkey("enumerable"), host)? {
            property.enumerable = self
                .get(&descriptor, &pkey("enumerable"), host)?
                .is_truthy()
        }
        if self.has(&descriptor, &pkey("configurable"), host)? {
            property.configurable = self
                .get(&descriptor, &pkey("configurable"), host)?
                .is_truthy()
        }
        let is_array = matches!(self.get_object(id)?.kind, ObjectKind::Array(_));
        let is_array_length = is_array && name == key("length");
        if is_array_length && has_value {
            property.value = JsValue::Number(f64::from(self.array_length_number(&property.value)?));
        }
        if let Some(old) = old
            && !old.configurable
        {
            let incompatible = property.configurable
                || property.enumerable != old.enumerable
                || property.accessor != old.accessor
                || if old.accessor {
                    property.getter != old.getter || property.setter != old.setter
                } else {
                    if !old.writable && !property.writable {
                        self.charge_same_value(&property.value, &old.value)?;
                    }
                    !old.writable && (property.writable || !same_value(&property.value, &old.value))
                };
            if incompatible {
                return Ok(false);
            }
        }
        // Compatible redefinitions of immutable virtual characters need no
        // physical property; their descriptor is derived from the UTF-16 data.
        if self.string_index(id, &name)?.is_some() {
            return Ok(true);
        }
        if is_array_length {
            return self.array_apply_length_result(id, property);
        }
        if is_array && !self.array_index_writable(id, &name, false)? {
            return Ok(false);
        }
        let mapping = if let ObjectKind::Arguments {
            environment,
            mapped,
        } = &self.get_object(id)?.kind
        {
            property_index(&name)
                .and_then(|index| mapped.get(&index))
                .map(|binding| (*environment, binding.clone()))
        } else {
            None
        };
        if let Some((environment, binding)) = &mapping
            && !property.accessor
            && !has_value
        {
            property.value = self
                .name(*environment, binding)
                .unwrap_or(JsValue::Undefined);
        }
        self.charge_bytes(property.key.owned_bytes() + value_bytes(&property.value) + 128)?;
        if let Some((environment, binding)) = mapping {
            if has_value {
                self.set_name(environment, binding.clone(), property.value.clone())?;
            }
            if (has_get || has_set || !property.writable)
                && let ObjectKind::Arguments { mapped, .. } = &mut self.get_object_mut(id)?.kind
                && let Some(index) = property_index(&name)
            {
                mapped.remove(&index);
            }
        }
        let object = self.get_object_mut(id)?;
        if let Some(old) = object.properties.iter_mut().find(|p| p.key == name) {
            *old = property;
        } else {
            object.properties.push(property);
        }
        if let ObjectKind::Array(length) = &mut object.kind
            && let Some(index) = property_index(&name)
        {
            *length = (*length).max(index + 1);
            let value = JsValue::Number(f64::from(*length));
            object
                .properties
                .iter_mut()
                .find(|p| key_is(&p.key, "length"))
                .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))?
                .value = value;
        }
        Ok(true)
    }
    fn array_length(&mut self, value: &JsValue, host: &mut impl JsHost) -> Result<u64, Fault> {
        let length = self.get(value, &pkey("length"), host)?;
        Ok(array_like::to_length(self.number_value(&length)?))
    }
    fn array_values(
        &mut self,
        value: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<Vec<JsValue>, Fault> {
        let logical_length = self.array_length(value, host)?;
        let length = usize::try_from(logical_length)
            .map_err(|_| JsError::Resource("array value storage size exhausted".into()))?;
        let bytes = length
            .checked_mul(std::mem::size_of::<JsValue>())
            .ok_or_else(|| JsError::Resource("array value storage size exhausted".into()))?;
        self.charge(logical_length)?;
        self.charge_bytes(bytes)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|_| JsError::Resource("array value storage allocation failed".into()))?;
        if values.capacity() > length {
            self.charge_bytes(
                (values.capacity() - length)
                    .checked_mul(std::mem::size_of::<JsValue>())
                    .ok_or_else(|| {
                        JsError::Resource("array value storage size exhausted".into())
                    })?,
            )?;
        }
        for index in 0..length {
            values.push(self.get(value, &pkey(&index.to_string()), host)?);
        }
        Ok(values)
    }
    fn math(&mut self, name: &str, args: &[JsValue]) -> ResultValue {
        let a = if matches!(name, "Math.random" | "Math.min" | "Math.max" | "Math.hypot") {
            f64::NAN
        } else {
            self.number_value(args.first().unwrap_or(&JsValue::Undefined))?
        };
        let b = if matches!(name, "Math.pow" | "Math.atan2" | "Math.imul") {
            self.number_value(args.get(1).unwrap_or(&JsValue::Undefined))?
        } else {
            f64::NAN
        };
        let value = match name {
            "Math.abs" => a.abs(),
            "Math.floor" => a.floor(),
            "Math.ceil" => a.ceil(),
            "Math.round" => number_format::round_half_up(a),
            "Math.acosh" => a.acosh(),
            "Math.asinh" => {
                // Keep the sign of zero, which the libm identity loses.
                if a == 0.0 { a } else { a.asinh() }
            }
            "Math.atanh" => a.atanh(),
            "Math.cbrt" => a.cbrt(),
            "Math.clz32" => f64::from((to_i32(a) as u32).leading_zeros()),
            "Math.cosh" => a.cosh(),
            "Math.expm1" => a.exp_m1(),
            "Math.f16round" => binary_data::round_to_half(a),
            "Math.fround" => f64::from(a as f32),
            "Math.imul" => f64::from(to_i32(a).wrapping_mul(to_i32(b))),
            "Math.log1p" => a.ln_1p(),
            "Math.log2" => a.log2(),
            "Math.sinh" => a.sinh(),
            "Math.tanh" => a.tanh(),
            "Math.hypot" => {
                let mut numbers = Vec::new();
                numbers.try_reserve_exact(args.len()).map_err(|_| {
                    JsError::Resource("Math.hypot storage allocation failed".into())
                })?;
                for value in args {
                    numbers.push(self.number_value(value)?);
                }
                number_format::hypot(&numbers)
            }
            "Math.trunc" => a.trunc(),
            "Math.sqrt" => a.sqrt(),
            "Math.pow" => number_format::exponentiate(a, b),
            "Math.sin" => a.sin(),
            "Math.cos" => a.cos(),
            "Math.tan" => a.tan(),
            "Math.asin" => a.asin(),
            "Math.acos" => a.acos(),
            "Math.atan" => a.atan(),
            "Math.atan2" => a.atan2(b),
            "Math.exp" => a.exp(),
            "Math.log" => a.ln(),
            "Math.log10" => a.log10(),
            "Math.sign" => {
                if a.is_nan() || a == 0.0 {
                    a
                } else {
                    a.signum()
                }
            }
            "Math.random" => {
                self.random ^= self.random << 13;
                self.random ^= self.random >> 7;
                self.random ^= self.random << 17;
                (self.random >> 11) as f64 / 9_007_199_254_740_992.0
            }
            "Math.min" | "Math.max" => {
                let mut result = if name == "Math.min" {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                };
                for value in args {
                    let n = self.number_value(value)?;
                    if n.is_nan() {
                        result = f64::NAN;
                        break;
                    }
                    // -0 is smaller than +0 here, unlike IEEE 754 comparison.
                    let zeros = n == 0.0 && result == 0.0;
                    let replace = if name == "Math.min" {
                        n < result || (zeros && n.is_sign_negative())
                    } else {
                        n > result || (zeros && n.is_sign_positive())
                    };
                    if replace {
                        result = n;
                    }
                }
                result
            }
            _ => return Err(JsException::type_error("unknown math function").into()),
        };
        Ok(JsValue::Number(value))
    }
    /// Linear UTF-16 substring search. Reverse search records the last match
    /// whose starting offset is at most position; overlaps remain eligible.
    fn find_units(
        &mut self,
        text: &[u16],
        pattern: &[u16],
        position: usize,
        reverse: bool,
    ) -> Result<Option<usize>, Fault> {
        let position = position.min(text.len());
        if pattern.is_empty() {
            return Ok(Some(position));
        }
        if pattern.len() > text.len() || (!reverse && pattern.len() > text.len() - position) {
            return Ok(None);
        }
        let scratch_bytes = pattern
            .len()
            .checked_mul(std::mem::size_of::<usize>())
            .ok_or_else(|| JsError::Resource("string search scratch size overflow".into()))?;
        self.charge_bytes(scratch_bytes)?;
        let result = (|| {
            let mut prefix = vec![0usize; pattern.len()];
            let mut matched = 0;
            for (index, unit) in pattern.iter().enumerate().skip(1) {
                loop {
                    self.charge_category(1, ChargeKind::String)?;
                    if pattern[matched] == *unit {
                        matched += 1;
                        break;
                    }
                    if matched == 0 {
                        break;
                    }
                    matched = prefix[matched - 1];
                }
                prefix[index] = matched;
            }
            let begin = if reverse { 0 } else { position };
            let end = if reverse {
                position.saturating_add(pattern.len()).min(text.len())
            } else {
                text.len()
            };
            matched = 0;
            let mut last = None;
            for (index, unit) in text.iter().enumerate().take(end).skip(begin) {
                loop {
                    self.charge_category(1, ChargeKind::String)?;
                    if pattern[matched] == *unit {
                        matched += 1;
                        break;
                    }
                    if matched == 0 {
                        break;
                    }
                    matched = prefix[matched - 1];
                }
                if matched == pattern.len() {
                    let found = index + 1 - pattern.len();
                    if !reverse {
                        return Ok(Some(found));
                    }
                    last = Some(found);
                    matched = prefix[matched - 1];
                }
            }
            Ok(last)
        })();
        // The prefix allocation has been dropped before releasing its charge.
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(scratch_bytes);
        result
    }
    fn string_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        _host: &mut impl JsHost,
    ) -> ResultValue {
        if matches!(
            name,
            "String.prototype.toString" | "String.prototype.valueOf"
        ) {
            return self.branded_primitive(&this, "string");
        }
        if matches!(this, JsValue::Null | JsValue::Undefined) {
            return Err(JsException::type_error("string receiver is null").into());
        }
        let text = self.coerce_units(&this)?;
        let length = text.len();
        self.charge_category(length as u64, ChargeKind::String)?;
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        if matches!(
            name,
            "String.prototype.startsWith"
                | "String.prototype.endsWith"
                | "String.prototype.includes"
        ) && self.regex(&arg(0)).is_some()
        {
            return Err(JsException::type_error(
                "regular expression is not a string search argument",
            )
            .into());
        }
        if name == "String.prototype.match" || name == "String.prototype.search" {
            let pattern = if self.regex(&arg(0)).is_some() {
                arg(0)
            } else {
                let source = if matches!(arg(0), JsValue::Undefined) {
                    Vec::new()
                } else {
                    self.coerce_string_key(&arg(0))?
                };
                self.new_regex(source, Vec::new())?
            };
            let mut regex = self.regex(&pattern).expect("created regex");
            if name.ends_with("search") {
                regex.global = false;
                let (matched, units) = self.search_regex(&regex, &text, 0)?;
                self.charge_category(units, ChargeKind::Regex)?;
                return Ok(JsValue::Number(matched.map_or(-1.0, |m| m.start as f64)));
            }
            if regex.global {
                let matches = self.replacement_matches(&pattern, &text)?;
                if matches.is_empty() {
                    return Ok(JsValue::Null);
                }
                return self
                    .array(
                        matches
                            .into_iter()
                            .map(|m| Some(JsValue::utf16(text[m.start..m.end].to_vec())))
                            .collect(),
                    )
                    .map_err(Into::into);
            }
            let matched = self.regex_exec(&pattern, &text)?;
            return self.match_array(matched, &text, &pattern);
        }
        if name == "String.prototype.split"
            && let Some(mut regex) = self.regex(&arg(0))
        {
            regex.global = false;
            regex.sticky = false;
            let limit = if matches!(arg(1), JsValue::Undefined) {
                u32::MAX
            } else {
                to_i32(self.number_value(&arg(1))?) as u32
            } as usize;
            let mut parts = Vec::new();
            let mut cursor = 0;
            let mut search = 0;
            if limit == 0 {
                return self.array(parts).map_err(Into::into);
            }
            while search <= text.len() {
                let (matched, units) = self.search_regex(&regex, &text, search)?;
                self.charge_category(units, ChargeKind::Regex)?;
                let Some(matched) = matched else { break };
                if text.is_empty() {
                    return self.array(Vec::new()).map_err(Into::into);
                }
                if matched.end == cursor {
                    search =
                        regexp_results::advance_string_index(&text, search, regex.full_unicode());
                    continue;
                }
                if matched.start == text.len() {
                    break;
                }
                parts.push(Some(JsValue::utf16(text[cursor..matched.start].to_vec())));
                for capture in matched.captures.into_iter().skip(1) {
                    if parts.len() >= limit {
                        break;
                    }
                    parts.push(Some(capture.map_or(JsValue::Undefined, |(a, b)| {
                        JsValue::utf16(text[a..b].to_vec())
                    })));
                }
                cursor = matched.end;
                search = matched.end;
                if parts.len() >= limit {
                    break;
                }
            }
            if parts.len() < limit {
                parts.push(Some(JsValue::utf16(text[cursor..].to_vec())));
            }
            return self.array(parts).map_err(Into::into);
        }
        let value = match name {
            "String.prototype.charAt"
            | "String.prototype.charCodeAt"
            | "String.prototype.codePointAt" => {
                let index = self.number_value(&arg(0))?;
                let index = if index.is_nan() { 0.0 } else { index.trunc() };
                if index < 0.0 || index >= length as f64 {
                    if name.ends_with("charAt") {
                        JsValue::utf16(Vec::new())
                    } else if name.ends_with("codePointAt") {
                        JsValue::Undefined
                    } else {
                        JsValue::Number(f64::NAN)
                    }
                } else {
                    let i = index as usize;
                    if name.ends_with("charAt") {
                        JsValue::utf16(vec![text[i]])
                    } else if name.ends_with("codePointAt")
                        && (0xd800..=0xdbff).contains(&text[i])
                        && text
                            .get(i + 1)
                            .is_some_and(|n| (0xdc00..=0xdfff).contains(n))
                    {
                        JsValue::Number(f64::from(
                            0x10000
                                + ((u32::from(text[i]) - 0xd800) << 10)
                                + u32::from(text[i + 1])
                                - 0xdc00,
                        ))
                    } else {
                        JsValue::Number(f64::from(text[i]))
                    }
                }
            }
            "String.prototype.substring" | "String.prototype.slice" | "String.prototype.substr" => {
                let start = self.number_value(&arg(0))?;
                let start = if name.ends_with("substring") {
                    clamped_index(start, length)
                } else {
                    relative_index(start, length)
                };
                let mut end = if matches!(arg(1), JsValue::Undefined) {
                    length
                } else if name.ends_with("substr") {
                    start
                        .saturating_add(self.number_value(&arg(1))?.max(0.0) as usize)
                        .min(length)
                } else if name.ends_with("substring") {
                    clamped_index(self.number_value(&arg(1))?, length)
                } else {
                    relative_index(self.number_value(&arg(1))?, length)
                };
                let start = if name.ends_with("substring") && start > end {
                    let old = end;
                    end = start;
                    old
                } else {
                    start
                };
                JsValue::utf16(text[start..end.max(start)].to_vec())
            }
            "String.prototype.indexOf"
            | "String.prototype.lastIndexOf"
            | "String.prototype.includes"
            | "String.prototype.startsWith"
            | "String.prototype.endsWith" => {
                let pattern = self.coerce_string_key(&arg(0))?;
                let position = if matches!(arg(1), JsValue::Undefined) {
                    if name.ends_with("lastIndexOf") || name.ends_with("endsWith") {
                        length
                    } else {
                        0
                    }
                } else {
                    let numeric_position = self.number_value(&arg(1))?;
                    if name.ends_with("lastIndexOf") && numeric_position.is_nan() {
                        length
                    } else {
                        clamped_index(numeric_position, length)
                    }
                };
                let found = if name.ends_with("startsWith") || name.ends_with("endsWith") {
                    self.charge_category(pattern.len() as u64, ChargeKind::String)?;
                    None
                } else {
                    self.find_units(&text, &pattern, position, name.ends_with("lastIndexOf"))?
                };
                if name.ends_with("includes") {
                    JsValue::Boolean(found.is_some())
                } else if name.ends_with("startsWith") {
                    JsValue::Boolean(
                        text.get(position..position.saturating_add(pattern.len()))
                            == Some(pattern.as_slice()),
                    )
                } else if name.ends_with("endsWith") {
                    JsValue::Boolean(
                        position >= pattern.len()
                            && text.get(position.saturating_sub(pattern.len())..position)
                                == Some(pattern.as_slice()),
                    )
                } else {
                    JsValue::Number(found.map_or(-1.0, |v| v as f64))
                }
            }
            "String.prototype.split" => {
                let limit = if matches!(arg(1), JsValue::Undefined) {
                    u32::MAX
                } else {
                    to_i32(self.number_value(&arg(1))?) as u32
                } as usize;
                let mut pieces = Vec::new();
                if limit > 0 {
                    if matches!(arg(0), JsValue::Undefined) {
                        pieces.push(Some(JsValue::utf16(text)))
                    } else {
                        let delimiter = self.coerce_string_key(&arg(0))?;
                        if delimiter.is_empty() {
                            pieces.extend(
                                text.iter()
                                    .copied()
                                    .take(limit)
                                    .map(|unit| Some(JsValue::utf16(vec![unit]))),
                            )
                        } else {
                            let mut start = 0;
                            while pieces.len() < limit {
                                if let Some(at) =
                                    self.find_units(&text, &delimiter, start, false)?
                                {
                                    pieces.push(Some(JsValue::utf16(text[start..at].to_vec())));
                                    start = at + delimiter.len()
                                } else {
                                    pieces.push(Some(JsValue::utf16(text[start..].to_vec())));
                                    break;
                                }
                            }
                        }
                    }
                }
                self.array(pieces)?
            }
            "String.prototype.toLowerCase"
            | "String.prototype.toUpperCase"
            | "String.prototype.toLocaleLowerCase"
            | "String.prototype.toLocaleUpperCase" => {
                // Convert well-formed runs with the full Unicode mappings,
                // including Final_Sigma. A lone surrogate is neither cased nor
                // case-ignorable, so it ends the context on both sides and is
                // copied through unchanged.
                let lower = name.ends_with("LowerCase");
                let mut output = Vec::with_capacity(length);
                let mut run = String::new();
                let flush = |run: &mut String, output: &mut Vec<u16>| {
                    if !run.is_empty() {
                        let converted = if lower {
                            run.to_lowercase()
                        } else {
                            run.to_uppercase()
                        };
                        output.extend(converted.encode_utf16());
                        run.clear();
                    }
                };
                for unit in char::decode_utf16(text.iter().copied()) {
                    match unit {
                        Ok(ch) => run.push(ch),
                        Err(error) => {
                            flush(&mut run, &mut output);
                            output.push(error.unpaired_surrogate())
                        }
                    }
                }
                flush(&mut run, &mut output);
                self.charge_bytes(output.len() * 2)?;
                JsValue::utf16(output)
            }
            "String.prototype.at" => {
                let index = self.number_value(&arg(0))?;
                let index = if index.is_nan() { 0.0 } else { index.trunc() };
                let index = if index < 0.0 {
                    index + length as f64
                } else {
                    index
                };
                if index < 0.0 || index >= length as f64 {
                    JsValue::Undefined
                } else {
                    JsValue::utf16(vec![text[index as usize]])
                }
            }
            "String.prototype.isWellFormed" => {
                JsValue::Boolean(char::decode_utf16(text.iter().copied()).all(|unit| unit.is_ok()))
            }
            "String.prototype.normalize" => {
                let form = match arg(0) {
                    JsValue::Undefined => key("NFC"),
                    other => self.coerce_string_key(&other)?,
                };
                let form = String::from_utf16_lossy(&form);
                let (compatibility, compose) = match form.as_str() {
                    "NFC" => (false, true),
                    "NFD" => (false, false),
                    "NFKC" => (true, true),
                    "NFKD" => (true, false),
                    _ => {
                        return Err(JsException::new(
                            "RangeError",
                            "The normalization form should be one of NFC, NFD, NFKC, NFKD",
                        )
                        .into());
                    }
                };
                // Decomposition can expand one code unit to at most eighteen.
                self.charge_category(length as u64 * 4, ChargeKind::String)?;
                let normalized = super::unicode_normalize::normalize(&text, compatibility, compose);
                self.charge_bytes(normalized.len() * 2)?;
                JsValue::utf16(normalized)
            }
            "String.prototype.toWellFormed" => {
                self.charge_bytes(length * 2)?;
                JsValue::utf16(
                    char::decode_utf16(text.iter().copied())
                        .flat_map(|unit| {
                            let mut buffer = [0; 2];
                            unit.unwrap_or(char::REPLACEMENT_CHARACTER)
                                .encode_utf16(&mut buffer)
                                .to_vec()
                        })
                        .collect::<Vec<_>>(),
                )
            }
            "String.prototype.localeCompare" => {
                // Without locale data the host-defined order is the code
                // point order of the canonical decompositions: consistent
                // and total as required, and canonically equivalent strings
                // compare equal.
                let that = self.coerce_string_key(&arg(0))?;
                self.charge_category((length + that.len()) as u64 * 4, ChargeKind::String)?;
                let points = |units: &[u16]| {
                    char::decode_utf16(super::unicode_normalize::normalize(units, false, false))
                        .map(|unit| {
                            unit.map_or_else(|e| u32::from(e.unpaired_surrogate()), u32::from)
                        })
                        .collect::<Vec<_>>()
                };
                let order = points(&text).cmp(&points(&that));
                JsValue::Number(match order {
                    std::cmp::Ordering::Less => -1.0,
                    std::cmp::Ordering::Equal => 0.0,
                    std::cmp::Ordering::Greater => 1.0,
                })
            }
            "String.prototype.trim" | "String.prototype.trimStart" | "String.prototype.trimEnd" => {
                let whitespace = |unit: &u16| {
                    char::from_u32(u32::from(*unit))
                        .is_some_and(|ch| ch.is_whitespace() || ch == '\u{feff}')
                };
                let start = if name.ends_with("trimEnd") {
                    0
                } else {
                    text.iter().position(|u| !whitespace(u)).unwrap_or(length)
                };
                let end = if name.ends_with("trimStart") {
                    length
                } else {
                    text.iter()
                        .rposition(|u| !whitespace(u))
                        .map_or(start, |i| i + 1)
                        .max(start)
                };
                JsValue::utf16(text[start..end].to_vec())
            }
            "String.prototype.concat" => {
                let mut text = text.to_vec();
                for value in args {
                    text.extend(self.coerce_string_key(&value)?);
                    self.charge_bytes(text.len() * 2)?
                }
                JsValue::utf16(text)
            }
            "String.prototype.repeat" => {
                let count = self.number_value(&arg(0))?;
                let count = if count.is_nan() { 0.0 } else { count.trunc() };
                if count.is_infinite() || count < 0.0 {
                    return Err(JsException::new("RangeError", "invalid repeat count").into());
                }
                if length == 0 {
                    return Ok(JsValue::utf16(Vec::new()));
                }
                let count = count as usize;
                let size = text
                    .len()
                    .checked_mul(count)
                    .ok_or_else(|| JsError::Resource("string length overflow".into()))?;
                self.charge_category(size as u64, ChargeKind::String)?;
                self.charge_bytes(size * 2)?;
                JsValue::utf16(text.repeat(count))
            }
            "String.prototype.replace" => {
                if self.is_callable(&arg(1)) {
                    return Err(
                        JsException::type_error("replacement callback dispatch invariant").into(),
                    );
                }
                let replacement = self.coerce_string_key(&arg(1))?;
                let matches = self.replacement_matches(&arg(0), &text)?;
                let regex = self.regex(&arg(0));
                let mut output = Vec::new();
                let mut cursor = 0;
                for matched in matches {
                    output.extend(&text[cursor..matched.start]);
                    let mut index = 0;
                    while index < replacement.len() {
                        if replacement[index] == 36 && index + 1 < replacement.len() {
                            let next = replacement[index + 1];
                            match next {
                                36 => {
                                    output.push(36);
                                    index += 2;
                                    continue;
                                }
                                38 => {
                                    output.extend(&text[matched.start..matched.end]);
                                    index += 2;
                                    continue;
                                }
                                96 => {
                                    output.extend(&text[..matched.start]);
                                    index += 2;
                                    continue;
                                }
                                39 => {
                                    output.extend(&text[matched.end..]);
                                    index += 2;
                                    continue;
                                }
                                60 => {
                                    if let Some((capture, consumed)) =
                                        regexp_results::named_reference(
                                            regex.as_ref(),
                                            &matched,
                                            &replacement,
                                            index,
                                        )
                                    {
                                        if let Some((a, b)) = capture {
                                            output.extend(&text[a..b]);
                                        }
                                        index += consumed;
                                        continue;
                                    }
                                }
                                48..=57 => {
                                    let mut capture = usize::from(next - 48);
                                    let mut consumed = 2;
                                    if let Some(digit) = replacement
                                        .get(index + 2)
                                        .filter(|d| (48..=57).contains(*d))
                                    {
                                        let double = capture * 10 + usize::from(*digit - 48);
                                        if double > 0 && double < matched.captures.len() {
                                            capture = double;
                                            consumed = 3;
                                        }
                                    }
                                    if capture > 0 && capture < matched.captures.len() {
                                        if let Some((a, b)) = matched.captures[capture] {
                                            output.extend(&text[a..b]);
                                        }
                                        index += consumed;
                                        continue;
                                    }
                                }
                                _ => {}
                            }
                        }
                        output.push(replacement[index]);
                        index += 1;
                    }
                    cursor = matched.end;
                    self.charge_bytes(output.len() * 2)?;
                }
                output.extend(&text[cursor..]);
                JsValue::utf16(output)
            }
            _ => {
                return Err(
                    JsException::type_error(format!("unsupported string builtin {name}")).into(),
                );
            }
        };
        self.charge_bytes(value_bytes(&value))?;
        Ok(value)
    }
    fn charge_collection_work(&mut self, units: u64) -> Result<(), JsError> {
        if units == 0 {
            return Ok(());
        }
        if self.job_active {
            self.charge(units)
        } else {
            // Initialization and post-cancellation cleanup do not belong to a
            // running guest job. Count their work without reviving or extending
            // the terminated job's budget. No guest code runs during collection.
            self.stats.charged_units = self.stats.charged_units.saturating_add(units);
            Ok(())
        }
    }
    fn collect(&mut self) {
        if !self.argument_scratch.is_empty() {
            self.deferred_fault = Some(JsError::Internal(
                "collection inside live argument scratch admission".into(),
            ));
            return;
        }
        let started = JsActiveClock::start();
        let (weak_entries, weak_work) = weak_gc::Edges::requirements(&self.heap);
        if let Err(error) = self.charge_collection_work(weak_work) {
            self.deferred_fault = Some(error);
            return;
        }
        let (mut weak_edges, mut pending) = match weak_gc::Edges::new(&self.heap, weak_entries) {
            Ok(state) => state,
            Err(error) => {
                self.deferred_fault = Some(error);
                return;
            }
        };
        if self.job_active {
            pending.set_work_limit(self.limits.fuel.saturating_sub(self.job_fuel));
        }
        pending.extend([
            self.global_env,
            self.global_object,
            self.object_prototype,
            self.function_prototype,
            self.array_prototype,
            self.iterator_prototype,
            self.array_iterator_prototype,
            self.string_iterator_prototype,
            self.array_values_function,
            self.string_prototype,
            self.number_prototype,
            self.bigint_prototype,
            self.bigint_intrinsic,
            self.boolean_prototype,
            self.symbol_prototype,
            self.date_prototype,
            self.regex_prototype,
        ]);
        pending.extend(self.error_prototypes.values().copied());
        // Well-known Symbol identities remain obtainable by language protocols
        // even if script deletes every public Symbol constructor property.
        for symbol in JsWellKnownSymbol::ALL {
            pending.value(&JsValue::Symbol(symbol.symbol()));
        }
        pending.extend(
            self.weak_collection_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(
            self.weak_ref_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(self.kept_objects.iter().copied());
        self.realms.roots(&mut pending);
        if self.proxies.intrinsic != 0 {
            pending.push(self.proxies.intrinsic);
        }
        pending.extend(
            [
                self.regexp_protocol.intrinsic,
                self.regexp_protocol.constructor,
                self.regexp_protocol.iterator_prototype,
            ]
            .into_iter()
            .filter(|id| *id != 0),
        );
        pending.extend(
            self.iterator_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(self.spread_intrinsics.iter().copied().filter(|id| *id != 0));
        pending.extend(
            self.collection_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(
            [
                self.iterator_constructor,
                self.iterator_helper_prototype,
                self.iterator_wrapper_prototype,
                self.iterator_helper_intrinsic,
            ]
            .into_iter()
            .filter(|id| *id != 0),
        );
        pending.extend(
            self.object_utility_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(self.restricted_thrower);
        if self.class_elements_intrinsic != 0 {
            pending.push(self.class_elements_intrinsic);
        }
        if self.regexp_to_string_join != 0 {
            pending.push(self.regexp_to_string_join);
        }
        if self.array_generic_intrinsic != 0 {
            pending.push(self.array_generic_intrinsic);
        }
        if self.array_copy_intrinsic != 0 {
            pending.push(self.array_copy_intrinsic);
        }
        if self.array_like_intrinsic != 0 {
            pending.push(self.array_like_intrinsic);
        }
        if self.array_species_intrinsic != 0 {
            pending.push(self.array_species_intrinsic);
        }
        if self.array_constructor != 0 {
            pending.push(self.array_constructor);
        }
        if self.buffer_prototype != 0 {
            pending.push(self.buffer_prototype);
        }
        if self.view_prototype != 0 {
            pending.push(self.view_prototype);
        }
        pending.extend(self.typed_intrinsics.iter().copied().filter(|id| *id != 0));
        if self.buffer_constructor != 0 {
            pending.push(self.buffer_constructor);
        }
        if self.view_constructor != 0 {
            pending.push(self.view_constructor);
        }
        if self.binary_intrinsic != 0 {
            pending.push(self.binary_intrinsic);
        }
        if self.reflect_construct_intrinsic != 0 {
            pending.push(self.reflect_construct_intrinsic);
        }
        if self.reflect_property_intrinsic != 0 {
            pending.push(self.reflect_property_intrinsic);
        }
        if self.reflect_operations_intrinsic != 0 {
            pending.push(self.reflect_operations_intrinsic);
        }
        pending.extend(
            self.number_parse_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(
            self.function_bind_intrinsics
                .iter()
                .copied()
                .filter(|id| *id != 0),
        );
        pending.extend(
            [
                self.generator_constructor,
                self.generator_function_prototype,
                self.generator_prototype,
                self.promise_constructor,
                self.promise_prototype,
                self.async_function_constructor,
                self.async_function_prototype,
                self.promise_intrinsic,
                self.promise_combinator_intrinsic,
                self.async_generator_function_constructor,
                self.async_generator_function_prototype,
                self.async_generator_prototype,
                self.async_iterator_prototype,
                self.async_from_sync_iterator_prototype,
                self.async_generator_intrinsic,
                self.async_iterator_intrinsic,
            ]
            .into_iter()
            .filter(|id| *id != 0),
        );
        pending.extend(self.module_environments.iter().copied());
        pending.extend(self.template_objects.values().copied());
        pending.extend(self.promise_unhandled.iter().copied());
        let mut bytes = self.frames.capacity() * std::mem::size_of::<Frame>()
            + 16 * std::mem::size_of::<u64>()
            + 2 * std::mem::size_of::<Vec<u64>>()
            + (self.promise_unhandled.capacity() + self.async_states.capacity())
                * std::mem::size_of::<u64>()
            + self.symbol_agent.owned_bytes()
            + std::mem::size_of_val(&self.argument_scratch)
            + self.argument_scratch.capacity()
                * std::mem::size_of::<arguments_list::ScratchAdmission>()
            + std::mem::size_of_val(&self.iterator_intrinsics)
            + std::mem::size_of_val(&self.collection_intrinsics)
            + std::mem::size_of_val(&self.weak_collection_intrinsics)
            + self.weak_ref_root_bytes()
            + 4 * std::mem::size_of::<u64>()
            + std::mem::size_of_val(&self.spread_intrinsics)
            + std::mem::size_of_val(&self.object_utility_intrinsics)
            + std::mem::size_of_val(&self.regexp_to_string_join)
            + std::mem::size_of_val(&self.number_parse_intrinsics)
            + std::mem::size_of_val(&self.function_bind_intrinsics)
            + std::mem::size_of_val(&self.array_like_intrinsic)
            + std::mem::size_of_val(&self.array_copy_intrinsic)
            + std::mem::size_of_val(&self.array_generic_intrinsic)
            + std::mem::size_of_val(&self.class_elements_intrinsic)
            + std::mem::size_of_val(&self.array_species_intrinsic)
            + std::mem::size_of_val(&self.array_constructor)
            + std::mem::size_of_val(&self.buffer_prototype)
            + std::mem::size_of_val(&self.view_prototype)
            + std::mem::size_of_val(&self.typed_intrinsics)
            + std::mem::size_of_val(&self.bigint_intrinsic)
            + std::mem::size_of_val(&self.bigint_prototype)
            + std::mem::size_of_val(&self.buffer_constructor)
            + std::mem::size_of_val(&self.view_constructor)
            + std::mem::size_of_val(&self.binary_intrinsic)
            + std::mem::size_of_val(&self.reflect_construct_intrinsic)
            + std::mem::size_of_val(&self.reflect_property_intrinsic)
            + std::mem::size_of_val(&self.reflect_operations_intrinsic)
            + std::mem::size_of_val(&self.array_values_function)
            + std::mem::size_of_val(&*self.helper_programs)
            + self.module_environments.len() * std::mem::size_of::<u64>()
            + self.modules.bytes()
            + self.shared.bytes()
            + self.realms.bytes()
            + self.template_objects.len() * TEMPLATE_SITE_BYTES;
        let visit = |value: &JsValue, pending: &mut GcTrace, bytes: &mut usize| {
            *bytes = bytes.saturating_add(value_bytes(value));
            pending.value(value);
        };
        for value in self
            .retained
            .values()
            .chain(self.host_roots.iter())
            .chain(std::iter::once(&self.last_result))
        {
            visit(value, &mut pending, &mut bytes)
        }
        for frame in &self.frames {
            bytes = bytes.saturating_add(generators::frame_heap_bytes(frame));
            generators::trace_frame(frame, &mut pending);
        }
        for job in self.jobs.iter().chain(self.microtasks.iter()) {
            bytes = bytes.saturating_add(std::mem::size_of_val(&job.args_payload_bytes));
            bytes = bytes.saturating_add(
                (job.args.capacity() - job.args.len()) * std::mem::size_of::<JsValue>(),
            );
            visit(&job.callee, &mut pending, &mut bytes);
            visit(&job.this, &mut pending, &mut bytes);
            for value in &job.args {
                visit(value, &mut pending, &mut bytes)
            }
        }
        let mut visited = 0u64;
        while let Some(key) = pending.pop() {
            if pending.exhausted() {
                break;
            }
            let id = match key {
                TraceKey::Symbol(id) => {
                    weak_edges.activate(
                        weak_collections::WeakKey::Symbol(id),
                        &self.heap,
                        &mut pending,
                    );
                    continue;
                }
                TraceKey::Object(id) => id,
            };
            if self.heap.mark(id).is_none() {
                continue;
            }
            weak_edges.activate(
                weak_collections::WeakKey::Object(id),
                &self.heap,
                &mut pending,
            );
            let entry = self.heap.get(&id).expect("newly marked entry");
            visited += 1;
            bytes = bytes.saturating_add(entry_bytes(entry));
            match entry {
                HeapEntry::FunctionContext {
                    this,
                    new_target,
                    function,
                    home_object,
                    ..
                } => {
                    for value in this.iter().chain(std::iter::once(new_target)) {
                        pending.value(value);
                    }
                    pending.extend(function);
                    pending.extend(home_object);
                }
                HeapEntry::PrivateName(_) | HeapEntry::PromiseResolved(_) => {}
                HeapEntry::AsyncState(state) => state.trace(&mut pending),
                HeapEntry::ClassElements(state) => state.trace(&mut pending),
                HeapEntry::Environment {
                    parent,
                    bindings,
                    private_names,
                } => {
                    if let Some(names) = private_names {
                        names.trace(&mut pending);
                    }
                    if let Some(parent) = parent {
                        pending.push(*parent)
                    }
                    for binding in bindings.values() {
                        if let Some(value) = &binding.value {
                            pending.value(value);
                        }
                    }
                }
                HeapEntry::Object(object) => {
                    if let Some(data) = &object.class_data {
                        data.trace(&mut pending);
                    }
                    if let Some(prototype) = object.prototype {
                        pending.push(prototype)
                    }
                    for property in &object.properties {
                        pending.key(&property.key);
                        for value in std::iter::once(&property.value)
                            .chain(property.getter.iter())
                            .chain(property.setter.iter())
                        {
                            pending.value(value);
                        }
                    }
                    match &object.kind {
                        ObjectKind::Function {
                            environment,
                            lexical_context,
                            home_object,
                            ..
                        } => {
                            pending.push(*environment);
                            pending.extend(lexical_context);
                            pending.extend(home_object);
                        }
                        ObjectKind::Arguments { environment, .. } => pending.push(*environment),
                        ObjectKind::DataView(view) => pending.push(view.buffer),
                        ObjectKind::TypedMethodScratch(state) => state.trace(&mut pending),
                        ObjectKind::ArrayCopyScratch(state) => state.trace(&mut pending),
                        ObjectKind::TypedArray(view) => {
                            if view.buffer != 0 {
                                pending.push(view.buffer);
                            }
                        }
                        ObjectKind::Bound { target, this, args } => {
                            for value in std::iter::once(target)
                                .chain(std::iter::once(this))
                                .chain(args.iter())
                            {
                                pending.value(value);
                            }
                        }
                        ObjectKind::Boxed(value) => pending.value(value),
                        ObjectKind::BigIntOperation(state) => state.trace(&mut pending),
                        ObjectKind::Json(state) => state.trace(&mut pending),
                        ObjectKind::DynamicFunction(state) => state.trace(&mut pending),
                        ObjectKind::Generator(state) => state.trace(&mut pending),
                        ObjectKind::AsyncGenerator(state) => state.trace(&mut pending),
                        ObjectKind::AsyncFromSyncIterator(state) => state.trace(&mut pending),
                        ObjectKind::Promise(state) => state.trace(&mut pending),
                        ObjectKind::PromiseCapability(state) => state.trace(&mut pending),
                        ObjectKind::PromiseFunction(state) => state.trace(&mut pending),
                        ObjectKind::PromiseCombinator(state) => state.trace(&mut pending),
                        ObjectKind::IteratorRecord(state) => state.trace(&mut pending),
                        ObjectKind::IteratorHelper(state) => state.trace(&mut pending),
                        ObjectKind::IteratorWrapper(record)
                        | ObjectKind::RegExpStringIterator(record) => pending.push(*record),
                        ObjectKind::Collection(state) => state.trace(&mut pending),
                        ObjectKind::WeakCollection(state) => {
                            for (key, value) in state.iter() {
                                if weak_gc::Edges::key_live(key, &self.heap, &pending) {
                                    pending.weak_value(value);
                                }
                            }
                        }
                        // A WeakRef never traces its object target.
                        ObjectKind::WeakRef(Some(weak_refs::WeakTarget::Symbol(symbol))) => {
                            pending.value(&JsValue::Symbol(symbol.clone()))
                        }
                        ObjectKind::FinalizationRegistry(state) => state.trace(&mut pending),
                        ObjectKind::Proxy(data) => {
                            if let Some((target, handler)) = data.pair {
                                pending.push(target);
                                pending.push(handler);
                            }
                        }
                        ObjectKind::CollectionIterator(state) => state.trace(&mut pending),
                        ObjectKind::ArgumentList(state) => state.trace(&mut pending),
                        ObjectKind::ObjectSpread(state) => state.trace(&mut pending),
                        ObjectKind::NameReference(state) => state.trace(&mut pending),
                        ObjectKind::NativeIterator(state) => state.trace(&mut pending),
                        _ => {}
                    }
                }
            }
        }
        let work_admission = self.charge_collection_work(pending.work());
        let admission = work_admission.and_then(|()| {
            if pending.storage_exhausted() {
                Err(JsError::Resource(
                    "weak collection GC queue exhausted".into(),
                ))
            } else {
                Ok(())
            }
        });
        if let Err(error) = admission {
            // Failed admission must never leave partial marks to masquerade as
            // reachability during a subsequent diagnostic collection.
            self.heap.reset_marks();
            self.deferred_fault = Some(error);
            return;
        }
        weak_edges.retain_live_keys(&self.heap, &pending);
        for entry in self.heap.iter_marked_mut() {
            if let HeapEntry::Object(Object {
                kind: ObjectKind::WeakCollection(state),
                ..
            }) = entry
            {
                let before = state.heap_bytes();
                state.retain(|key| weak_edges.contains_key(key));
                bytes = bytes.saturating_sub(before.saturating_sub(state.heap_bytes()));
            }
        }
        self.prune_weak_refs();
        self.heap.sweep();
        self.sweep_weak_refs();
        self.async_states.retain(|id| self.heap.get(id).is_some());
        bytes = bytes.saturating_add(self.program_owned_bytes);
        self.stats.owned_heap_bytes = bytes;
        self.shared.publish_heap(bytes);
        self.stats.peak_heap_bytes = self.stats.peak_heap_bytes.max(bytes);
        self.stats.collections += 1;
        self.stats.gc_entries_visited = self.stats.gc_entries_visited.saturating_add(visited);
        self.stats.gc_mark_metadata_bytes = self.heap.mark_bytes();
        // Include release of collection scratch storage in the diagnostic time.
        drop(pending);
        drop(weak_edges);
        self.stats.gc_active_micros = self
            .stats
            .gc_active_micros
            .saturating_add(started.elapsed().as_micros() as u64);
        self.bytes_since_collection = 0;
        if bytes > self.limits.heap_bytes {
            self.deferred_fault = Some(JsError::Resource("accounted heap exhausted".into()))
        }
    }
}

#[cfg(test)]
#[path = "constant_string_tests.rs"]
mod constant_string_tests;
#[cfg(test)]
#[path = "parameters_tests.rs"]
mod parameters_tests;
#[cfg(test)]
#[path = "program_accounting_tests.rs"]
mod program_accounting_tests;

/// Conservative retained size of one template-site registry entry.
const TEMPLATE_SITE_BYTES: usize = 64;
fn constant_string_bytes(units: usize) -> usize {
    // Arc<[u16]> has no retained Vec spare capacity. Account its two reference
    // counters and round the slice allocation outward to their alignment.
    // Count per operand even when a cloned program shares the allocation, just
    // as runtime strings are conservatively charged per live reference.
    let alignment = std::mem::align_of::<usize>();
    units
        .checked_mul(std::mem::size_of::<u16>())
        .and_then(|bytes| bytes.checked_add(2 * std::mem::size_of::<usize>()))
        .and_then(|bytes| bytes.checked_add(alignment - 1))
        .map_or(usize::MAX, |bytes| bytes & !(alignment - 1))
}
/// Charge immutable bytecode storage both when installed and after collection.
/// Shared string operands are conservatively counted per operand; remaining
/// buffers retain capacity-sensitive accounting. A large constant must not
/// escape admission merely because its instruction fits in a few bytes.
/// Whether assembled code names `arguments` or holds a direct eval, which
/// could name it.
fn names_arguments(code: &[JsInstruction]) -> bool {
    code.iter().any(|instruction| match instruction {
        JsInstruction::GetName { name, .. }
        | JsInstruction::ResolveNameReference { name, .. }
        | JsInstruction::DeleteName { name, .. }
        | JsInstruction::WithObject { name, .. }
        | JsInstruction::WithReference { name, .. }
        | JsInstruction::TypeOfName { name, .. }
        | JsInstruction::ProbeUnresolvableName { name, .. }
        | JsInstruction::SetName { name, .. }
        | JsInstruction::DeclareFunction { name, .. }
        | JsInstruction::InitializeName { name, .. }
        | JsInstruction::DeclareAnnexB { name, .. }
        | JsInstruction::SetAnnexB { name, .. }
        | JsInstruction::DeclareName { name }
        | JsInstruction::NamedClosure { name, .. }
        | JsInstruction::PrivateGet { name, .. }
        | JsInstruction::PrivateSet { name, .. }
        | JsInstruction::PrivateIn { name, .. }
        | JsInstruction::ClassPrivateMethod { name, .. }
        | JsInstruction::Class { name, .. }
        | JsInstruction::ClassWithPrototype { name, .. } => name == "arguments",
        JsInstruction::EnterScope { names }
        | JsInstruction::CloneScope { names }
        | JsInstruction::EnterPrivateScope { names } => {
            names.iter().any(|name| name == "arguments")
        }
        JsInstruction::EnterLexicalScope { bindings } => {
            bindings.iter().any(|binding| binding.name == "arguments")
        }
        JsInstruction::DirectEval { .. } | JsInstruction::DirectEvalArguments { .. } => true,
        _ => false,
    })
}
/// Marks each function whose source text holds neither the word `arguments`
/// nor the word `eval`, nor a Unicode escape that could spell one. Only such
/// a word can reach the arguments object of a call: nested arrow functions
/// and direct eval code lie inside the function's own text, and every other
/// function has an arguments binding of its own. The test is textual, so a
/// string or comment that holds the word keeps the object too. A function
/// without retained source text is never marked.
fn arguments_unused(program: &JsProgram) -> Vec<bool> {
    let mut unused = vec![false; program.functions.len()];
    let Some(source) = &program.source else {
        return unused;
    };
    let text = source.text.as_bytes();
    let part = |at: Option<&u8>| {
        at.is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'))
    };
    let word = |at: usize, word: &[u8]| {
        text[at..].starts_with(word)
            && !part(at.checked_sub(1).and_then(|before| text.get(before)))
            && !part(text.get(at + word.len()))
    };
    let marks: Vec<usize> = (0..text.len())
        .filter(|&at| text[at..].starts_with(b"\\u") || word(at, b"arguments") || word(at, b"eval"))
        .collect();
    for (unused, span) in unused.iter_mut().zip(&source.spans) {
        if let Some((start, end)) = *span {
            let next = marks.partition_point(|&at| at < start as usize);
            *unused = start <= end
                && end as usize <= text.len()
                && marks.get(next).is_none_or(|&at| at >= end as usize);
        }
    }
    unused
}
fn program_bytes(program: &JsProgram) -> usize {
    fn names_bytes(names: &Vec<String>) -> usize {
        names.iter().fold(
            names.capacity() * std::mem::size_of::<String>(),
            |bytes, name| bytes.saturating_add(name.capacity()),
        )
    }
    fn lexicals_bytes(bindings: &Vec<JsLexicalBinding>) -> usize {
        bindings.capacity() * std::mem::size_of::<JsLexicalBinding>()
            + bindings
                .iter()
                .map(|binding| binding.name.capacity())
                .sum::<usize>()
    }
    let mut bytes = std::mem::size_of::<JsProgram>()
        .saturating_add(program.source_url.capacity())
        .saturating_add(program.source.as_ref().map_or(0, |source| {
            source
                .text
                .len()
                .saturating_add(source.spans.capacity() * std::mem::size_of::<Option<(u32, u32)>>())
        }))
        .saturating_add(program.functions.capacity() * std::mem::size_of::<JsFunction>())
        // One `arguments_unused` flag per function.
        .saturating_add(program.functions.len())
        .saturating_add(program.module.as_ref().map_or(0, modules::module_bytes));
    for function in &program.functions {
        bytes = bytes
            .saturating_add(function.name.capacity())
            .saturating_add(names_bytes(&function.params))
            .saturating_add(names_bytes(&function.locals))
            .saturating_add(lexicals_bytes(&function.lexicals))
            .saturating_add(function.locations.capacity() * std::mem::size_of::<JsLocation>())
            .saturating_add(function.code.capacity() * std::mem::size_of::<JsInstruction>());
        if let Some(plan) = &function.parameter_plan {
            bytes = bytes.saturating_add(names_bytes(&plan.body_functions));
        }
        for instruction in &function.code {
            let owned = match instruction {
                JsInstruction::Constant {
                    value: JsConstant::String(text),
                    ..
                } => constant_string_bytes(text.len()),
                JsInstruction::BigIntLiteral { value, .. } => constant_string_bytes(value.len()),
                JsInstruction::RegExp { source, flags, .. } => {
                    (source.capacity() + flags.capacity()) * 2
                }
                JsInstruction::TemplateObject { cooked, raw, .. } => {
                    cooked.capacity() * std::mem::size_of::<Option<Arc<[u16]>>>()
                        + raw.capacity() * std::mem::size_of::<Arc<[u16]>>()
                        + cooked
                            .iter()
                            .flatten()
                            .chain(raw)
                            .map(|text| constant_string_bytes(text.len()))
                            .sum::<usize>()
                }
                JsInstruction::GetName { name, .. }
                | JsInstruction::ResolveNameReference { name, .. }
                | JsInstruction::DeleteName { name, .. }
                | JsInstruction::WithObject { name, .. }
                | JsInstruction::WithReference { name, .. }
                | JsInstruction::TypeOfName { name, .. }
                | JsInstruction::ProbeUnresolvableName { name, .. }
                | JsInstruction::SetName { name, .. }
                | JsInstruction::DeclareFunction { name, .. }
                | JsInstruction::InitializeName { name, .. }
                | JsInstruction::DeclareAnnexB { name, .. }
                | JsInstruction::SetAnnexB { name, .. }
                | JsInstruction::DeclareName { name }
                | JsInstruction::NamedClosure { name, .. }
                | JsInstruction::PrivateGet { name, .. }
                | JsInstruction::PrivateSet { name, .. }
                | JsInstruction::PrivateIn { name, .. }
                | JsInstruction::ClassPrivateMethod { name, .. } => name.capacity(),
                JsInstruction::Class { name, .. }
                | JsInstruction::ClassWithPrototype { name, .. } => name.capacity(),
                JsInstruction::ThrowTypeError { message }
                | JsInstruction::ThrowReferenceError { message } => message.capacity(),
                JsInstruction::EnterScope { names }
                | JsInstruction::CloneScope { names }
                | JsInstruction::EnterPrivateScope { names } => names_bytes(names),
                JsInstruction::EnterLexicalScope { bindings } => lexicals_bytes(bindings),
                JsInstruction::Array { items, .. } => {
                    items.capacity() * std::mem::size_of::<Option<u16>>()
                }
                JsInstruction::Call { args, .. }
                | JsInstruction::Construct { args, .. }
                | JsInstruction::SuperCall { args, .. }
                | JsInstruction::DirectEval { args, .. } => {
                    args.capacity() * std::mem::size_of::<u16>()
                }
                JsInstruction::CopyDataPropertiesExcept { excluded, .. } => {
                    excluded.capacity() * std::mem::size_of::<u16>()
                }
                JsInstruction::GeneratorStart
                | JsInstruction::Await { .. }
                | JsInstruction::Yield { .. }
                | JsInstruction::YieldResult { .. }
                | JsInstruction::YieldDelegate { .. }
                | JsInstruction::GeneratorReturn { .. }
                | JsInstruction::Constant { .. }
                | JsInstruction::GetArgument { .. }
                | JsInstruction::RestArguments { .. }
                | JsInstruction::EnterFunctionBody
                | JsInstruction::StoreNameReference { .. }
                | JsInstruction::Move { .. }
                | JsInstruction::This { .. }
                | JsInstruction::NewTarget { .. }
                | JsInstruction::ClassMethod { .. }
                | JsInstruction::ClassField { .. }
                | JsInstruction::ClassStaticBlock { .. }
                | JsInstruction::ClassInitialize { .. }
                | JsInstruction::ValidateClassHeritage { .. }
                | JsInstruction::SuperGet { .. }
                | JsInstruction::SuperSet { .. }
                | JsInstruction::SuperReference { .. }
                | JsInstruction::SuperConstructor { .. }
                | JsInstruction::ForwardSuper { .. }
                | JsInstruction::ToString { .. }
                | JsInstruction::PrimitiveToString { .. }
                | JsInstruction::ToPropertyKey { .. }
                | JsInstruction::PrimitiveToPropertyKey { .. }
                | JsInstruction::PrimitiveHint { .. }
                | JsInstruction::RequireObjectCoercible { .. }
                | JsInstruction::WellKnownSymbol { .. }
                | JsInstruction::ExitScope
                | JsInstruction::EnterWith { .. }
                | JsInstruction::Object { .. }
                | JsInstruction::Closure { .. }
                | JsInstruction::MakeMethod { .. }
                | JsInstruction::LiteralPrototype { .. }
                | JsInstruction::SetFunctionName { .. }
                | JsInstruction::DefineAccessor { .. }
                | JsInstruction::DefineDataProperty { .. }
                | JsInstruction::CopyDataProperties { .. }
                | JsInstruction::GetProperty { .. }
                | JsInstruction::SetProperty { .. }
                | JsInstruction::DeleteProperty { .. }
                | JsInstruction::Unary { .. }
                | JsInstruction::Binary { .. }
                | JsInstruction::Jump { .. }
                | JsInstruction::AbruptJump { .. }
                | JsInstruction::JumpIfFalse { .. }
                | JsInstruction::Return { .. }
                | JsInstruction::Throw { .. }
                | JsInstruction::Rethrow { .. }
                | JsInstruction::PushCatch { .. }
                | JsInstruction::PopCatch
                | JsInstruction::PushFinally { .. }
                | JsInstruction::RunFinally { .. }
                | JsInstruction::EndFinally
                | JsInstruction::PopFinally
                | JsInstruction::GetAsyncIterator { .. }
                | JsInstruction::AsyncIteratorStep { .. }
                | JsInstruction::AsyncIteratorClose { .. }
                | JsInstruction::GetIterator { .. }
                | JsInstruction::GetIteratorFromMethod { .. }
                | JsInstruction::ArgumentsNew { .. }
                | JsInstruction::ArgumentsAppend { .. }
                | JsInstruction::ArgumentsDrop { .. }
                | JsInstruction::CallArguments { .. }
                | JsInstruction::ConstructArguments { .. }
                | JsInstruction::DirectEvalArguments { .. }
                | JsInstruction::SuperCallArguments { .. }
                | JsInstruction::IteratorStep { .. }
                | JsInstruction::IteratorSkip { .. }
                | JsInstruction::IteratorValue { .. }
                | JsInstruction::IteratorClose { .. }
                | JsInstruction::ForInKeys { .. }
                | JsInstruction::ForInPresent { .. }
                | JsInstruction::ImportCall { .. }
                | JsInstruction::ImportMeta { .. } => 0,
            };
            bytes = bytes.saturating_add(owned);
        }
    }
    bytes
}

/// Marker binding of the environment that holds a simple catch parameter.
/// No identifier can spell it.
const CATCH_SCOPE: &str = "\0catch";
fn key(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
/// `candidate == key(text)` without building the code units, for the
/// property scans that run on every call and every function object.
fn key_is(candidate: &Key, text: &str) -> bool {
    matches!(candidate, Key::String(units) if units.iter().copied().eq(text.encode_utf16()))
}
fn pkey(text: &str) -> Key {
    Key::String(key(text))
}
fn property_index(name: &Key) -> Option<u32> {
    name.as_string().and_then(array_index)
}
// Shared string payloads are conservatively charged per live reference; this
// can overcount, but never hides retained text behind cheap Arc clones.
fn value_bytes(value: &JsValue) -> usize {
    std::mem::size_of::<JsValue>()
        + match value {
            JsValue::String(text) => text.len() * 2 + 2 * std::mem::size_of::<usize>(),
            JsValue::HostFunction(name) => name.capacity(),
            JsValue::Symbol(symbol) => symbol.owned_bytes(),
            JsValue::BigInt(value) => value.owned_bytes(),
            _ => 0,
        }
}
fn completion_bytes(completion: &Completion) -> usize {
    match completion {
        Completion::Return(value) | Completion::GeneratorReturn(value) => value_bytes(value),
        Completion::Throw {
            value, source_url, ..
        } => value_bytes(value) + source_url.capacity(),
        _ => 0,
    }
}
fn entry_bytes(entry: &HeapEntry) -> usize {
    128 + gc_heap::MARK_BYTES
        + match entry {
            HeapEntry::FunctionContext {
                this, new_target, ..
            } => {
                std::mem::size_of::<bool>()
                    + this.as_ref().map_or(0, value_bytes)
                    + value_bytes(new_target)
            }
            HeapEntry::PrivateName(name) => name.capacity(),
            HeapEntry::PromiseResolved(_) => std::mem::size_of::<bool>(),
            HeapEntry::AsyncState(state) => state.bytes(),
            HeapEntry::ClassElements(state) => state.bytes(),
            HeapEntry::Environment {
                bindings,
                private_names,
                ..
            } => {
                std::mem::size_of_val(private_names)
                    + private_names.as_ref().map_or(0, |names| names.bytes())
                    + bindings
                        .iter()
                        .map(|(name, binding)| {
                            name.len() + binding.value.as_ref().map_or(0, value_bytes) + 96
                        })
                        .sum::<usize>()
            }
            HeapEntry::Object(object) => {
                std::mem::size_of_val(&object.class_data)
                    + object.class_data.as_ref().map_or(0, |data| data.bytes())
                    + object
                        .properties
                        .iter()
                        .map(|p| {
                            p.key.owned_bytes()
                                + value_bytes(&p.value)
                                + p.getter.as_ref().map_or(0, value_bytes)
                                + p.setter.as_ref().map_or(0, value_bytes)
                                + 96
                        })
                        .sum::<usize>()
                    + match &object.kind {
                        ObjectKind::RegExp(regex) => regex.heap_bytes(),
                        ObjectKind::ArrayBuffer(buffer) => {
                            buffer.heap_bytes()
                                + (object.properties.capacity() * std::mem::size_of::<Property>())
                                    .saturating_sub(
                                        object.properties.len()
                                            * (96 + std::mem::size_of::<JsValue>()),
                                    )
                        }
                        ObjectKind::DataView(_) => {
                            std::mem::size_of::<binary_data::View>()
                                + (object.properties.capacity() * std::mem::size_of::<Property>())
                                    .saturating_sub(
                                        object.properties.len()
                                            * (96 + std::mem::size_of::<JsValue>()),
                                    )
                        }
                        ObjectKind::BigIntOperation(state) => state.heap_bytes(),
                        ObjectKind::TypedMethodScratch(state) => state.heap_bytes(),
                        ObjectKind::ArrayCopyScratch(state) => state.heap_bytes(),
                        ObjectKind::TypedArray(_) => {
                            std::mem::size_of::<typed_arrays::TypedView>()
                                + (object.properties.capacity() * std::mem::size_of::<Property>())
                                    .saturating_sub(
                                        object.properties.len()
                                            * (96 + std::mem::size_of::<JsValue>()),
                                    )
                        }
                        ObjectKind::Arguments { mapped, .. } => {
                            mapped.values().map(|name| name.len() + 32).sum::<usize>()
                                + (object.properties.capacity() * std::mem::size_of::<Property>())
                                    .saturating_sub(
                                        object.properties.len()
                                            * (96 + std::mem::size_of::<JsValue>()),
                                    )
                        }
                        ObjectKind::Array(_) | ObjectKind::Ordinary | ObjectKind::IsHtmlDda => {
                            (object.properties.capacity() * std::mem::size_of::<Property>())
                                .saturating_sub(
                                    object.properties.len() * (96 + std::mem::size_of::<JsValue>()),
                                )
                        }
                        ObjectKind::Function { .. } => 0,
                        ObjectKind::Builtin(name) => name.len(),
                        ObjectKind::Boxed(value) => value_bytes(value),
                        ObjectKind::Json(state) => state.heap_bytes(),
                        ObjectKind::LegacyString(state) => state.heap_bytes(),
                        ObjectKind::HtmlString(state) => state.heap_bytes(),
                        ObjectKind::DynamicFunction(state) => state.heap_bytes(),
                        ObjectKind::Promise(state) => state.bytes() + property_spare_bytes(object),
                        ObjectKind::PromiseCapability(state) => {
                            state.bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::PromiseFunction(state) => {
                            state.bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::PromiseCombinator(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::Generator(state) => {
                            state.heap_bytes()
                                + (object.properties.capacity() * std::mem::size_of::<Property>())
                                    .saturating_sub(
                                        object.properties.len()
                                            * (96 + std::mem::size_of::<JsValue>()),
                                    )
                        }
                        ObjectKind::AsyncGenerator(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::AsyncFromSyncIterator(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::IteratorRecord(state) => state.heap_bytes(),
                        ObjectKind::IteratorHelper(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::IteratorWrapper(_) | ObjectKind::RegExpStringIterator(_) => {
                            property_spare_bytes(object)
                        }
                        ObjectKind::Collection(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::WeakCollection(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::WeakRef(_) => {
                            std::mem::size_of::<weak_refs::WeakTarget>()
                                + property_spare_bytes(object)
                        }
                        ObjectKind::FinalizationRegistry(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::Proxy(_) => {
                            std::mem::size_of::<proxy::ProxyData>() + property_spare_bytes(object)
                        }
                        ObjectKind::CollectionIterator(state) => {
                            state.heap_bytes() + property_spare_bytes(object)
                        }
                        ObjectKind::ArgumentList(state) => state.heap_bytes(),
                        ObjectKind::ObjectSpread(state) => state.heap_bytes(),
                        ObjectKind::NameReference(state) => state.heap_bytes(),
                        ObjectKind::NativeIterator(state) => state.heap_bytes(),
                        ObjectKind::Bound { target, this, args } => {
                            (object.properties.capacity() * std::mem::size_of::<Property>())
                                .saturating_sub(
                                    object.properties.len() * (96 + std::mem::size_of::<JsValue>()),
                                )
                                + value_bytes(target)
                                + value_bytes(this)
                                + args.iter().map(value_bytes).sum::<usize>()
                                + (args.capacity() - args.len()) * std::mem::size_of::<JsValue>()
                        }
                        _ => 0,
                    }
            }
        }
}
fn property_spare_bytes(object: &Object) -> usize {
    (object.properties.capacity() * std::mem::size_of::<Property>())
        .saturating_sub(object.properties.len() * (96 + std::mem::size_of::<JsValue>()))
}
fn is_object(value: &JsValue) -> bool {
    matches!(
        value,
        JsValue::Object(_) | JsValue::HostObject(_) | JsValue::HostFunction(_)
    )
}
fn same_value(left: &JsValue, right: &JsValue) -> bool {
    match (left, right) {
        (JsValue::Number(left), JsValue::Number(right)) => {
            (left.is_nan() && right.is_nan())
                || (left == right
                    && (*left != 0.0 || left.is_sign_negative() == right.is_sign_negative()))
        }
        _ => strict_equal(left, right),
    }
}
fn strict_equal(left: &JsValue, right: &JsValue) -> bool {
    left == right
}
fn array_index(name: &[u16]) -> Option<u32> {
    if name.is_empty() || name.len() > 10 || name.len() > 1 && name[0] == 48 {
        return None;
    }
    let mut index = 0u32;
    for unit in name {
        if !(48..=57).contains(unit) {
            return None;
        }
        index = index.checked_mul(10)?.checked_add(u32::from(*unit - 48))?
    }
    if index == u32::MAX { None } else { Some(index) }
}
fn to_i32(number: f64) -> i32 {
    if !number.is_finite() || number == 0.0 {
        0
    } else {
        number.trunc().rem_euclid(4_294_967_296.0) as u32 as i32
    }
}
fn number_string(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else if value == 0.0 {
        "0".into()
    } else if value.abs() >= 1e21 || value.abs() < 1e-6 {
        let string = format!("{value:e}");
        if let Some((mantissa, exponent)) = string.split_once('e') {
            let exponent = exponent.parse::<i32>().unwrap_or(0);
            format!(
                "{mantissa}e{}{exponent}",
                if exponent >= 0 { "+" } else { "" }
            )
        } else {
            string
        }
    } else {
        value.to_string()
    }
}
// https://262.ecma-international.org/16.0/#sec-regexp.escape
fn regexp_escape(text: &[u16]) -> Vec<u16> {
    fn hex(output: &mut Vec<u16>, prefix: u8, value: u32, width: usize) {
        output.push(u16::from(b'\\'));
        output.push(u16::from(prefix));
        output.extend(format!("{value:0width$x}").encode_utf16());
    }
    let mut output = Vec::with_capacity(text.len());
    for unit in char::decode_utf16(text.iter().copied()) {
        let ch = match unit {
            Ok(ch) => ch,
            Err(error) => {
                hex(&mut output, b'u', u32::from(error.unpaired_surrogate()), 4);
                continue;
            }
        };
        if output.is_empty() && ch.is_ascii_alphanumeric() {
            hex(&mut output, b'x', ch as u32, 2);
            continue;
        }
        let control = match ch {
            '\t' => Some('t'),
            '\n' => Some('n'),
            '\u{b}' => Some('v'),
            '\u{c}' => Some('f'),
            '\r' => Some('r'),
            _ => None,
        };
        if let Some(letter) = control {
            output.extend([u16::from(b'\\'), letter as u16]);
        } else if "^$\\.*+?()[]{}|/".contains(ch) {
            output.extend([u16::from(b'\\'), ch as u16]);
        } else if ",-=<>#&!%:;@~'`\"".contains(ch)
            || ch == '\u{feff}'
            || ch == '\u{2028}'
            || ch == '\u{2029}'
            || matches!(
                ch,
                ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                    ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
            )
        {
            if (ch as u32) <= 0xff {
                hex(&mut output, b'x', ch as u32, 2);
            } else {
                let mut buffer = [0; 2];
                for unit in ch.encode_utf16(&mut buffer) {
                    hex(&mut output, b'u', u32::from(*unit), 4);
                }
            }
        } else {
            let mut buffer = [0; 2];
            output.extend(ch.encode_utf16(&mut buffer).iter().copied());
        }
    }
    output
}
fn now_millis() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}
fn relative_index(number: f64, length: usize) -> usize {
    // ToIntegerOrInfinity precedes the negative-relative branch. In particular,
    // -0.5 becomes -0 and denotes index zero, not the end of the sequence.
    let number = number.trunc();
    if number.is_nan() {
        0
    } else if number < 0.0 {
        (length as f64 + number).max(0.0) as usize
    } else {
        number.min(length as f64) as usize
    }
}
fn clamped_index(number: f64, length: usize) -> usize {
    if number.is_nan() {
        0
    } else {
        number.max(0.0).min(length as f64) as usize
    }
}

impl JsRuntime {
    /// GetTemplateObject: one frozen strings array with a frozen `raw` array per
    /// site and realm, created on first evaluation.
    fn template_object(
        &mut self,
        site: u32,
        cooked: Vec<Option<Arc<[u16]>>>,
        raw: Vec<Arc<[u16]>>,
    ) -> ResultValue {
        let program = self.frames.last().expect("executing frame").program;
        if let Some(id) = self.template_objects.get(&(program, site)) {
            return Ok(JsValue::Object(*id));
        }
        let raw = self.array(
            raw.into_iter()
                .map(|text| Some(JsValue::String(text)))
                .collect(),
        )?;
        let template = self.array(
            cooked
                .into_iter()
                .map(|text| Some(text.map_or(JsValue::Undefined, JsValue::String)))
                .collect(),
        )?;
        let (JsValue::Object(raw_id), JsValue::Object(id)) = (&raw, &template) else {
            unreachable!("fresh template arrays")
        };
        let (raw_id, id) = (*raw_id, *id);
        self.hidden(id, "raw", raw)?;
        for object in [raw_id, id] {
            let object = self.get_object_mut(object)?;
            object.extensible = false;
            for property in &mut object.properties {
                property.writable = false;
                property.configurable = false;
            }
        }
        self.charge_bytes(TEMPLATE_SITE_BYTES)?;
        self.template_objects.insert((program, site), id);
        Ok(template)
    }
    /// Builds a pattern under this runtime's bounds and records its shape.
    pub(super) fn build_regex(
        &mut self,
        source: Vec<u16>,
        flags: &[u16],
    ) -> Result<Regex, JsException> {
        let regex = Regex::with_limits(source, flags, self.limits.regexp)?;
        let [groups, terms, nesting] = regex.structure();
        let stats = &mut self.stats;
        stats.peak_regexp_groups = stats.peak_regexp_groups.max(groups);
        stats.peak_regexp_terms = stats.peak_regexp_terms.max(terms);
        stats.peak_regexp_nesting = stats.peak_regexp_nesting.max(nesting);
        Ok(regex)
    }
    /// One search with the fuel this job has left; records the states held.
    pub(super) fn search_regex(
        &mut self,
        regex: &Regex,
        text: &[u16],
        start: usize,
    ) -> Result<(Option<Match>, u64), JsError> {
        let available = self.limits.fuel.saturating_sub(self.job_fuel);
        let (matched, units, states) = regex.execute_observed(text, start, available)?;
        self.stats.peak_regexp_states = self.stats.peak_regexp_states.max(states);
        Ok((matched, units))
    }
    fn new_regex(&mut self, source: Vec<u16>, flags: Vec<u16>) -> ResultValue {
        let regex = self.build_regex(source, &flags)?;
        self.charge_category(regex.source.len() as u64, ChargeKind::Regex)?;
        let value = self.object(ObjectKind::RegExp(regex), Some(self.regex_prototype))?;
        let JsValue::Object(id) = value else {
            return Err(JsError::Internal("RegExp allocation returned a non-object".into()).into());
        };
        self.hidden(id, "lastIndex", JsValue::Number(0.0))?;
        let property = self
            .get_object_mut(id)?
            .properties
            .last_mut()
            .ok_or_else(|| JsError::Internal("RegExp lastIndex is missing".into()))?;
        property.writable = true;
        property.configurable = false;
        Ok(value)
    }
    fn regex(&self, value: &JsValue) -> Option<Regex> {
        if let JsValue::Object(id) = value
            && let Ok(Object {
                kind: ObjectKind::RegExp(regex),
                ..
            }) = self.get_object(*id)
        {
            return Some(regex.clone());
        }
        None
    }
    fn regex_exec(&mut self, value: &JsValue, text: &[u16]) -> Result<Option<Match>, Fault> {
        let JsValue::Object(id) = value else {
            return Err(JsException::type_error("RegExp receiver required").into());
        };
        let regex = self
            .regex(value)
            .ok_or_else(|| JsException::type_error("RegExp receiver required"))?;
        let start = if regex.global || regex.sticky {
            let value = self
                .get_object(*id)?
                .properties
                .iter()
                .find(|p| key_is(&p.key, "lastIndex"))
                .map(|p| p.value.clone())
                .unwrap_or(JsValue::Number(0.0));
            self.number_value(&value)?.max(0.0) as usize
        } else {
            0
        };
        let (result, units) = self.search_regex(&regex, text, start)?;
        self.charge_category(units, ChargeKind::Regex)?;
        if regex.global || regex.sticky {
            self.own_set(
                *id,
                key("lastIndex"),
                JsValue::Number(result.as_ref().map_or(0.0, |matched| matched.end as f64)),
            )?
        }
        Ok(result)
    }
    fn replacement_matches(
        &mut self,
        pattern: &JsValue,
        text: &[u16],
    ) -> Result<Vec<Match>, Fault> {
        if let Some(regex) = self.regex(pattern) {
            if regex.global {
                let JsValue::Object(id) = pattern else {
                    unreachable!()
                };
                self.own_set(*id, key("lastIndex"), JsValue::Number(0.0))?;
            }
            let mut result = Vec::new();
            while let Some(matched) = self.regex_exec(pattern, text)? {
                let end = matched.end;
                let empty = matched.start == end;
                result.push(matched);
                self.charge_bytes(64 + result.last().map_or(0, |m| m.captures.len() * 24))?;
                if !regex.global {
                    break;
                }
                if empty {
                    let JsValue::Object(id) = pattern else {
                        unreachable!()
                    };
                    let next =
                        regexp_results::advance_string_index(text, end, regex.full_unicode());
                    self.own_set(*id, key("lastIndex"), JsValue::Number(next as f64))?;
                }
            }
            Ok(result)
        } else {
            let pattern = self.coerce_string_key(pattern)?;
            Ok(self
                .find_units(text, &pattern, 0, false)?
                .map_or_else(Vec::new, |start| {
                    vec![Match {
                        start,
                        end: start + pattern.len(),
                        captures: vec![Some((start, start + pattern.len()))],
                    }]
                }))
        }
    }
    fn replace_callback(
        &mut self,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let text = self.coerce_units(&this)?;
        let pattern = args.first().cloned().unwrap_or(JsValue::Undefined);
        let callback = args.get(1).cloned().unwrap_or(JsValue::Undefined);
        let matches = self.replacement_matches(&pattern, &text)?;
        let regex = self.regex(&pattern);
        let mut cursor = 0;
        let mut entries = Vec::new();
        for matched in matches {
            let prefix = JsValue::utf16(text[cursor..matched.start].to_vec());
            let mut args = matched
                .captures
                .iter()
                .copied()
                .map(|capture| {
                    Some(capture.map_or(JsValue::Undefined, |(a, b)| {
                        JsValue::utf16(text[a..b].to_vec())
                    }))
                })
                .collect::<Vec<_>>();
            args.push(Some(JsValue::Number(matched.start as f64)));
            args.push(Some(JsValue::utf16(text.clone())));
            if let Some(regex) = &regex {
                let groups = self.regex_groups(regex, &matched, |_, _, (a, b)| {
                    Ok(JsValue::utf16(text[a..b].to_vec()))
                })?;
                if !matches!(groups, JsValue::Undefined) {
                    args.push(Some(groups));
                }
            }
            let args = self.array(args)?;
            let entry = self.array(vec![Some(prefix), Some(args)])?;
            entries.push(Some(entry));
            cursor = matched.end;
        }
        let entries = self.array(entries)?;
        let suffix = JsValue::utf16(text[cursor..].to_vec());
        let function = self.replacement_function()?;
        self.invoke(
            function,
            JsValue::Undefined,
            vec![callback, entries, suffix],
            destination,
            false,
            host,
        )
    }
    fn replacement_function(&mut self) -> Result<JsValue, JsError> {
        let name = "[[replacementCallback]]";
        if let Some(value) = self.retained.values().find(|value| {
            if let JsValue::Object(id) = value {
                self.get_object(*id).is_ok_and(|object| {
                    object
                        .properties
                        .iter()
                        .any(|p| key_is(&p.key, "name") && p.value == JsValue::string(name))
                })
            } else {
                false
            }
        }) {
            return Ok(value.clone());
        }
        use JsBinaryOp as B;
        use JsConstant as C;
        use JsInstruction as I;
        let code = vec![
            I::GetName {
                dst: 0,
                name: "callback".into(),
            },
            I::GetName {
                dst: 1,
                name: "entries".into(),
            },
            I::GetName {
                dst: 2,
                name: "suffix".into(),
            },
            I::Constant {
                dst: 3,
                value: C::Number(0.0),
            },
            I::Constant {
                dst: 4,
                value: C::Number(1.0),
            },
            I::Constant {
                dst: 5,
                value: C::Undefined,
            },
            I::Constant {
                dst: 6,
                value: C::String(Vec::new().into()),
            },
            I::Constant {
                dst: 7,
                value: C::String(key("length").into()),
            },
            I::GetProperty {
                dst: 7,
                object: 1,
                key: 7,
            },
            I::Constant {
                dst: 8,
                value: C::String(key("apply").into()),
            },
            I::GetProperty {
                dst: 8,
                object: 0,
                key: 8,
            },
            I::Constant {
                dst: 9,
                value: C::Number(0.0),
            },
            I::Binary {
                dst: 10,
                op: B::Less,
                left: 9,
                right: 7,
            },
            I::JumpIfFalse {
                condition: 10,
                target: 23,
            },
            I::GetProperty {
                dst: 10,
                object: 1,
                key: 9,
            },
            I::GetProperty {
                dst: 11,
                object: 10,
                key: 3,
            },
            I::Binary {
                dst: 6,
                op: B::Add,
                left: 6,
                right: 11,
            },
            I::GetProperty {
                dst: 11,
                object: 10,
                key: 4,
            },
            I::Call {
                dst: 11,
                callee: 8,
                this: 0,
                args: vec![5, 11],
            },
            I::Binary {
                dst: 6,
                op: B::Add,
                left: 6,
                right: 11,
            },
            I::Binary {
                dst: 9,
                op: B::Add,
                left: 9,
                right: 4,
            },
            I::Jump { target: 12 },
            I::Return { value: 6 },
            I::Binary {
                dst: 6,
                op: B::Add,
                left: 6,
                right: 2,
            },
            I::Return { value: 6 },
        ];
        let function = JsFunction {
            name: name.into(),
            params: vec!["callback".into(), "entries".into(), "suffix".into()],
            parameter_plan: None,
            locals: Vec::new(),
            lexicals: Vec::new(),
            arrow: false,
            generator: false,
            async_function: false,
            code,
            register_count: 12,
            strict: true,
            locations: Vec::new(),
        };
        let id = self.add_helper_program(JsProgram {
            module: None,
            source: None,
            source_url: "rustscript:builtin".into(),
            functions: vec![function],
            entry: 0,
        })?;
        let value = self.closure(id, 0, self.global_env)?;
        self.retain(value.clone());
        Ok(value)
    }
}
fn uri_transform(text: &[u16], name: &str) -> Result<Vec<u16>, JsException> {
    let encode = name.starts_with("encode");
    let component = name.ends_with("Component");
    if encode {
        let text = String::from_utf16(text)
            .map_err(|_| JsException::new("URIError", "unpaired UTF-16 surrogate"))?;
        let mut output = String::new();
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric()
                || b"-_.!~*'()".contains(&byte)
                || !component && b";/?:@&=+$,#".contains(&byte)
            {
                output.push(char::from(byte))
            } else {
                output.push('%');
                output.push(char::from(b"0123456789ABCDEF"[usize::from(byte >> 4)]));
                output.push(char::from(b"0123456789ABCDEF"[usize::from(byte & 15)]));
            }
        }
        Ok(key(&output))
    } else {
        let mut output = Vec::new();
        let mut i = 0;
        while i < text.len() {
            if text[i] != 37 {
                output.push(text[i]);
                i += 1;
                continue;
            }
            let start = i;
            let byte = uri_byte(text, i)?;
            i += 3;
            if byte < 128 {
                if !component && b";/?:@&=+$,#".contains(&byte) {
                    output.extend(&text[start..i])
                } else {
                    output.push(u16::from(byte))
                }
                continue;
            }
            let count = if byte & 0xe0 == 0xc0 {
                2
            } else if byte & 0xf0 == 0xe0 {
                3
            } else if byte & 0xf8 == 0xf0 {
                4
            } else {
                return Err(JsException::new("URIError", "invalid UTF-8 escape"));
            };
            let mut bytes = [0u8; 4];
            bytes[0] = byte;
            for slot in &mut bytes[1..count] {
                *slot = uri_byte(text, i)?;
                i += 3
            }
            let decoded = std::str::from_utf8(&bytes[..count])
                .map_err(|_| JsException::new("URIError", "invalid UTF-8 escape"))?;
            output.extend(decoded.encode_utf16());
        }
        Ok(output)
    }
}
fn uri_byte(text: &[u16], index: usize) -> Result<u8, JsException> {
    if text.get(index) != Some(&37) {
        return Err(JsException::new("URIError", "invalid percent escape"));
    }
    let hex = |unit: Option<&u16>| {
        unit.and_then(|u| char::from_u32(u32::from(*u)))
            .and_then(|c| c.to_digit(16))
    };
    match (hex(text.get(index + 1)), hex(text.get(index + 2))) {
        (Some(a), Some(b)) => Ok((a * 16 + b) as u8),
        _ => Err(JsException::new("URIError", "invalid percent escape")),
    }
}

impl JsRuntime {
    fn cached_helper(&self, name: &str) -> Option<JsValue> {
        self.retained
            .values()
            .find(|value| {
                if let JsValue::Object(id) = value {
                    *id & realms::NAMESPACE_MASK == self.realm
                        && self.get_object(*id).is_ok_and(|object| {
                        matches!(object.kind, ObjectKind::Function { program, .. }
                            if self.helper_programs[program as usize / 64] & (1 << (program % 64)) != 0)
                            && object
                            .properties
                            .iter()
                            .any(|p| key_is(&p.key, "name") && p.value == JsValue::string(name))
                    })
                } else {
                    false
                }
            })
            .cloned()
    }
    fn save_helper(
        &mut self,
        name: String,
        params: Vec<String>,
        code: Vec<JsInstruction>,
        registers: u16,
    ) -> Result<JsValue, JsError> {
        self.save_execution_helper(name, params, code, registers, false)
    }
    pub(super) fn save_async_helper(
        &mut self,
        name: String,
        params: Vec<String>,
        code: Vec<JsInstruction>,
        registers: u16,
    ) -> Result<JsValue, JsError> {
        self.save_execution_helper(name, params, code, registers, true)
    }
    fn save_execution_helper(
        &mut self,
        name: String,
        params: Vec<String>,
        code: Vec<JsInstruction>,
        registers: u16,
        asynchronous: bool,
    ) -> Result<JsValue, JsError> {
        let function = JsFunction {
            name,
            params,
            parameter_plan: None,
            locals: Vec::new(),
            lexicals: Vec::new(),
            arrow: false,
            generator: false,
            async_function: asynchronous,
            code,
            register_count: registers,
            strict: true,
            locations: Vec::new(),
        };
        let id = self.add_helper_program(JsProgram {
            module: None,
            source: None,
            source_url: "rustscript:builtin".into(),
            functions: vec![function],
            entry: 0,
        })?;
        let closure = self.closure(id, 0, self.global_env)?;
        self.retain(closure.clone());
        Ok(closure)
    }
    fn coercion_function(
        &mut self,
        binary: Option<JsBinaryOp>,
        unary: Option<JsUnaryOp>,
        string: bool,
        boxed: bool,
    ) -> Result<JsValue, JsError> {
        let name = format!("[[coerce:{binary:?}:{unary:?}:{string}:{boxed}]]");
        if let Some(value) = self.cached_helper(&name) {
            return Ok(value);
        }
        use JsInstruction as I;
        let mut code = vec![
            I::GetName {
                dst: 0,
                name: "left".into(),
            },
            I::GetName {
                dst: 1,
                name: "right".into(),
            },
            I::GetName {
                dst: 2,
                name: "converter".into(),
            },
            I::GetName {
                dst: 3,
                name: "hint".into(),
            },
            I::Constant {
                dst: 4,
                value: JsConstant::Undefined,
            },
            I::Call {
                dst: 0,
                callee: 2,
                this: 4,
                args: vec![0, 3],
            },
        ];
        if let Some(op) = binary {
            let numeric = matches!(
                op,
                JsBinaryOp::Subtract
                    | JsBinaryOp::Multiply
                    | JsBinaryOp::Divide
                    | JsBinaryOp::Remainder
                    | JsBinaryOp::Exponent
                    | JsBinaryOp::BitAnd
                    | JsBinaryOp::BitOr
                    | JsBinaryOp::BitXor
                    | JsBinaryOp::LeftShift
                    | JsBinaryOp::RightShift
                    | JsBinaryOp::UnsignedRightShift
            );
            // Numeric operators complete the left ToNumeric before beginning
            // the right conversion. Add/comparison instead obtain both
            // primitives first, as required by their distinct algorithms.
            if numeric {
                code.push(I::Unary {
                    dst: 0,
                    op: JsUnaryOp::ToNumeric,
                    value: 0,
                });
            }
            code.push(I::Call {
                dst: 1,
                callee: 2,
                this: 4,
                args: vec![1, 3],
            });
            if numeric {
                code.push(I::Unary {
                    dst: 1,
                    op: JsUnaryOp::ToNumeric,
                    value: 1,
                });
            }
            code.push(I::Binary {
                dst: 0,
                op,
                left: 0,
                right: 1,
            })
        } else if string {
            code.push(I::PrimitiveToString { dst: 0, value: 0 })
        } else if let Some(op) = unary {
            code.push(I::Unary {
                dst: 0,
                op,
                value: 0,
            })
        }
        if boxed {
            code.push(I::GetName {
                dst: 1,
                name: "boxer".into(),
            });
            code.push(I::Call {
                dst: 0,
                callee: 1,
                this: 4,
                args: vec![0],
            });
        }
        code.push(I::Return { value: 0 });
        self.save_helper(
            name,
            vec![
                "left".into(),
                "right".into(),
                "converter".into(),
                "hint".into(),
                "boxer".into(),
            ],
            code,
            5,
        )
    }
}
