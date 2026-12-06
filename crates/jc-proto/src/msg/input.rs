//! The input messages: pointer motion, buttons, wheel and keys, and the enter and leave that
//! hand the pointer and keyboard between two PCs.
//!
//! Coordinates are physical pixels on a PC's virtual desktop, the space its monitors are
//! arranged in ([`Monitor`](super::Monitor)), so they can be negative. Keys travel as scan
//! codes, not characters: the receiving PC's own keyboard layout turns them into text.
//!
//! None of these is acted on unless it arrives from an approved PC (R-NET-003).

use serde::{Deserialize, Serialize};

/// A point on a PC's virtual desktop, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Position {
    /// Pixels right of the desktop's origin; negative left of it.
    pub x: i32,
    /// Pixels below the desktop's origin; negative above it.
    pub y: i32,
}

/// A relative pointer movement, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PointerMotion {
    /// Pixels moved right; negative is left.
    pub dx: i32,
    /// Pixels moved down; negative is up.
    pub dy: i32,
}

/// A mouse button.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Button {
    /// The primary button.
    Left,
    /// The secondary button.
    Right,
    /// The wheel button.
    Middle,
    /// The first side button, "back" in a browser (X1 on Windows, `BTN_SIDE` on Linux).
    Back,
    /// The second side button, "forward" in a browser (X2 on Windows, `BTN_EXTRA` on Linux).
    Forward,
}

/// Whether a button or key went down or came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Press {
    /// Pressed.
    Down,
    /// Released.
    Up,
}

/// A button went down or came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ButtonEvent {
    /// Which button.
    pub button: Button,
    /// Down or up.
    pub press: Press,
}

/// Wheel units in one notch of a wheel: 120, as on both Windows (`WHEEL_DELTA`) and libei.
/// A high-resolution wheel or a touchpad sends fractions of a notch.
pub const WHEEL_NOTCH: i32 = 120;

/// A wheel or touchpad scroll, in [`WHEEL_NOTCH`]ths of a notch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Wheel {
    /// Horizontal scroll; positive is right.
    pub dx: i32,
    /// Vertical scroll; positive is away from the user, which scrolls the page up.
    pub dy: i32,
}

/// A key, by its PC/AT scan code (set 1), the same on every keyboard layout.
///
/// The value is the make code. A key whose code has the `E0` prefix carries it in the high
/// byte: right Ctrl is `0xE01D`, left Ctrl `0x001D`. Windows reports this pair as its
/// scan code and extended flag; the Linux platform maps it to and from evdev key codes.
/// Pause, whose code is a sequence, is `0xE11D`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScanCode(pub u16);

impl ScanCode {
    /// The `E0` prefix, in the high byte.
    pub const EXTENDED: u16 = 0xE000;

    /// Whether the key's code has the `E0` prefix.
    #[must_use]
    pub const fn is_extended(self) -> bool {
        self.0 & 0xFF00 == Self::EXTENDED
    }
}

/// A key went down or came up. A held key's auto-repeat arrives as more `Down`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyEvent {
    /// Which key.
    pub key: ScanCode,
    /// Down or up.
    pub press: Press,
}

/// The input messages, sent on the control stream from the PC that holds the mouse and
/// keyboard to the PC they are controlling, apart from [`Input::Leave`] and
/// [`Input::Paused`].
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Input {
    /// The sender hands the pointer and keyboard to the receiver, whose pointer appears at
    /// this position on the receiver's desktop. Keys and buttons held on the sender were
    /// released there first (R-INPUT-001), so nothing is held when control arrives.
    Enter(Position),
    /// The pointer crossed out of the sender's desktop at this position, on the sender's
    /// desktop, and control goes back to the receiver, which maps the position through the
    /// layout. Sent by the controlled PC. The receiver releases nothing: the sender released
    /// what it held before sending this.
    Leave(Position),
    /// The pointer moved by this much.
    Motion(PointerMotion),
    /// A button went down or up.
    Button(ButtonEvent),
    /// The wheel turned.
    Wheel(Wheel),
    /// A key went down or up.
    Key(KeyEvent),
    /// The sender paused sharing (`true`) or resumed it (`false`). While it is paused, the
    /// receiver doesn't hand it the pointer, and a pointer of the receiver's on it comes
    /// home. Sent to every peer when it changes, and to a peer whose session opens while
    /// paused; a new session starts unpaused.
    Paused(bool),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, encode};

    fn round_trip(message: &Input) {
        let bytes = encode(message).expect("encodes");
        assert_eq!(&decode::<Input>(&bytes).expect("decodes"), message);
    }

    #[test]
    fn every_input_message_round_trips() {
        round_trip(&Input::Enter(Position { x: -1920, y: 540 }));
        round_trip(&Input::Leave(Position { x: 3839, y: 0 }));
        round_trip(&Input::Motion(PointerMotion { dx: -3, dy: 7 }));
        round_trip(&Input::Motion(PointerMotion {
            dx: i32::MIN,
            dy: i32::MAX,
        }));
        for button in [
            Button::Left,
            Button::Right,
            Button::Middle,
            Button::Back,
            Button::Forward,
        ] {
            for press in [Press::Down, Press::Up] {
                round_trip(&Input::Button(ButtonEvent { button, press }));
            }
        }
        round_trip(&Input::Wheel(Wheel {
            dx: 0,
            dy: -WHEEL_NOTCH,
        }));
        round_trip(&Input::Wheel(Wheel { dx: 15, dy: 0 }));
        round_trip(&Input::Paused(true));
        round_trip(&Input::Paused(false));
        round_trip(&Input::Key(KeyEvent {
            key: ScanCode(0x001E),
            press: Press::Down,
        }));
        round_trip(&Input::Key(KeyEvent {
            key: ScanCode(0xE01D),
            press: Press::Up,
        }));
    }

    #[test]
    fn a_truncated_input_message_is_refused() {
        let bytes = encode(&Input::Enter(Position { x: 100_000, y: -5 })).expect("encodes");
        assert!(decode::<Input>(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn extended_keys_are_told_apart() {
        assert!(ScanCode(0xE01D).is_extended());
        assert!(!ScanCode(0x001D).is_extended());
        assert!(!ScanCode(0xE11D).is_extended());
    }
}
