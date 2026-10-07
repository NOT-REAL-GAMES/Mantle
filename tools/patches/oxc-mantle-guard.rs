//! Mantle's scoped compiler quotas. See tools/prepare-js-parser.py.
use std::cell::RefCell;

// Generated from pristine, checksum-pinned parser sources. IDs are stable for
// this table hash, including sites excluded from a particular parser build.
include!("mantle_sites.rs");
pub const MAX_PROFILE_SITES: usize = 1024;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub depth: usize,
    pub tokens: usize,
    pub calls: usize,
    pub arena_bytes: usize,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub calls: usize,
    pub token_quota_units: usize,
    pub arena_bytes: usize,
    pub peak_depth: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectionKind {
    Depth,
    Calls,
    Tokens,
    Arena,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub kind: RejectionKind,
    pub site: Option<usize>,
    pub requested_bytes: usize,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Profile {
    pub counters: Counters,
    pub calls_by_site: [u64; MAX_PROFILE_SITES],
    pub rejection: Option<Rejection>,
    pub lexer_peeks: u64,
    pub lexer_rewinds: u64,
    /// Lexer cursor observations, not an exact diagnostic span. Lookahead can
    /// advance and rewind this cursor without committing a parser token.
    pub last_lexer_offset: u32,
    pub furthest_lexer_offset: u32,
}
impl Profile {
    fn new() -> Self {
        Self {
            counters: Counters::default(),
            calls_by_site: [0; MAX_PROFILE_SITES],
            rejection: None,
            lexer_peeks: 0,
            lexer_rewinds: 0,
            last_lexer_offset: 0,
            furthest_lexer_offset: 0,
        }
    }
}
struct State {
    limits: Limits,
    depth: usize,
    counters: Counters,
    profile: Option<Box<Profile>>,
}
thread_local! { static CURRENT: RefCell<Option<State>> = const { RefCell::new(None) }; }
#[derive(Debug)]
pub struct Exceeded(pub &'static str);
pub fn fail(message: &'static str) -> ! {
    std::panic::resume_unwind(Box::new(Exceeded(message)))
}
pub struct Scope(Option<State>);
impl Scope {
    pub fn new(limits: Limits) -> Self {
        Self::with_profile(limits, false)
    }
    pub fn with_profile(limits: Limits, enabled: bool) -> Self {
        Self(CURRENT.with(|s| {
            s.replace(Some(State {
                limits,
                depth: 0,
                counters: Counters::default(),
                profile: enabled.then(|| Box::new(Profile::new())),
            }))
        }))
    }
    /// Call after quota unwinding and before this scope is dropped.
    pub fn take_profile(&self) -> Option<Box<Profile>> {
        CURRENT.with(|s| {
            let mut s = s.borrow_mut();
            let state = s.as_mut()?;
            let mut profile = state.profile.take()?;
            profile.counters = state.counters;
            Some(profile)
        })
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|s| {
            s.replace(self.0.take());
        });
    }
}
/// Cheap aggregate phase snapshot; does not copy the histogram.
pub fn counters() -> Counters {
    CURRENT.with(|s| {
        s.borrow()
            .as_ref()
            .map_or(Counters::default(), |s| s.counters)
    })
}
pub struct Depth(bool);
pub fn enter(site: usize) -> Depth {
    let (active, failure) = CURRENT.with(|s| {
        let mut s = s.borrow_mut();
        let Some(state) = s.as_mut() else {
            return (false, None);
        };
        // Keep the original quota ordering and accepted-entry boundaries.
        let failure = if state.depth >= state.limits.depth {
            Some((
                RejectionKind::Depth,
                "JavaScript parser recursion limit exceeded",
            ))
        } else if state.counters.calls >= state.limits.calls {
            Some((
                RejectionKind::Calls,
                "JavaScript parser work limit exceeded",
            ))
        } else {
            None
        };
        if let Some((kind, message)) = failure {
            if let Some(profile) = state.profile.as_mut() {
                profile.rejection = Some(Rejection {
                    kind,
                    site: Some(site),
                    requested_bytes: 0,
                });
            }
            return (true, Some(message));
        }
        state.depth += 1;
        state.counters.calls += 1;
        if let Some(profile) = state.profile.as_mut() {
            // The generator rejects tables larger than this fixed array.
            profile.calls_by_site[site] += 1;
            state.counters.peak_depth = state.counters.peak_depth.max(state.depth);
        }
        (true, None)
    });
    if let Some(message) = failure {
        fail(message);
    }
    Depth(active)
}
impl Drop for Depth {
    fn drop(&mut self) {
        if self.0 {
            CURRENT.with(|s| {
                if let Some(state) = s.borrow_mut().as_mut() {
                    state.depth -= 1;
                }
            });
        }
    }
}
pub fn token(offset: u32) {
    let exhausted = CURRENT.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(state) = s.as_mut() {
            if let Some(profile) = state.profile.as_mut() {
                profile.last_lexer_offset = offset;
                profile.furthest_lexer_offset = profile.furthest_lexer_offset.max(offset);
            }
            if state.counters.token_quota_units >= state.limits.tokens {
                if let Some(profile) = state.profile.as_mut() {
                    profile.rejection = Some(Rejection {
                        kind: RejectionKind::Tokens,
                        site: None,
                        requested_bytes: 0,
                    });
                }
                return true;
            }
            state.counters.token_quota_units += 1;
        }
        false
    });
    if exhausted {
        fail("JavaScript token limit exceeded");
    }
}
pub fn lexer_peek() {
    CURRENT.with(|s| {
        if let Some(profile) = s.borrow_mut().as_mut().and_then(|s| s.profile.as_mut()) {
            profile.lexer_peeks += 1;
        }
    });
}
pub fn lexer_rewind(offset: u32) {
    CURRENT.with(|s| {
        if let Some(profile) = s.borrow_mut().as_mut().and_then(|s| s.profile.as_mut()) {
            profile.lexer_rewinds += 1;
            profile.last_lexer_offset = offset;
        }
    });
}
pub fn allocation(bytes: usize) {
    let exhausted = CURRENT.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(state) = s.as_mut() {
            if bytes
                > state
                    .limits
                    .arena_bytes
                    .saturating_sub(state.counters.arena_bytes)
            {
                if let Some(profile) = state.profile.as_mut() {
                    profile.rejection = Some(Rejection {
                        kind: RejectionKind::Arena,
                        site: None,
                        requested_bytes: bytes,
                    });
                }
                return true;
            }
            state.counters.arena_bytes += bytes;
        }
        false
    });
    if exhausted {
        fail("JavaScript compiler arena allocation limit exceeded");
    }
}
