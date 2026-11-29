//! JavaScript compatibility bytecode executed by Rustscript's bounded VM.
//!
//! This is a separate value/instruction lane: typed Rustscript programs retain
//! their original verifier and semantics. No JavaScript source is interpreted.
mod bigint;
mod bytecode;
mod clock;
mod date;
mod regexp;
mod regexp_parse;
mod regexp_sets;
mod runtime;
mod unicode_normalize;
#[rustfmt::skip]
mod unicode_tables;
/// Agent clusters: the shared admission account, paged shared buffers and
/// the waiter list behind Atomics.wait and Atomics.notify.
#[cfg(target_has_atomic = "64")]
pub mod shared_cluster;
/// Low-level shared-storage foundation; no JavaScript intrinsics are exposed.
#[cfg(target_has_atomic = "64")]
pub mod shared_memory;
mod value;

pub use bigint::JsBigInt;
pub use bytecode::*;
pub use clock::JsActiveClock;
pub use regexp::JsRegExpLimits;
pub use runtime::*;
#[cfg(target_has_atomic = "64")]
pub use shared_cluster::{JsSharedBufferHandle, JsSharedCluster};
pub use value::*;

#[cfg(test)]
mod tests;

/// Apply the same bounded grammar to literals during compilation and bytecode
/// verification; regexp literals never consult the mutable global constructor.
pub fn validate_regex_literal(source: &[u16], flags: &[u16]) -> Result<(), JsException> {
    if source.len() > regexp::MAX_SOURCE_UNITS || flags.len() > 8 {
        return Err(JsException::resource(
            "regular expression source/flag limit exceeded",
        ));
    }
    regexp::Regex::new(source.to_vec(), flags).map(|_| ())
}
