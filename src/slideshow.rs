//! Slideshow state: auto-advance timer with an adjustable interval.

use std::time::Duration;

pub const MIN_INTERVAL: Duration = Duration::from_millis(500);
pub const MAX_INTERVAL: Duration = Duration::from_secs(30);
pub const INTERVAL_STEP: Duration = Duration::from_millis(500);

pub struct Slideshow {
    pub active: bool,
    interval: Duration,
    /// Time accumulated towards the next advance.
    accum: Duration,
}

impl Slideshow {
    pub fn new(interval: Duration) -> Self {
        Slideshow {
            active: false,
            interval: interval.clamp(MIN_INTERVAL, MAX_INTERVAL),
            accum: Duration::ZERO,
        }
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    pub fn set_interval(&mut self, interval: Duration) {
        self.interval = interval.clamp(MIN_INTERVAL, MAX_INTERVAL);
        self.accum = self.accum.min(self.interval);
    }

    pub fn toggle(&mut self) {
        self.active = !self.active;
        self.accum = Duration::ZERO;
    }

    /// Stop without toggling (e.g. when the image list is closed).
    #[allow(dead_code)]
    pub fn stop(&mut self) {
        self.active = false;
        self.accum = Duration::ZERO;
    }

    /// Shift the interval by `steps` × 0.5 s, clamped to 0.5 s..=30 s.
    pub fn adjust(&mut self, steps: i32) {
        let cur = self.interval.as_millis() as i64;
        let step = INTERVAL_STEP.as_millis() as i64;
        let new = (cur + steps as i64 * step).clamp(
            MIN_INTERVAL.as_millis() as i64,
            MAX_INTERVAL.as_millis() as i64,
        );
        self.set_interval(Duration::from_millis(new as u64));
    }

    /// Accumulate elapsed time; returns `true` once per interval when it is
    /// time to advance to the next image.
    pub fn tick(&mut self, dt: Duration) -> bool {
        if !self.active {
            return false;
        }
        self.accum += dt;
        if self.accum >= self.interval {
            self.accum = Duration::ZERO;
            true
        } else {
            false
        }
    }

    /// Time until the next automatic advance (for repaint scheduling).
    pub fn time_to_next(&self) -> Duration {
        self.interval.saturating_sub(self.accum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_INTERVAL: Duration = Duration::from_secs(3);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn advances_on_interval() {
        let mut s = Slideshow::new(DEFAULT_INTERVAL);
        s.toggle();
        assert!(!s.tick(ms(2999)));
        assert!(s.tick(ms(1)));
        // Timer restarted after advancing.
        assert!(!s.tick(ms(2999)));
        assert!(s.tick(ms(2)));
    }

    #[test]
    fn inactive_never_advances() {
        let mut s = Slideshow::new(DEFAULT_INTERVAL);
        assert!(!s.tick(Duration::from_secs(600)));
    }

    #[test]
    fn toggle_resets_timer() {
        let mut s = Slideshow::new(DEFAULT_INTERVAL);
        s.toggle();
        s.tick(ms(2500));
        s.toggle(); // off
        s.toggle(); // on again, timer reset
        assert!(!s.tick(ms(2999)));
        assert!(s.tick(ms(1)));
    }

    #[test]
    fn adjust_clamps_to_range() {
        let mut s = Slideshow::new(DEFAULT_INTERVAL);
        s.adjust(-100);
        assert_eq!(s.interval(), MIN_INTERVAL);
        s.adjust(1000);
        assert_eq!(s.interval(), MAX_INTERVAL);
        s.adjust(-2);
        assert_eq!(s.interval(), Duration::from_millis(29000));
    }

    #[test]
    fn adjust_steps_by_half_second() {
        let mut s = Slideshow::new(DEFAULT_INTERVAL);
        s.adjust(1);
        assert_eq!(s.interval(), ms(3500));
        s.adjust(-1);
        assert_eq!(s.interval(), DEFAULT_INTERVAL);
    }

    #[test]
    fn new_clamps_interval() {
        assert_eq!(Slideshow::new(Duration::ZERO).interval(), MIN_INTERVAL);
        assert_eq!(
            Slideshow::new(Duration::from_secs(999)).interval(),
            MAX_INTERVAL
        );
    }
}
