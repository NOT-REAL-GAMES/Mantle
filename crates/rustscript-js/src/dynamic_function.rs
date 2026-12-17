//! CreateDynamicFunction validates FormalParameters and the selected function
//! body grammar separately (ordinary, generator, async, or async generator).
//! The bounded wrappers are parser contexts, never executable guest scripts.
use super::*;
use oxc_ast::ast::{Expression, Program, Statement};
use rustscript_vm::js::{JsDynamicFunction, JsInstruction};
use std::sync::Arc;

const PREFIX: &str = "(function anonymous(";
const GENERATOR_PREFIX: &str = "(function* anonymous(";
const ASYNC_PREFIX: &str = "(async function anonymous(";
const ASYNC_GENERATOR_PREFIX: &str = "(async function* anonymous(";
const MIDDLE: &str = "\n) {\n";
const SUFFIX: &str = "\n})";
#[derive(Clone, Copy, PartialEq, Eq)]
enum DynamicKind {
    Ordinary,
    Generator,
    Async,
    AsyncGenerator,
}
fn prefix(kind: DynamicKind) -> &'static str {
    match kind {
        DynamicKind::Ordinary => PREFIX,
        DynamicKind::Generator => GENERATOR_PREFIX,
        DynamicKind::Async => ASYNC_PREFIX,
        DynamicKind::AsyncGenerator => ASYNC_GENERATOR_PREFIX,
    }
}
fn overhead(kind: DynamicKind) -> usize {
    prefix(kind).len() + MIDDLE.len() + SUFFIX.len()
}

/// Compile an ordinary Function constructor after the VM has converted every
/// parameter argument, then the body argument, using intrinsic ToString.
///
/// Three Script-context parser passes share one parser/arena/AST budget. The
/// profile records their repeated phases with cumulative counters. Spans refer
/// to the final synthesized FunctionExpression, including its mandatory LFs.
/// Raw unpaired UTF-16 source units remain an explicit limitation here (eval
/// source takes `with_dynamic_source`); JavaScript escape sequences producing
/// lone surrogates remain supported.
pub fn compile_function_profiled(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
    limits: CompileLimits,
) -> (Result<JsDynamicFunction, Diagnostic>, CompileProfile) {
    let (result, _, profile) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        limits,
        DynamicKind::Ordinary,
        true,
    );
    (result, profile.expect("profiling was requested"))
}

pub fn compile_function_measured(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
) -> (Result<JsDynamicFunction, Diagnostic>, Duration) {
    let (result, active, _) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        CompileLimits::default(),
        DynamicKind::Ordinary,
        false,
    );
    (result, active)
}

/// Compile a synchronous GeneratorFunction using the same bounded, isolated
/// fragment parsing as Function, with GeneratorExpression/GeneratorBody goals.
/// The returned target is not executed and is instantiated in the global realm
/// by the host, independent of the caller's lexical environment.
pub fn compile_generator_function_profiled(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
    limits: CompileLimits,
) -> (Result<JsDynamicFunction, Diagnostic>, CompileProfile) {
    let (result, _, profile) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        limits,
        DynamicKind::Generator,
        true,
    );
    (result, profile.expect("profiling was requested"))
}

pub fn compile_generator_function_measured(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
) -> (Result<JsDynamicFunction, Diagnostic>, Duration) {
    let (result, active, _) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        CompileLimits::default(),
        DynamicKind::Generator,
        false,
    );
    (result, active)
}

/// Compile AsyncFunction with AsyncFormalParameters/AsyncFunctionBody grammar
/// boundaries and the same shared quotas as Function and GeneratorFunction.
/// Compilation returns an unexecuted global-realm target; Promise creation and
/// async completion belong to invocation in the VM, not this parser wrapper.
pub fn compile_async_function_profiled(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
    limits: CompileLimits,
) -> (Result<JsDynamicFunction, Diagnostic>, CompileProfile) {
    let (result, _, profile) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        limits,
        DynamicKind::Async,
        true,
    );
    (result, profile.expect("profiling was requested"))
}

pub fn compile_async_function_measured(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
) -> (Result<JsDynamicFunction, Diagnostic>, Duration) {
    let (result, active, _) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        CompileLimits::default(),
        DynamicKind::Async,
        false,
    );
    (result, active)
}

/// Compile AsyncGeneratorFunction with separate formal-parameter and
/// AsyncGeneratorBody grammar passes sharing the existing source/AST quotas.
/// Invocation performs FDI synchronously; the returned body's execution is lazy.
pub fn compile_async_generator_function_profiled(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
    limits: CompileLimits,
) -> (Result<JsDynamicFunction, Diagnostic>, CompileProfile) {
    let (result, _, profile) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        limits,
        DynamicKind::AsyncGenerator,
        true,
    );
    (result, profile.expect("profiling was requested"))
}

pub fn compile_async_generator_function_measured(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
) -> (Result<JsDynamicFunction, Diagnostic>, Duration) {
    let (result, active, _) = compile_function_goal(
        source_url,
        parameters,
        body,
        trust,
        CompileLimits::default(),
        DynamicKind::AsyncGenerator,
        false,
    );
    (result, active)
}

fn compile_function_goal(
    source_url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    trust: SourceTrust,
    limits: CompileLimits,
    kind: DynamicKind,
    profiling: bool,
) -> (
    Result<JsDynamicFunction, Diagnostic>,
    Duration,
    Option<CompileProfile>,
) {
    let _ = trust; // Fixture provenance never bypasses admission.
    let worker_failure = |message: String| {
        let mut profile = profiling.then(|| CompileProfile::new(CompileGoal::Script, 0));
        if let Some(profile) = &mut profile {
            profile.phases.push(PhaseProfile {
                phase: CompilePhase::Worker,
                completed: false,
                active_time: Duration::ZERO,
                counters: mantle_guard::Counters::default(),
            });
        }
        (
            Err(Diagnostic {
                kind: DiagnosticKind::Internal,
                source_url: source_url.into(),
                start: 0,
                end: 0,
                message,
            }),
            Duration::ZERO,
            profile,
        )
    };
    std::thread::scope(|scope| {
        let worker = match std::thread::Builder::new()
            .name("mantle-js-compiler".into())
            .stack_size(limits.worker_stack_bytes())
            .spawn_scoped(scope, || {
                let clock = JsActiveClock::start();
                let mut profile = profiling.then(|| CompileProfile::new(CompileGoal::Script, 0));
                let result =
                    compile_inner(source_url, parameters, body, limits, kind, profile.as_mut());
                let active = clock.elapsed();
                if let Some(profile) = &mut profile {
                    profile.worker_active_time = active;
                    profile.uses_thread_cpu = clock.uses_thread_cpu();
                    profile.completed = result.is_ok();
                }
                (result, active, profile)
            }) {
            Ok(worker) => worker,
            Err(error) => return worker_failure(format!("JavaScript compiler worker: {error}")),
        };
        worker
            .join()
            .unwrap_or_else(|_| worker_failure("JavaScript compiler worker failed".into()))
    })
}

fn source_lengths(
    url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    limit: usize,
    kind: DynamicKind,
) -> Result<(usize, usize), Diagnostic> {
    let resource = || {
        diagnostic(
            url,
            Span::default(),
            "JavaScript source byte limit exceeded",
        )
    };
    // Each separator and UTF-16 unit requires at least one UTF-8 source byte.
    // Reject an excessive argument vector before walking its entries.
    let commas = parameters.len().saturating_sub(1);
    let mut minimum = overhead(kind).checked_add(commas).ok_or_else(resource)?;
    if minimum > limit || minimum > u32::MAX as usize || body.len() > limit {
        return Err(resource());
    }
    for units in parameters.iter().map(AsRef::as_ref).chain([body]) {
        minimum = minimum.checked_add(units.len()).ok_or_else(resource)?;
        if minimum > limit || minimum > u32::MAX as usize {
            return Err(resource());
        }
    }
    let mut total = overhead(kind) + commas;
    let mut parameter_bytes = commas;
    for (index, units) in parameters
        .iter()
        .map(AsRef::as_ref)
        .chain([body])
        .enumerate()
    {
        let before = total;
        for character in char::decode_utf16(units.iter().copied()) {
            let character = character.map_err(|_| {
                diagnostic(
                    url,
                    Span::default(),
                    "unpaired UTF-16 Function source is unsupported",
                )
            })?;
            total = total
                .checked_add(character.len_utf8())
                .ok_or_else(resource)?;
            if total > limit || total > u32::MAX as usize {
                return Err(resource());
            }
        }
        if index < parameters.len() {
            parameter_bytes += total - before;
        }
    }
    Ok((parameter_bytes, total - overhead(kind) - parameter_bytes))
}

fn reserve_source(url: &str, bytes: usize) -> Result<String, Diagnostic> {
    let mut source = String::new();
    source.try_reserve_exact(bytes).map_err(|_| {
        diagnostic(
            url,
            Span::default(),
            "JavaScript source allocation limit exceeded",
        )
    })?;
    Ok(source)
}

fn wrapper(
    url: &str,
    parameters: &str,
    body: &str,
    kind: DynamicKind,
) -> Result<String, Diagnostic> {
    let mut source = reserve_source(url, overhead(kind) + parameters.len() + body.len())?;
    source.push_str(prefix(kind));
    source.push_str(parameters);
    source.push_str(MIDDLE);
    source.push_str(body);
    source.push_str(SUFFIX);
    Ok(source)
}

fn syntax(url: &str, span: Span, message: &str) -> Diagnostic {
    Diagnostic {
        kind: DiagnosticKind::Syntax,
        source_url: url.into(),
        start: span.start,
        end: span.end,
        message: message.into(),
    }
}

/// An isolated fragment must consume precisely its own grammar boundary. This
/// rejects delimiter/comment breakout even when the assembled Script parses.
fn validate_shape(
    url: &str,
    ast: &Program<'_>,
    parameter_bytes: usize,
    body_bytes: usize,
    kind: DynamicKind,
) -> Result<(), Diagnostic> {
    let length = (overhead(kind) + parameter_bytes + body_bytes) as u32;
    let failure = || {
        syntax(
            url,
            Span::new(0, length),
            "Function fragment crosses its grammar boundary",
        )
    };
    if !ast.directives.is_empty() || ast.body.len() != 1 {
        return Err(failure());
    }
    let Statement::ExpressionStatement(statement) = &ast.body[0] else {
        return Err(failure());
    };
    let Expression::ParenthesizedExpression(parenthesized) = &statement.expression else {
        return Err(failure());
    };
    let Expression::FunctionExpression(function) = &parenthesized.expression else {
        return Err(failure());
    };
    let Some(body) = &function.body else {
        return Err(failure());
    };
    let parameter_end = (prefix(kind).len() + parameter_bytes + 2) as u32;
    let body_start = (prefix(kind).len() + parameter_bytes + 3) as u32;
    if statement.span != Span::new(0, length)
        || parenthesized.span != Span::new(0, length)
        || function.span != Span::new(1, length - 1)
        || function.params.span != Span::new((prefix(kind).len() - 1) as u32, parameter_end)
        || body.span != Span::new(body_start, length - 1)
        || function
            .id
            .as_ref()
            .is_none_or(|id| id.name.as_str() != "anonymous")
        || function.r#async != matches!(kind, DynamicKind::Async | DynamicKind::AsyncGenerator)
        || function.generator
            != matches!(kind, DynamicKind::Generator | DynamicKind::AsyncGenerator)
    {
        return Err(failure());
    }
    Ok(())
}

fn compile_inner(
    url: &str,
    parameters: &[Arc<[u16]>],
    body: &[u16],
    limits: CompileLimits,
    kind: DynamicKind,
    mut profile: Option<&mut CompileProfile>,
) -> Result<JsDynamicFunction, Diagnostic> {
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
    phase.phase = CompilePhase::Source;
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (parameter_bytes, body_bytes) =
            source_lengths(url, parameters, body, limits.source_bytes, kind)?;
        if let Some(profile) = profile.as_deref_mut() {
            profile.source_bytes = overhead(kind) + parameter_bytes + body_bytes;
        }
        let mut parameter_text = reserve_source(url, parameter_bytes)?;
        for (index, units) in parameters.iter().enumerate() {
            if index > 0 {
                parameter_text.push(',');
            }
            parameter_text.extend(
                char::decode_utf16(units.iter().copied()).map(|c| c.expect("preflighted UTF-16")),
            );
        }
        let mut body_text = reserve_source(url, body_bytes)?;
        body_text.extend(
            char::decode_utf16(body.iter().copied()).map(|c| c.expect("preflighted UTF-16")),
        );
        let mut ast_nodes = 0;
        // Fragment parsers establish grammar/early errors without lowering:
        // unsupported parameter syntax cannot hide a real combined SyntaxError.
        for pass in 0..3 {
            let (parameters, body) = match pass {
                0 => (parameter_text.as_str(), ""),
                1 => ("", body_text.as_str()),
                _ => (parameter_text.as_str(), body_text.as_str()),
            };
            let source = wrapper(url, parameters, body, kind)?;
            phase.next(&mut profile, CompilePhase::Parser);
            let allocator = Allocator::default();
            let parsed = parse_checked(
                url,
                &source,
                &allocator,
                ParseContext {
                    limits,
                    source_type: SourceType::cjs().with_script(true),
                    inherited_strict: false,
                    eval_context: None,
                },
                &mut phase,
                &mut profile,
                &mut ast_nodes,
            )
            .map_err(|mut error| {
                // The body-only pass has an empty parameter prefix. Translate
                // its body/suffix locations into the final synthesized source.
                if pass == 1 {
                    let body_start = (prefix(kind).len() + MIDDLE.len() - 2) as u32;
                    if error.start >= body_start {
                        error.start += parameter_bytes as u32;
                    }
                    if error.end >= body_start {
                        error.end += parameter_bytes as u32;
                    }
                }
                error
            })?;
            validate_shape(url, &parsed, parameters.len(), body.len(), kind).map_err(
                |mut error| {
                    if pass == 1 {
                        error.end += parameter_bytes as u32;
                    }
                    error
                },
            )?;
            if pass == 2 {
                phase.next(&mut profile, CompilePhase::Lowering);
                let program = lower::compile(url, &source, &parsed, limits, false, false)?;
                let mut closures = program.functions[program.entry as usize]
                    .code
                    .iter()
                    .filter_map(|instruction| {
                        if let JsInstruction::NamedClosure { function, name, .. } = instruction
                            && name == "anonymous"
                        {
                            Some(*function)
                        } else {
                            None
                        }
                    });
                let function = closures.next().ok_or_else(|| Diagnostic {
                    kind: DiagnosticKind::Internal,
                    source_url: url.into(),
                    start: 0,
                    end: 0,
                    message: "dynamic function target was not lowered".into(),
                })?;
                if closures.next().is_some() {
                    return Err(Diagnostic {
                        kind: DiagnosticKind::Internal,
                        source_url: url.into(),
                        start: 0,
                        end: 0,
                        message: "ambiguous dynamic function target".into(),
                    });
                }
                return Ok(JsDynamicFunction { program, function });
            }
        }
        unreachable!("combined pass returns compiled function")
    }));
    let result = match attempt {
        Ok(result) => result,
        Err(payload) => {
            if let Some(quota) = payload.downcast_ref::<mantle_guard::Exceeded>() {
                Err(diagnostic(url, Span::default(), quota.0))
            } else {
                Err(Diagnostic {
                    kind: DiagnosticKind::Internal,
                    source_url: url.into(),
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
