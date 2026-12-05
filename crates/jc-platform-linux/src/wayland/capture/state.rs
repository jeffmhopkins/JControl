//! What the capture does, as a state machine with no I/O, so every path is tested without a
//! compositor.
//!
//! On GNOME the compositor, not JControl, decides when input is captured: a capture starts
//! when the pointer pushes against a barrier ([`Input::Activated`]), and while it lasts the
//! compositor hands every local event to JControl, keeps the pointer still and hides it.
//! JControl ends a capture by releasing it. So here:
//!
//! - **The pointer reaching an edge** is the activation. It is reported as
//!   [`CapturedEvent::PointerAt`], the only position the portal gives while input is local.
//! - **Swallowing** keeps the capture. An activation the runtime does not answer with
//!   [`Input::Swallow`]`(true)` within [`DECIDE_WITHIN`] is released, so pushing against an
//!   edge that leads nowhere never takes the keyboard away for long.
//! - **The local pointer is hidden only while a capture is kept**, which is exactly while
//!   the pointer is on another PC. It is never hidden otherwise, and asking to show it
//!   ([`Input::Hide`]`(false)`) during a capture releases the capture, so the pointer shows:
//!   showing always wins. When JControl exits or crashes, its D-Bus connection closes, the
//!   portal ends the session and the compositor shows the pointer again by itself.
//! - **Swallowing needs a capture.** When the compositor ends a kept capture by itself
//!   ([`Input::Deactivated`] or [`Input::Disabled`]), or the runtime asks to swallow when no
//!   capture is running (its answer came after [`DECIDE_WITHIN`]), the pointer is local
//!   again: swallowing ends and [`CapturedEvent::CaptureLost`] tells the runtime, so it
//!   takes the pointer home. A later push against a barrier is a new activation, never a
//!   capture kept silently.

use std::time::{Duration, Instant};

use jc_core::platform::CapturedEvent;

use crate::wayland::displays::StageMap;

/// How long an activation waits for the runtime to swallow input before it is released.
pub const DECIDE_WITHIN: Duration = Duration::from_millis(250);

/// Something that happened, from the runtime or from the portal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// The runtime called `set_swallow`.
    Swallow(bool),
    /// The runtime called `set_pointer_hidden`.
    Hide(bool),
    /// The portal started a capture: the pointer pushed against a barrier at this stage
    /// position.
    Activated {
        /// The portal's id for this capture, to release it by.
        id: Option<u32>,
        /// Where the pointer is, on the stage.
        at: Option<(f64, f64)>,
    },
    /// A capture ended without JControl releasing it: the portal deactivated it, or JControl
    /// disabled the session to move the barriers.
    Deactivated {
        /// Which one; `None` for whichever is running.
        id: Option<u32>,
    },
    /// The portal disabled the session: no capture starts until it is enabled again.
    Disabled,
    /// Time passed; `now` is the current instant.
    Tick(Instant),
}

/// What the runner does in answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// Hands this event to the runtime.
    Push(CapturedEvent),
    /// Ends the capture, giving input back to the local apps and showing the pointer.
    Release {
        /// The capture's id.
        id: Option<u32>,
    },
    /// Enables the session again, so barriers start captures.
    Enable,
}

/// A capture the compositor is running.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Active {
    id: Option<u32>,
    /// Until when the runtime may still decide to swallow; `None` once it has.
    deciding_until: Option<Instant>,
}

/// The capture's state ([module docs](self)).
#[derive(Debug, Clone)]
pub struct State {
    swallow: bool,
    hide: bool,
    active: Option<Active>,
    map: StageMap,
}

impl State {
    /// Nothing captured, nothing swallowed, the pointer shown.
    #[must_use]
    pub const fn new(map: StageMap) -> Self {
        Self {
            swallow: false,
            hide: false,
            active: None,
            map,
        }
    }

    /// Changes the stage map, as when the monitors change.
    pub const fn set_map(&mut self, map: StageMap) {
        self.map = map;
    }

    /// Whether the compositor is capturing, so libei's events are JControl's.
    #[must_use]
    pub const fn capturing(&self) -> bool {
        self.active.is_some()
    }

    /// Whether the local pointer is hidden now: only while a capture is kept.
    #[must_use]
    pub const fn pointer_hidden(&self) -> bool {
        self.active.is_some() && self.swallow
    }

    /// Whether the runtime last asked for the pointer to be hidden.
    #[must_use]
    pub const fn hide_requested(&self) -> bool {
        self.hide
    }

    /// When the next [`Input::Tick`] is due, if one is.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.active.and_then(|active| active.deciding_until)
    }

    /// Ends any capture, as when capture stops.
    pub fn stop(&mut self) -> Vec<Action> {
        self.swallow = false;
        self.hide = false;
        self.release()
    }

    fn release(&mut self) -> Vec<Action> {
        self.active
            .take()
            .map(|active| Action::Release { id: active.id })
            .into_iter()
            .collect()
    }

    /// The compositor ended the capture: if it was kept, swallowing ends with it and the
    /// runtime is told.
    fn lost(&mut self) -> Vec<Action> {
        self.active = None;
        if std::mem::take(&mut self.swallow) {
            vec![Action::Push(CapturedEvent::CaptureLost)]
        } else {
            Vec::new()
        }
    }

    /// Takes `input` at `now` and returns what to do.
    pub fn handle(&mut self, input: Input, now: Instant) -> Vec<Action> {
        match input {
            Input::Swallow(true) => match &mut self.active {
                Some(active) => {
                    self.swallow = true;
                    active.deciding_until = None;
                    Vec::new()
                }
                // Nothing to keep: the capture was released or ended before the answer came,
                // and the pointer is local.
                None => {
                    self.swallow = false;
                    vec![Action::Push(CapturedEvent::CaptureLost)]
                }
            },
            Input::Swallow(false) => {
                self.swallow = false;
                self.release()
            }
            Input::Hide(hide) => {
                self.hide = hide;
                if !hide && self.pointer_hidden() {
                    // Showing wins: the capture ends so the compositor shows the pointer.
                    self.swallow = false;
                    self.release()
                } else {
                    Vec::new()
                }
            }
            Input::Activated { id, at } => {
                self.active = Some(Active {
                    id,
                    deciding_until: Some(now + DECIDE_WITHIN),
                });
                at.map(|(x, y)| Action::Push(CapturedEvent::PointerAt(self.map.to_desktop(x, y))))
                    .into_iter()
                    .collect()
            }
            Input::Deactivated { id } => {
                if self
                    .active
                    .is_some_and(|active| id.is_none() || active.id == id)
                {
                    self.lost()
                } else {
                    Vec::new()
                }
            }
            Input::Disabled => {
                let mut actions = self.lost();
                actions.push(Action::Enable);
                actions
            }
            Input::Tick(at) => match self.active {
                Some(Active {
                    deciding_until: Some(until),
                    ..
                }) if at >= until && !self.swallow => self.release(),
                _ => Vec::new(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use jc_core::msg::Position;

    use super::*;

    fn activated(id: u32, x: f64, y: f64) -> Input {
        Input::Activated {
            id: Some(id),
            at: Some((x, y)),
        }
    }

    #[test]
    fn reaching_an_edge_reports_the_pointer_there_in_desktop_pixels() {
        let state_map = {
            let state = crate::wayland::displays::DisplayState {
                layout_mode: crate::wayland::displays::LayoutMode::Logical,
                monitors: vec![crate::wayland::displays::LogicalMonitor {
                    x: 0,
                    y: 0,
                    scale: 2.0,
                    transform: 0,
                    primary: true,
                    mode: Some((3840, 2160)),
                    name: String::new(),
                }],
            };
            crate::wayland::displays::layout(&state).1
        };
        let mut s = State::new(state_map);
        let now = Instant::now();
        assert_eq!(
            s.handle(activated(1, 1919.5, 300.0), now),
            [Action::Push(CapturedEvent::PointerAt(Position {
                x: 3839,
                y: 600
            }))]
        );
        assert!(s.capturing());
        assert!(!s.pointer_hidden());
    }

    #[test]
    fn swallowing_keeps_the_capture_and_hides_the_pointer_until_it_returns() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(7, 1919.0, 10.0), now);
        assert!(s.handle(Input::Swallow(true), now).is_empty());
        assert!(s.handle(Input::Hide(true), now).is_empty());
        assert!(s.pointer_hidden());
        // No deadline once swallowing: the capture lasts while the pointer is away.
        assert_eq!(s.deadline(), None);
        assert!(
            s.handle(Input::Tick(now + DECIDE_WITHIN * 10), now)
                .is_empty()
        );
        assert!(s.pointer_hidden());
        // The pointer comes back.
        assert_eq!(
            s.handle(Input::Swallow(false), now),
            [Action::Release { id: Some(7) }]
        );
        assert!(!s.pointer_hidden());
        assert!(s.handle(Input::Hide(false), now).is_empty());
        assert!(!s.capturing());
    }

    #[test]
    fn an_edge_that_leads_nowhere_gives_input_back_quickly() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(2, 0.0, 10.0), now);
        assert_eq!(s.deadline(), Some(now + DECIDE_WITHIN));
        assert!(
            s.handle(Input::Tick(now + DECIDE_WITHIN / 2), now)
                .is_empty()
        );
        assert_eq!(
            s.handle(Input::Tick(now + DECIDE_WITHIN), now),
            [Action::Release { id: Some(2) }]
        );
        assert!(!s.capturing());
        assert_eq!(s.deadline(), None);
    }

    #[test]
    fn showing_the_pointer_during_a_capture_ends_it() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(3, 1919.0, 0.0), now);
        s.handle(Input::Swallow(true), now);
        s.handle(Input::Hide(true), now);
        // A show arriving before the swallow ends: the pointer must show at once.
        assert_eq!(
            s.handle(Input::Hide(false), now),
            [Action::Release { id: Some(3) }]
        );
        assert!(!s.pointer_hidden());
        // The swallow ending after that has nothing left to release.
        assert!(s.handle(Input::Swallow(false), now).is_empty());
    }

    #[test]
    fn hiding_without_a_capture_hides_nothing() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        assert!(s.handle(Input::Hide(true), now).is_empty());
        assert!(s.hide_requested());
        assert!(!s.pointer_hidden());
    }

    #[test]
    fn hide_and_show_out_of_order_never_leave_the_pointer_hidden_locally() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        // Show arrives before hide, then the pointer comes back.
        s.handle(activated(4, 1919.0, 0.0), now);
        s.handle(Input::Swallow(true), now);
        s.handle(Input::Hide(false), now);
        s.handle(Input::Hide(true), now);
        s.handle(Input::Swallow(false), now);
        assert!(!s.pointer_hidden());
        assert!(!s.capturing());
    }

    #[test]
    fn a_capture_the_compositor_ends_is_forgotten() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(5, 0.0, 0.0), now);
        s.handle(Input::Swallow(true), now);
        // Another capture's end changes nothing.
        assert!(s.handle(Input::Deactivated { id: Some(4) }, now).is_empty());
        assert!(s.capturing());
        assert_eq!(
            s.handle(Input::Deactivated { id: Some(5) }, now),
            [Action::Push(CapturedEvent::CaptureLost)]
        );
        assert!(!s.capturing());
        assert!(!s.pointer_hidden());
        // Nothing left to release when the runtime takes the pointer home.
        assert!(s.handle(Input::Swallow(false), now).is_empty());
        assert!(s.handle(Input::Hide(false), now).is_empty());
    }

    #[test]
    fn a_lost_capture_is_never_kept_again_silently() {
        // Issue #37: after the compositor ended a kept capture, the next push against the
        // barrier was kept with no report, and control jumped back to the other PC.
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(5, 1919.0, 10.0), now);
        s.handle(Input::Swallow(true), now);
        s.handle(Input::Hide(true), now);
        assert_eq!(
            s.handle(Input::Deactivated { id: Some(5) }, now),
            [Action::Push(CapturedEvent::CaptureLost)]
        );
        // The next push is a new activation: reported, and released unless swallowed.
        assert_eq!(
            s.handle(activated(6, 1919.0, 20.0), now),
            [Action::Push(CapturedEvent::PointerAt(Position {
                x: 1919,
                y: 20
            }))]
        );
        assert_eq!(s.deadline(), Some(now + DECIDE_WITHIN));
        assert!(!s.pointer_hidden());
        assert_eq!(
            s.handle(Input::Tick(now + DECIDE_WITHIN), now),
            [Action::Release { id: Some(6) }]
        );
    }

    #[test]
    fn a_capture_ended_by_disabling_the_session_is_lost() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(7, 0.0, 0.0), now);
        s.handle(Input::Swallow(true), now);
        // JControl's own disable, to move the barriers: whichever capture is running.
        assert_eq!(
            s.handle(Input::Deactivated { id: None }, now),
            [Action::Push(CapturedEvent::CaptureLost)]
        );
        assert!(!s.capturing());
        // The signal that may follow changes nothing.
        assert!(s.handle(Input::Deactivated { id: Some(7) }, now).is_empty());
    }

    #[test]
    fn a_capture_ended_before_it_was_kept_reports_nothing() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(8, 0.0, 0.0), now);
        assert!(s.handle(Input::Deactivated { id: Some(8) }, now).is_empty());
        assert!(!s.capturing());
    }

    #[test]
    fn a_disabled_session_is_enabled_again() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(6, 0.0, 0.0), now);
        assert_eq!(s.handle(Input::Disabled, now), [Action::Enable]);
        assert!(!s.capturing());
    }

    #[test]
    fn a_kept_capture_the_compositor_disables_is_lost() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(6, 0.0, 0.0), now);
        s.handle(Input::Swallow(true), now);
        s.handle(Input::Hide(true), now);
        assert_eq!(
            s.handle(Input::Disabled, now),
            [Action::Push(CapturedEvent::CaptureLost), Action::Enable]
        );
        assert!(!s.capturing());
        assert!(!s.pointer_hidden());
    }

    #[test]
    fn stopping_releases_a_kept_capture() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        s.handle(activated(8, 0.0, 0.0), now);
        s.handle(Input::Swallow(true), now);
        s.handle(Input::Hide(true), now);
        assert_eq!(s.stop(), [Action::Release { id: Some(8) }]);
        assert!(!s.pointer_hidden());
        assert!(!s.hide_requested());
        assert!(s.stop().is_empty());
    }

    #[test]
    fn swallowing_with_no_capture_running_is_lost_at_once() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        // The answer came after the activation was released.
        s.handle(activated(9, 1919.0, 0.0), now);
        s.handle(Input::Tick(now + DECIDE_WITHIN), now);
        assert_eq!(
            s.handle(Input::Swallow(true), now),
            [Action::Push(CapturedEvent::CaptureLost)]
        );
        assert!(!s.pointer_hidden());
        // So the next push against the barrier is reported, not kept silently.
        assert_eq!(
            s.handle(activated(10, 1919.0, 0.0), now),
            [Action::Push(CapturedEvent::PointerAt(Position {
                x: 1919,
                y: 0
            }))]
        );
        assert_eq!(s.deadline(), Some(now + DECIDE_WITHIN));
    }

    #[test]
    fn repeated_fast_crossings_end_with_the_pointer_shown() {
        let mut s = State::new(StageMap::IDENTITY);
        let now = Instant::now();
        for id in 0..50 {
            s.handle(activated(id, 1919.0, 0.0), now);
            s.handle(Input::Swallow(true), now);
            s.handle(Input::Hide(true), now);
            assert!(s.pointer_hidden());
            s.handle(Input::Hide(false), now);
            s.handle(Input::Swallow(false), now);
            assert!(!s.pointer_hidden());
        }
        assert!(!s.capturing());
    }
}
