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
        Self {
            wall: Instant::now(),
            cpu_nanos: thread_cpu_nanos(),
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
    }
}
