//! The discoverable window (PRODUCT › Discovery): marking a PC discoverable is temporary and
//! turns itself off after a few minutes, or once a PC pairs.
//!
//! This is the timer. `jc-core` owns the trigger: it opens the window when the user asks,
//! and calls [`DiscoverableWindow::paired`] when an Approve lands. Callers pass the current
//! [`Instant`], so the window never reads a clock itself and tests stay hermetic (R-TEST-002).

use std::time::{Duration, Instant};

/// How long a PC stays discoverable unless a PC pairs first.
pub const DEFAULT_DISCOVERABLE_FOR: Duration = Duration::from_secs(5 * 60);

/// Whether this PC is discoverable, and until when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiscoverableWindow {
    until: Option<Instant>,
}

impl DiscoverableWindow {
    /// A closed window: the PC is not discoverable.
    #[must_use]
    pub const fn closed() -> Self {
        Self { until: None }
    }

    /// Opens the window from `now` for `for_`, or reopens it with a fresh deadline.
    pub fn open(&mut self, now: Instant, for_: Duration) {
        self.until = now.checked_add(for_);
    }

    /// Closes the window at the user's request.
    pub fn close(&mut self) {
        self.until = None;
    }

    /// A PC paired: the window closes, since it served its purpose.
    pub fn paired(&mut self) {
        self.close();
    }

    /// Whether the PC is discoverable at `now`. Closes the window once its deadline passes.
    pub fn is_open(&mut self, now: Instant) -> bool {
        match self.until {
            Some(until) if now < until => true,
            Some(_) => {
                self.until = None;
                false
            }
            None => false,
        }
    }

    /// How long until the window closes by itself; `None` when it is closed.
    #[must_use]
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_by_default() {
        let now = Instant::now();
        let mut w = DiscoverableWindow::default();
        assert!(!w.is_open(now));
        assert_eq!(w.remaining(now), None);
    }

    #[test]
    fn closes_itself_at_the_deadline() {
        let t0 = Instant::now();
        let mut w = DiscoverableWindow::closed();
        w.open(t0, DEFAULT_DISCOVERABLE_FOR);
        let almost = t0 + DEFAULT_DISCOVERABLE_FOR - Duration::from_millis(1);
        assert!(w.is_open(almost));
        assert_eq!(w.remaining(almost), Some(Duration::from_millis(1)));
        assert!(!w.is_open(t0 + DEFAULT_DISCOVERABLE_FOR));
        assert_eq!(w, DiscoverableWindow::closed());
    }

    #[test]
    fn closes_once_a_pc_pairs() {
        let t0 = Instant::now();
        let mut w = DiscoverableWindow::closed();
        w.open(t0, DEFAULT_DISCOVERABLE_FOR);
        w.paired();
        assert!(!w.is_open(t0));
    }

    #[test]
    fn reopening_restarts_the_deadline() {
        let t0 = Instant::now();
        let mut w = DiscoverableWindow::closed();
        w.open(t0, Duration::from_secs(60));
        let t1 = t0 + Duration::from_secs(50);
        w.open(t1, Duration::from_secs(60));
        assert!(w.is_open(t0 + Duration::from_secs(100)));
        w.close();
        assert!(!w.is_open(t1));
    }
}
