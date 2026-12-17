//! ECMAScript modules, ECMA-262 2025 §16.2: module records, loading through
//! the host, linking, module namespace objects, evaluation with top-level
//! await, dynamic `import()` and `import.meta`.
//!
//! Loading and linking run natively because they execute no guest code.
//! Evaluation runs module bodies, so Evaluate, InnerModuleEvaluation and the
//! async completion steps are verified bytecode helpers around one private
//! intrinsic, like the Proxy internal methods: module bodies keep ordinary
//! yielding, exception and quota behavior.
//!
//! A module namespace object is an internal Proxy over a target that already
//! has the namespace's shape. Every path that dispatches Proxy traps therefore
//! handles namespaces, and only the four internal methods whose results depend
//! on live bindings have traps.
use super::*;
use JsBinaryOp as B;
use JsInstruction as I;
use helper_asm::Asm;

pub(super) const PRIVATE: &str = "[[module]]";
const TRAP_GET: &str = "[[module.get]]";
const TRAP_SET: &str = "[[module.set]]";
const TRAP_DESCRIBE: &str = "[[module.getOwnPropertyDescriptor]]";
const TRAP_DEFINE: &str = "[[module.defineProperty]]";
const TRAPS: [(&str, &str); 4] = [
    ("get", TRAP_GET),
    ("set", TRAP_SET),
    ("getOwnPropertyDescriptor", TRAP_DESCRIBE),
    ("defineProperty", TRAP_DEFINE),
];
/// The binding of `export default` when the exported value has no name.
const DEFAULT_BINDING: &str = "*default*";
/// Programs compiled from strings have no module identity of their own.
const DYNAMIC_URLS: [&str; 2] = ["<eval>", "<Function>"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Unlinked,
    Linking,
    Linked,
    Evaluating,
    EvaluatingAsync,
    Evaluated,
}
/// [[AsyncEvaluationOrder]]: unset, a position in the execution order, or done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AsyncOrder {
    Unset,
    At(u64),
    Done,
}
/// A ResolvedBinding Record: a binding in a module's environment, or the
/// namespace object of a module (`export * as name`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Binding { module: u32, name: String },
    Namespace(u32),
}
enum Resolution {
    Found(Target),
    Missing,
    Ambiguous,
}
struct Capability {
    promise: u64,
    resolve: JsValue,
    reject: JsValue,
}
struct Record {
    url: String,
    /// The module's bytecode; None for a synthetic (JSON) module.
    program: Option<u32>,
    /// The module of each request, in request order, once the graph loaded.
    requested: Vec<u32>,
    loaded: bool,
    status: Status,
    environment: u64,
    namespace: u64,
    /// The namespace's exports sorted by code unit order.
    exports: Vec<(Vec<u16>, Target)>,
    meta: u64,
    error: Option<JsValue>,
    dfs_index: u32,
    dfs_ancestor: u32,
    cycle_root: u32,
    has_tla: bool,
    async_order: AsyncOrder,
    capability: Option<Capability>,
    async_parents: Vec<u32>,
    pending: u32,
}

#[derive(Default)]
pub(super) struct ModuleState {
    records: Vec<Record>,
    by_program: BTreeMap<u32, u32>,
    /// Resolved URL and `type` attribute to module record.
    by_key: BTreeMap<(String, Vec<u16>), u32>,
    intrinsic: u64,
    handler_prototype: u64,
    helpers: Vec<(&'static str, JsValue)>,
    /// The linked environment the next Module frame runs in.
    pub(super) entering: Option<u64>,
    /// The stack of the running Evaluate call.
    stack: Vec<u32>,
    /// Capability functions the running helper still has to call.
    calls: VecDeque<JsValue>,
    /// The sorted execution list of the running AsyncModuleExecutionFulfilled.
    ancestors: VecDeque<u32>,
    next_order: u64,
}
impl ModuleState {
    /// Exchanges what belongs to one realm. Module records stay with the
    /// agent's first realm, the only one that loads modules.
    pub(super) fn swap_realm(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.intrinsic, &mut other.intrinsic);
        std::mem::swap(&mut self.handler_prototype, &mut other.handler_prototype);
        std::mem::swap(&mut self.helpers, &mut other.helpers);
    }
    pub(super) fn realm_roots(&self, trace: &mut GcTrace) {
        trace.extend(
            [self.intrinsic, self.handler_prototype]
                .into_iter()
                .filter(|id| *id != 0),
        );
        for (_, helper) in &self.helpers {
            trace.value(helper);
        }
    }
    pub(super) fn bytes(&self) -> usize {
        self.records.capacity() * std::mem::size_of::<Record>()
            + self
                .records
                .iter()
                .map(|record| {
                    record.url.capacity()
                        + (record.requested.capacity() + record.async_parents.capacity()) * 4
                        + record
                            .exports
                            .iter()
                            .map(|(name, _)| name.capacity() * 2 + 64)
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self.by_key.len() * 96
            + self.by_program.len() * 16
    }
}

pub(super) fn is_module_builtin(name: &str) -> bool {
    name.starts_with("[[module")
}
/// Owned storage of a program's module tables.
pub(super) fn module_bytes(module: &JsModule) -> usize {
    let text = |units: &Vec<u16>| units.capacity() * 2;
    std::mem::size_of::<JsModule>()
        + module
            .requests
            .iter()
            .map(|request| {
                std::mem::size_of::<JsModuleRequest>()
                    + text(&request.specifier)
                    + request
                        .attributes
                        .iter()
                        .map(|(key, value)| 48 + text(key) + text(value))
                        .sum::<usize>()
            })
            .sum::<usize>()
        + module
            .imports
            .iter()
            .map(|import| {
                std::mem::size_of::<JsModuleImport>()
                    + import.local.capacity()
                    + import.name.as_ref().map_or(0, String::capacity)
            })
            .sum::<usize>()
        + module
            .exports
            .iter()
            .map(|export| {
                std::mem::size_of::<JsModuleExport>()
                    + match export {
                        JsModuleExport::Local { name, local } => name.capacity() + local.capacity(),
                        JsModuleExport::Indirect { name, import, .. } => {
                            name.capacity() + import.as_ref().map_or(0, String::capacity)
                        }
                        JsModuleExport::Star { .. } => 0,
                    }
            })
            .sum::<usize>()
        + module
            .functions
            .iter()
            .map(|(name, _)| std::mem::size_of::<(String, u32)>() + name.capacity())
            .sum::<usize>()
}

fn invalid() -> JsError {
    JsError::Verification("invalid module continuation".into())
}
fn syntax_error(message: String) -> Fault {
    JsException::syntax_error(message).into()
}
fn type_error(message: &str) -> Fault {
    JsException::type_error(message).into()
}
fn as_id(value: &JsValue) -> Result<u64, JsError> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(invalid()),
    }
}
fn named(name: &[u16], text: &str) -> bool {
    name.len() == text.len()
        && name
            .iter()
            .zip(text.bytes())
            .all(|(unit, byte)| *unit == u16::from(byte))
}
/// Calls every queued capability function with `argument`.
fn drain(a: &mut Asm, argument: u16) {
    let start = a.at();
    let function = a.op("call", &[]);
    let undefined = a.undefined;
    let done = a.binary(B::StrictEqual, function, undefined);
    let more = a.unless(done);
    let exit = a.jump();
    a.land(more);
    a.call(function, undefined, &[argument]);
    a.jump_to(start);
    a.land(exit);
}
fn push_catch(a: &mut Asm) -> (usize, u16) {
    let register = a.reg();
    a.code.push(I::PushCatch {
        target: 0,
        register,
    });
    (a.at() - 1, register)
}
fn land_catch(a: &mut Asm, at: usize) {
    let here = a.at();
    if let I::PushCatch { target, .. } = &mut a.code[at] {
        *target = here;
    }
}
fn equals(a: &mut Asm, value: u16, number: f64) -> u16 {
    let wanted = a.number(number);
    a.binary(B::StrictEqual, value, wanted)
}

impl JsRuntime {
    // ---- Records -----------------------------------------------------------

    fn module(&self, index: u32) -> Result<&Record, JsError> {
        self.modules.records.get(index as usize).ok_or_else(invalid)
    }
    fn module_mut(&mut self, index: u32) -> Result<&mut Record, JsError> {
        self.modules
            .records
            .get_mut(index as usize)
            .ok_or_else(invalid)
    }
    fn module_index(&self, value: &JsValue) -> Result<u32, JsError> {
        match value {
            JsValue::Number(number)
                if number.fract() == 0.0
                    && *number >= 0.0
                    && (*number as usize) < self.modules.records.len() =>
            {
                Ok(*number as u32)
            }
            _ => Err(invalid()),
        }
    }
    fn module_record(
        &mut self,
        url: String,
        kind: Vec<u16>,
        program: Option<u32>,
    ) -> Result<u32, JsError> {
        self.charge_bytes(std::mem::size_of::<Record>() + 2 * url.len() + kind.len() * 2 + 128)?;
        let index = self.modules.records.len() as u32;
        let has_tla = program.is_some_and(|program| {
            self.programs[program as usize]
                .module
                .as_ref()
                .is_some_and(|module| module.top_level_await)
        });
        self.modules.records.push(Record {
            url: url.clone(),
            program,
            requested: Vec::new(),
            loaded: program.is_none(),
            status: Status::Unlinked,
            environment: 0,
            namespace: 0,
            exports: Vec::new(),
            meta: 0,
            error: None,
            dfs_index: 0,
            dfs_ancestor: 0,
            cycle_root: index,
            has_tla,
            async_order: AsyncOrder::Unset,
            capability: None,
            async_parents: Vec::new(),
            pending: 0,
        });
        if let Some(program) = program {
            self.modules.by_program.insert(program, index);
        }
        self.modules.by_key.entry((url, kind)).or_insert(index);
        Ok(index)
    }
    fn module_tables(&self, index: u32) -> Result<Option<&JsModule>, JsError> {
        Ok(match self.module(index)?.program {
            Some(program) => self.programs[program as usize].module.as_ref(),
            None => None,
        })
    }
    /// The value an import binding reads through to; None while the exporting
    /// module is unlinked or the binding is in its temporal dead zone.
    pub(super) fn module_binding(&self, module: u32, name: &str) -> Option<JsValue> {
        let environment = self.modules.records.get(module as usize)?.environment;
        match self.heap.get(&environment) {
            Some(HeapEntry::Environment { bindings, .. }) => bindings.get(name)?.value.clone(),
            _ => None,
        }
    }
    fn module_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.modules.intrinsic == 0 {
            let value = self.builtin(PRIVATE)?;
            self.modules.intrinsic = as_id(&value)?;
            self.retain(value);
        }
        Ok(JsValue::Object(self.modules.intrinsic))
    }

    // ---- Host entry points -------------------------------------------------

    /// Registers a module program and queues its loading, linking and
    /// evaluation as one job. An evaluation failure is reported like an
    /// uncaught exception of a script.
    pub(super) fn install_module_program(&mut self, program: JsProgram) -> Result<u32, JsError> {
        let url = program.source_url.clone();
        let id = self.add_program(program)?;
        let module = self.module_record(url, Vec::new(), Some(id))?;
        self.evaluate_module(module)?;
        Ok(id)
    }
    /// Loads the module's whole import graph through the host and links it.
    /// No guest code runs. A failure is the SyntaxError, ReferenceError or
    /// host error that module resolution throws.
    pub fn prepare_module(
        &mut self,
        mut program: JsProgram,
        host: &mut impl JsHost,
    ) -> Result<u32, JsError> {
        if program.module.is_none() {
            return Err(JsError::Verification("program is not a module".into()));
        }
        if let Some(entry) = program.functions.get_mut(program.entry as usize) {
            entry.strict = true;
        }
        let url = program.source_url.clone();
        let id = self.add_program(program)?;
        let module = self.module_record(url.clone(), Vec::new(), Some(id))?;
        let result = match self.module_load_graph(module, host) {
            Ok(()) => self.module_link(module),
            Err(fault) => Err(fault),
        };
        match result {
            Ok(()) => Ok(module),
            Err(fault) => {
                let value = self.fault_value(fault)?;
                Err(JsError::Exception {
                    value,
                    source_url: url,
                    location: JsLocation::default(),
                })
            }
        }
    }
    /// Queues the evaluation of a module record as a job.
    pub fn evaluate_module(&mut self, module: u32) -> Result<(), JsError> {
        self.module(module)?;
        let helper = self.module_helper("run")?;
        let intrinsic = self.module_intrinsic()?;
        self.enqueue_call(
            helper,
            JsValue::Undefined,
            vec![JsValue::Number(f64::from(module)), intrinsic],
        )
    }

    // ---- Loading -----------------------------------------------------------

    /// HostLoadImportedModule for one request: the same resolved URL and
    /// `type` attribute always yield the same module record.
    fn module_import(
        &mut self,
        referrer: &str,
        specifier: &[u16],
        kind: &[u16],
        host: &mut impl JsHost,
    ) -> Result<u32, Fault> {
        self.charge(16 + specifier.len() as u64)?;
        let resolved = host.resolve_module(referrer, specifier);
        let url = self.finish_host(host, resolved)?;
        if let Some(index) = self.modules.by_key.get(&(url.clone(), kind.to_vec())) {
            return Ok(*index);
        }
        let loaded = host.load_module(&url, kind);
        match self.finish_host(host, loaded)? {
            JsModuleSource::Program(mut program) => {
                if program.module.is_none() {
                    return Err(type_error("the host did not supply a module"));
                }
                if let Some(entry) = program.functions.get_mut(program.entry as usize) {
                    entry.strict = true;
                }
                let id = self.add_program(program)?;
                Ok(self.module_record(url, kind.to_vec(), Some(id))?)
            }
            JsModuleSource::Json(text) => {
                // ParseJSONModule: the default export exists once the module
                // is created, and a synthetic module has nothing to link.
                let value = self.json_parse_text(text, host)?;
                let index = self.module_record(url, kind.to_vec(), None)?;
                let mut binding = Binding::lexical(false);
                self.charge_bytes(DEFAULT_BINDING.len() + 96 + value_bytes(&value))?;
                binding.value = Some(value);
                let environment = self.allocate(HeapEntry::Environment {
                    private_names: None,
                    parent: None,
                    bindings: BTreeMap::from([(DEFAULT_BINDING.to_owned(), binding)]),
                })?;
                self.module_root_environment(index, environment)?;
                self.module_mut(index)?.status = Status::Evaluated;
                Ok(index)
            }
        }
    }
    /// Keeps a module environment alive for the lifetime of the realm.
    fn module_root_environment(&mut self, index: u32, environment: u64) -> Result<(), JsError> {
        let previous = std::mem::replace(&mut self.module_mut(index)?.environment, environment);
        if let Some(slot) = self
            .module_environments
            .iter_mut()
            .find(|slot| previous != 0 && **slot == previous)
        {
            *slot = environment;
        } else {
            self.charge_bytes(std::mem::size_of::<u64>())?;
            self.module_environments.push(environment);
        }
        Ok(())
    }
    /// LoadRequestedModules with a synchronous host: depth first, in request
    /// order, so the first failure in source order is the one reported.
    fn module_load_graph(&mut self, root: u32, host: &mut impl JsHost) -> Result<(), Fault> {
        let mut visited = BTreeSet::new();
        self.module_load(root, &mut visited, host)
    }
    fn module_load(
        &mut self,
        index: u32,
        visited: &mut BTreeSet<u32>,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        if self.module(index)?.loaded || !visited.insert(index) {
            return Ok(());
        }
        let url = self.module(index)?.url.clone();
        let requests = self
            .module_tables(index)?
            .map(|module| module.requests.clone())
            .unwrap_or_default();
        self.charge_bytes(requests.len() * 4)?;
        let mut requested = Vec::with_capacity(requests.len());
        for request in &requests {
            // HostGetSupportedImportAttributes: `type` is the only key. An
            // unsupported one fails the load, not the parse of the importer.
            if let Some((key, _)) = request
                .attributes
                .iter()
                .find(|(key, _)| !named(key, "type"))
            {
                return Err(syntax_error(format!(
                    "unsupported import attribute {}",
                    String::from_utf16_lossy(key)
                )));
            }
            let kind = request
                .attributes
                .iter()
                .find(|(key, _)| named(key, "type"))
                .map_or(&[][..], |(_, value)| value);
            let module = self.module_import(&url, &request.specifier, kind, host)?;
            requested.push(module);
            self.module_load(module, visited, host)?;
        }
        let record = self.module_mut(index)?;
        record.requested = requested;
        record.loaded = true;
        Ok(())
    }

    // ---- Linking -----------------------------------------------------------

    /// Link, §16.2.1.5.1.
    fn module_link(&mut self, root: u32) -> Result<(), Fault> {
        let mut stack = Vec::new();
        match self.module_inner_link(root, &mut stack, 0) {
            Ok(_) => Ok(()),
            Err(fault) => {
                for index in stack {
                    self.module_mut(index)?.status = Status::Unlinked;
                }
                Err(fault)
            }
        }
    }
    fn module_inner_link(
        &mut self,
        index: u32,
        stack: &mut Vec<u32>,
        mut counter: u32,
    ) -> Result<u32, Fault> {
        self.charge(8)?;
        let record = self.module(index)?;
        if record.status != Status::Unlinked {
            return Ok(counter);
        }
        if !record.loaded {
            return Err(JsError::Internal("linking a module that did not load".into()).into());
        }
        let requested = record.requested.clone();
        let record = self.module_mut(index)?;
        record.status = Status::Linking;
        record.dfs_index = counter;
        record.dfs_ancestor = counter;
        counter += 1;
        stack.push(index);
        for required in requested {
            counter = self.module_inner_link(required, stack, counter)?;
            let other = self.module(required)?;
            if other.status == Status::Linking {
                let ancestor = other.dfs_ancestor;
                let record = self.module_mut(index)?;
                record.dfs_ancestor = record.dfs_ancestor.min(ancestor);
            }
        }
        self.module_initialize_environment(index)?;
        let record = self.module(index)?;
        if record.dfs_ancestor == record.dfs_index {
            while let Some(member) = stack.pop() {
                self.module_mut(member)?.status = Status::Linked;
                if member == index {
                    break;
                }
            }
        }
        Ok(counter)
    }
    /// InitializeEnvironment, §16.2.1.6.4.
    fn module_initialize_environment(&mut self, index: u32) -> Result<(), Fault> {
        let record = self.module(index)?;
        let Some(program) = record.program else {
            return Ok(());
        };
        let url = record.url.clone();
        let requested = record.requested.clone();
        let module = self.programs[program as usize]
            .module
            .clone()
            .ok_or_else(invalid)?;
        self.charge(8 + (module.imports.len() + module.exports.len()) as u64 * 4)?;
        for export in &module.exports {
            if let JsModuleExport::Indirect { name, .. } = export
                && !matches!(
                    self.module_resolve_export(index, name, &mut Vec::new())?,
                    Resolution::Found(_)
                )
            {
                return Err(syntax_error(format!(
                    "{url} cannot re-export {name}: it is missing or ambiguous"
                )));
            }
        }
        let mut bindings = BTreeMap::new();
        for import in &module.imports {
            let imported = *requested.get(import.request as usize).ok_or_else(invalid)?;
            let mut binding = Binding::lexical(false);
            match &import.name {
                None => binding.value = Some(self.module_namespace(imported)?),
                Some(name) => {
                    match self.module_resolve_export(imported, name, &mut Vec::new())? {
                        Resolution::Found(Target::Namespace(module)) => {
                            binding.value = Some(self.module_namespace(module)?)
                        }
                        Resolution::Found(Target::Binding { module, name }) => {
                            // CreateImportBinding: an initialized immutable
                            // binding that reads the exporting module's.
                            binding.value = Some(JsValue::Undefined);
                            binding.alias = Some(Box::new((module, name)));
                        }
                        Resolution::Missing => {
                            return Err(syntax_error(format!(
                                "{} does not export {name}",
                                self.module(imported)?.url
                            )));
                        }
                        Resolution::Ambiguous => {
                            return Err(syntax_error(format!(
                                "the export {name} of {} is ambiguous",
                                self.module(imported)?.url
                            )));
                        }
                    }
                }
            }
            self.charge_bytes(import.local.len() + 128)?;
            bindings.insert(import.local.clone(), binding);
        }
        let environment = self.allocate(HeapEntry::Environment {
            private_names: None,
            parent: Some(self.global_env),
            bindings,
        })?;
        self.module_root_environment(index, environment)?;
        let entry = &self.programs[program as usize].functions
            [self.programs[program as usize].entry as usize];
        let (locals, lexicals) = (entry.locals.clone(), entry.lexicals.clone());
        for name in locals {
            self.declare(environment, name, false)?;
        }
        self.declare_lexicals(environment, &lexicals)?;
        for (name, function) in &module.functions {
            let closure = self.closure(program, *function, environment)?;
            self.charge_bytes(name.len() + 96)?;
            let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment)
            else {
                return Err(invalid().into());
            };
            bindings.insert(name.clone(), Binding::variable(closure, false));
        }
        Ok(())
    }
    /// ResolveExport, §16.2.1.6.3.
    fn module_resolve_export(
        &mut self,
        index: u32,
        name: &str,
        resolve_set: &mut Vec<(u32, String)>,
    ) -> Result<Resolution, Fault> {
        self.charge(4 + resolve_set.len() as u64)?;
        if resolve_set.len() > 4096 {
            return Err(JsError::Resource("module export resolution depth exceeded".into()).into());
        }
        if resolve_set
            .iter()
            .any(|(module, export)| *module == index && export == name)
        {
            return Ok(Resolution::Missing);
        }
        resolve_set.push((index, name.to_owned()));
        let record = self.module(index)?;
        let Some(program) = record.program else {
            return Ok(if name == "default" {
                Resolution::Found(Target::Binding {
                    module: index,
                    name: DEFAULT_BINDING.into(),
                })
            } else {
                Resolution::Missing
            });
        };
        let requested = record.requested.clone();
        let request = |index: u32| requested.get(index as usize).copied().ok_or_else(invalid);
        let exports = self.programs[program as usize]
            .module
            .as_ref()
            .ok_or_else(invalid)?
            .exports
            .clone();
        self.charge(exports.len() as u64)?;
        let mut stars = Vec::new();
        for export in exports {
            match export {
                JsModuleExport::Local {
                    name: exported,
                    local,
                } if exported == name => {
                    return Ok(Resolution::Found(Target::Binding {
                        module: index,
                        name: local,
                    }));
                }
                JsModuleExport::Indirect {
                    name: exported,
                    request: from,
                    import,
                } if exported == name => {
                    let imported = request(from)?;
                    return match import {
                        None => Ok(Resolution::Found(Target::Namespace(imported))),
                        Some(import) => self.module_resolve_export(imported, &import, resolve_set),
                    };
                }
                JsModuleExport::Star { request: from } => stars.push(request(from)?),
                _ => {}
            }
        }
        if name == "default" {
            return Ok(Resolution::Missing);
        }
        let mut star = None;
        for imported in stars {
            match self.module_resolve_export(imported, name, resolve_set)? {
                Resolution::Ambiguous => return Ok(Resolution::Ambiguous),
                Resolution::Missing => {}
                Resolution::Found(target) => match &star {
                    None => star = Some(target),
                    Some(found) if *found != target => return Ok(Resolution::Ambiguous),
                    Some(_) => {}
                },
            }
        }
        Ok(star.map_or(Resolution::Missing, Resolution::Found))
    }
    /// GetExportedNames, §16.2.1.6.2.
    fn module_exported_names(
        &mut self,
        index: u32,
        star_set: &mut Vec<u32>,
        names: &mut Vec<String>,
    ) -> Result<(), Fault> {
        self.charge(4 + star_set.len() as u64)?;
        if star_set.contains(&index) {
            return Ok(());
        }
        star_set.push(index);
        let record = self.module(index)?;
        let Some(program) = record.program else {
            names.push("default".into());
            return Ok(());
        };
        let requested = record.requested.clone();
        let exports = self.programs[program as usize]
            .module
            .as_ref()
            .ok_or_else(invalid)?
            .exports
            .clone();
        self.charge(exports.len() as u64)?;
        let mut stars = Vec::new();
        for export in exports {
            match export {
                JsModuleExport::Local { name, .. } | JsModuleExport::Indirect { name, .. } => {
                    self.charge_bytes(name.len() + 24)?;
                    names.push(name);
                }
                JsModuleExport::Star { request } => stars.push(
                    requested
                        .get(request as usize)
                        .copied()
                        .ok_or_else(invalid)?,
                ),
            }
        }
        for imported in stars {
            let mut inherited = Vec::new();
            self.module_exported_names(imported, star_set, &mut inherited)?;
            self.charge((inherited.len() * names.len().max(1)) as u64 / 8 + 1)?;
            for name in inherited {
                if name != "default" && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        Ok(())
    }

    // ---- Namespace objects ---------------------------------------------------

    /// GetModuleNamespace, §16.2.1.10, and ModuleNamespaceCreate, §10.4.6.12.
    fn module_namespace(&mut self, index: u32) -> ResultValue {
        let existing = self.module(index)?.namespace;
        if existing != 0 {
            return Ok(JsValue::Object(existing));
        }
        let mut names = Vec::new();
        self.module_exported_names(index, &mut Vec::new(), &mut names)?;
        let mut exports = Vec::new();
        for name in names {
            if let Resolution::Found(target) =
                self.module_resolve_export(index, &name, &mut Vec::new())?
            {
                exports.push((key(&name), target));
            }
        }
        exports.sort_by(|left, right| left.0.cmp(&right.0));
        exports.dedup_by(|left, right| left.0 == right.0);
        self.charge(exports.len() as u64 * 8 + 32)?;
        self.charge_bytes(exports.iter().map(|(name, _)| name.len() * 2 + 64).sum())?;
        // The target carries the namespace's shape: every export as a
        // writable, enumerable, non-configurable data property, the
        // @@toStringTag, no prototype and no extensibility. Its values are
        // never read; the traps supply the live bindings.
        let target = as_id(&self.object(ObjectKind::Ordinary, None)?)?;
        for (name, _) in &exports {
            self.own_set(target, name.clone(), JsValue::Undefined)?;
        }
        let tag = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
        self.own_set(target, tag.clone(), JsValue::string("Module"))?;
        let object = self.get_object_mut(target)?;
        for property in &mut object.properties {
            property.configurable = false;
            if property.key == tag {
                property.writable = false;
                property.enumerable = false;
            }
        }
        object.extensible = false;
        if self.modules.handler_prototype == 0 {
            let prototype = self.object(ObjectKind::Ordinary, None)?;
            let id = as_id(&prototype)?;
            for (name, builtin) in TRAPS {
                self.method(id, name, builtin)?;
            }
            self.modules.handler_prototype = id;
            self.retain(prototype);
        }
        let handler =
            as_id(&self.object(ObjectKind::Ordinary, Some(self.modules.handler_prototype))?)?;
        self.own_set(handler, key("module"), JsValue::Number(f64::from(index)))?;
        let namespace = self.internal_proxy(target, handler)?;
        self.retain(namespace.clone());
        let record = self.module_mut(index)?;
        record.namespace = as_id(&namespace)?;
        record.exports = exports;
        Ok(namespace)
    }
    fn module_export_value(&mut self, target: &Target) -> ResultValue {
        match target {
            Target::Namespace(module) => self.module_namespace(*module),
            Target::Binding { module, name } => {
                self.module_binding(*module, name).ok_or_else(|| {
                    JsException::new("ReferenceError", format!("{name} is not initialized")).into()
                })
            }
        }
    }
    /// The [[Get]], [[Set]], [[GetOwnProperty]] and [[DefineOwnProperty]] of
    /// a module namespace exotic object, §10.4.6, as Proxy traps.
    fn module_trap(&mut self, name: &str, this: &JsValue, args: &[JsValue]) -> ResultValue {
        self.charge(8)?;
        let handler = self.get_object(as_id(this)?)?;
        let Some(Property {
            value: JsValue::Number(index),
            ..
        }) = Self::object_own_descriptor(handler, &pkey("module"))
        else {
            return Err(invalid().into());
        };
        let index = index as u32;
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let target = as_id(&arg(0))?;
        let property = match arg(1) {
            JsValue::String(text) => Key::String(text.to_vec()),
            JsValue::Symbol(symbol) => Key::Symbol(symbol),
            _ => return Err(invalid().into()),
        };
        let export = match &property {
            Key::String(name) => {
                let exports = &self.module(index)?.exports;
                self.charge(exports.len().checked_ilog2().unwrap_or(0) as u64 + 1)?;
                let exports = &self.module(index)?.exports;
                exports
                    .binary_search_by(|(candidate, _)| candidate.cmp(name))
                    .ok()
                    .map(|slot| exports[slot].1.clone())
            }
            Key::Symbol(_) => None,
        };
        // Symbol-keyed properties are ordinary: only @@toStringTag exists.
        let ordinary = Self::object_own_descriptor(self.get_object(target)?, &property)
            .filter(|_| export.is_none() && matches!(property, Key::Symbol(_)));
        if name == TRAP_SET {
            return Ok(JsValue::Boolean(false));
        }
        let current = match (&export, ordinary) {
            (Some(target), _) => Some((self.module_export_value(target)?, true, true)),
            (None, Some(property)) => {
                Some((property.value, property.writable, property.enumerable))
            }
            (None, None) => None,
        };
        match name {
            TRAP_GET => Ok(current.map_or(JsValue::Undefined, |(value, _, _)| value)),
            TRAP_DESCRIBE => {
                let Some((value, writable, enumerable)) = current else {
                    return Ok(JsValue::Undefined);
                };
                let descriptor = self.ordinary()?;
                let id = as_id(&descriptor)?;
                self.own_set(id, key("value"), value)?;
                self.own_set(id, key("writable"), JsValue::Boolean(writable))?;
                self.own_set(id, key("enumerable"), JsValue::Boolean(enumerable))?;
                self.own_set(id, key("configurable"), JsValue::Boolean(false))?;
                Ok(descriptor)
            }
            TRAP_DEFINE => {
                let Some((value, writable, enumerable)) = current else {
                    return Ok(JsValue::Boolean(false));
                };
                let descriptor = self.get_object(as_id(&arg(2))?)?;
                let field = |name: &str| {
                    Self::object_own_descriptor(descriptor, &pkey(name))
                        .map(|property| property.value)
                };
                let differs = |name: &str, expected: bool| {
                    field(name).is_some_and(|value| value != JsValue::Boolean(expected))
                };
                Ok(JsValue::Boolean(
                    !(differs("configurable", false)
                        || differs("enumerable", enumerable)
                        || differs("writable", writable)
                        || field("get").is_some()
                        || field("set").is_some()
                        || field("value").is_some_and(|wanted| !same_value(&wanted, &value))),
                ))
            }
            _ => Err(invalid().into()),
        }
    }

    // ---- import() and import.meta --------------------------------------------

    /// The URL of the script or module that owns the running code. Code
    /// compiled from a string belongs to the script or module that ran it.
    fn module_referrer(&self) -> String {
        self.frames
            .iter()
            .rev()
            .filter(|frame| {
                self.helper_programs[frame.program as usize / 64] & (1 << (frame.program % 64)) == 0
            })
            .map(|frame| match self.modules.by_program.get(&frame.program) {
                Some(module) => self.modules.records[*module as usize].url.as_str(),
                None => self.programs[frame.program as usize].source_url.as_str(),
            })
            .find(|url| !DYNAMIC_URLS.contains(url))
            .unwrap_or_default()
            .to_owned()
    }
    /// EvaluateImportCall, §13.3.10.2: the promise of the namespace.
    pub(super) fn import_call(
        &mut self,
        dst: u16,
        specifier: JsValue,
        options: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let helper = self.module_helper("import")?;
        let referrer = JsValue::string(self.module_referrer());
        let intrinsic = self.module_intrinsic()?;
        self.charge_bytes(value_bytes(&referrer))?;
        match self.invoke(
            helper,
            JsValue::Undefined,
            vec![specifier, options, referrer, intrinsic],
            Some(dst),
            false,
            host,
        )? {
            InvocationResult::Value(value) => self.put(dst, value)?,
            InvocationResult::Frame => {}
        }
        Ok(())
    }
    /// `import.meta`, §13.3.12.1: one null-prototype object per module.
    pub(super) fn import_meta(&mut self) -> ResultValue {
        let program = self.frames.last().ok_or_else(invalid)?.program;
        let Some(index) = self.modules.by_program.get(&program).copied() else {
            return Err(JsError::Verification("import.meta outside a module".into()).into());
        };
        let existing = self.module(index)?.meta;
        if existing != 0 {
            return Ok(JsValue::Object(existing));
        }
        let meta = self.object(ObjectKind::Ordinary, None)?;
        self.retain(meta.clone());
        self.module_mut(index)?.meta = as_id(&meta)?;
        Ok(meta)
    }
    /// Validates the entries of an import() `with` object and returns the
    /// value of its `type` attribute, or the empty string.
    fn module_attributes(&mut self, entries: &JsValue) -> ResultValue {
        let list = self.get_object(as_id(entries)?)?;
        let ObjectKind::Array(length) = list.kind else {
            return Err(invalid().into());
        };
        self.charge(u64::from(length) * 4 + 1)?;
        let mut kind = JsValue::string("");
        for index in 0..length {
            let list = self.get_object(as_id(entries)?)?;
            let Some(entry) = Self::object_own_descriptor(list, &pkey(&index.to_string())) else {
                return Err(invalid().into());
            };
            let entry = self.get_object(as_id(&entry.value)?)?;
            let part = |name: &str| {
                Self::object_own_descriptor(entry, &pkey(name))
                    .map(|property| property.value)
                    .ok_or_else(invalid)
            };
            let (name, value) = (part("0")?, part("1")?);
            let JsValue::String(name) = name else {
                continue;
            };
            if !matches!(value, JsValue::String(_)) {
                return Err(type_error("import attribute values must be strings"));
            }
            if !named(&name, "type") {
                return Err(syntax_error(format!(
                    "unsupported import attribute {}",
                    String::from_utf16_lossy(&name)
                )));
            }
            kind = value;
        }
        Ok(kind)
    }

    // ---- Evaluation ----------------------------------------------------------

    fn module_capability_call(&mut self, index: u32, reject: bool) -> Result<(), JsError> {
        if let Some(capability) = &self.module(index)?.capability {
            let function = if reject {
                capability.reject.clone()
            } else {
                capability.resolve.clone()
            };
            self.charge_bytes(std::mem::size_of::<JsValue>())?;
            self.modules.calls.push_back(function);
        }
        Ok(())
    }
    /// AsyncModuleExecutionRejected, §16.2.1.5.3.6.
    fn module_rejected(&mut self, index: u32, error: &JsValue, depth: u32) -> Result<(), JsError> {
        self.charge(4)?;
        if depth as usize > self.modules.records.len() {
            return Err(invalid());
        }
        let record = self.module_mut(index)?;
        if record.status == Status::Evaluated {
            return Ok(());
        }
        record.error = Some(error.clone());
        record.status = Status::Evaluated;
        record.async_order = AsyncOrder::Done;
        let parents = record.async_parents.clone();
        self.retain(error.clone());
        for parent in parents {
            self.module_rejected(parent, error, depth + 1)?;
        }
        self.module_capability_call(index, true)
    }
    /// GatherAvailableAncestors, §16.2.1.5.3.3.
    fn module_gather(&mut self, index: u32, list: &mut Vec<u32>) -> Result<(), JsError> {
        self.charge(4)?;
        for parent in self.module(index)?.async_parents.clone() {
            let root = self.module(parent)?.cycle_root;
            if list.contains(&parent) || self.module(root)?.error.is_some() {
                continue;
            }
            let record = self.module_mut(parent)?;
            record.pending = record.pending.saturating_sub(1);
            if record.pending == 0 {
                let has_tla = record.has_tla;
                list.push(parent);
                if !has_tla {
                    self.module_gather(parent, list)?;
                }
            }
        }
        Ok(())
    }
    /// ExecuteModule: the module body as a frame in its linked environment.
    fn module_execute(
        &mut self,
        index: u32,
        asynchronous: bool,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let record = self.module(index)?;
        let (Some(program), environment) = (record.program, record.environment) else {
            return Err(invalid().into());
        };
        let entry = self.programs[program as usize].entry;
        if asynchronous {
            return self.start_async_module(program, entry, environment, destination, host);
        }
        self.modules.entering = Some(environment);
        self.push_frame(
            program,
            entry,
            self.global_env,
            JsValue::Undefined,
            Vec::new(),
            destination,
            None,
            FrameKind::Module,
        )?;
        Ok(InvocationResult::Frame)
    }
    fn module_bound(&mut self, target: JsValue, args: Vec<JsValue>) -> Result<JsValue, JsError> {
        self.charge_bytes(args.len() * std::mem::size_of::<JsValue>())?;
        self.object(
            ObjectKind::Bound {
                target,
                this: JsValue::Undefined,
                args,
            },
            Some(self.function_prototype),
        )
    }

    pub(super) fn call_module_builtin(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == PRIVATE {
            return self.module_operation(args, destination, host);
        }
        self.module_trap(name, this, args)
            .map(InvocationResult::Value)
    }

    fn module_operation(
        &mut self,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::String(operation)) = args.first() else {
            return Err(invalid().into());
        };
        let operation = String::from_utf16(operation).map_err(|_| invalid())?;
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let (a, b, c) = (arg(1), arg(2), arg(3));
        self.charge(2)?;
        let value = match operation.as_str() {
            "inner" | "evaluate" => self.module_helper(if operation == "inner" {
                "inner"
            } else {
                "evaluate"
            })?,
            "entries" => self.builtin("Object.entries")?,
            "throw" => return Err(Fault::Exception(a)),
            "object" => {
                if !is_object(&a) {
                    return Err(type_error("import() options must be an object"));
                }
                a
            }
            "attributes" => self.module_attributes(&a)?,
            "call" => self.modules.calls.pop_front().unwrap_or(JsValue::Undefined),
            // Evaluate, §16.2.1.5.2, steps 3 to 8.
            "root" => {
                let index = self.module_index(&a)?;
                let record = self.module(index)?;
                JsValue::Number(f64::from(
                    if matches!(record.status, Status::EvaluatingAsync | Status::Evaluated) {
                        record.cycle_root
                    } else {
                        index
                    },
                ))
            }
            "promise" => match &self.module(self.module_index(&a)?)?.capability {
                Some(capability) => JsValue::Object(capability.promise),
                None => JsValue::Undefined,
            },
            "start" => {
                let index = self.module_index(&a)?;
                let promise = self.new_intrinsic_promise()?;
                let capability = self.resolving_capability(promise)?;
                let (promise_value, resolve, reject) =
                    self.promise_capability_parts(&JsValue::Object(capability))?;
                for value in [&promise_value, &resolve, &reject] {
                    self.retain(value.clone());
                }
                self.module_mut(index)?.capability = Some(Capability {
                    promise,
                    resolve,
                    reject,
                });
                self.modules.stack.clear();
                JsValue::Undefined
            }
            "complete" => {
                let index = self.module_index(&a)?;
                if self.module(index)?.async_order == AsyncOrder::Unset {
                    self.module_capability_call(index, false)?;
                }
                self.modules.stack.clear();
                JsValue::Undefined
            }
            "abort" => {
                let index = self.module_index(&a)?;
                for member in std::mem::take(&mut self.modules.stack) {
                    let record = self.module_mut(member)?;
                    record.status = Status::Evaluated;
                    record.error = Some(b.clone());
                    record.cycle_root = member;
                }
                self.retain(b.clone());
                self.module_capability_call(index, true)?;
                JsValue::Undefined
            }
            // InnerModuleEvaluation, §16.2.1.5.2.1.
            "enter" => {
                let index = self.module_index(&a)?;
                let record = self.module(index)?;
                match record.status {
                    Status::EvaluatingAsync | Status::Evaluated => match &record.error {
                        Some(error) => return Err(Fault::Exception(error.clone())),
                        None => b,
                    },
                    Status::Evaluating => b,
                    Status::Linked => {
                        let JsValue::Number(counter) = b else {
                            return Err(invalid().into());
                        };
                        self.charge_bytes(4)?;
                        let record = self.module_mut(index)?;
                        record.status = Status::Evaluating;
                        record.dfs_index = counter as u32;
                        record.dfs_ancestor = counter as u32;
                        record.pending = 0;
                        self.modules.stack.push(index);
                        JsValue::Undefined
                    }
                    Status::Unlinked | Status::Linking => {
                        return Err(
                            JsError::Internal("evaluating an unlinked module".into()).into()
                        );
                    }
                }
            }
            "requests" => {
                JsValue::Number(self.module(self.module_index(&a)?)?.requested.len() as f64)
            }
            "request" => {
                let JsValue::Number(slot) = b else {
                    return Err(invalid().into());
                };
                let record = self.module(self.module_index(&a)?)?;
                JsValue::Number(f64::from(
                    *record.requested.get(slot as usize).ok_or_else(invalid)?,
                ))
            }
            "required" => {
                let (index, mut required) = (self.module_index(&a)?, self.module_index(&b)?);
                let other = self.module(required)?;
                if other.status == Status::Evaluating {
                    let ancestor = other.dfs_ancestor;
                    let record = self.module_mut(index)?;
                    record.dfs_ancestor = record.dfs_ancestor.min(ancestor);
                } else {
                    required = other.cycle_root;
                    if let Some(error) = &self.module(required)?.error {
                        return Err(Fault::Exception(error.clone()));
                    }
                }
                if matches!(self.module(required)?.async_order, AsyncOrder::At(_)) {
                    self.charge_bytes(4)?;
                    self.module_mut(index)?.pending += 1;
                    self.module_mut(required)?.async_parents.push(index);
                }
                JsValue::Undefined
            }
            // 0: run the body now; 1: wait for async dependencies; 2: start
            // the body, which awaits at its top level.
            "ready" => {
                let index = self.module_index(&a)?;
                let order = self.modules.next_order;
                let record = self.module_mut(index)?;
                if record.pending > 0 || record.has_tla {
                    record.async_order = AsyncOrder::At(order);
                    let waiting = record.pending > 0;
                    self.modules.next_order += 1;
                    JsValue::Number(if waiting { 1.0 } else { 2.0 })
                } else {
                    JsValue::Number(0.0)
                }
            }
            "execute" | "executeAsync" => {
                let index = self.module_index(&a)?;
                return self.module_execute(index, operation == "executeAsync", destination, host);
            }
            // ExecuteAsyncModule, §16.2.1.5.3.2: completion of the body
            // continues in AsyncModuleExecutionFulfilled or Rejected.
            "watch" => {
                let intrinsic = self.module_intrinsic()?;
                let fulfilled = self.module_helper("fulfilled")?;
                let rejected = self.module_helper("rejected")?;
                let on_fulfilled =
                    self.module_bound(fulfilled, vec![a.clone(), intrinsic.clone()])?;
                let on_rejected = self.module_bound(rejected, vec![a, intrinsic])?;
                self.perform_promise_then(as_id(&b)?, on_fulfilled, on_rejected, None)?;
                JsValue::Undefined
            }
            "leave" => {
                let index = self.module_index(&a)?;
                let record = self.module(index)?;
                if record.dfs_ancestor == record.dfs_index {
                    while let Some(member) = self.modules.stack.pop() {
                        let record = self.module_mut(member)?;
                        record.status = if record.async_order == AsyncOrder::Unset {
                            Status::Evaluated
                        } else {
                            Status::EvaluatingAsync
                        };
                        record.cycle_root = index;
                        if member == index {
                            break;
                        }
                    }
                }
                JsValue::Undefined
            }
            // AsyncModuleExecutionFulfilled, §16.2.1.5.3.4, steps 1 to 11.
            "fulfilled" => {
                let index = self.module_index(&a)?;
                self.modules.ancestors.clear();
                let record = self.module_mut(index)?;
                if record.status != Status::Evaluated {
                    record.async_order = AsyncOrder::Done;
                    record.status = Status::Evaluated;
                    self.module_capability_call(index, false)?;
                    let mut list = Vec::new();
                    self.module_gather(index, &mut list)?;
                    self.charge(list.len() as u64 * 4 + 1)?;
                    self.charge_bytes(list.len() * 4)?;
                    let mut ordered = Vec::with_capacity(list.len());
                    for member in list {
                        let AsyncOrder::At(order) = self.module(member)?.async_order else {
                            return Err(invalid().into());
                        };
                        ordered.push((order, member));
                    }
                    ordered.sort_unstable();
                    self.modules
                        .ancestors
                        .extend(ordered.into_iter().map(|(_, member)| member));
                }
                JsValue::Undefined
            }
            "ancestor" => match self.modules.ancestors.pop_front() {
                Some(index) => JsValue::Number(f64::from(index)),
                None => JsValue::Undefined,
            },
            // 0: already failed; 1: a body with top-level await; 2: a
            // synchronous body.
            "ancestorKind" => {
                let record = self.module(self.module_index(&a)?)?;
                JsValue::Number(if record.status == Status::Evaluated {
                    0.0
                } else if record.has_tla {
                    1.0
                } else {
                    2.0
                })
            }
            "ancestorDone" => {
                let index = self.module_index(&a)?;
                let record = self.module_mut(index)?;
                record.async_order = AsyncOrder::Done;
                record.status = Status::Evaluated;
                self.module_capability_call(index, false)?;
                JsValue::Undefined
            }
            "rejected" => {
                let index = self.module_index(&a)?;
                self.module_rejected(index, &b, 0)?;
                JsValue::Undefined
            }
            // The host-facing steps of a module job and of import().
            "load" => {
                let index = self.module_index(&a)?;
                self.module_load_graph(index, host)?;
                JsValue::Undefined
            }
            "link" => {
                let index = self.module_index(&a)?;
                self.module_link(index)?;
                JsValue::Undefined
            }
            "import" => {
                let (JsValue::String(referrer), JsValue::String(specifier), JsValue::String(kind)) =
                    (&a, &b, &c)
                else {
                    return Err(invalid().into());
                };
                let referrer = String::from_utf16_lossy(referrer);
                JsValue::Number(f64::from(
                    self.module_import(&referrer, specifier, kind, host)?,
                ))
            }
            "namespace" => {
                let index = self.module_index(&a)?;
                self.module_namespace(index)?
            }
            // An evaluation failure nothing else handles is reported like
            // the uncaught exception of a script.
            "report" => {
                let intrinsic = self.module_intrinsic()?;
                let reporter = self.module_bound(intrinsic, vec![JsValue::string("throw")])?;
                self.perform_promise_then(as_id(&a)?, JsValue::Undefined, reporter, None)?;
                JsValue::Undefined
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    // ---- Bytecode helpers ----------------------------------------------------

    fn module_helper(&mut self, name: &'static str) -> Result<JsValue, JsError> {
        if let Some((_, helper)) = self.modules.helpers.iter().find(|(key, _)| *key == name) {
            return Ok(helper.clone());
        }
        let (params, a, asynchronous) = Self::module_helper_code(name)?;
        let parameters: Vec<String> = params.iter().map(|name| (*name).into()).collect();
        self.charge_bytes(std::mem::size_of::<(&str, JsValue)>())?;
        let helper = self.save_execution_helper(
            format!("[[Module:{name}]]"),
            parameters,
            a.code,
            a.next + 1,
            asynchronous,
        )?;
        self.modules.helpers.push((name, helper.clone()));
        Ok(helper)
    }

    fn module_helper_code(name: &str) -> Result<(&'static [&'static str], Asm, bool), JsError> {
        Ok(match name {
            // One module job: load, link, evaluate, report.
            "run" => {
                let params = &["module", "intrinsic"];
                let mut a = Asm::new(params);
                let (undefined, intrinsic) = (a.undefined, a.intrinsic);
                a.op("load", &[0]);
                a.op("link", &[0]);
                let evaluate = a.op("evaluate", &[]);
                let promise = a.call(evaluate, undefined, &[0, intrinsic]);
                a.op("report", &[promise]);
                a.ret(undefined);
                (params, a, false)
            }
            // Evaluate, §16.2.1.5.2.
            "evaluate" => {
                let params = &["module", "intrinsic"];
                let mut a = Asm::new(params);
                let (undefined, intrinsic) = (a.undefined, a.intrinsic);
                let root = a.op("root", &[0]);
                let existing = a.op("promise", &[root]);
                let absent = a.binary(B::StrictEqual, existing, undefined);
                let have = a.unless(absent);
                a.op("start", &[root]);
                let (catch, error) = push_catch(&mut a);
                let zero = a.number(0.0);
                let inner = a.op("inner", &[]);
                a.call(inner, undefined, &[root, zero, intrinsic]);
                a.code.push(I::PopCatch);
                a.op("complete", &[root]);
                drain(&mut a, undefined);
                let done = a.jump();
                land_catch(&mut a, catch);
                a.op("abort", &[root, error]);
                drain(&mut a, error);
                a.land(done);
                let promise = a.op("promise", &[root]);
                a.ret(promise);
                a.land(have);
                a.ret(existing);
                (params, a, false)
            }
            // InnerModuleEvaluation, §16.2.1.5.2.1.
            "inner" => {
                let params = &["module", "index", "intrinsic"];
                let mut a = Asm::new(params);
                let (undefined, intrinsic) = (a.undefined, a.intrinsic);
                let state = a.op("enter", &[0, 1]);
                let proceed = a.binary(B::StrictEqual, state, undefined);
                let finished = a.unless(proceed);
                let one = a.number(1.0);
                a.code.push(I::Binary {
                    dst: 1,
                    op: B::Add,
                    left: 1,
                    right: one,
                });
                let count = a.op("requests", &[0]);
                let slot = a.number(0.0);
                let start = a.at();
                let more = a.binary(B::Less, slot, count);
                let exit = a.unless(more);
                let required = a.op("request", &[0, slot]);
                let inner = a.op("inner", &[]);
                let next = a.call(inner, undefined, &[required, 1, intrinsic]);
                a.mov(1, next);
                a.op("required", &[0, required]);
                a.next(slot, start, exit);
                let ready = a.op("ready", &[0]);
                let sync = equals(&mut a, ready, 0.0);
                let not_sync = a.unless(sync);
                a.op("execute", &[0]);
                a.land(not_sync);
                let now = equals(&mut a, ready, 2.0);
                let not_now = a.unless(now);
                let promise = a.op("executeAsync", &[0]);
                a.op("watch", &[0, promise]);
                a.land(not_now);
                a.op("leave", &[0]);
                a.ret(1);
                a.land(finished);
                a.ret(state);
                (params, a, false)
            }
            // AsyncModuleExecutionFulfilled, §16.2.1.5.3.4.
            "fulfilled" => {
                let params = &["module", "intrinsic"];
                let mut a = Asm::new(params);
                let undefined = a.undefined;
                a.op("fulfilled", &[0]);
                drain(&mut a, undefined);
                let start = a.at();
                let next = a.op("ancestor", &[]);
                let done = a.binary(B::StrictEqual, next, undefined);
                let more = a.unless(done);
                let exit = a.jump();
                a.land(more);
                let kind = a.op("ancestorKind", &[next]);
                let asynchronous = equals(&mut a, kind, 1.0);
                let not_async = a.unless(asynchronous);
                let promise = a.op("executeAsync", &[next]);
                a.op("watch", &[next, promise]);
                a.jump_to(start);
                a.land(not_async);
                let sync = equals(&mut a, kind, 2.0);
                let skip = a.unless(sync);
                let (catch, error) = push_catch(&mut a);
                a.op("execute", &[next]);
                a.code.push(I::PopCatch);
                a.op("ancestorDone", &[next]);
                drain(&mut a, undefined);
                a.jump_to(start);
                land_catch(&mut a, catch);
                a.op("rejected", &[next, error]);
                drain(&mut a, error);
                a.jump_to(start);
                a.land(skip);
                a.jump_to(start);
                a.land(exit);
                a.ret(undefined);
                (params, a, false)
            }
            // AsyncModuleExecutionRejected, §16.2.1.5.3.6.
            "rejected" => {
                let params = &["module", "intrinsic", "error"];
                let mut a = Asm::new(params);
                a.intrinsic = 1;
                let undefined = a.undefined;
                a.op("rejected", &[0, 2]);
                drain(&mut a, 2);
                a.ret(undefined);
                (params, a, false)
            }
            // EvaluateImportCall and ContinueDynamicImport, §13.3.10. The
            // helper is async, so every abrupt step rejects the promise.
            "import" => {
                let params = &["specifier", "options", "referrer", "intrinsic"];
                let mut a = Asm::new(params);
                let (undefined, intrinsic) = (a.undefined, a.intrinsic);
                let specifier = a.reg();
                a.code.push(I::ToString {
                    dst: specifier,
                    value: 0,
                });
                let kind = a.string("");
                let absent = a.binary(B::StrictEqual, 1, undefined);
                let present = a.unless(absent);
                let no_options = a.jump();
                a.land(present);
                a.op("object", &[1]);
                let with = a.get_named(1, "with");
                let missing = a.binary(B::StrictEqual, with, undefined);
                let has_with = a.unless(missing);
                let no_with = a.jump();
                a.land(has_with);
                a.op("object", &[with]);
                let entries = a.op("entries", &[]);
                let list = a.call(entries, undefined, &[with]);
                let found = a.op("attributes", &[list]);
                a.mov(kind, found);
                a.land(no_options);
                a.land(no_with);
                let module = a.op("import", &[2, specifier, kind]);
                // A failure to load the rest of the graph rejects one turn
                // later, like the load promise it stands for.
                let (catch, error) = push_catch(&mut a);
                a.op("load", &[module]);
                a.code.push(I::PopCatch);
                let loaded = a.jump();
                land_catch(&mut a, catch);
                let turn = a.reg();
                a.code.push(I::Await {
                    dst: turn,
                    value: undefined,
                });
                a.code.push(I::Throw { value: error });
                a.land(loaded);
                a.code.push(I::Await {
                    dst: turn,
                    value: undefined,
                });
                a.op("link", &[module]);
                let evaluate = a.op("evaluate", &[]);
                let promise = a.call(evaluate, undefined, &[module, intrinsic]);
                a.code.push(I::Await {
                    dst: turn,
                    value: promise,
                });
                let namespace = a.op("namespace", &[module]);
                a.ret(namespace);
                (params, a, true)
            }
            _ => return Err(JsError::Verification("unknown module helper".into())),
        })
    }
}
