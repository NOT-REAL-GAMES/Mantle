use std::sync::Arc;

use super::{JsError, JsLocation, JsValue, JsWellKnownSymbol};

#[derive(Clone, Debug)]
pub struct JsProgram {
    pub source_url: String,
    pub functions: Vec<JsFunction>,
    pub entry: u32,
    /// The text this program was compiled from, for Function.prototype.toString.
    /// Programs assembled without source text leave it empty.
    pub source: Option<JsProgramSource>,
    /// Import and export tables when this program is a module body. The entry
    /// function then runs in the environment created when the module links.
    pub module: Option<JsModule>,
}
/// The static shape of a Source Text Module Record, ECMA-262 §16.2.1.7.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JsModule {
    /// Distinct module requests in first-occurrence order.
    pub requests: Vec<JsModuleRequest>,
    pub imports: Vec<JsModuleImport>,
    pub exports: Vec<JsModuleExport>,
    /// Top-level function declarations: binding name and function index. They
    /// are instantiated when the module links, before any module evaluates.
    pub functions: Vec<(String, u32)>,
    /// The body awaits at its top level and runs as an async function.
    pub top_level_await: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct JsModuleRequest {
    pub specifier: Vec<u16>,
    /// Import attributes sorted by key.
    pub attributes: Vec<(Vec<u16>, Vec<u16>)>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct JsModuleImport {
    pub request: u32,
    /// The imported export name, or None for a namespace import.
    pub name: Option<String>,
    pub local: String,
}
#[derive(Clone, Debug, PartialEq)]
pub enum JsModuleExport {
    Local {
        name: String,
        local: String,
    },
    /// `export { import as name } from`; `import` is None for `export * as name`.
    Indirect {
        name: String,
        request: u32,
        import: Option<String>,
    },
    Star {
        request: u32,
    },
}
/// What a host supplies for one resolved module request.
#[derive(Clone, Debug)]
pub enum JsModuleSource {
    /// A program compiled with the module goal.
    Program(JsProgram),
    /// The text of a JSON module (`with { type: "json" }`).
    Json(Vec<u16>),
}
/// Retained source text and the part of it that defines each function.
#[derive(Clone, Debug)]
pub struct JsProgramSource {
    pub text: Arc<str>,
    /// UTF-8 byte range per function, indexed like `JsProgram::functions`.
    pub spans: Vec<Option<(u32, u32)>>,
    /// The text carries each unpaired surrogate of the original code units
    /// as the private-use code point 0xF0000 plus that unit.
    pub lone_surrogates: bool,
}
/// A separately admitted Function-constructor body. The wrapper entry is never
/// executed: the VM creates this function directly in the realm's global scope.
#[derive(Clone, Debug)]
pub struct JsDynamicFunction {
    pub program: JsProgram,
    pub function: u32,
}
#[derive(Clone, Debug)]
pub struct JsLexicalBinding {
    pub name: String,
    pub mutable: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsClassMethodKind {
    Method,
    Getter,
    Setter,
}
#[derive(Clone, Debug)]
pub struct JsParameterPlan {
    /// Defaults and computed binding keys require a separate body var scope.
    pub has_expressions: bool,
    /// ExpectedArgumentCount, before the first default or rest parameter.
    pub expected_length: u32,
    /// Body function declarations suppress initial copies of matching params.
    pub body_functions: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct JsFunction {
    pub name: String,
    /// Positional names for simple lists; unique BoundNames for a parameter plan.
    pub params: Vec<String>,
    pub parameter_plan: Option<JsParameterPlan>,
    pub locals: Vec<String>,
    pub lexicals: Vec<JsLexicalBinding>,
    pub arrow: bool,
    pub generator: bool,
    pub async_function: bool,
    pub code: Vec<JsInstruction>,
    pub register_count: u16,
    pub strict: bool,
    /// Empty, or one original source position per instruction.
    pub locations: Vec<JsLocation>,
}
impl JsFunction {
    pub fn expected_length(&self) -> usize {
        self.parameter_plan
            .as_ref()
            .map_or(self.params.len(), |plan| plan.expected_length as usize)
    }
}
#[derive(Clone, Debug)]
pub enum JsConstant {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    /// Shared immutable UTF-16, including lone surrogates. Instruction clones
    /// retain this payload rather than rebuilding a string during dispatch.
    String(Arc<[u16]>),
}
impl From<JsConstant> for JsValue {
    fn from(value: JsConstant) -> Self {
        match value {
            JsConstant::Undefined => Self::Undefined,
            JsConstant::Null => Self::Null,
            JsConstant::Boolean(v) => Self::Boolean(v),
            JsConstant::Number(v) => Self::Number(v),
            JsConstant::String(v) => Self::String(v),
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum JsUnaryOp {
    Not,
    Negate,
    Plus,
    /// Internal numeric conversion. Unlike unary plus, preserves BigInt.
    ToNumeric,
    /// Internal ToBigInt, used by BigInt binary storage; rejects Number.
    ToBigInt,
    /// Number constructor conversion, which explicitly permits BigInt.
    NumberConvert,
    /// BigInt constructor conversion, which permits integral Number values.
    BigIntConvert,
    /// Internal StringToBigInt for equality/relational comparison.
    ParseBigIntOrUndefined,
    /// ToIndex validation for BigInt.asIntN/asUintN before value conversion.
    BigIntIndex,
    Increment,
    Decrement,
    BitNot,
    TypeOf,
    /// Internal predicates; never implemented using observable typeof.
    IsCallable,
    IsObject,
    Void,
}
#[derive(Clone, Copy, Debug)]
pub enum JsBinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Exponent,
    Equal,
    NotEqual,
    StrictEqual,
    StrictNotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    BitAnd,
    BitOr,
    BitXor,
    LeftShift,
    RightShift,
    UnsignedRightShift,
    In,
    InstanceOf,
}
#[derive(Clone, Debug)]
pub enum JsInstruction {
    /// An unsigned, normalized decimal payload already parsed by the frontend.
    /// Materialization uses metered VM arithmetic and may yield.
    BigIntLiteral {
        dst: u16,
        value: Arc<[u16]>,
    },
    /// Eager FDI ends here; the remaining function body starts on first next().
    GeneratorStart,
    Await {
        dst: u16,
        value: u16,
    },
    Yield {
        dst: u16,
        value: u16,
    },
    YieldDelegate {
        dst: u16,
        value: u16,
    },
    /// Trusted delegation receives the resume kind (normal/throw/return).
    YieldResult {
        mode: u16,
        value: u16,
        result: u16,
    },
    /// Return from the surrounding generator through transparent helper frames.
    GeneratorReturn {
        value: u16,
    },
    Constant {
        dst: u16,
        value: JsConstant,
    },
    RegExp {
        dst: u16,
        source: Vec<u16>,
        flags: Vec<u16>,
    },
    /// Tagged-template site object. `site` is unique within its program, so
    /// every evaluation of one site in a realm yields the same frozen array.
    /// An invalid escape sequence has no cooked value.
    TemplateObject {
        dst: u16,
        site: u32,
        cooked: Vec<Option<Arc<[u16]>>>,
        raw: Vec<Arc<[u16]>>,
    },
    Move {
        dst: u16,
        src: u16,
    },
    GetName {
        dst: u16,
        name: String,
    },
    TypeOfName {
        dst: u16,
        name: String,
    },
    /// Non-strict deletion of an environment binding, without reading its value.
    DeleteName {
        dst: u16,
        name: String,
    },
    SetName {
        name: String,
        src: u16,
    },
    /// True when the identifier is an unresolvable Reference now. Strict
    /// assignment asks before its right operand runs, because PutValue
    /// throws for such a Reference even when the operand created the binding.
    ProbeUnresolvableName {
        dst: u16,
        name: String,
    },
    /// Initialize a body-level function declaration. In global code this is
    /// CreateGlobalFunctionBinding, which redefines a configurable property;
    /// elsewhere it assigns like `SetName`.
    DeclareFunction {
        name: String,
        src: u16,
    },
    /// Capture an identifier Reference before destructuring performs guest Gets.
    ResolveNameReference {
        dst: u16,
        name: String,
    },
    StoreNameReference {
        reference: u16,
        src: u16,
    },
    InitializeName {
        name: String,
        src: u16,
    },
    GetArgument {
        dst: u16,
        index: u32,
    },
    RestArguments {
        dst: u16,
        start: u32,
    },
    /// Finish parameter initialization before installing body declarations.
    EnterFunctionBody,
    /// Returns whether Annex B may create/update this optional outer var.
    DeclareAnnexB {
        dst: u16,
        name: String,
    },
    /// Copies a block binding to its variable environment, bypassing shadowing.
    SetAnnexB {
        name: String,
        src: u16,
        enabled: u16,
    },
    EnterLexicalScope {
        bindings: Vec<JsLexicalBinding>,
    },
    CloneScope {
        names: Vec<String>,
    },
    DeclareName {
        name: String,
    },
    This {
        dst: u16,
    },
    NewTarget {
        dst: u16,
    },
    Class {
        dst: u16,
        constructor: u32,
        name: String,
        superclass: Option<u16>,
    },
    ClassMethod {
        class: u16,
        key: u16,
        function: u32,
        kind: JsClassMethodKind,
        is_static: bool,
    },
    ValidateClassHeritage {
        superclass: u16,
    },
    ClassWithPrototype {
        dst: u16,
        constructor: u32,
        name: String,
        superclass: u16,
        prototype: u16,
    },
    EnterPrivateScope {
        names: Vec<String>,
    },
    ClassField {
        class: u16,
        key: u16,
        initializer: Option<u32>,
        is_static: bool,
        is_private: bool,
    },
    ClassPrivateMethod {
        class: u16,
        name: String,
        function: u32,
        kind: JsClassMethodKind,
        is_static: bool,
    },
    ClassStaticBlock {
        class: u16,
        function: u32,
    },
    ClassInitialize {
        class: u16,
    },
    PrivateGet {
        dst: u16,
        object: u16,
        name: String,
    },
    PrivateSet {
        object: u16,
        name: String,
        value: u16,
    },
    PrivateIn {
        dst: u16,
        object: u16,
        name: String,
    },
    SuperGet {
        dst: u16,
        base: u16,
        receiver: u16,
        key: u16,
    },
    SuperSet {
        base: u16,
        receiver: u16,
        key: u16,
        value: u16,
    },
    SuperReference {
        base: u16,
        receiver: u16,
    },
    SuperConstructor {
        dst: u16,
    },
    SuperCall {
        dst: u16,
        callee: u16,
        args: Vec<u16>,
    },
    ForwardSuper {
        dst: u16,
    },
    /// Intrinsic ToString; ordinary object coercion may suspend in guest frames.
    ToString {
        dst: u16,
        value: u16,
    },
    PrimitiveToString {
        dst: u16,
        value: u16,
    },
    /// Intrinsic ToPropertyKey with string-hint object coercion that may yield.
    /// The destination retains the primitive String or Symbol identity.
    ToPropertyKey {
        dst: u16,
        value: u16,
    },
    /// The input is already primitive; Symbol is preserved without ToString.
    PrimitiveToPropertyKey {
        dst: u16,
        value: u16,
    },
    /// Check a reference base before its deferred property-key conversion.
    RequireObjectCoercible {
        value: u16,
    },
    /// A canonical ES2025 symbol, independent of mutable guest globals.
    WellKnownSymbol {
        dst: u16,
        symbol: JsWellKnownSymbol,
    },
    PrimitiveHint {
        dst: u16,
        value: u16,
        hint: u16,
    },
    ThrowTypeError {
        message: String,
    },
    ThrowReferenceError {
        message: String,
    },
    EnterScope {
        names: Vec<String>,
    },
    ExitScope,
    /// Enter the object Environment Record of a `with` statement. The operand
    /// is converted with ToObject; `ExitScope` leaves the environment.
    EnterWith {
        object: u16,
    },
    /// The binding object of the enclosing `with` environment selected by
    /// `depth` (a count of nearer `with` environments already rejected), or
    /// undefined once a declarative binding for `name` or the end of the
    /// environment chain comes first. Performs no observable operation.
    WithObject {
        dst: u16,
        depth: u16,
        name: String,
    },
    /// Capture an identifier Reference whose base is the `with` binding object
    /// in `base`, or an ordinary name Reference when `base` is undefined.
    WithReference {
        dst: u16,
        base: u16,
        name: String,
    },
    Object {
        dst: u16,
    },
    Array {
        dst: u16,
        items: Vec<Option<u16>>,
    },
    Closure {
        dst: u16,
        function: u32,
    },
    NamedClosure {
        dst: u16,
        function: u32,
        name: String,
    },
    /// Contextual SetFunctionName for an anonymous literal definition. The key
    /// has already been converted once and retains String or Symbol identity.
    /// Complete an object/class method closure with its lexical super base.
    MakeMethod {
        function: u16,
        home: u16,
    },
    /// An object literal's `__proto__: value` entry: an Object or null value
    /// becomes the new object's prototype and any other value is ignored.
    LiteralPrototype {
        object: u16,
        value: u16,
    },
    SetFunctionName {
        function: u16,
        key: u16,
        kind: JsClassMethodKind,
    },
    DefineAccessor {
        object: u16,
        key: u16,
        getter: Option<u16>,
        setter: Option<u16>,
    },
    DefineDataProperty {
        object: u16,
        key: u16,
        value: u16,
    },
    /// Object-literal spread. The target must be a VM ordinary object; each
    /// definition still validates its current descriptor and extensibility.
    CopyDataProperties {
        target: u16,
        source: u16,
    },
    CopyDataPropertiesExcept {
        target: u16,
        source: u16,
        excluded: Vec<u16>,
    },
    GetProperty {
        dst: u16,
        object: u16,
        key: u16,
    },
    SetProperty {
        object: u16,
        key: u16,
        value: u16,
    },
    DeleteProperty {
        dst: u16,
        object: u16,
        key: u16,
    },
    Unary {
        dst: u16,
        op: JsUnaryOp,
        value: u16,
    },
    Binary {
        dst: u16,
        op: JsBinaryOp,
        left: u16,
        right: u16,
    },
    Jump {
        target: usize,
    },
    /// A source-level break/continue. Crossed finally handlers execute before
    /// the destination's handler and lexical scope depths are restored.
    AbruptJump {
        target: usize,
        handler_depth: u16,
        scope_depth: u16,
    },
    JumpIfFalse {
        condition: u16,
        target: usize,
    },
    Call {
        dst: u16,
        callee: u16,
        this: u16,
        args: Vec<u16>,
    },
    Construct {
        dst: u16,
        callee: u16,
        args: Vec<u16>,
    },
    DirectEval {
        dst: u16,
        callee: u16,
        args: Vec<u16>,
    },
    ArgumentsNew {
        dst: u16,
    },
    ArgumentsAppend {
        list: u16,
        value: u16,
    },
    ArgumentsDrop {
        list: u16,
    },
    CallArguments {
        dst: u16,
        callee: u16,
        this: u16,
        list: u16,
    },
    ConstructArguments {
        dst: u16,
        callee: u16,
        list: u16,
    },
    DirectEvalArguments {
        dst: u16,
        callee: u16,
        list: u16,
    },
    SuperCallArguments {
        dst: u16,
        callee: u16,
        list: u16,
    },
    Return {
        value: u16,
    },
    Throw {
        value: u16,
    },
    /// Trusted helper rethrow after internal cleanup; preserves the intercepted
    /// authored origin. Rejected at runtime outside an admitted helper catch.
    Rethrow {
        value: u16,
    },
    PushCatch {
        target: usize,
        register: u16,
    },
    PopCatch,
    PushFinally {
        target: usize,
    },
    RunFinally {
        resume: usize,
    },
    EndFinally,
    /// Discard a pending (not active) cleanup on normal loop continuation.
    PopFinally,
    GetAsyncIterator {
        dst: u16,
        value: u16,
    },
    AsyncIteratorStep {
        dst: u16,
        iterator: u16,
    },
    AsyncIteratorClose {
        iterator: u16,
    },
    GetIterator {
        dst: u16,
        value: u16,
    },
    /// Invoke an already captured iterator method without re-reading @@iterator.
    GetIteratorFromMethod {
        dst: u16,
        value: u16,
        method: u16,
    },
    /// IteratorStepValue: true means a current value is available. An abrupt
    /// next/done/value operation marks the record done before propagating.
    IteratorStep {
        dst: u16,
        iterator: u16,
    },
    /// IteratorStep for elisions: inspect next/done but never get value.
    IteratorSkip {
        dst: u16,
        iterator: u16,
    },
    IteratorValue {
        dst: u16,
        iterator: u16,
    },
    /// Close while an ActiveFinally holds the original completion.
    IteratorClose {
        iterator: u16,
    },
    ForInKeys {
        dst: u16,
        object: u16,
    },
    /// Whether a key collected by `ForInKeys` is still a property of the
    /// object or its prototypes, so keys deleted mid-loop are skipped.
    ForInPresent {
        dst: u16,
        object: u16,
        key: u16,
    },
    /// `import(specifier, options)`: the promise of the module namespace.
    ImportCall {
        dst: u16,
        specifier: u16,
        options: u16,
    },
    /// `import.meta` of the module that owns the running function.
    ImportMeta {
        dst: u16,
    },
}

/// Reject malformed control flow and register references before execution.
/// Values are dynamically typed, but bytecode structure remains verified.
pub fn verify_js(program: &JsProgram) -> Result<(), JsError> {
    let fail = |message: &str| JsError::Verification(message.to_owned());
    if program.functions.is_empty()
        || program.functions.len() > 1024
        || program.entry as usize >= program.functions.len()
    {
        return Err(fail("invalid function table"));
    }
    if let Some(source) = &program.source {
        let valid = |&(start, end): &(u32, u32)| {
            start <= end
                && source.text.is_char_boundary(start as usize)
                && source.text.is_char_boundary(end as usize)
        };
        if source.spans.len() != program.functions.len()
            || !source.spans.iter().flatten().all(valid)
        {
            return Err(fail("function source ranges do not match the program"));
        }
    }
    if let Some(module) = &program.module {
        let request = |index: u32| (index as usize) < module.requests.len();
        let valid = module.requests.len() <= 4096
            && module.imports.len() <= 65_536
            && module.exports.len() <= 65_536
            && module
                .imports
                .iter()
                .all(|import| request(import.request) && !import.local.is_empty())
            && module.exports.iter().all(|export| match export {
                JsModuleExport::Local { local, .. } => !local.is_empty(),
                JsModuleExport::Indirect { request: index, .. }
                | JsModuleExport::Star { request: index } => request(*index),
            })
            && module.functions.iter().all(|(name, function)| {
                !name.is_empty()
                    && (*function as usize) < program.functions.len()
                    && *function != program.entry
            })
            && module.requests.iter().all(|request| {
                request
                    .attributes
                    .windows(2)
                    .all(|pair| pair[0].0 < pair[1].0)
            });
        let entry = &program.functions[program.entry as usize];
        if !valid
            || !entry.strict
            || entry.generator
            || entry.arrow
            || entry.parameter_plan.is_some()
            || !entry.params.is_empty()
            || entry.async_function != module.top_level_await
        {
            return Err(fail("invalid module record"));
        }
    }
    let mut total = 0usize;
    for function in &program.functions {
        total = total.saturating_add(function.code.len());
        if total > 100_000 || function.register_count == 0 || function.code.is_empty() {
            return Err(fail("instruction/register limit or empty function"));
        }
        if !function.locations.is_empty() && function.locations.len() != function.code.len() {
            return Err(fail("source locations do not match instructions"));
        }
        if let Some(plan) = &function.parameter_plan {
            let names: std::collections::BTreeSet<_> = function.params.iter().collect();
            if names.len() != function.params.len()
                || plan.body_functions.len() > function.locals.len()
                || plan
                    .body_functions
                    .iter()
                    .any(|name| !function.locals.contains(name))
                || function
                    .code
                    .iter()
                    .filter(|op| matches!(op, JsInstruction::EnterFunctionBody))
                    .count()
                    != 1
                || function
                    .code
                    .iter()
                    .any(|op| matches!(op, JsInstruction::ForwardSuper { .. }))
            {
                return Err(fail("invalid parameter initialization plan"));
            }
        }
        if function.generator
            && (function.arrow
                || function
                    .code
                    .iter()
                    .filter(|op| matches!(op, JsInstruction::GeneratorStart))
                    .count()
                    != 1)
        {
            return Err(fail("invalid generator initialization boundary"));
        }
        let mut lexical_names = std::collections::BTreeSet::new();
        for binding in &function.lexicals {
            if !lexical_names.insert(&binding.name)
                || function.locals.contains(&binding.name)
                || function.params.contains(&binding.name)
            {
                return Err(fail("duplicate lexical declaration"));
            }
        }
        for instruction in &function.code {
            let mut registers = Vec::new();
            match instruction {
                JsInstruction::GeneratorStart => {
                    if !function.generator {
                        return Err(fail("generator boundary in ordinary function"));
                    }
                }
                JsInstruction::Await { dst, value }
                | JsInstruction::Yield { dst, value }
                | JsInstruction::YieldDelegate { dst, value } => registers.extend([*dst, *value]),
                JsInstruction::YieldResult {
                    mode,
                    value,
                    result,
                } => registers.extend([*mode, *value, *result]),
                JsInstruction::GeneratorReturn { value } => registers.push(*value),
                JsInstruction::TemplateObject {
                    dst, cooked, raw, ..
                } => {
                    registers.push(*dst);
                    if raw.is_empty() || cooked.len() != raw.len() {
                        return Err(fail("template site strings do not match"));
                    }
                }
                JsInstruction::RegExp { dst, source, flags } => {
                    registers.push(*dst);
                    super::validate_regex_literal(source, flags).map_err(|error| {
                        if error.resource {
                            JsError::Resource(error.message)
                        } else if error.unsupported {
                            JsError::Unsupported(error.message)
                        } else {
                            fail(&error.to_string())
                        }
                    })?;
                }
                JsInstruction::BigIntLiteral { dst, value } => {
                    if value.is_empty() || value.iter().any(|unit| !(48..=57).contains(unit)) {
                        return Err(fail("invalid BigInt literal payload"));
                    }
                    registers.push(*dst);
                }
                JsInstruction::Constant { dst, .. }
                | JsInstruction::WellKnownSymbol { dst, .. }
                | JsInstruction::GetName { dst, .. }
                | JsInstruction::ResolveNameReference { dst, .. }
                | JsInstruction::TypeOfName { dst, .. }
                | JsInstruction::ProbeUnresolvableName { dst, .. }
                | JsInstruction::This { dst }
                | JsInstruction::NewTarget { dst }
                | JsInstruction::SuperConstructor { dst }
                | JsInstruction::ForwardSuper { dst }
                | JsInstruction::Object { dst } => registers.push(*dst),
                JsInstruction::GetArgument { dst, .. }
                | JsInstruction::RestArguments { dst, .. } => {
                    if function.parameter_plan.is_none() {
                        return Err(fail("argument prologue instruction without parameter plan"));
                    }
                    registers.push(*dst);
                }
                JsInstruction::EnterFunctionBody => {
                    if function.parameter_plan.is_none() {
                        return Err(fail("body transition without parameter plan"));
                    }
                }
                JsInstruction::Class {
                    dst,
                    constructor,
                    superclass,
                    ..
                } => {
                    registers.push(*dst);
                    registers.extend(superclass);
                    let Some(function) = program.functions.get(*constructor as usize) else {
                        return Err(fail("class constructor outside function table"));
                    };
                    if !function.strict || function.arrow || function.generator {
                        return Err(fail("class constructor must be a strict ordinary function"));
                    }
                }
                JsInstruction::ClassMethod {
                    class,
                    key,
                    function,
                    ..
                } => {
                    registers.extend([*class, *key]);
                    let Some(function) = program.functions.get(*function as usize) else {
                        return Err(fail("class method outside function table"));
                    };
                    if !function.strict || function.arrow {
                        return Err(fail("class method must be a strict ordinary function"));
                    }
                }
                JsInstruction::ValidateClassHeritage { superclass } => registers.push(*superclass),
                JsInstruction::ClassWithPrototype {
                    dst,
                    constructor,
                    superclass,
                    prototype,
                    ..
                } => {
                    registers.extend([*dst, *superclass, *prototype]);
                    let Some(f) = program.functions.get(*constructor as usize) else {
                        return Err(fail("class constructor outside function table"));
                    };
                    if !f.strict || f.arrow || f.generator {
                        return Err(fail("invalid class constructor"));
                    }
                }
                JsInstruction::EnterPrivateScope { names } => {
                    if names.len() > 100_000 || names.iter().any(|name| name.len() > 4096) {
                        return Err(fail("private-name scope exceeds limits"));
                    }
                    let unique: std::collections::BTreeSet<_> = names.iter().collect();
                    if unique.len() != names.len() {
                        return Err(fail("duplicate private name"));
                    }
                }
                JsInstruction::ClassInitialize { class } => registers.push(*class),
                JsInstruction::PrivateGet { dst, object, name }
                | JsInstruction::PrivateIn { dst, object, name } => {
                    registers.extend([*dst, *object]);
                    if name.len() > 4096 {
                        return Err(fail("private name exceeds limits"));
                    }
                }
                JsInstruction::PrivateSet {
                    object,
                    value,
                    name,
                } => {
                    registers.extend([*object, *value]);
                    if name.len() > 4096 {
                        return Err(fail("private name exceeds limits"));
                    }
                }
                JsInstruction::ClassField {
                    class,
                    key,
                    initializer,
                    ..
                } => {
                    registers.extend([*class, *key]);
                    if let Some(index) = initializer {
                        let Some(f) = program.functions.get(*index as usize) else {
                            return Err(fail("field initializer outside function table"));
                        };
                        if !f.strict || f.arrow || f.generator {
                            return Err(fail("invalid field initializer"));
                        }
                    }
                }
                JsInstruction::ClassPrivateMethod {
                    class, function, ..
                }
                | JsInstruction::ClassStaticBlock { class, function } => {
                    if let JsInstruction::ClassPrivateMethod { name, .. } = instruction
                        && name.len() > 4096
                    {
                        return Err(fail("private name exceeds limits"));
                    }
                    registers.push(*class);
                    let Some(f) = program.functions.get(*function as usize) else {
                        return Err(fail("class element outside function table"));
                    };
                    if !f.strict
                        || f.arrow
                        || (matches!(instruction, JsInstruction::ClassStaticBlock { .. })
                            && f.generator)
                    {
                        return Err(fail("invalid class element function"));
                    }
                }
                JsInstruction::SuperReference { base, receiver } => {
                    registers.extend([*base, *receiver])
                }
                JsInstruction::SuperGet {
                    dst,
                    base,
                    receiver,
                    key,
                } => registers.extend([*dst, *base, *receiver, *key]),
                JsInstruction::SuperSet {
                    base,
                    receiver,
                    key,
                    value,
                } => registers.extend([*base, *receiver, *key, *value]),
                JsInstruction::SuperCall { dst, callee, args } => {
                    registers.extend([*dst, *callee]);
                    registers.extend(args);
                }
                JsInstruction::StoreNameReference {
                    reference: dst,
                    src,
                }
                | JsInstruction::Move { dst, src }
                | JsInstruction::PrimitiveToString { dst, value: src }
                | JsInstruction::ToPropertyKey { dst, value: src }
                | JsInstruction::PrimitiveToPropertyKey { dst, value: src }
                | JsInstruction::GetAsyncIterator { dst, value: src }
                | JsInstruction::GetIterator { dst, value: src }
                | JsInstruction::IteratorStep { dst, iterator: src }
                | JsInstruction::AsyncIteratorStep { dst, iterator: src }
                | JsInstruction::IteratorSkip { dst, iterator: src }
                | JsInstruction::IteratorValue { dst, iterator: src }
                | JsInstruction::ToString { dst, value: src } => registers.extend([*dst, *src]),
                JsInstruction::GetIteratorFromMethod { dst, value, method } => {
                    registers.extend([*dst, *value, *method]);
                }
                JsInstruction::ArgumentsNew { dst } => registers.push(*dst),
                JsInstruction::ArgumentsAppend { list, value } => registers.extend([*list, *value]),
                JsInstruction::ArgumentsDrop { list } => registers.push(*list),
                JsInstruction::CallArguments {
                    dst,
                    callee,
                    this,
                    list,
                } => {
                    registers.extend([*dst, *callee, *this, *list]);
                }
                JsInstruction::ConstructArguments { dst, callee, list }
                | JsInstruction::DirectEvalArguments { dst, callee, list }
                | JsInstruction::SuperCallArguments { dst, callee, list } => {
                    registers.extend([*dst, *callee, *list]);
                }
                JsInstruction::DeleteName { dst, .. } => {
                    if function.strict {
                        return Err(fail("identifier deletion in strict code"));
                    }
                    registers.push(*dst);
                }
                JsInstruction::EnterWith { object } => {
                    if function.strict {
                        return Err(fail("with statement in strict code"));
                    }
                    registers.push(*object);
                }
                JsInstruction::WithObject { dst, depth, .. } => {
                    registers.extend([*dst, *depth]);
                }
                JsInstruction::WithReference { dst, base, .. } => {
                    registers.extend([*dst, *base]);
                }
                JsInstruction::DeclareAnnexB { dst, .. } => {
                    if function.strict {
                        return Err(fail("Annex B instruction in strict code"));
                    }
                    registers.push(*dst);
                }
                JsInstruction::SetAnnexB { src, enabled, .. } => {
                    if function.strict {
                        return Err(fail("Annex B instruction in strict code"));
                    }
                    registers.extend([*src, *enabled]);
                }
                JsInstruction::SetName { src, .. }
                | JsInstruction::DeclareFunction { src, .. }
                | JsInstruction::RequireObjectCoercible { value: src }
                | JsInstruction::AsyncIteratorClose { iterator: src }
                | JsInstruction::IteratorClose { iterator: src }
                | JsInstruction::InitializeName { src, .. }
                | JsInstruction::Return { value: src }
                | JsInstruction::Throw { value: src }
                | JsInstruction::Rethrow { value: src } => registers.push(*src),
                JsInstruction::ThrowTypeError { message }
                | JsInstruction::ThrowReferenceError { message } => {
                    if message.len() > 4096 {
                        return Err(fail("intrinsic error message exceeds 4096 bytes"));
                    }
                }
                JsInstruction::DeclareName { .. }
                | JsInstruction::PopCatch
                | JsInstruction::EndFinally
                | JsInstruction::PopFinally
                | JsInstruction::EnterScope { .. }
                | JsInstruction::EnterLexicalScope { .. }
                | JsInstruction::CloneScope { .. }
                | JsInstruction::ExitScope => {}
                JsInstruction::Array { dst, items } => {
                    registers.push(*dst);
                    registers.extend(items.iter().flatten());
                }
                JsInstruction::Closure { dst, function }
                | JsInstruction::NamedClosure { dst, function, .. } => {
                    registers.push(*dst);
                    if *function as usize >= program.functions.len() {
                        return Err(fail("closure function out of range"));
                    }
                }
                JsInstruction::GetProperty { dst, object, key }
                | JsInstruction::DeleteProperty { dst, object, key } => {
                    registers.extend([*dst, *object, *key])
                }
                JsInstruction::MakeMethod { function, home } => {
                    registers.extend([*function, *home])
                }
                JsInstruction::LiteralPrototype { object, value } => {
                    registers.extend([*object, *value])
                }
                JsInstruction::SetFunctionName { function, key, .. } => {
                    registers.extend([*function, *key])
                }
                JsInstruction::PrimitiveHint { dst, value, hint } => {
                    registers.extend([*dst, *value, *hint])
                }
                JsInstruction::DefineAccessor {
                    object,
                    key,
                    getter,
                    setter,
                } => {
                    registers.extend([*object, *key]);
                    registers.extend(getter);
                    registers.extend(setter);
                }
                JsInstruction::SetProperty { object, key, value }
                | JsInstruction::DefineDataProperty { object, key, value } => {
                    registers.extend([*object, *key, *value])
                }
                JsInstruction::CopyDataProperties { target, source } => {
                    registers.extend([*target, *source])
                }
                JsInstruction::CopyDataPropertiesExcept {
                    target,
                    source,
                    excluded,
                } => {
                    if excluded.len() > 100_000 {
                        return Err(fail("object-rest exclusion list exceeds instruction limit"));
                    }
                    registers.extend([*target, *source]);
                    registers.extend(excluded);
                }
                JsInstruction::Unary { dst, value, .. } => registers.extend([*dst, *value]),
                JsInstruction::Binary {
                    dst, left, right, ..
                } => registers.extend([*dst, *left, *right]),
                JsInstruction::Jump { target } => {
                    if *target >= function.code.len() {
                        return Err(fail("jump outside function"));
                    }
                }
                JsInstruction::AbruptJump {
                    target,
                    handler_depth,
                    scope_depth,
                } => {
                    if *target >= function.code.len() || *handler_depth > 256 || *scope_depth > 256
                    {
                        return Err(fail("invalid abrupt jump destination/depth"));
                    }
                }
                JsInstruction::PushFinally { target }
                | JsInstruction::RunFinally { resume: target } => {
                    if *target >= function.code.len() {
                        return Err(fail("finally destination outside function"));
                    }
                }
                JsInstruction::JumpIfFalse { condition, target } => {
                    registers.push(*condition);
                    if *target >= function.code.len() {
                        return Err(fail("jump outside function"));
                    }
                }
                JsInstruction::Call {
                    dst,
                    callee,
                    this,
                    args,
                } => {
                    registers.extend([*dst, *callee, *this]);
                    registers.extend(args);
                }
                JsInstruction::Construct { dst, callee, args }
                | JsInstruction::DirectEval { dst, callee, args } => {
                    registers.extend([*dst, *callee]);
                    registers.extend(args);
                }
                JsInstruction::PushCatch { target, register } => {
                    registers.push(*register);
                    if *target >= function.code.len() {
                        return Err(fail("catch outside function"));
                    }
                }
                JsInstruction::ForInKeys { dst, object } => registers.extend([*dst, *object]),
                JsInstruction::ForInPresent { dst, object, key } => {
                    registers.extend([*dst, *object, *key])
                }
                JsInstruction::ImportCall {
                    dst,
                    specifier,
                    options,
                } => registers.extend([*dst, *specifier, *options]),
                JsInstruction::ImportMeta { dst } => registers.push(*dst),
            }
            if registers.iter().any(|r| *r >= function.register_count) {
                return Err(fail("register out of range"));
            }
        }
    }
    Ok(())
}
