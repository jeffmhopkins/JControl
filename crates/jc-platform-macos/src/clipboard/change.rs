//! [`ChangeFilter`]: which changes of the pasteboard's `changeCount` are the user's copies.
//!
//! macOS sends no notice when the pasteboard changes, so the watcher reads its
//! `changeCount` again and again. A count it hasn't seen is a change; a count that this app's
//! own write left is not the user's, so it isn't reported, and a peer's copy is never sent
//! back. Plain logic, tested on every OS.

/// Tells the user's copies from this app's own writes, by the pasteboard's `changeCount`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeFilter {
    /// The count last read or written.
    seen: isize,
    /// The count right after this app's last write.
    written: Option<isize>,
}

impl ChangeFilter {
    /// A filter that has seen `count`, so only later changes are reported.
    #[must_use]
    pub fn new(count: isize) -> Self {
        Self {
            seen: count,
            written: None,
        }
    }

    /// The pasteboard's count is now `count`. Whether that is a new change made by someone
    /// other than this app, to report once.
    pub fn observe(&mut self, count: isize) -> bool {
        if count == self.seen {
            return false;
        }
        self.seen = count;
        self.written != Some(count)
    }

    /// This app just wrote the pasteboard, leaving its count at `count`.
    pub fn wrote(&mut self, count: isize) {
        self.seen = count;
        self.written = Some(count);
    }

    /// From now on, report only changes after `count`: the watcher starts again.
    pub fn restart(&mut self, count: isize) {
        self.seen = count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_count_is_reported_once() {
        let mut filter = ChangeFilter::new(5);
        assert!(!filter.observe(5));
        assert!(filter.observe(6));
        assert!(!filter.observe(6));
        assert!(filter.observe(9));
    }

    #[test]
    fn this_apps_own_write_is_never_reported() {
        let mut filter = ChangeFilter::new(5);
        filter.wrote(6);
        assert!(!filter.observe(6));
        // The user copies after it: reported.
        assert!(filter.observe(7));
    }

    #[test]
    fn a_write_the_watcher_never_saw_is_still_not_reported() {
        let mut filter = ChangeFilter::new(5);
        filter.wrote(6);
        filter.wrote(7);
        assert!(!filter.observe(7));
    }

    #[test]
    fn restarting_skips_what_changed_before() {
        let mut filter = ChangeFilter::new(5);
        filter.restart(8);
        assert!(!filter.observe(8));
        assert!(filter.observe(9));
    }
}
