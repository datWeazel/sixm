//! How often a captured view is captured: often while it changes or the
//! player works it, ever more rarely while it stays the same.

use std::time::{Duration, Instant};

pub struct Pace {
    last: Option<Instant>,
    wait: Duration,
    /// Until when input keeps the pace fast: the page may draw it late.
    fast_until: Option<Instant>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            last: None,
            wait: Self::FAST,
            fast_until: None,
        }
    }
}

impl Pace {
    /// The shortest time between two captures.
    pub const FAST: Duration = Duration::from_millis(33);
    /// The longest, for a view that stays the same.
    pub const IDLE: Duration = Duration::from_millis(500);
    /// How long the pace stays fast after input.
    pub const AFTER_INPUT: Duration = Duration::from_secs(1);

    /// Whether the next capture may start now.
    pub fn due(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|last| now.saturating_duration_since(last) >= self.wait)
    }

    /// A capture started.
    pub fn started(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// A capture came back, `changed` from the last one sent.
    pub fn captured(&mut self, changed: bool, now: Instant) {
        let lively = changed || self.fast_until.is_some_and(|until| now < until);
        self.wait = if lively {
            Self::FAST
        } else {
            (self.wait * 2).min(Self::IDLE)
        };
    }

    /// The player worked the view: captured at once, and fast for a while.
    pub fn input(&mut self, now: Instant) {
        self.last = None;
        self.wait = Self::FAST;
        self.fast_until = Some(now + Self::AFTER_INPUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_view_that_stays_the_same_is_captured_ever_more_rarely() {
        let t = Instant::now();
        let mut pace = Pace::default();
        assert!(pace.due(t), "the first capture at once");
        pace.started(t);
        pace.captured(false, t);
        assert!(!pace.due(t + 40 * MS), "unchanged: twice the shortest wait");
        assert!(pace.due(t + 66 * MS));
        for _ in 0..10 {
            pace.started(t);
            pace.captured(false, t);
        }
        assert!(!pace.due(t + 499 * MS));
        assert!(pace.due(t + Pace::IDLE));
        pace.started(t);
        pace.captured(true, t);
        assert!(pace.due(t + Pace::FAST), "a change: fast again");
    }

    #[test]
    fn input_is_captured_at_once_and_stays_fast_for_a_while() {
        let t = Instant::now();
        let mut pace = Pace::default();
        for _ in 0..10 {
            pace.started(t);
            pace.captured(false, t);
        }
        pace.input(t + 10 * MS);
        assert!(pace.due(t + 10 * MS), "no waiting for the idle pace");
        pace.started(t + 10 * MS);
        pace.captured(false, t + 30 * MS);
        assert!(
            pace.due(t + 10 * MS + Pace::FAST),
            "the page may not have drawn the input yet"
        );
        let later = t + 10 * MS + Pace::AFTER_INPUT;
        pace.started(later);
        pace.captured(false, later);
        assert!(!pace.due(later + Pace::FAST), "slows down again later");
    }
}
