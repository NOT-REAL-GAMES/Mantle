//! The spatial effect clock, shared semantics with apple/Shared/DocumentBridge.swift
//! (spatialAnimationTime) and macos/GPUCanvas.swift: active animation time only
//! advances while animated weight text is visible in an active window, and is
//! quantised to 240 states per second so every glyph of a frame agrees on a tick.
use std::time::{Duration, Instant};

/// Logical effect states per second.
pub const UPDATES_PER_SECOND: f64 = 240.0;
/// One logical state, about 4.17 ms.
pub const TICK: f64 = 1.0 / UPDATES_PER_SECOND;

/// Quantise elapsed active seconds to the start of its 1/240 s state. The
/// result always maps back to the same tick (floor(seconds * 240) == tick).
pub fn quantise(elapsed: f64) -> f64 {
    let tick = (elapsed.max(0.0) * UPDATES_PER_SECOND).floor();
    let seconds = tick / UPDATES_PER_SECOND;
    if seconds * UPDATES_PER_SECOND < tick {
        seconds.next_up()
    } else {
        seconds
    }
}

/// Accumulates active seconds while running; pausing drops the gap.
#[derive(Clone, Debug, Default)]
pub struct AnimationClock {
    elapsed: f64,
    stamp: Option<Instant>,
}

impl AnimationClock {
    /// Advance to now while animation is visible and active; otherwise pause.
    pub fn update(&mut self, running: bool, now: Instant) {
        if running {
            if let Some(previous) = self.stamp {
                self.elapsed += now.saturating_duration_since(previous).as_secs_f64();
            }
            self.stamp = Some(now);
        } else {
            self.stamp = None;
        }
    }
    pub fn running(&self) -> bool {
        self.stamp.is_some()
    }
    /// Active seconds, unquantised.
    pub fn elapsed(&self) -> f64 {
        self.elapsed
    }
    /// The quantised effect time handed to mantle_spatial_begin.
    pub fn seconds(&self) -> f64 {
        quantise(self.elapsed)
    }
    /// When the next 1/240 s state begins, measured from the last update.
    pub fn next_tick(&self) -> Option<Instant> {
        let stamp = self.stamp?;
        let tick = (self.elapsed * UPDATES_PER_SECOND).floor() + 1.0;
        let wait = (tick / UPDATES_PER_SECOND - self.elapsed).max(0.000_5);
        Some(stamp + Duration::from_secs_f64(wait.min(TICK)))
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_changes_state_at_240_hz() {
        assert_eq!(quantise(0.0), 0.0);
        assert_eq!(quantise(TICK * 0.999), 0.0);
        assert_eq!((quantise(TICK) * UPDATES_PER_SECOND).floor(), 1.0);
        assert_eq!((quantise(1.5) * UPDATES_PER_SECOND).floor(), 360.0);
        assert_eq!(quantise(-3.0), 0.0);
        for tick in 0..2400u32 {
            let elapsed = (f64::from(tick) + 0.5) / UPDATES_PER_SECOND;
            assert_eq!(
                (quantise(elapsed) * UPDATES_PER_SECOND).floor(),
                f64::from(tick)
            );
        }
    }

    #[test]
    fn paused_time_does_not_accumulate() {
        let start = Instant::now();
        let mut clock = AnimationClock::default();
        clock.update(true, start);
        clock.update(true, start + Duration::from_millis(100));
        assert!((clock.elapsed() - 0.1).abs() < 1e-9);
        clock.update(false, start + Duration::from_millis(150));
        assert!(!clock.running());
        assert!(clock.next_tick().is_none());
        // Resuming starts a new stamp; the hidden 850 ms are not counted.
        clock.update(true, start + Duration::from_secs(1));
        clock.update(true, start + Duration::from_millis(1010));
        assert!((clock.elapsed() - 0.11).abs() < 1e-9);
        let next = clock.next_tick().unwrap();
        let wait = next - (start + Duration::from_millis(1010));
        assert!(wait <= Duration::from_secs_f64(TICK) + Duration::from_micros(1));
        clock.reset();
        assert_eq!(clock.seconds(), 0.0);
    }
}
