//! JavaScript frontend for Mantle's document-owned compatibility lane.
//! No JavaScript execution engine is embedded by this crate.
mod dynamic_function;
mod dynamic_source;
mod eval_context;
mod lower;
pub use dynamic_function::{
    compile_async_function_measured, compile_async_function_profiled,
    compile_async_generator_function_measured, compile_async_generator_function_profiled,
    compile_function_measured, compile_function_profiled, compile_generator_function_measured,
    compile_generator_function_profiled,
};
pub use dynamic_source::with_dynamic_source;
pub mod test262;
pub mod test262_modern;

use oxc_allocator::{Allocator, mantle_guard};
use oxc_ast::{ast::Directive, builder::AstBuilder};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};
use rustscript_vm::js::{JsActiveClock, JsEvalContext, JsProgram};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    Syntax,
    Unsupported,
    Resource,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    pub source_url: String,
    pub start: u32,
    pub end: u32,
    pub message: String,
}
impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}..{}: {}",
            self.source_url, self.start, self.end, self.message
        )
    }
}
impl std::error::Error for Diagnostic {}

/// Source provenance is retained by embedders; both cases use the same guarded
/// parser, AST, lowering and allocation quotas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceTrust {
    TrustedFixture,
    UntrustedDocument,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileLimits {
    pub source_bytes: usize,
    pub functions: usize,
    pub instructions: usize,
    pub registers_per_function: usize,
    pub lowering_depth: usize,
    pub parser_depth: usize,
    pub tokens: usize,
    pub parser_calls: usize,
    pub arena_bytes: usize,
    pub ast_nodes: usize,
}
impl CompileLimits {
    /// The bounds of a conformance run, for a test harness and never a page.
    /// Two files of the pinned Test262 ES2025 corpus need more than the
    /// defaults: 32 function expressions nested as call operands reach parser
    /// depth 965 and tree depth 161 (`S13.2.1_A1_T1`), and BigInt literals of
    /// several hundred digits cost 1,352,215 units of parser work
    /// (`exponentiation/bigint-arithmetic`).
    pub fn conformance() -> Self {
        Self {
            lowering_depth: 256,
            parser_depth: 1024,
            parser_calls: 2_000_000,
            ..Self::default()
        }
    }
    /// Stack of the compiler thread: 8 MiB under the default depth bounds
    /// and proportionally more under deeper ones, so a wider profile keeps
    /// the margin the defaults have.
    pub(crate) fn worker_stack_bytes(&self) -> usize {
        let defaults = Self::default();
        let scale = (self.parser_depth.div_ceil(defaults.parser_depth))
            .max(self.lowering_depth.div_ceil(defaults.lowering_depth))
            .clamp(1, 8);
        scale * 8 * 1024 * 1024
    }
}
impl Default for CompileLimits {
    fn default() -> Self {
        Self {
            source_bytes: 1024 * 1024,
            functions: 1024,
            instructions: 100_000,
            registers_per_function: 20_000,
            lowering_depth: 128,
            parser_depth: 512,
            tokens: 200_000,
            parser_calls: 1_000_000,
            arena_bytes: 32 * 1024 * 1024,
            ast_nodes: 200_000,
        }
    }
}

/// Grammar goal for compilation-only profiling. This does not execute code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileGoal {
    Script,
    Module,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompilePhase {
    Source,
    Worker,
    Parser,
    AstGuard,
    Semantic,
    Lowering,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AstProfile {
    pub nodes: usize,
    pub peak_depth: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseProfile {
    pub phase: CompilePhase,
    pub completed: bool,
    pub active_time: Duration,
    /// Cumulative quota accounting at this phase boundary. Arena accounting
    /// includes semantic analysis/lowering, not only parser allocations.
    pub counters: mantle_guard::Counters,
}

#[derive(Debug)]
pub struct CompileProfile {
    pub site_table_sha256: &'static str,
    pub metering_policy: &'static str,
    pub metering_policy_sha256: &'static str,
    pub guarded_sites: &'static [bool],
    pub goal: CompileGoal,
    pub source_bytes: usize,
    pub completed: bool,
    pub worker_active_time: Duration,
    pub uses_thread_cpu: bool,
    pub phases: Vec<PhaseProfile>,
    pub ast: AstProfile,
    pub parser: Option<Box<mantle_guard::Profile>>,
}
impl CompileProfile {
    fn new(goal: CompileGoal, source_bytes: usize) -> Self {
        Self {
            site_table_sha256: mantle_guard::SITE_TABLE_SHA256,
            metering_policy: mantle_guard::METERING_POLICY,
            metering_policy_sha256: mantle_guard::METERING_POLICY_SHA256,
            guarded_sites: &mantle_guard::SITE_GUARDED,
            goal,
            source_bytes,
            completed: false,
            worker_active_time: Duration::ZERO,
            uses_thread_cpu: false,
            phases: Vec::with_capacity(4),
            ast: AstProfile::default(),
            parser: None,
        }
    }
}
/// IDs refer to this exact generated table. Compare the hash before comparing
/// histograms from different dependency patches.
pub fn parser_profile_sites() -> &'static [&'static str] {
    &mantle_guard::SITES
}
pub fn parser_profile_site_table_sha256() -> &'static str {
    mantle_guard::SITE_TABLE_SHA256
}
/// A false entry means the audited constant getter has no quota/profiling
/// hook. Its histogram slot is preserved and zero means unmetered, not unused.
pub fn parser_profile_site_guarded() -> &'static [bool] {
    &mantle_guard::SITE_GUARDED
}
pub fn parser_profile_metering_policy() -> (&'static str, &'static str) {
    (
        mantle_guard::METERING_POLICY,
        mantle_guard::METERING_POLICY_SHA256,
    )
}

/// Opt-in, bounded diagnostics. The same limits and rejection boundaries are
/// used by normal compilation; neither profiling nor provenance bypasses them.
pub fn compile_profiled(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    goal: CompileGoal,
    limits: CompileLimits,
) -> (Result<JsProgram, Diagnostic>, CompileProfile) {
    let source_type = match goal {
        CompileGoal::Script => SourceType::cjs().with_script(true),
        CompileGoal::Module => SourceType::mjs(),
    };
    let (result, _, profile) =
        compile_goal(source_url, source, trust, limits, source_type, false, true);
    (result, profile.expect("profiling was requested"))
}

/// Profile eval using its real Script grammar and inherited strict context.
/// Source bytes, spans, and URLs remain unchanged.
pub fn compile_eval_profiled(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    inherited_strict: bool,
    limits: CompileLimits,
) -> (Result<JsProgram, Diagnostic>, CompileProfile) {
    let (result, _, profile) = compile_goal(
        source_url,
        source,
        trust,
        limits,
        SourceType::cjs().with_script(true),
        inherited_strict,
        true,
    );
    (result, profile.expect("profiling was requested"))
}

/// Eval uses the same bounds as loaded scripts. A direct caller can supply
/// strictness without inserting text or shifting diagnostic locations.
pub fn compile_eval_measured(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    inherited_strict: bool,
) -> (Result<JsProgram, Diagnostic>, Duration) {
    compile_goal_measured(
        source_url,
        source,
        trust,
        CompileLimits::default(),
        SourceType::cjs().with_script(true),
        inherited_strict,
    )
}

/// Direct-eval grammar admission with the caller's real lexical capabilities.
/// Context names are private identities resolved by the VM, never property keys.
pub fn compile_eval_context_profiled(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    context: &JsEvalContext,
    limits: CompileLimits,
) -> (Result<JsProgram, Diagnostic>, CompileProfile) {
    let (result, _, profile) = compile_goal_context(
        source_url,
        source,
        trust,
        limits,
        SourceType::script(),
        context.strict,
        true,
        Some(context),
    );
    (result, profile.expect("profiling was requested"))
}

pub fn compile_eval_context_measured(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    context: &JsEvalContext,
) -> (Result<JsProgram, Diagnostic>, Duration) {
    let (result, active, _) = compile_goal_context(
        source_url,
        source,
        trust,
        CompileLimits::default(),
        SourceType::script(),
        context.strict,
        false,
        Some(context),
    );
    (result, active)
}

pub fn compile(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
) -> Result<JsProgram, Diagnostic> {
    compile_measured(source_url, source, trust).0
}

/// Parse a module goal through the same bounded frontend. Module code is always
/// strict and must be installed with `JsRuntime::install_module`, never as a
/// classic script. Unsupported linking syntax remains an explicit diagnostic.
pub fn compile_module(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
) -> Result<JsProgram, Diagnostic> {
    compile_module_measured(source_url, source, trust).0
}

pub fn compile_module_measured(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
) -> (Result<JsProgram, Diagnostic>, Duration) {
    compile_goal_measured(
        source_url,
        source,
        trust,
        CompileLimits::default(),
        SourceType::mjs(),
        false,
    )
}

/// Reports the compiler worker's active time, including rejected source. Hosts
/// add this to the originating activation because waiting on a worker does not
/// consume the VM thread's CPU clock.
pub fn compile_measured(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
) -> (Result<JsProgram, Diagnostic>, Duration) {
    compile_with_limits_measured(source_url, source, trust, CompileLimits::default())
}

pub fn compile_with_limits(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    limits: CompileLimits,
) -> Result<JsProgram, Diagnostic> {
    compile_with_limits_measured(source_url, source, trust, limits).0
}

pub fn compile_with_limits_measured(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    limits: CompileLimits,
) -> (Result<JsProgram, Diagnostic>, Duration) {
    compile_goal_measured(
        source_url,
        source,
        trust,
        limits,
        SourceType::cjs().with_script(true),
        false,
    )
}

fn compile_goal_measured(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    limits: CompileLimits,
    source_type: SourceType,
    inherited_strict: bool,
) -> (Result<JsProgram, Diagnostic>, Duration) {
    let (result, active, _) = compile_goal(
        source_url,
        source,
        trust,
        limits,
        source_type,
        inherited_strict,
        false,
    );
    (result, active)
}

fn compile_goal(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    limits: CompileLimits,
    source_type: SourceType,
    inherited_strict: bool,
    profiling: bool,
) -> (
    Result<JsProgram, Diagnostic>,
    Duration,
    Option<CompileProfile>,
) {
    compile_goal_context(
        source_url,
        source,
        trust,
        limits,
        source_type,
        inherited_strict,
        profiling,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn compile_goal_context(
    source_url: &str,
    source: &str,
    trust: SourceTrust,
    limits: CompileLimits,
    source_type: SourceType,
    inherited_strict: bool,
    profiling: bool,
    eval_context: Option<&JsEvalContext>,
) -> (
    Result<JsProgram, Diagnostic>,
    Duration,
    Option<CompileProfile>,
) {
    let goal = if source_type.is_module() {
        CompileGoal::Module
    } else {
        CompileGoal::Script
    };
    let empty_profile = || profiling.then(|| CompileProfile::new(goal, source.len()));
    let fail = |message: String| Diagnostic {
        kind: DiagnosticKind::Internal,
        source_url: source_url.into(),
        start: 0,
        end: 0,
        message,
    };
    let failed_profile = |phase| {
        let mut profile = empty_profile();
        if let Some(profile) = &mut profile {
            profile.phases.push(PhaseProfile {
                phase,
                completed: false,
                active_time: Duration::ZERO,
                counters: mantle_guard::Counters::default(),
            });
        }
        profile
    };
    if source.len() > limits.source_bytes {
        return (
            Err(diagnostic(
                source_url,
                Span::default(),
                "JavaScript source byte limit exceeded",
            )),
            Duration::ZERO,
            failed_profile(CompilePhase::Source),
        );
    }
    if let Some(context) = eval_context {
        let bytes = context
            .private_names
            .iter()
            .try_fold(0usize, |total, name| total.checked_add(name.len()));
        if context.private_names.len() > limits.ast_nodes / 2
            || bytes.is_none_or(|bytes| bytes > limits.source_bytes)
        {
            return (
                Err(diagnostic(
                    source_url,
                    Span::default(),
                    "eval private context limit exceeded",
                )),
                Duration::ZERO,
                failed_profile(CompilePhase::Source),
            );
        }
    }
    let _ = trust; // Trusted fixtures never bypass quotas.
    let surrogates = dynamic_source::active();
    std::thread::scope(|scope| {
        let worker = match std::thread::Builder::new()
            .name("mantle-js-compiler".into())
            .stack_size(limits.worker_stack_bytes())
            .spawn_scoped(scope, || {
                let _surrogates = dynamic_source::on_worker(surrogates);
                let clock = JsActiveClock::start();
                let mut profile = empty_profile();
                let result = compile_inner(
                    source_url,
                    source,
                    limits,
                    source_type,
                    inherited_strict,
                    eval_context,
                    profile.as_mut(),
                )
                .map_err(dynamic_source::readable);
                let active = clock.elapsed();
                if let Some(profile) = &mut profile {
                    profile.worker_active_time = active;
                    profile.uses_thread_cpu = clock.uses_thread_cpu();
                    profile.completed = result.is_ok();
                }
                (result, active, profile)
            }) {
            Ok(worker) => worker,
            Err(error) => {
                return (
                    Err(fail(format!("JavaScript compiler worker: {error}"))),
                    Duration::ZERO,
                    failed_profile(CompilePhase::Worker),
                );
            }
        };
        worker.join().unwrap_or_else(|_| {
            (
                Err(fail("JavaScript compiler worker failed".into())),
                Duration::ZERO,
                failed_profile(CompilePhase::Worker),
            )
        })
    })
}

struct PhaseTracker {
    phase: CompilePhase,
    clock: Option<JsActiveClock>,
}
impl PhaseTracker {
    fn new(profiling: bool) -> Self {
        Self {
            phase: CompilePhase::Parser,
            clock: profiling.then(JsActiveClock::start),
        }
    }
    fn finish(&mut self, profile: &mut Option<&mut CompileProfile>, completed: bool) {
        if let (Some(clock), Some(profile)) = (self.clock.take(), profile.as_deref_mut()) {
            profile.phases.push(PhaseProfile {
                phase: self.phase,
                completed,
                active_time: clock.elapsed(),
                counters: mantle_guard::counters(),
            });
        }
    }
    fn next(&mut self, profile: &mut Option<&mut CompileProfile>, phase: CompilePhase) {
        self.finish(profile, true);
        self.phase = phase;
        self.clock = profile.as_ref().map(|_| JsActiveClock::start());
    }
}

fn compile_inner(
    source_url: &str,
    source: &str,
    limits: CompileLimits,
    source_type: SourceType,
    inherited_strict: bool,
    eval_context: Option<&JsEvalContext>,
    mut profile: Option<&mut CompileProfile>,
) -> Result<JsProgram, Diagnostic> {
    let quota = mantle_guard::Scope::with_profile(
        mantle_guard::Limits {
            depth: limits.parser_depth,
            tokens: limits.tokens,
            calls: limits.parser_calls,
            arena_bytes: limits.arena_bytes,
        },
        profile.is_some(),
    );
    let mut phase = PhaseTracker::new(profile.is_some());
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let allocator = Allocator::default();
        let mut ast_nodes = 0;
        let program = parse_checked(
            source_url,
            source,
            &allocator,
            ParseContext {
                limits,
                source_type,
                inherited_strict,
                eval_context,
            },
            &mut phase,
            &mut profile,
            &mut ast_nodes,
        )?;
        phase.next(&mut profile, CompilePhase::Lowering);
        lower::compile(
            source_url,
            source,
            &program,
            limits,
            inherited_strict,
            eval_context.is_some_and(|context| context.in_with),
        )
    }));
    let result = match attempt {
        Ok(result) => result,
        Err(payload) => {
            if let Some(quota) = payload.downcast_ref::<mantle_guard::Exceeded>() {
                Err(diagnostic(source_url, Span::default(), quota.0))
            } else {
                Err(Diagnostic {
                    kind: DiagnosticKind::Internal,
                    source_url: source_url.into(),
                    start: 0,
                    end: 0,
                    message: "JavaScript compiler internal failure".into(),
                })
            }
        }
    };
    phase.finish(&mut profile, result.is_ok());
    if let Some(profile) = profile {
        profile.parser = quota.take_profile();
    }
    result
}

#[derive(Clone, Copy)]
struct ParseContext<'a> {
    limits: CompileLimits,
    source_type: SourceType,
    inherited_strict: bool,
    eval_context: Option<&'a JsEvalContext>,
}

// All entry points share syntax checking and AST/semantic admission. The caller
// owns the parser quota; dynamic functions keep it alive across all three passes.
fn parse_checked<'a>(
    source_url: &str,
    source: &'a str,
    allocator: &'a Allocator,
    context: ParseContext<'_>,
    phase: &mut PhaseTracker,
    profile: &mut Option<&mut CompileProfile>,
    ast_nodes: &mut usize,
) -> Result<oxc_ast::ast::Program<'a>, Diagnostic> {
    let ParseContext {
        limits,
        source_type,
        inherited_strict,
        eval_context,
    } = context;
    // default-features=false excludes Oxc's separate regex parser from
    // this build. The compatibility lane uses its own bounded parser.
    let parser_type = if eval_context.is_some_and(|context| context.allow_new_target) {
        source_type.with_commonjs(true)
    } else {
        source_type
    };
    let mut parsed = Parser::new(allocator, source, parser_type).parse();
    parsed.program.source_type = source_type;
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        let error = parsed.diagnostics.first();
        let span = error
            .and_then(|e| e.labels.first())
            .map_or(Span::default(), |s| s.span());
        let message = error.map_or_else(
            || "fatal parser error".into(),
            |e| e.message.chars().take(1024).collect::<String>(),
        );
        let mut error = diagnostic(
            source_url,
            span,
            format!("JavaScript parse error: {message}"),
        );
        error.kind = DiagnosticKind::Syntax;
        return Err(error);
    }
    // Oxc determines strict semantic checks from the program directives.
    // A synthetic AST directive represents the execution context while
    // leaving original source locations and bytes intact. Remove it before
    // lowering so it cannot affect the eval completion value.
    let synthetic_strict = inherited_strict && !parsed.program.has_use_strict_directive();
    if synthetic_strict {
        parsed
            .program
            .directives
            .push(Directive::new_use_strict(&AstBuilder::new(allocator)));
    }
    phase.next(profile, CompilePhase::AstGuard);
    struct AstGuard<'p> {
        profile: Option<&'p mut AstProfile>,
        depth: usize,
        nodes: usize,
        depth_limit: usize,
        node_limit: usize,
    }
    impl<'a> Visit<'a> for AstGuard<'_> {
        fn enter_node(&mut self, _: oxc_ast::AstKind<'a>) {
            if self.depth >= self.depth_limit {
                mantle_guard::fail("JavaScript AST depth limit exceeded");
            }
            if self.nodes >= self.node_limit {
                mantle_guard::fail("JavaScript AST node limit exceeded");
            }
            self.depth += 1;
            self.nodes += 1;
            if let Some(profile) = &mut self.profile {
                profile.nodes = self.nodes;
                profile.peak_depth = profile.peak_depth.max(self.depth);
            }
        }
        fn leave_node(&mut self, _: oxc_ast::AstKind<'a>) {
            self.depth -= 1;
        }
    }
    let mut guard = AstGuard {
        profile: profile.as_deref_mut().map(|profile| &mut profile.ast),
        depth: 0,
        nodes: *ast_nodes,
        depth_limit: limits.lowering_depth,
        node_limit: limits.ast_nodes,
    };
    guard.visit_program(&parsed.program);
    *ast_nodes = guard.nodes;
    phase.next(profile, CompilePhase::Semantic);
    let semantic_error = if let Some(context) = eval_context {
        eval_context::check(&mut parsed.program, context, allocator, limits, ast_nodes)
    } else {
        eval_context::ordinary_error(&parsed.program)
    };
    if let Some((span, message)) = semantic_error {
        let mut error = diagnostic(
            source_url,
            span,
            format!("JavaScript scope error: {message}"),
        );
        error.kind = DiagnosticKind::Syntax;
        return Err(error);
    }
    // A regular expression literal whose pattern or flags do not parse is an
    // early error (ECMA-262 13.2.7.2), so the VM's pattern grammar is applied
    // here. Capability and resource rejections are not grammar errors; they
    // stay with lowering, which validates every literal again.
    struct RegExpEarlyErrors {
        error: Option<(Span, String)>,
    }
    impl<'a> Visit<'a> for RegExpEarlyErrors {
        fn visit_reg_exp_literal(&mut self, literal: &oxc_ast::ast::RegExpLiteral<'a>) {
            if self.error.is_some() {
                return;
            }
            let source = dynamic_source::units(literal.regex.pattern.text.as_str());
            let flags = literal
                .regex
                .flags
                .to_string()
                .encode_utf16()
                .collect::<Vec<_>>();
            if let Err(error) = rustscript_vm::js::validate_regex_literal(&source, &flags)
                && !error.resource
                && !error.unsupported
            {
                self.error = Some((literal.span, error.message));
            }
        }
    }
    let mut regexps = RegExpEarlyErrors { error: None };
    regexps.visit_program(&parsed.program);
    if let Some((span, message)) = regexps.error {
        let mut error = diagnostic(
            source_url,
            span,
            format!("Invalid regular expression: {message}"),
        );
        error.kind = DiagnosticKind::Syntax;
        return Err(error);
    }
    if synthetic_strict {
        parsed.program.directives.pop();
    }
    Ok(parsed.program)
}

pub(crate) fn diagnostic(url: &str, span: Span, message: impl Into<String>) -> Diagnostic {
    let message = message.into();
    Diagnostic {
        kind: if message.contains("limit exceeded") {
            DiagnosticKind::Resource
        } else {
            DiagnosticKind::Unsupported
        },
        source_url: url.into(),
        start: span.start,
        end: span.end,
        message,
    }
}

/// Decode Oxc's reversible lone-surrogate representation into JS code units.
pub(crate) fn string_units(value: &str, lone_surrogates: bool) -> Vec<u16> {
    if !lone_surrogates {
        return dynamic_source::units(value);
    }
    let mut result = Vec::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{fffd}' {
            let escaped: String = chars.by_ref().take(4).collect();
            // The parser owns this encoding; source cannot inject malformed
            // sequences when the lone_surrogates flag is set.
            result.push(u16::from_str_radix(&escaped, 16).expect("Oxc surrogate escape"));
        } else {
            dynamic_source::push(&mut result, ch);
        }
    }
    result
}
