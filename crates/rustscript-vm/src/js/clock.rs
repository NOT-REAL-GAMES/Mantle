use std::time::{Duration, Instant};

/// An execution-slice timer. Apple/Linux64 use the calling thread's CPU time,
/// excluding descheduling and waits. Other targets use elapsed slice time.
/// Workers must create their own mark and report their elapsed CPU separately.
#[derive(Clone, Copy, Debug)]
pub struct JsActiveClock {
    wall: Instant,
    cpu_nanos: Option<u64>,
}
impl JsActiveClock {
    pub fn start() -> Self {
        // The wall mark must precede the CPU mark: the Apple fast gate below
        // uses wall elapsed as an upper bound for this same thread's CPU work.
        let wall = Instant::now();
        let cpu_nanos = thread_cpu_nanos();
        Self { wall, cpu_nanos }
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

    /// Return a precise sample unless an Apple raw-uptime bound proves that
    /// this slice cannot yet have reached `deadline`. `None` is only a proof
    /// that no deadline check is needed, never an elapsed-time measurement.
    /// Callers must still sample `elapsed()` when their slice returns.
    pub fn elapsed_if_may_reach(&self, deadline: Duration) -> Option<Duration> {
        #[cfg(all(
            target_pointer_width = "64",
            any(target_os = "macos", target_os = "ios")
        ))]
        if self.cpu_nanos.is_some()
            && apple_wall_bound_is_below(Instant::now().checked_duration_since(self.wall), deadline)
        {
            return None;
        }
        #[cfg(not(all(
            target_pointer_width = "64",
            any(target_os = "macos", target_os = "ios")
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
fn apple_wall_bound_is_below(wall: Option<Duration>, deadline: Duration) -> bool {
    // Pinned Rust 1.99 uses CLOCK_UPTIME_RAW for Apple Instant. Apple libc
    // converts that Mach uptime and thread CPU ticks with the same timebase.
    // CPU time cannot exceed raw uptime on this thread; sample 1 us early to
    // cover conversion rounding (the supported Apple clocks resolve to 42 ns
    // or finer). Neither this margin nor descheduling is charged as CPU time.
    // Other backends stay precise: portable monotonic clocks can be adjusted
    // at a different rate from a thread CPU clock.
    wall.and_then(|elapsed| elapsed.checked_add(Duration::from_micros(1)))
        .is_some_and(|upper_bound| upper_bound < deadline)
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

    #[test]
    fn apple_gate_samples_at_margin_and_exact_deadline() {
        let deadline = Duration::from_millis(4);
        assert!(apple_wall_bound_is_below(
            Some(deadline - Duration::from_nanos(1_001)),
            deadline
        ));
        for gap in [1_000, 999, 1, 0] {
            assert!(!apple_wall_bound_is_below(
                Some(deadline - Duration::from_nanos(gap)),
                deadline
            ));
        }
        assert!(!apple_wall_bound_is_below(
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
            assert!(!apple_wall_bound_is_below(Some(Duration::ZERO), deadline));
        }
        assert!(!apple_wall_bound_is_below(None, Duration::from_millis(4)));
        assert!(!apple_wall_bound_is_below(
            Some(Duration::MAX),
            Duration::MAX
        ));
    }

    #[test]
    fn apple_gate_uses_the_current_remaining_job_budget() {
        let elapsed = Some(Duration::from_micros(50));
        assert!(apple_wall_bound_is_below(elapsed, Duration::from_millis(4)));
        // External worker CPU reduces the job budget independently of this
        // thread's elapsed time. It must force a new exact sample immediately.
        assert!(!apple_wall_bound_is_below(
            elapsed,
            Duration::from_micros(50)
        ));
    }

    #[test]
    fn unavailable_cpu_clock_always_returns_a_measurement() {
        let clock = JsActiveClock {
            wall: Instant::now(),
            cpu_nanos: None,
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
        assert!(clock.elapsed_if_may_reach(Duration::MAX).is_none());
        assert!(clock.elapsed_if_may_reach(Duration::ZERO).is_some());
    }

    #[cfg(not(all(
        target_pointer_width = "64",
        any(target_os = "macos", target_os = "ios")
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
