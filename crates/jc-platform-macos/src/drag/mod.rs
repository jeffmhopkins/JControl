//! Files the user drags off this Mac's screen: which files a drag carries as the pointer
//! leaves with a button held, and ending that drag here once it has crossed.
//!
//! AppKit puts a drag's items on the drag pasteboard (`NSPasteboardNameDrag`) when the drag
//! starts, clearing it first, and any app may read it, so no window at the edge is needed.
//! The pasteboard keeps the last drag's items after it ends, so a drag counts as under way
//! only when the pasteboard changed during the press now held: a watcher notes its change
//! count each time the left button goes down ([`Press`]). Ending the drag taps Escape, which
//! cancels it, as on Windows.
//!
//! [`Press`] is plain logic, built and tested on every OS. The rest compiles only on macOS.

#[cfg(target_os = "macos")]
mod sys;

#[cfg(target_os = "macos")]
pub use sys::MacDragDrop;

/// The left button's press as the watcher last saw it, and the drag pasteboard's change
/// count when it went down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// The drag pasteboard's change count when the button went down, while it is held.
    baseline: Option<isize>,
}

impl Press {
    /// One look at the button: whether it is held now. `count` reads the drag pasteboard's
    /// change count, and is called only as the button goes down.
    pub fn sample(&mut self, held: bool, count: impl FnOnce() -> isize) {
        match (held, self.baseline) {
            (true, None) => self.baseline = Some(count()),
            (false, Some(_)) => self.baseline = None,
            _ => {}
        }
    }

    /// Whether a drag started during the press: the button is held, and the drag pasteboard
    /// changed (`count`) since it went down. A press the watcher missed counts as no drag.
    #[must_use]
    pub fn dragging(&self, held: bool, count: isize) -> bool {
        held && self.baseline.is_some_and(|baseline| baseline != count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_is_a_pasteboard_change_during_the_press() {
        let mut press = Press::default();
        press.sample(true, || 7);
        assert!(!press.dragging(true, 7), "no drag yet");
        assert!(press.dragging(true, 8), "the drag started");
        assert!(!press.dragging(false, 8), "the button is up");
    }

    #[test]
    fn the_last_drag_left_on_the_pasteboard_is_not_a_drag() {
        let mut press = Press::default();
        press.sample(true, || 7);
        press.sample(false, || unreachable!("read only on a press"));
        // A text selection: a new press, and the pasteboard still holds the old drag.
        press.sample(true, || 8);
        assert!(!press.dragging(true, 8));
    }

    #[test]
    fn the_count_is_read_once_per_press() {
        let mut press = Press::default();
        press.sample(true, || 3);
        press.sample(true, || unreachable!("already held"));
        assert!(press.dragging(true, 4));
    }

    #[test]
    fn a_missed_press_is_no_drag() {
        assert!(!Press::default().dragging(true, 9));
    }
}
