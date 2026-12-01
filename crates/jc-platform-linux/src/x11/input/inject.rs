//! [`X11Inject`]: a peer's input played into this X server through XTest.
//!
//! XTest input comes from the X server's own XTest devices, which belong to the core pointer
//! and keyboard, so the pointer an X server draws moves with it whether or not a mouse is
//! plugged in. Keeping the pointer shown therefore only needs this client to lift its own hide
//! ([`cursor`](super::cursor)).

use std::sync::Arc;

use jc_core::platform::{InputInject, PlatformError};
use jc_proto::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Press, WHEEL_NOTCH, Wheel};
use x11rb::NONE;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
    MOTION_NOTIFY_EVENT, Window,
};
use x11rb::protocol::xtest::ConnectionExt;

use super::keymap::{keycode_of, notch_button, number_of};
use super::{Shared, os_error};

/// Plays input into this X server. Make one with [`X11Input::inject`](super::X11Input::inject).
#[derive(Debug)]
pub struct X11Inject {
    shared: Arc<Shared>,
    wheel: WheelRest,
}

impl X11Inject {
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            wheel: WheelRest::default(),
        }
    }

    /// Sends one XTest event and flushes it to the X server.
    fn fake(
        &self,
        kind: u8,
        detail: u8,
        root: Window,
        x: i16,
        y: i16,
    ) -> Result<(), PlatformError> {
        let conn = &*self.shared.conn;
        conn.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, root, x, y, 0)
            .map_err(os_error("XTestFakeInput"))?;
        conn.flush().map_err(os_error("XFlush"))
    }

    fn click(&self, button: u8) -> Result<(), PlatformError> {
        self.fake(BUTTON_PRESS_EVENT, button, NONE, 0, 0)?;
        self.fake(BUTTON_RELEASE_EVENT, button, NONE, 0, 0)
    }
}

/// Clamps a coordinate or a distance to X11's 16 bits.
fn clamp(value: i32) -> i16 {
    i16::try_from(value).unwrap_or(if value < 0 { i16::MIN } else { i16::MAX })
}

impl InputInject for X11Inject {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        // Detail 0: an absolute position on the root window.
        self.fake(
            MOTION_NOTIFY_EVENT,
            0,
            self.shared.root,
            clamp(at.x),
            clamp(at.y),
        )
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        // Detail 1: relative to where the pointer is.
        self.fake(MOTION_NOTIFY_EVENT, 1, NONE, clamp(by.dx), clamp(by.dy))
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        let kind = match event.press {
            Press::Down => BUTTON_PRESS_EVENT,
            Press::Up => BUTTON_RELEASE_EVENT,
        };
        self.fake(kind, number_of(event.button), NONE, 0, 0)
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        let (dx, dy) = self.wheel.add(wheel);
        for (notches, vertical) in [(dy, true), (dx, false)] {
            let button = notch_button(vertical, notches > 0);
            for _ in 0..notches.unsigned_abs() {
                self.click(button)?;
            }
        }
        Ok(())
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        let keycode = keycode_of(event.key)
            .ok_or(PlatformError::Unsupported("a key with no X11 key code"))?;
        let kind = match event.press {
            Press::Down => KEY_PRESS_EVENT,
            Press::Up => KEY_RELEASE_EVENT,
        };
        self.fake(kind, keycode, NONE, 0, 0)
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.shared
            .update_visibility(|visibility| visibility.set_shown_by_inject(shown))
    }
}

/// The part of a notch the wheel has turned but X11 can't click yet: X11 turns the wheel only
/// by whole notches, so a high-resolution wheel's fractions add up here.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct WheelRest {
    dx: i32,
    dy: i32,
}

impl WheelRest {
    /// Adds `wheel` and returns the whole notches to click now, as `(dx, dy)`.
    fn add(&mut self, wheel: Wheel) -> (i32, i32) {
        let take = |rest: &mut i32, delta: i32| {
            let total = rest.saturating_add(delta);
            let notches = total / WHEEL_NOTCH;
            *rest = total % WHEEL_NOTCH;
            notches
        };
        (take(&mut self.dx, wheel.dx), take(&mut self.dy, wheel.dy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_notches_click_at_once() {
        let mut rest = WheelRest::default();
        assert_eq!(rest.add(Wheel { dx: 0, dy: 240 }), (0, 2));
        assert_eq!(rest.add(Wheel { dx: -120, dy: 0 }), (-1, 0));
        assert_eq!(rest, WheelRest::default());
    }

    #[test]
    fn fractions_of_a_notch_add_up_to_a_click() {
        let mut rest = WheelRest::default();
        assert_eq!(rest.add(Wheel { dx: 0, dy: 50 }), (0, 0));
        assert_eq!(rest.add(Wheel { dx: 0, dy: 50 }), (0, 0));
        assert_eq!(rest.add(Wheel { dx: 0, dy: 50 }), (0, 1));
        assert_eq!(rest, WheelRest { dx: 0, dy: 30 });
        assert_eq!(rest.add(Wheel { dx: 0, dy: -150 }), (0, -1));
        assert_eq!(rest, WheelRest::default());
    }

    #[test]
    fn coordinates_clamp_to_sixteen_bits() {
        assert_eq!(clamp(-5), -5);
        assert_eq!(clamp(i32::MAX), i16::MAX);
        assert_eq!(clamp(i32::MIN), i16::MIN);
    }
}
