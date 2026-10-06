//! A bounded, strict TypeScript-like front end for Rustscript's internal bytecode.
mod lexer;
mod lower;
mod parser;

use rustscript_vm::bytecode::{HostSignature, Program, Span, standard_hosts};
use std::fmt;

/// A source byte range and a human-readable compilation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
}
impl Diagnostic {
    pub(crate) fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span,
        }
    }
}
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at bytes {}..{}",
            self.message, self.span.start, self.span.end
        )
    }
}
impl std::error::Error for Diagnostic {}

/// Compilation limits apply before allocating the corresponding large structure.
#[derive(Clone, Copy, Debug)]
pub struct CompileLimits {
    pub max_source_bytes: usize,
    pub max_tokens: usize,
    pub max_nesting: usize,
    pub max_registers: usize,
    pub max_instructions: usize,
    pub max_functions: usize,
}
impl Default for CompileLimits {
    fn default() -> Self {
        Self {
            max_source_bytes: 1024 * 1024,
            max_tokens: 100_000,
            max_nesting: 64,
            max_registers: 100_000,
            max_instructions: 100_000,
            max_functions: 1024,
        }
    }
}

pub fn compile(source: &str) -> Result<Program, Diagnostic> {
    compile_with_hosts(source, standard_hosts())
}

pub fn compile_with_hosts(source: &str, hosts: Vec<HostSignature>) -> Result<Program, Diagnostic> {
    compile_with_limits(source, hosts, CompileLimits::default())
}

pub fn compile_with_limits(
    source: &str,
    hosts: Vec<HostSignature>,
    limits: CompileLimits,
) -> Result<Program, Diagnostic> {
    if source.len() > limits.max_source_bytes {
        return Err(Diagnostic::new(
            Span {
                start: 0,
                end: source.len(),
            },
            "source byte limit exceeded",
        ));
    }
    // Even callers who relax resource budgets cannot disable the native-stack guard.
    let limits = CompileLimits {
        max_nesting: limits.max_nesting.min(64),
        ..limits
    };
    let tokens = lexer::lex(source, limits)?;
    let ast = parser::parse(tokens, limits)?;
    lower::lower(ast, hosts, limits)
}
