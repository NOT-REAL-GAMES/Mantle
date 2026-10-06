//! A bounded, strict TypeScript-like front end for Rustscript's internal bytecode.
mod defaults;
mod lexer;
mod lower;
mod parser;

use rustscript_vm::bytecode::{
    Constant, HostSignature, Instruction, Op, Program, Span, Type, standard_hosts,
};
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
    compile_with_host_defaults(source, hosts, limits, &[])
}

/// Lower embedding-defined trailing scalar defaults into ordinary typed calls.
/// Defaults add no VM capability and undergo the usual register/instruction checks.
pub fn compile_with_host_defaults(
    source: &str,
    hosts: Vec<HostSignature>,
    limits: CompileLimits,
    defaults: &[(String, Vec<Constant>)],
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
    let mut ast = parser::parse(tokens, limits)?;
    defaults::apply(&mut ast, &hosts, defaults, limits)?;
    lower::lower(ast, hosts, limits)
}

/// The private result callback used by `compile_computed_with_limits`. Its
/// spelling cannot be expressed as a Rustscript source identifier.
pub const COMPUTED_RESULT_HOST: &str = "<computed-result>";

/// Compile a pure, synchronous value body with top-level function declarations
/// and `return`. Return types are inferred once by the ordinary compiler. The
/// generated entry calls the body and passes its result to a typed private host
/// callback; source text cannot call that callback or override its signature.
/// The embedding supplies only its allowed hosts and handles the final callback.
pub fn compile_computed_with_limits(
    source: &str,
    hosts: Vec<HostSignature>,
    limits: CompileLimits,
) -> Result<Program, Diagnostic> {
    compile_computed_with_defaults(source, hosts, limits, &[])
}

/// Computed-body variant of `compile_with_host_defaults`.
pub fn compile_computed_with_defaults(
    source: &str,
    hosts: Vec<HostSignature>,
    limits: CompileLimits,
    defaults: &[(String, Vec<Constant>)],
) -> Result<Program, Diagnostic> {
    let span = Span {
        start: 0,
        end: source.len(),
    };
    if source.len() > limits.max_source_bytes {
        return Err(Diagnostic::new(span, "source byte limit exceeded"));
    }
    if hosts
        .iter()
        .any(|host| host.name == COMPUTED_RESULT_HOST || host.is_async)
    {
        return Err(Diagnostic::new(
            span,
            "computed values require synchronous public hosts",
        ));
    }
    // Reserve space for the wrapper, private host, and generated entry before
    // ordinary lowering applies the same global register/instruction budgets.
    if limits.max_functions < 2
        || hosts.len() >= limits.max_functions
        || limits.max_registers < 2
        || limits.max_instructions < 3
    {
        return Err(Diagnostic::new(
            span,
            "computed value compiler limit exceeded",
        ));
    }
    let limits = CompileLimits {
        max_nesting: limits.max_nesting.min(64),
        ..limits
    };
    let tokens = lexer::lex(source, limits)?;
    let mut ast = parser::parse(tokens, limits)?;
    defaults::apply(&mut ast, &hosts, defaults, limits)?;
    if ast.functions.len() + 1 >= limits.max_functions
        || ast.functions.iter().any(|function| function.is_async)
    {
        return Err(Diagnostic::new(
            span,
            "computed values require bounded synchronous functions",
        ));
    }
    let wrapper_index = ast.functions.len();
    ast.functions.push(parser::Function {
        name: "<computed-body>".into(),
        params: Vec::new(),
        result: None,
        is_async: false,
        body: parser::Stmt {
            kind: parser::Statement::Block(std::mem::take(&mut ast.statements)),
            span,
        },
        span,
    });
    let mut program = lower::lower(
        ast,
        hosts,
        CompileLimits {
            max_registers: limits.max_registers - 2,
            max_instructions: limits.max_instructions - 3,
            ..limits
        },
    )?;
    let result = program.functions[wrapper_index].result.clone();
    fn host_value(ty: &Type) -> bool {
        match ty {
            Type::Number | Type::Boolean | Type::String => true,
            Type::Record(fields) => fields.iter().all(|(_, ty)| host_value(ty)),
            _ => false,
        }
    }
    if !host_value(&result) {
        return Err(Diagnostic::new(
            span,
            "computed body must return a scalar or closed record",
        ));
    }
    let capture_index = program.hosts.len();
    program.hosts.push(HostSignature {
        name: COMPUTED_RESULT_HOST.into(),
        params: vec![result.clone()],
        result: Type::Void,
        is_async: false,
    });
    let entry = &mut program.functions[program.entry];
    entry.registers = vec![result, Type::Void];
    entry.code = vec![
        Instruction {
            op: Op::Call {
                dst: 0,
                function: wrapper_index,
                args: Vec::new(),
            },
            span,
        },
        Instruction {
            op: Op::HostCall {
                dst: 1,
                host: capture_index,
                args: vec![0],
            },
            span,
        },
        Instruction {
            op: Op::Return { src: 1 },
            span,
        },
    ];
    rustscript_vm::verify(&program).map_err(|error| {
        Diagnostic::new(
            error.span,
            format!("bytecode validation failed: {}", error.message),
        )
    })?;
    Ok(program)
}
