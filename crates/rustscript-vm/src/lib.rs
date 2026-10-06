//! A bounded, standalone interpreter for Rustscript's internal typed bytecode.
//!
//! This runtime is not the browser page runtime or a production security sandbox.
pub mod bytecode;
mod runtime;
mod verifier;

pub use runtime::{
    CompletionId, Host, HostResult, HostValue, Limits, RunResult, RuntimeError, StandardHost, Step,
    Vm, run,
};
pub use verifier::{VerificationError, verify};

#[cfg(test)]
mod tests;
