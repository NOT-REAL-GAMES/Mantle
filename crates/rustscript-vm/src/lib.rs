//! A bounded interpreter for Rustscript's internal typed bytecode.
//!
//! Standalone checks do not establish browser integration or a production
//! security sandbox. Document mode requires a trusted native embedding host.
pub mod bytecode;
pub mod js;
mod runtime;
mod verifier;

pub use runtime::{
    CompletionId, Host, HostResult, HostValue, Limits, RunResult, RuntimeError, StandardHost, Step,
    VerifiedProgram, Vm, run,
};
pub use verifier::{VerificationError, verify};

#[cfg(test)]
mod tests;
