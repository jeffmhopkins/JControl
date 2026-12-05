//! Whether the local pointer is hidden, from what capture and injection each ask.
//!
//! Capture hides the pointer while it is away on another PC; injection keeps it shown while a
//! peer controls this PC. The PC the pointer is on always shows it, so a "shown" from
//! injection wins over a "hidden" from capture. On X11 the pointer is hidden with XFixes,
//! whose hide the X server undoes by itself when this client's connection closes, so a crash
//! or a kill never leaves the pointer hidden.

/// What capture and injection asked for, and what the X server was last told.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Visibility {
    /// Capture asked to hide the pointer: it is away on another PC.
    hidden_by_capture: bool,
    /// Injection asked to show the pointer: a peer controls this PC.
    shown_by_inject: bool,
    /// Whether this client's XFixes hide is in effect.
    applied: bool,
}

/// What the X server must be told to bring the pointer to the state asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// Send `XFixesHideCursor`.
    Hide,
    /// Send `XFixesShowCursor`.
    Show,
}

impl Visibility {
    /// Records capture's ask, and returns what to send, if anything.
    pub(crate) fn set_hidden_by_capture(&mut self, hidden: bool) -> Option<Change> {
        self.hidden_by_capture = hidden;
        self.next()
    }

    /// Records injection's ask, and returns what to send, if anything.
    pub(crate) fn set_shown_by_inject(&mut self, shown: bool) -> Option<Change> {
        self.shown_by_inject = shown;
        self.next()
    }

    /// Drops every ask, as when capture stops, and returns what to send, if anything.
    pub(crate) fn reset(&mut self) -> Option<Change> {
        self.hidden_by_capture = false;
        self.shown_by_inject = false;
        self.next()
    }

    /// Whether this client's hide is in effect.
    #[cfg(test)]
    const fn is_hidden(self) -> bool {
        self.applied
    }

    /// Records that `change` did not reach the X server, so the next ask tries again.
    pub(crate) fn failed(&mut self, change: Change) {
        self.applied = matches!(change, Change::Show);
    }

    fn next(&mut self) -> Option<Change> {
        let hide = self.hidden_by_capture && !self.shown_by_inject;
        if hide == self.applied {
            return None;
        }
        self.applied = hide;
        Some(if hide { Change::Hide } else { Change::Show })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_hides_and_shows_once_each() {
        let mut visibility = Visibility::default();
        assert_eq!(visibility.set_hidden_by_capture(true), Some(Change::Hide));
        assert!(visibility.is_hidden());
        assert_eq!(visibility.set_hidden_by_capture(true), None);
        assert_eq!(visibility.set_hidden_by_capture(false), Some(Change::Show));
        assert!(!visibility.is_hidden());
        assert_eq!(visibility.set_hidden_by_capture(false), None);
    }

    #[test]
    fn the_pc_in_control_never_hides_its_pointer() {
        let mut visibility = Visibility::default();
        assert_eq!(visibility.set_shown_by_inject(true), None);
        assert_eq!(visibility.set_hidden_by_capture(true), None);
        assert!(!visibility.is_hidden());

        let mut visibility = Visibility::default();
        assert_eq!(visibility.set_hidden_by_capture(true), Some(Change::Hide));
        assert_eq!(visibility.set_shown_by_inject(true), Some(Change::Show));
        assert!(!visibility.is_hidden());
        assert_eq!(visibility.set_shown_by_inject(false), Some(Change::Hide));
    }

    #[test]
    fn a_reset_always_leaves_the_pointer_shown() {
        let mut visibility = Visibility::default();
        visibility.set_hidden_by_capture(true);
        assert_eq!(visibility.reset(), Some(Change::Show));
        assert!(!visibility.is_hidden());
        assert_eq!(visibility.reset(), None);
    }

    #[test]
    fn a_change_that_failed_is_tried_again() {
        let mut visibility = Visibility::default();
        let change = visibility.set_hidden_by_capture(true).expect("hides");
        visibility.failed(change);
        assert!(!visibility.is_hidden());
        assert_eq!(visibility.set_hidden_by_capture(true), Some(Change::Hide));

        let change = visibility.set_hidden_by_capture(false).expect("shows");
        visibility.failed(change);
        assert!(visibility.is_hidden());
        assert_eq!(visibility.reset(), Some(Change::Show));
    }
}
