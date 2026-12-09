//! What each event the tap sees is, and where it goes: to the local apps, to `jc-core`, or
//! both. Plain logic with no OS calls, so it is unit-tested on every OS.

use jc_core::msg::{
    Button, ButtonEvent, KeyEvent, PointerMotion, Position, Press, ScanCode, Wheel,
};
use jc_core::platform::CapturedEvent;

use crate::inject::events::{flag, kind};
use crate::keymap::{KeyCode, scan_code_of};

/// Core Graphics' event types the tap reads, beyond the mouse's in [`kind`].
pub mod tap_kind {
    /// `kCGEventKeyDown`.
    pub const KEY_DOWN: u32 = 10;
    /// `kCGEventKeyUp`.
    pub const KEY_UP: u32 = 11;
    /// `kCGEventFlagsChanged`: a modifier key went down or up.
    pub const FLAGS_CHANGED: u32 = 12;
    /// `kCGEventScrollWheel`.
    pub const SCROLL_WHEEL: u32 = 22;
}

/// Every event type the tap asks for, as a Core Graphics event mask.
pub const EVENT_MASK: u64 = {
    let kinds = [
        kind::LEFT_DOWN,
        kind::LEFT_UP,
        kind::RIGHT_DOWN,
        kind::RIGHT_UP,
        kind::MOVED,
        kind::LEFT_DRAGGED,
        kind::RIGHT_DRAGGED,
        kind::OTHER_DOWN,
        kind::OTHER_UP,
        kind::OTHER_DRAGGED,
        tap_kind::KEY_DOWN,
        tap_kind::KEY_UP,
        tap_kind::FLAGS_CHANGED,
        tap_kind::SCROLL_WHEEL,
    ];
    let mut mask = 0;
    let mut i = 0;
    while i < kinds.len() {
        mask |= 1 << kinds[i];
        i += 1;
    }
    mask
};

/// A notch of the wheel on the wire: Windows' `WHEEL_DELTA`.
const NOTCH: f64 = 120.0;

/// Pixels to a line of scrolling: Core Graphics' default, which a touchpad's pixel
/// scrolling is measured against.
const PIXELS_PER_LINE: f64 = 10.0;

/// One event from the tap, decoded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Raw {
    /// The pointer moved: where it is now in desktop pixels, and by how many pixels the
    /// mouse moved, which is what counts while the pointer is held still.
    Move {
        /// Where the pointer is.
        at: Position,
        /// How far the mouse moved, in pixels.
        by: (f64, f64),
    },
    /// A button went down or up.
    Button(ButtonEvent),
    /// The wheel turned.
    Wheel(Wheel),
    /// A key went down or up.
    Key(KeyEvent),
}

/// Whether an event of `kind` is the pointer moving, with or without a button held.
#[must_use]
pub const fn is_move(kind: u32) -> bool {
    matches!(
        kind,
        kind::MOVED | kind::LEFT_DRAGGED | kind::RIGHT_DRAGGED | kind::OTHER_DRAGGED
    )
}

/// The button event of a mouse event of `kind`, whose button number is `number`, or `None`
/// for any other event or a button the wire has no name for. macOS's back and forward are
/// buttons 3 and 4.
#[must_use]
pub fn button(kind: u32, number: i64) -> Option<ButtonEvent> {
    let (button, press) = match kind {
        kind::LEFT_DOWN => (Button::Left, Press::Down),
        kind::LEFT_UP => (Button::Left, Press::Up),
        kind::RIGHT_DOWN => (Button::Right, Press::Down),
        kind::RIGHT_UP => (Button::Right, Press::Up),
        kind::OTHER_DOWN | kind::OTHER_UP => {
            let button = match number {
                2 => Button::Middle,
                3 => Button::Back,
                4 => Button::Forward,
                _ => return None,
            };
            let press = if kind == kind::OTHER_DOWN {
                Press::Down
            } else {
                Press::Up
            };
            (button, press)
        }
        _ => return None,
    };
    Some(ButtonEvent { button, press })
}

/// The scan code of the virtual key code a key event carries, or `None` for one with no
/// scan code (Fn, and codes out of range).
fn scan_code(code: i64) -> Option<ScanCode> {
    scan_code_of(KeyCode::try_from(code).ok()?)
}

/// A key going down or up, from a key event's virtual key code. A key held down repeats as
/// more presses, as on Windows.
#[must_use]
pub fn key(code: i64, down: bool) -> Option<KeyEvent> {
    Some(KeyEvent {
        key: scan_code(code)?,
        press: if down { Press::Down } else { Press::Up },
    })
}

/// The modifier keys: each one's code, its own side's bit and the other side's.
const MODIFIERS: &[(KeyCode, u64, u64, u64)] = &[
    (0x38, flag::SHIFT, flag::LEFT_SHIFT, flag::RIGHT_SHIFT),
    (0x3C, flag::SHIFT, flag::RIGHT_SHIFT, flag::LEFT_SHIFT),
    (0x3B, flag::CONTROL, flag::LEFT_CONTROL, flag::RIGHT_CONTROL),
    (0x3E, flag::CONTROL, flag::RIGHT_CONTROL, flag::LEFT_CONTROL),
    (0x3A, flag::OPTION, flag::LEFT_OPTION, flag::RIGHT_OPTION),
    (0x3D, flag::OPTION, flag::RIGHT_OPTION, flag::LEFT_OPTION),
    (0x37, flag::COMMAND, flag::LEFT_COMMAND, flag::RIGHT_COMMAND),
    (0x36, flag::COMMAND, flag::RIGHT_COMMAND, flag::LEFT_COMMAND),
];

/// `kVK_CapsLock`.
const CAPS_LOCK: KeyCode = 0x39;

/// The key events of a flags-changed event for the key `code`, with the flags it carries.
///
/// A modifier is down while its side's bit is set. A keyboard that sets neither side's bit
/// is read by the modifier's own flag instead. Caps Lock sends one flags change for each
/// press, so it is a press and a release at once. Fn, and anything else, is nothing.
#[must_use]
pub fn flags_changed(code: i64, flags: u64) -> Vec<KeyEvent> {
    let Ok(code) = KeyCode::try_from(code) else {
        return Vec::new();
    };
    let Some(key) = scan_code_of(code) else {
        return Vec::new();
    };
    let event = |press| KeyEvent { key, press };
    if code == CAPS_LOCK {
        return vec![event(Press::Down), event(Press::Up)];
    }
    let Some(&(_, generic, own, other)) = MODIFIERS.iter().find(|m| m.0 == code) else {
        return Vec::new();
    };
    let down = if flags & (own | other) == 0 {
        flags & generic != 0
    } else {
        flags & own != 0
    };
    vec![event(if down { Press::Down } else { Press::Up })]
}

/// The wire's wheel turn for a scroll event, or `None` when it turns nothing.
///
/// A wheel mouse's turn is read in lines (`lines`, the fixed-point deltas, vertical then
/// horizontal), a line to a notch. A touchpad's continuous scrolling is read in pixels
/// (`pixels`), [`PIXELS_PER_LINE`] to a notch, as injection posts it. Core Graphics' axes
/// point the other way from the wire's horizontal one: positive scrolls left.
#[must_use]
pub fn wheel(continuous: bool, lines: (f64, f64), pixels: (f64, f64)) -> Option<Wheel> {
    let (vertical, horizontal) = if continuous {
        (
            pixels.0 * NOTCH / PIXELS_PER_LINE,
            pixels.1 * NOTCH / PIXELS_PER_LINE,
        )
    } else {
        (lines.0 * NOTCH, lines.1 * NOTCH)
    };
    let wheel = Wheel {
        dx: whole(-horizontal),
        dy: whole(vertical),
    };
    (wheel.dx != 0 || wheel.dy != 0).then_some(wheel)
}

/// `value` rounded to a whole number. A float to integer `as` saturates, and a turn of the
/// wheel is far inside `i32`.
fn whole(value: f64) -> i32 {
    if value.is_finite() {
        value.round() as i32
    } else {
        0
    }
}

/// What to do with one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// Whether the event reaches the local apps. When false, the tap swallows it.
    pub pass: bool,
    /// What to hand `jc-core`, if anything.
    pub report: Option<CapturedEvent>,
}

/// A key or button that is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Key(ScanCode),
    Button(Button),
}

/// Routes each event by whether input is swallowed, so that a key or button comes up where
/// it went down: one pressed locally and released while the pointer is away is released
/// locally, and one pressed while away and released after the pointer is back stays away.
/// No local app is ever left with a key or button held. The same rules as Windows'.
#[derive(Debug, Default)]
pub struct Router {
    /// Whether input is swallowed.
    swallowing: bool,
    /// The part of a pixel of motion not reported yet, while swallowing.
    rest: (f64, f64),
    /// Keys and buttons whose press reached the local apps and is not released yet.
    local: Vec<Held>,
    /// Keys and buttons whose press was swallowed and is not released yet.
    away: Vec<Held>,
}

impl Router {
    /// Swallows from now on, or stops.
    pub fn set_swallowing(&mut self, swallowing: bool) {
        if swallowing != self.swallowing {
            self.swallowing = swallowing;
            self.rest = (0.0, 0.0);
        }
    }

    /// Whether input is swallowed.
    #[must_use]
    pub const fn swallowing(&self) -> bool {
        self.swallowing
    }

    /// Decides where `raw` goes. An event software posted, ours or another program's,
    /// always reaches the local apps, and only its pointer position is reported, while
    /// input is local, as [`CapturedEvent::InjectedAt`], so it never crosses an edge.
    pub fn route(&mut self, raw: Raw, injected: bool) -> Verdict {
        let pass = |report| Verdict { pass: true, report };
        let swallow = |report| Verdict {
            pass: false,
            report,
        };
        if injected {
            return pass(match raw {
                Raw::Move { at, .. } if !self.swallowing => Some(CapturedEvent::InjectedAt(at)),
                _ => None,
            });
        }
        match raw {
            Raw::Move { at, .. } if !self.swallowing => pass(Some(CapturedEvent::PointerAt(at))),
            Raw::Move { by, .. } => {
                let x = self.rest.0 + by.0;
                let y = self.rest.1 + by.1;
                let (dx, dy) = (x.trunc(), y.trunc());
                self.rest = (x - dx, y - dy);
                let motion = PointerMotion {
                    dx: whole(dx),
                    dy: whole(dy),
                };
                swallow((motion.dx != 0 || motion.dy != 0).then_some(CapturedEvent::Motion(motion)))
            }
            Raw::Wheel(wheel) if !self.swallowing => pass(Some(CapturedEvent::Wheel(wheel))),
            Raw::Wheel(wheel) => swallow(Some(CapturedEvent::Wheel(wheel))),
            Raw::Button(event) => self.press(
                Held::Button(event.button),
                event.press,
                CapturedEvent::Button(event),
            ),
            Raw::Key(event) => {
                self.press(Held::Key(event.key), event.press, CapturedEvent::Key(event))
            }
        }
    }

    /// Routes a press or release. A key held down sends more presses as it repeats; they
    /// follow the first one.
    fn press(&mut self, held: Held, press: Press, report: CapturedEvent) -> Verdict {
        let away_now = self.swallowing;
        let was_local = self.local.contains(&held);
        let was_away = self.away.contains(&held);
        let to_local = if was_local {
            true
        } else if was_away {
            false
        } else {
            !away_now
        };
        let list = if to_local {
            &mut self.local
        } else {
            &mut self.away
        };
        match press {
            Press::Down if !list.contains(&held) => list.push(held),
            Press::Down => {}
            Press::Up => list.retain(|h| *h != held),
        }
        // Report what goes where the pointer is now, and a release here while away, as
        // Windows does: a press made just as the pointer crossed may have reached the peer
        // too, and without its release the peer holds it down.
        let release_here_while_away = away_now && to_local && press == Press::Up;
        let report = (to_local != away_now || release_here_while_away).then_some(report);
        Verdict {
            pass: to_local,
            report,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: ScanCode = ScanCode(0x001E);
    const LEFT_SHIFT: ScanCode = ScanCode(0x002A);
    const RIGHT_SHIFT: ScanCode = ScanCode(0x0036);

    fn passed(report: Option<CapturedEvent>) -> Verdict {
        Verdict { pass: true, report }
    }

    fn swallowed(report: Option<CapturedEvent>) -> Verdict {
        Verdict {
            pass: false,
            report,
        }
    }

    fn key_event(key: ScanCode, press: Press) -> KeyEvent {
        KeyEvent { key, press }
    }

    fn moved(x: i32, y: i32, by: (f64, f64)) -> Raw {
        Raw::Move {
            at: Position { x, y },
            by,
        }
    }

    fn left(press: Press) -> Raw {
        Raw::Button(ButtonEvent {
            button: Button::Left,
            press,
        })
    }

    #[test]
    fn the_mask_asks_for_every_input_event() {
        for kind in [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27] {
            assert_ne!(EVENT_MASK & (1 << kind), 0, "kind {kind}");
        }
        assert_eq!(EVENT_MASK.count_ones(), 14);
    }

    #[test]
    fn buttons_decode_by_type_and_number() {
        let b = |button, press| Some(ButtonEvent { button, press });
        assert_eq!(button(kind::LEFT_DOWN, 0), b(Button::Left, Press::Down));
        assert_eq!(button(kind::RIGHT_UP, 1), b(Button::Right, Press::Up));
        assert_eq!(button(kind::OTHER_DOWN, 2), b(Button::Middle, Press::Down));
        assert_eq!(button(kind::OTHER_UP, 3), b(Button::Back, Press::Up));
        assert_eq!(button(kind::OTHER_DOWN, 4), b(Button::Forward, Press::Down));
        assert_eq!(button(kind::OTHER_DOWN, 7), None);
        assert_eq!(button(kind::MOVED, 0), None);
    }

    #[test]
    fn moves_include_drags() {
        for kind in [
            kind::MOVED,
            kind::LEFT_DRAGGED,
            kind::RIGHT_DRAGGED,
            kind::OTHER_DRAGGED,
        ] {
            assert!(is_move(kind));
        }
        assert!(!is_move(kind::LEFT_DOWN));
    }

    #[test]
    fn keys_decode_to_scan_codes_and_fn_has_none() {
        assert_eq!(key(0x00, true), Some(key_event(A, Press::Down)));
        assert_eq!(key(0x00, false), Some(key_event(A, Press::Up)));
        assert_eq!(key(0x3F, true), None);
        assert_eq!(key(-1, true), None);
        assert_eq!(key(0x1_0000, true), None);
    }

    #[test]
    fn a_modifier_is_down_while_its_side_is_set() {
        let down = flag::SHIFT | flag::LEFT_SHIFT;
        assert_eq!(
            flags_changed(0x38, down),
            [key_event(LEFT_SHIFT, Press::Down)]
        );
        // The right Shift goes down while the left one is held.
        let both = down | flag::RIGHT_SHIFT;
        assert_eq!(
            flags_changed(0x3C, both),
            [key_event(RIGHT_SHIFT, Press::Down)]
        );
        // The left one comes up while the right one is still held.
        assert_eq!(
            flags_changed(0x38, flag::SHIFT | flag::RIGHT_SHIFT),
            [key_event(LEFT_SHIFT, Press::Up)]
        );
        assert_eq!(flags_changed(0x3C, 0), [key_event(RIGHT_SHIFT, Press::Up)]);
    }

    #[test]
    fn a_keyboard_without_side_bits_is_read_by_the_modifier_flag() {
        assert_eq!(
            flags_changed(0x38, flag::SHIFT),
            [key_event(LEFT_SHIFT, Press::Down)]
        );
        assert_eq!(flags_changed(0x38, 0), [key_event(LEFT_SHIFT, Press::Up)]);
    }

    #[test]
    fn caps_lock_is_a_press_and_a_release_and_fn_is_nothing() {
        let caps = ScanCode(0x003A);
        assert_eq!(
            flags_changed(0x39, flag::CAPS_LOCK),
            [key_event(caps, Press::Down), key_event(caps, Press::Up)]
        );
        assert!(flags_changed(0x3F, flag::FUNCTION).is_empty());
        assert!(flags_changed(0x00, 0).is_empty());
    }

    #[test]
    fn a_wheel_turns_by_lines_and_a_touchpad_by_pixels() {
        assert_eq!(
            wheel(false, (1.0, 0.0), (10.0, 0.0)),
            Some(Wheel { dx: 0, dy: 120 })
        );
        // Positive horizontal is left in Core Graphics, right on the wire.
        assert_eq!(
            wheel(false, (0.0, -2.0), (0.0, -20.0)),
            Some(Wheel { dx: 240, dy: 0 })
        );
        assert_eq!(
            wheel(true, (0.0, 0.0), (-5.0, 3.0)),
            Some(Wheel { dx: -36, dy: -60 })
        );
        assert_eq!(wheel(false, (0.0, 0.0), (0.0, 0.0)), None);
        assert_eq!(wheel(false, (f64::NAN, 0.0), (0.0, 0.0)), None);
    }

    #[test]
    fn local_input_reaches_local_apps_and_is_reported() {
        let mut router = Router::default();
        assert_eq!(
            router.route(moved(-5, 7, (1.0, 1.0)), false),
            passed(Some(CapturedEvent::PointerAt(Position { x: -5, y: 7 })))
        );
        let wheel = Wheel { dx: 0, dy: 120 };
        assert_eq!(
            router.route(Raw::Wheel(wheel), false),
            passed(Some(CapturedEvent::Wheel(wheel)))
        );
        let down = key_event(A, Press::Down);
        assert_eq!(
            router.route(Raw::Key(down), false),
            passed(Some(CapturedEvent::Key(down)))
        );
    }

    #[test]
    fn swallowed_motion_is_reported_in_whole_pixels_keeping_the_rest() {
        let mut router = Router::default();
        router.set_swallowing(true);
        let motion = |dx, dy| Some(CapturedEvent::Motion(PointerMotion { dx, dy }));
        assert_eq!(
            router.route(moved(0, 0, (3.0, -2.0)), false),
            swallowed(motion(3, -2))
        );
        assert_eq!(
            router.route(moved(0, 0, (0.5, 0.0)), false),
            swallowed(None)
        );
        assert_eq!(
            router.route(moved(0, 0, (0.5, 0.0)), false),
            swallowed(motion(1, 0))
        );
        let wheel = Wheel { dx: 0, dy: -120 };
        assert_eq!(
            router.route(Raw::Wheel(wheel), false),
            swallowed(Some(CapturedEvent::Wheel(wheel)))
        );
    }

    #[test]
    fn posted_events_pass_and_report_only_where_the_pointer_is() {
        let mut router = Router::default();
        assert_eq!(
            router.route(moved(4, 4, (1.0, 0.0)), true),
            passed(Some(CapturedEvent::InjectedAt(Position { x: 4, y: 4 })))
        );
        assert_eq!(router.route(left(Press::Down), true), passed(None));
        router.set_swallowing(true);
        assert_eq!(router.route(moved(4, 4, (1.0, 0.0)), true), passed(None));
    }

    #[test]
    fn a_key_comes_up_where_it_went_down() {
        let mut router = Router::default();
        let down = Raw::Key(key_event(A, Press::Down));
        let up = Raw::Key(key_event(A, Press::Up));
        // Down locally, up while away: released locally, and reported too.
        assert!(router.route(down, false).pass);
        router.set_swallowing(true);
        let verdict = router.route(up, false);
        assert!(verdict.pass);
        assert_eq!(
            verdict.report,
            Some(CapturedEvent::Key(key_event(A, Press::Up)))
        );
        // Down while away, up after coming back: swallowed here, and the peer's copy is
        // released when control leaves it (R-INPUT-001).
        assert_eq!(
            router.route(down, false),
            swallowed(Some(CapturedEvent::Key(key_event(A, Press::Down))))
        );
        router.set_swallowing(false);
        assert_eq!(router.route(up, false), swallowed(None));
    }

    #[test]
    fn a_repeating_key_follows_its_first_press() {
        let mut router = Router::default();
        router.set_swallowing(true);
        let down = Raw::Key(key_event(A, Press::Down));
        assert!(!router.route(down, false).pass);
        router.set_swallowing(false);
        assert!(!router.route(down, false).pass);
        assert!(!router.route(Raw::Key(key_event(A, Press::Up)), false).pass);
        assert!(router.route(down, false).pass);
    }

    #[test]
    fn a_button_pressed_locally_is_released_locally() {
        let mut router = Router::default();
        assert!(router.route(left(Press::Down), false).pass);
        router.set_swallowing(true);
        assert!(router.swallowing());
        assert!(router.route(left(Press::Up), false).pass);
        assert!(!router.route(left(Press::Down), false).pass);
    }
}
