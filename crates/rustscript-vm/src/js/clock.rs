use std::time::{Duration, Instant};

/// An execution-slice timer. Apple/Linux64 use the calling thread's CPU time,
/// excluding descheduling and waits. Other targets use elapsed slice time.
/// Workers must create their own mark and report their elapsed CPU separately.
#[derive(Clone, Copy, Debug)]
pub struct JsActiveClock {
    wall: Instant,
    cpu_nanos: Option<u64>,
    #[cfg(all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios")
    ))]
    raw: Option<AppleRawMark>,
}
impl JsActiveClock {
    pub fn start() -> Self {
        // Both elapsed-time marks precede the CPU mark. The Apple fast gate
        // must enclose this same thread's CPU interval, even after descheduling.
        let wall = Instant::now();
        #[cfg(all(
            target_pointer_width = "64",
            any(target_os = "macos", target_os = "ios")
        ))]
        let raw = AppleRawMark::start();
        let cpu_nanos = thread_cpu_nanos();
        Self {
            wall,
            cpu_nanos,
            #[cfg(all(
                target_pointer_width = "64",
                any(target_os = "macos", target_os = "ios")
            ))]
            raw,
        }
    }
    pub fn elapsed(&self) -> Duration {
        match (self.cpu_nanos, thread_cpu_nanos()) {
            (Some(start), Some(end)) if end >= start => Duration::from_nanos(end - start),
            _ => self.wall.elapsed(),
        }
    }
    pub fn uses_thread_cpu(&self) -> bool {
        self.cpu_nanos.is_some()
    }

    /// Return a precise sample unless an Apple raw-uptime bound, or on Linux
    /// the time elapsed since the mark, proves that this slice cannot yet
    /// have reached `deadline`. `None` is only a proof that no deadline check
    /// is needed, never an elapsed-time measurement.
    /// Callers must still sample `elapsed()` when their slice returns.
    pub fn elapsed_if_may_reach(&self, deadline: Duration) -> Option<Duration> {
        #[cfg(all(
            target_pointer_width = "64",
            any(target_os = "macos", target_os = "ios")
        ))]
        if self.cpu_nanos.is_some() && self.raw.is_some_and(|mark| mark.is_below(deadline)) {
            return None;
        }
        // Linux reads thread CPU time with a system call and elapsed time
        // without one. The thread cannot have used more CPU than the time
        // elapsed since `wall`, which was marked first. The margin of one
        // part in 32 requests early precise sampling and absorbs any rate
        // difference between the two clocks; it is never charged.
        #[cfg(all(target_pointer_width = "64", target_os = "linux"))]
        if self.cpu_nanos.is_some()
            && deadline
                .checked_sub(deadline / 32 + Duration::from_micros(1))
                .is_some_and(|bound| self.wall.elapsed() < bound)
        {
            return None;
        }
        #[cfg(not(all(
            target_pointer_width = "64",
            any(target_os = "macos", target_os = "ios", target_os = "linux")
        )))]
        let _ = deadline;
        Some(self.elapsed())
    }
}

#[cfg(any(
    test,
    all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios")
    )
))]
#[derive(Clone, Copy, Debug)]
struct AppleTimebase {
    numerator: u64,
    denominator: u64,
}
#[cfg(any(
    test,
    all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios")
    )
))]
impl AppleTimebase {
    fn checked(numerator: u32, denominator: u32) -> Option<Self> {
        let (numerator, denominator) = (u64::from(numerator), u64::from(denominator));
        // Unknown/invalid scales and ticks coarser than the existing 1 us
        // sampling margin never enable the optimization.
        (numerator != 0 && denominator != 0 && numerator <= denominator * 1_000).then_some(Self {
            numerator,
            denominator,
        })
    }
    fn is_below(self, ticks: Option<u64>, deadline: Duration) -> bool {
        // Apple libc converts raw uptime and thread CPU ticks with this same
        // timebase. The enclosing raw interval bounds the thread's CPU work.
        // Compare tick_delta * numer < (deadline_ns - 1000) * denom rather
        // than constructing Instant/timespec/nanoseconds at each instruction.
        // The strict 1 us margin requests early precise sampling; it is never
        // charged as CPU or added to a budget. Every arithmetic anomaly falls
        // back to the unchanged precise sample, including very long pauses.
        let Some(left) = ticks.and_then(|ticks| ticks.checked_mul(self.numerator)) else {
            return false;
        };
        let Some(right) = deadline
            .as_secs()
            .checked_mul(1_000_000_000)
            .and_then(|seconds| seconds.checked_add(u64::from(deadline.subsec_nanos())))
            .and_then(|nanos| nanos.checked_sub(1_000))
            .and_then(|nanos| nanos.checked_mul(self.denominator))
        else {
            return false;
        };
        left < right
    }
}

#[cfg(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios")
))]
#[derive(Clone, Copy, Debug)]
struct AppleRawMark {
    ticks: u64,
    timebase: AppleTimebase,
}
#[cfg(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios")
))]
impl AppleRawMark {
    fn start() -> Option<Self> {
        #[repr(C)]
        struct MachTimebase {
            numerator: u32,
            denominator: u32,
        }
        unsafe extern "C" {
            fn mach_timebase_info(info: *mut MachTimebase) -> i32;
        }
        static TIMEBASE: std::sync::OnceLock<Option<AppleTimebase>> = std::sync::OnceLock::new();
        let timebase = (*TIMEBASE.get_or_init(|| {
            let mut value = MachTimebase {
                numerator: 0,
                denominator: 0,
            };
            // SAFETY: mach_time.h specifies two uint32_t fields and a
            // kern_return_t result. The pointer references initialized writable
            // storage; this read-only public API exists on both Apple targets.
            if unsafe { mach_timebase_info(&mut value) } != 0 {
                return None;
            }
            AppleTimebase::checked(value.numerator, value.denominator)
        }))?;
        Some(Self {
            ticks: apple_raw_ticks(),
            timebase,
        })
    }
    fn is_below(self, deadline: Duration) -> bool {
        self.timebase
            .is_below(apple_raw_ticks().checked_sub(self.ticks), deadline)
    }
}
#[cfg(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios")
))]
fn apple_raw_ticks() -> u64 {
    unsafe extern "C" {
        fn mach_absolute_time() -> u64;
    }
    // SAFETY: Public read-only no-argument uptime API declared in mach_time.h.
    unsafe { mach_absolute_time() }
}
#[cfg(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios")
))]
fn thread_cpu_nanos() -> Option<u64> {
    unsafe extern "C" {
        fn clock_gettime_nsec_np(clock_id: u32) -> u64;
    }
    // SAFETY: CLOCK_THREAD_CPUTIME_ID is 16 in Apple's SDK _time.h. This
    // read-only libc call takes no pointers and is available on our deployment
    // targets (macOS 13+/iOS 17+). Zero is a valid newly-started thread time.
    Some(unsafe { clock_gettime_nsec_np(16) })
}
#[cfg(all(target_pointer_width = "64", target_os = "linux"))]
fn thread_cpu_nanos() -> Option<u64> {
    use std::ffi::{c_int, c_long};
    #[repr(C)]
    struct Timespec {
        seconds: i64,
        nanos: c_long,
    }
    unsafe extern "C" {
        fn clock_gettime(clock_id: c_int, time: *mut Timespec) -> c_int;
    }
    let mut time = Timespec {
        seconds: 0,
        nanos: 0,
    };
    // SAFETY: Linux64 CLOCK_THREAD_CPUTIME_ID is 3; Timespec has the target's
    // time_t/long layout and references initialized writable storage.
    if unsafe { clock_gettime(3, &mut time) } != 0 || time.seconds < 0 || time.nanos < 0 {
        return None;
    }
    (time.seconds as u64)
        .checked_mul(1_000_000_000)?
        .checked_add(time.nanos as u64)
}
#[cfg(not(all(
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "ios", target_os = "linux")
)))]
fn thread_cpu_nanos() -> Option<u64> {
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    fn nanosecond_gate(elapsed: Option<Duration>, deadline: Duration) -> bool {
        AppleTimebase::checked(1, 1).unwrap().is_below(
            elapsed.and_then(|time| u64::try_from(time.as_nanos()).ok()),
            deadline,
        )
    }
    #[test]
    fn blocked_native_wait_does_not_consume_thread_cpu_budget() {
        let clock = JsActiveClock::start();
        if !clock.uses_thread_cpu() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
        assert!(clock.elapsed() < Duration::from_millis(15));
        // Descheduling can force an exact sample, but must not turn wall time
        // into charged active time.
        assert!(
            clock
                .elapsed_if_may_reach(Duration::from_millis(4))
                .expect("wall bound expired")
                < Duration::from_millis(15)
        );
    }

    #[cfg(all(target_pointer_width = "64", target_os = "linux"))]
    #[test]
    fn linux_gate_skips_the_sample_only_well_before_the_deadline() {
        let clock = JsActiveClock::start();
        assert!(clock.uses_thread_cpu());
        assert!(
            clock
                .elapsed_if_may_reach(Duration::from_secs(60))
                .is_none()
        );
        for deadline in [Duration::ZERO, Duration::from_micros(1)] {
            assert!(clock.elapsed_if_may_reach(deadline).is_some());
        }
        // Inside the last part in 32 of the deadline the sample is precise.
        std::thread::sleep(Duration::from_millis(32));
        let sample = clock.elapsed_if_may_reach(Duration::from_millis(33));
        assert!(sample.is_some_and(|cpu| cpu < Duration::from_millis(32)));
    }

    #[test]
    fn apple_gate_samples_at_margin_and_exact_deadline() {
        let deadline = Duration::from_millis(4);
        assert!(nanosecond_gate(
            Some(deadline - Duration::from_nanos(1_001)),
            deadline
        ));
        for gap in [1_000, 999, 1, 0] {
            assert!(!nanosecond_gate(
                Some(deadline - Duration::from_nanos(gap)),
                deadline
            ));
        }
        assert!(!nanosecond_gate(
            Some(deadline + Duration::from_nanos(1)),
            deadline
        ));
    }

    #[test]
    fn apple_gate_never_skips_tiny_deadlines_or_clock_anomalies() {
        for deadline in [
            Duration::ZERO,
            Duration::from_nanos(1),
            Duration::from_micros(1),
        ] {
            assert!(!nanosecond_gate(Some(Duration::ZERO), deadline));
        }
        assert!(!nanosecond_gate(None, Duration::from_millis(4)));
        assert!(!nanosecond_gate(Some(Duration::MAX), Duration::MAX));
    }

    #[test]
    fn apple_gate_uses_the_current_remaining_job_budget() {
        let elapsed = Some(Duration::from_micros(50));
        assert!(nanosecond_gate(elapsed, Duration::from_millis(4)));
        // External worker CPU reduces the job budget independently of this
        // thread's elapsed time. It must force a new exact sample immediately.
        assert!(!nanosecond_gate(elapsed, Duration::from_micros(50)));
    }

    #[test]
    fn raw_gate_rejects_invalid_scales_and_every_checked_overflow() {
        for (numerator, denominator) in [(0, 1), (1, 0), (1001, 1), (u32::MAX, 1)] {
            assert!(AppleTimebase::checked(numerator, denominator).is_none());
        }
        let fractional = AppleTimebase::checked(125, 3).unwrap();
        assert!(!fractional.is_below(None, Duration::from_millis(4)));
        assert!(!fractional.is_below(Some(u64::MAX), Duration::from_millis(4)));
        assert!(!fractional.is_below(Some(0), Duration::MAX));
        let large_denominator = AppleTimebase::checked(1, u32::MAX).unwrap();
        assert!(!large_denominator.is_below(Some(0), Duration::from_secs(5)));
    }

    #[test]
    fn raw_fractional_ticks_preserve_the_strict_sampling_margin() {
        let scale = AppleTimebase::checked(125, 3).unwrap();
        let deadline = Duration::from_millis(4);
        assert!(scale.is_below(Some(95_975), deadline));
        assert!(!scale.is_below(Some(95_976), deadline));
        assert!(!scale.is_below(Some(95_977), deadline));
        assert!(!scale.is_below(Some(96_000), deadline));
        // A worker's newly charged CPU can reduce the remaining job budget
        // while this raw mark remains unchanged; do not cache the threshold.
        assert!(!scale.is_below(Some(95_975), Duration::from_millis(3)));
    }

    #[test]
    fn raw_gate_agrees_with_wide_integer_bound_without_rounding_away_ticks() {
        for (numerator, denominator) in [
            (1, 1),
            (125, 3),
            (3, 125),
            (1, 3),
            (999, 1),
            (u32::MAX, u32::MAX),
        ] {
            let scale = AppleTimebase::checked(numerator, denominator).unwrap();
            for ticks in [0, 1, 2, 23, 24, 95_975, 95_976, 96_000, 1_000_000] {
                for nanos in [
                    0,
                    1,
                    999,
                    1000,
                    1001,
                    1_050,
                    2_000,
                    4_000_000,
                    2_000_000_000,
                ] {
                    let expected = u128::from(ticks) * u128::from(numerator)
                        + 1_000 * u128::from(denominator)
                        < u128::from(nanos) * u128::from(denominator);
                    assert_eq!(
                        scale.is_below(Some(ticks), Duration::from_nanos(nanos)),
                        expected,
                        "{ticks} ticks, {numerator}/{denominator} timebase, {nanos} ns deadline"
                    );
                }
            }
        }
    }

    #[test]
    fn unavailable_cpu_clock_always_returns_a_measurement() {
        let clock = JsActiveClock {
            wall: Instant::now(),
            cpu_nanos: None,
            #[cfg(all(
                target_pointer_width = "64",
                any(target_os = "macos", target_os = "ios")
            ))]
            raw: None,
        };
        assert!(clock.elapsed_if_may_reach(Duration::MAX).is_some());
    }

    #[cfg(all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios")
    ))]
    #[test]
    fn apple_cpu_clock_skips_only_a_provably_distant_deadline() {
        let clock = JsActiveClock::start();
        assert!(
            clock
                .elapsed_if_may_reach(Duration::from_secs(60))
                .is_none()
        );
        assert!(clock.elapsed_if_may_reach(Duration::MAX).is_some());
        let mut missing_raw = clock;
        missing_raw.raw = None;
        assert!(
            missing_raw
                .elapsed_if_may_reach(Duration::from_secs(60))
                .is_some()
        );
        assert!(clock.elapsed_if_may_reach(Duration::ZERO).is_some());
    }

    #[cfg(not(all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios", target_os = "linux")
    )))]
    #[test]
    fn other_platforms_always_sample_the_active_clock() {
        assert!(
            JsActiveClock::start()
                .elapsed_if_may_reach(Duration::MAX)
                .is_some()
        );
    }
}
