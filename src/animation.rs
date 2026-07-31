//! Animated image playback state: a sequence of per-frame delays plus a
//! cursor that advances as wall-clock time passes. The GUI drives it with
//! `tick(dt)` and schedules repaints via `time_to_next`.

use std::time::Duration;

/// GIF files often specify 0ms delays; browsers clamp those to ~10ms, and
/// the clamp also keeps `tick` from busy-looping on zero delays.
pub const MIN_FRAME_DELAY: Duration = Duration::from_millis(10);

pub struct Animation {
    delays: Vec<Duration>,
    current: usize,
    /// Time already accumulated in the current frame.
    accum: Duration,
}

impl Animation {
    /// `delays` has one entry per decoded frame, in display order.
    /// An empty list becomes a single static (never-advancing) frame.
    pub fn new(delays: Vec<Duration>) -> Self {
        let delays = if delays.is_empty() {
            vec![Duration::from_secs(3600)]
        } else {
            delays.into_iter().map(|d| d.max(MIN_FRAME_DELAY)).collect()
        };
        Animation {
            delays,
            current: 0,
            accum: Duration::ZERO,
        }
    }

    pub fn is_animated(&self) -> bool {
        self.delays.len() > 1
    }

    pub fn current_index(&self) -> usize {
        self.current
    }

    /// Advance by `dt` of elapsed time. Returns `true` if the current frame
    /// changed. Large `dt` values can skip multiple frames.
    pub fn tick(&mut self, dt: Duration) -> bool {
        if !self.is_animated() {
            return false;
        }
        self.accum += dt;
        let mut changed = false;
        while self.accum >= self.delays[self.current] {
            self.accum -= self.delays[self.current];
            self.current = (self.current + 1) % self.delays.len();
            changed = true;
        }
        changed
    }

    /// Time remaining until the next frame should be shown.
    pub fn time_to_next(&self) -> Duration {
        self.delays[self.current].saturating_sub(self.accum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn advances_by_frame_delay() {
        let mut a = Animation::new(vec![ms(100), ms(200), ms(300)]);
        assert!(!a.tick(ms(50)));
        assert_eq!(a.current_index(), 0);
        assert!(a.tick(ms(60))); // 110ms into a 100ms frame
        assert_eq!(a.current_index(), 1);
        assert!(!a.tick(ms(100))); // 110ms into a 200ms frame
        assert_eq!(a.current_index(), 1);
    }

    #[test]
    fn large_tick_skips_and_wraps() {
        let mut a = Animation::new(vec![ms(100), ms(200), ms(300)]);
        assert!(a.tick(ms(100 + 200 + 300))); // exactly one full cycle
        assert_eq!(a.current_index(), 0);
        assert!(a.tick(ms(350))); // frame0 (100) + frame1 (200) + 50 into frame2
        assert_eq!(a.current_index(), 2);
        assert_eq!(a.time_to_next(), ms(250));
    }

    #[test]
    fn zero_delay_is_clamped() {
        let mut a = Animation::new(vec![Duration::ZERO, Duration::ZERO]);
        assert!(!a.tick(ms(5))); // clamped to 10ms
        assert!(a.tick(ms(5)));
        assert_eq!(a.current_index(), 1);
    }

    #[test]
    fn single_frame_never_advances() {
        let mut a = Animation::new(vec![ms(100)]);
        assert!(!a.is_animated());
        assert!(!a.tick(ms(10_000)));
        assert_eq!(a.current_index(), 0);
    }

    #[test]
    fn empty_becomes_static() {
        let mut a = Animation::new(vec![]);
        assert!(!a.is_animated());
        assert!(!a.tick(ms(10_000)));
        assert_eq!(a.current_index(), 0);
    }

    #[test]
    fn time_to_next_tracks_accum() {
        let mut a = Animation::new(vec![ms(100), ms(100)]);
        a.tick(ms(30));
        assert_eq!(a.time_to_next(), ms(70));
    }
}
