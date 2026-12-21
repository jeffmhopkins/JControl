//! The input messages: pointer motion, buttons, wheel and keys, and the enter and leave that
//! hand the pointer and keyboard between two PCs.
//!
//! Coordinates are physical pixels on a PC's virtual desktop, the space its monitors are
//! arranged in ([`Monitor`](super::Monitor)), so they can be negative. Keys travel as scan
//! codes, not characters: the receiving PC's own keyboard layout turns them into text.
//!
//! None of these is acted on unless it arrives from an approved PC (R-NET-003).

use serde::{Deserialize, Serialize};

use super::Fingerprint;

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

/// When an [`Activation`] was made, so every PC keeps the same, latest one: the sender's
/// count of activations it has seen, plus one, and the sender as the tie-break. A later
/// stamp is greater: compared by `seq`, then by `by`'s bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stamp {
    /// One more than the highest `seq` the sender had seen.
    pub seq: u64,
    /// The PC that made the activation.
    pub by: Fingerprint,
}

impl PartialOrd for Stamp {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Stamp {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.seq
            .cmp(&other.seq)
            .then_with(|| self.by.0.cmp(&other.by.0))
    }
}

/// The active PC changed: the shared pointer is now on `pc`, and every PC's mouse and
/// keyboard drive it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Activation {
    /// The PC that is active now.
    pub pc: Fingerprint,
    /// Where the pointer lands on `pc`'s desktop, when it crossed onto it; `None` when it
    /// stays where it is there, as when `pc` took the pointer back itself.
    pub at: Option<Position>,
    /// When it was made.
    pub stamp: Stamp,
}

/// The input messages, sent on the control stream between connected PCs.
///
/// Every PC keeps the same view of which PC is active, from the latest [`Input::Active`] it
/// has heard. The other PCs swallow their own mouse and keyboard and send them to the active
/// PC as [`Input::Motion`], [`Input::Button`], [`Input::Wheel`] and [`Input::Key`].
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Input {
    /// The active PC changed. Sent by the PC that made the change to every PC it is
    /// connected to, and passed on by each PC that hears it first, so it reaches them all.
    Active(Activation),
    /// The sender, the active PC, stops being active (it is quitting or pausing): a PC whose
    /// input went to it works on its own again. Any receiver releases whatever the sender
    /// pressed on it (R-INPUT-001).
    Leave,
    /// The pointer moved by this much.
    Motion(PointerMotion),
    /// A button went down or up.
    Button(ButtonEvent),
    /// The wheel turned.
    Wheel(Wheel),
    /// A key went down or up.
    Key(KeyEvent),
    /// The sender paused sharing (`true`) or resumed it (`false`). While it is paused, no
    /// PC makes it active, and a PC whose input went to it works on its own. Sent to every
    /// peer when it changes, and to a peer whose session opens while paused; a new session
    /// starts unpaused.
    Paused(bool),
    /// The activation the sender holds, sent as a session opens, so both PCs hold the
    /// latest. A PC holding an older one takes it, but a PC whose input works locally keeps
    /// it local until the next [`Input::Active`]: a session opening never takes over a PC's
    /// mouse and keyboard.
    Current(Activation),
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
        round_trip(&Input::Active(Activation {
            pc: Fingerprint([7; 32]),
            at: Some(Position { x: -1920, y: 540 }),
            stamp: Stamp {
                seq: u64::MAX,
                by: Fingerprint([9; 32]),
            },
        }));
        round_trip(&Input::Active(Activation {
            pc: Fingerprint([7; 32]),
            at: None,
            stamp: Stamp {
                seq: 1,
                by: Fingerprint([7; 32]),
            },
        }));
        round_trip(&Input::Leave);
        round_trip(&Input::Current(Activation {
            pc: Fingerprint([1; 32]),
            at: None,
            stamp: Stamp {
                seq: 3,
                by: Fingerprint([2; 32]),
            },
        }));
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
    fn stamps_order_by_count_then_by_sender() {
        let stamp = |seq, by| Stamp {
            seq,
            by: Fingerprint([by; 32]),
        };
        assert!(stamp(2, 0) > stamp(1, 9));
        assert!(stamp(1, 9) > stamp(1, 1));
        assert_eq!(stamp(3, 3).cmp(&stamp(3, 3)), core::cmp::Ordering::Equal);
    }

    #[test]
    fn a_truncated_input_message_is_refused() {
        let bytes = encode(&Input::Motion(PointerMotion {
            dx: 100_000,
            dy: -5,
        }))
        .expect("encodes");
        assert!(decode::<Input>(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn extended_keys_are_told_apart() {
        assert!(ScanCode(0xE01D).is_extended());
        assert!(!ScanCode(0x001D).is_extended());
        assert!(!ScanCode(0xE11D).is_extended());
    }
}
