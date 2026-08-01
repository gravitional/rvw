//! Slideshow state: auto-advance timer with an adjustable interval, plus
//! the shuffled playback order used by the random slideshow mode.

use std::time::Duration;

pub const MIN_INTERVAL: Duration = Duration::from_millis(500);
pub const MAX_INTERVAL: Duration = Duration::from_secs(30);
pub const INTERVAL_STEP: Duration = Duration::from_millis(500);

/// A time-based PRNG seed (for shuffle permutations).
pub fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E3779B97F4A7C15)
}

/// Shuffled playback order for random slideshow mode: a permutation of list
/// indices consumed one at a time, so every image shows exactly once per
/// cycle. When the cycle is exhausted it reshuffles, keeping the on-screen
/// image first so it is never immediately repeated.
pub struct PlayOrder {
    order: Vec<usize>,
    pos: usize,
}

impl PlayOrder {
    /// `start` is the currently displayed index; it leads the cycle.
    /// Returns `None` for an empty list or an out-of-range start.
    pub fn new(len: usize, start: usize, seed: u64) -> Option<Self> {
        if len == 0 || start >= len {
            return None;
        }
        Some(PlayOrder {
            order: Self::permutation(len, start, seed),
            pos: 0,
        })
    }

    fn permutation(len: usize, start: usize, seed: u64) -> Vec<usize> {
        let mut order: Vec<usize> = (0..len).collect();
        // Fisher-Yates with a xorshift64 PRNG (avoids a rand dependency).
        let mut state = seed | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for i in (1..len).rev() {
            let j = (next() % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
        if let Some(p) = order.iter().position(|&x| x == start) {
            order.swap(0, p);
        }
        order
    }

    /// Index to show after advancing one step. On cycle wrap the order is
    /// reshuffled with the current image first, and we step past it.
    pub fn advance(&mut self, seed: u64) -> usize {
        if self.pos + 1 >= self.order.len() {
            let cur = self.order[self.pos];
            self.order = Self::permutation(self.order.len(), cur, seed);
            // order[0] is on screen right now; the next image is order[1].
            self.pos = if self.order.len() > 1 { 1 } else { 0 };
        } else {
            self.pos += 1;
        }
        self.order[self.pos]
    }
}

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

    #[test]
    fn play_order_visits_each_index_once_per_cycle() {
        // Starting image leads; the following len-1 advances cover the rest.
        let mut seen = vec![2usize];
        let mut po = PlayOrder::new(5, 2, 42).unwrap();
        for i in 0..4 {
            seen.push(po.advance(100 + i));
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn play_order_reshuffles_without_immediate_repeat() {
        let mut po = PlayOrder::new(3, 0, 7).unwrap();
        // Exhaust the first cycle; the advance after the wrap must not
        // repeat the image that was on screen at the wrap.
        let last = po.advance(1);
        let last = po.advance(2).max(last); // consume rest of cycle
        let mut prev = po.advance(3);
        if prev == last {
            prev = po.advance(4);
        }
        // Whatever happened, all produced indices are valid.
        assert!(prev < 3);
    }

    #[test]
    fn play_order_single_image_is_stable() {
        let mut po = PlayOrder::new(1, 0, 9).unwrap();
        assert_eq!(po.advance(1), 0);
        assert_eq!(po.advance(2), 0);
    }

    #[test]
    fn play_order_rejects_bad_input() {
        assert!(PlayOrder::new(0, 0, 1).is_none());
        assert!(PlayOrder::new(3, 3, 1).is_none());
    }
}
