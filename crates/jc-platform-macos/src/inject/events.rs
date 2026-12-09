//! The Core Graphics events a peer's input turns into, as plain data, so the mapping is
//! tested on every OS without posting anything.
//!
//! [`EventBuilder`] keeps what a Mac's own keyboard and mouse driver would: which modifiers
//! and buttons are down, how many clicks in a row a button has had, and the part of a
//! scroll too small to post yet. Each [`Posted`] carries the modifier flags that were down
//! when it happened, since events from a private event source don't pick them up from the
//! system.

use std::time::{Duration, Instant};

use jc_core::msg::{Button, ButtonEvent, KeyEvent, Press, Wheel};
use jc_core::platform::PlatformError;

use crate::keymap::{KeyCode, key_code_of};

/// A point on the global desktop in Core Graphics' points: top-left origin, y going down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// Points right of the main display's left edge.
    pub x: f64,
    /// Points below the main display's top edge.
    pub y: f64,
}

/// `CGEventType` values, as Core Graphics numbers them.
pub mod kind {
    /// `kCGEventLeftMouseDown`.
    pub const LEFT_DOWN: u32 = 1;
    /// `kCGEventLeftMouseUp`.
    pub const LEFT_UP: u32 = 2;
    /// `kCGEventRightMouseDown`.
    pub const RIGHT_DOWN: u32 = 3;
    /// `kCGEventRightMouseUp`.
    pub const RIGHT_UP: u32 = 4;
    /// `kCGEventMouseMoved`.
    pub const MOVED: u32 = 5;
    /// `kCGEventLeftMouseDragged`.
    pub const LEFT_DRAGGED: u32 = 6;
    /// `kCGEventRightMouseDragged`.
    pub const RIGHT_DRAGGED: u32 = 7;
    /// `kCGEventOtherMouseDown`.
    pub const OTHER_DOWN: u32 = 25;
    /// `kCGEventOtherMouseUp`.
    pub const OTHER_UP: u32 = 26;
    /// `kCGEventOtherMouseDragged`.
    pub const OTHER_DRAGGED: u32 = 27;
}

/// `CGEventFlags` bits, as Core Graphics numbers them. The device-dependent bits say which
/// of a left and right modifier is down (`NX_DEVICE*KEYMASK` in IOKit's `IOLLEvent.h`).
pub mod flag {
    /// `kCGEventFlagMaskNonCoalesced`: set on every event a real device sends.
    pub const NON_COALESCED: u64 = 0x0000_0100;
    /// `kCGEventFlagMaskAlphaShift`: Caps Lock is on.
    pub const CAPS_LOCK: u64 = 0x0001_0000;
    /// `kCGEventFlagMaskShift`.
    pub const SHIFT: u64 = 0x0002_0000;
    /// `kCGEventFlagMaskControl`.
    pub const CONTROL: u64 = 0x0004_0000;
    /// `kCGEventFlagMaskAlternate`: Option.
    pub const OPTION: u64 = 0x0008_0000;
    /// `kCGEventFlagMaskCommand`.
    pub const COMMAND: u64 = 0x0010_0000;
    /// `kCGEventFlagMaskNumericPad`: the key is on the keypad, or is an arrow.
    pub const NUMERIC_PAD: u64 = 0x0020_0000;
    /// `kCGEventFlagMaskSecondaryFn`: a function or navigation key.
    pub const FUNCTION: u64 = 0x0080_0000;

    /// `NX_DEVICELCTLKEYMASK`.
    pub const LEFT_CONTROL: u64 = 0x0000_0001;
    /// `NX_DEVICELSHIFTKEYMASK`.
    pub const LEFT_SHIFT: u64 = 0x0000_0002;
    /// `NX_DEVICERSHIFTKEYMASK`.
    pub const RIGHT_SHIFT: u64 = 0x0000_0004;
    /// `NX_DEVICELCMDKEYMASK`.
    pub const LEFT_COMMAND: u64 = 0x0000_0008;
    /// `NX_DEVICERCMDKEYMASK`.
    pub const RIGHT_COMMAND: u64 = 0x0000_0010;
    /// `NX_DEVICELALTKEYMASK`.
    pub const LEFT_OPTION: u64 = 0x0000_0020;
    /// `NX_DEVICERALTKEYMASK`.
    pub const RIGHT_OPTION: u64 = 0x0000_0040;
    /// `NX_DEVICERCTLKEYMASK`.
    pub const RIGHT_CONTROL: u64 = 0x0000_2000;
}

/// How a scroll is measured, as `CGScrollEventUnit` numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollUnit {
    /// `kCGScrollEventUnitPixel`.
    Pixel = 0,
    /// `kCGScrollEventUnitLine`.
    Line = 1,
}

/// One event to post.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Posted {
    /// A mouse event: `CGEventCreateMouseEvent`.
    Mouse {
        /// Its `CGEventType`, from [`kind`].
        kind: u32,
        /// Where the pointer is, or goes.
        at: Point,
        /// The button's number: 0 left, 1 right, 2 middle, 3 back, 4 forward.
        button: u32,
        /// `kCGMouseEventClickState`: 1 for a click, 2 for the second of a double click,
        /// and so on; 0 for a move.
        clicks: i64,
        /// `kCGMouseEventDeltaX` and `DeltaY`: how far the pointer moved, in points.
        delta: (i64, i64),
        /// The modifier flags.
        flags: u64,
    },
    /// A key: `CGEventCreateKeyboardEvent`.
    Key {
        /// The virtual key code.
        code: KeyCode,
        /// Whether it went down.
        down: bool,
        /// Whether it is a modifier, posted as `kCGEventFlagsChanged`.
        modifier: bool,
        /// `kCGKeyboardEventAutorepeat`: a held key repeating.
        repeat: bool,
        /// The modifier flags once this key has changed them, with the key's own
        /// keypad and function bits.
        flags: u64,
    },
    /// A scroll: `CGEventCreateScrollWheelEvent2`.
    Scroll {
        /// Lines or pixels.
        unit: ScrollUnit,
        /// Axis 1: positive scrolls up.
        vertical: i32,
        /// Axis 2: positive scrolls left.
        horizontal: i32,
        /// The modifier flags.
        flags: u64,
    },
}

/// A notch of the wheel on the wire: Windows' `WHEEL_DELTA`.
const NOTCH: i32 = 120;

/// The longest gap between two presses of a button that still counts them as one double
/// click: macOS's default double-click speed.
pub const DOUBLE_CLICK: Duration = Duration::from_millis(500);

/// How far, in points, the pointer may move between two presses that count as one double
/// click.
pub const CLICK_SLOP: f64 = 4.0;

/// The modifier keys, with the flag each sets and the bit that says which side.
const MODIFIERS: &[(KeyCode, u64, u64)] = &[
    (0x38, flag::SHIFT, flag::LEFT_SHIFT),
    (0x3C, flag::SHIFT, flag::RIGHT_SHIFT),
    (0x3B, flag::CONTROL, flag::LEFT_CONTROL),
    (0x3E, flag::CONTROL, flag::RIGHT_CONTROL),
    (0x3A, flag::OPTION, flag::LEFT_OPTION),
    (0x3D, flag::OPTION, flag::RIGHT_OPTION),
    (0x37, flag::COMMAND, flag::LEFT_COMMAND),
    (0x36, flag::COMMAND, flag::RIGHT_COMMAND),
];

/// `kVK_CapsLock`.
const CAPS_LOCK: KeyCode = 0x39;

/// The keypad's keys: `kVK_ANSI_Keypad*` and `kVK_JIS_KeypadComma`.
const KEYPAD: &[KeyCode] = &[
    0x41, 0x43, 0x45, 0x47, 0x4B, 0x4C, 0x4E, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
    0x5B, 0x5C, 0x5F,
];

/// The arrows, which a Mac keyboard reports as keypad and function keys at once.
const ARROWS: &[KeyCode] = &[0x7B, 0x7C, 0x7D, 0x7E];

/// F1 to F20, Help, Home, End, Page Up, Page Down and Forward Delete, which a Mac keyboard
/// reports with the function flag.
const FUNCTION_KEYS: &[KeyCode] = &[
    0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A,
    0x40, 0x4F, 0x50, 0x5A, 0x72, 0x73, 0x77, 0x74, 0x79, 0x75,
];

/// The flags a key carries for what kind of key it is.
fn key_class(code: KeyCode) -> u64 {
    if ARROWS.contains(&code) {
        flag::NUMERIC_PAD | flag::FUNCTION
    } else if KEYPAD.contains(&code) {
        flag::NUMERIC_PAD
    } else if FUNCTION_KEYS.contains(&code) {
        flag::FUNCTION
    } else {
        0
    }
}

/// The last press of a button, to count clicks in a row.
#[derive(Debug, Clone, Copy)]
struct LastPress {
    button: Button,
    when: Instant,
    at: Point,
    clicks: i64,
}

/// Turns a peer's input into [`Posted`] events, keeping the state a Mac's own driver keeps.
#[derive(Debug, Default, Clone)]
pub struct EventBuilder {
    /// The device bits of the modifiers held down.
    modifiers: u64,
    /// Whether Caps Lock is on.
    caps_lock: bool,
    /// The other keys held down, so a second `Down` is posted as a repeat.
    keys: Vec<KeyCode>,
    /// The buttons held down, each with the click count its press had.
    buttons: Vec<(Button, i64)>,
    /// The last button press.
    last_press: Option<LastPress>,
    /// The wheel's turn not yet posted, in 120ths of a pixel scroll: `(dx, dy)`.
    wheel_rest: (i32, i32),
}

impl EventBuilder {
    /// A builder with nothing held.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds an event with `build` and posts it with `post`. If posting fails, the builder
    /// goes back to how it was, so a press the OS refused, such as one made without the
    /// Accessibility permission, isn't held here. `HeldInput` doesn't hold it either, and
    /// a modifier held only here would stay in every later event's flags.
    ///
    /// # Errors
    /// What `build` or `post` returned.
    pub fn post_with(
        &mut self,
        build: impl FnOnce(&mut Self) -> Result<Option<Posted>, PlatformError>,
        post: impl FnOnce(&Posted) -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let before = self.clone();
        let result = build(self).and_then(|posted| posted.as_ref().map_or(Ok(()), post));
        if result.is_err() {
            *self = before;
        }
        result
    }

    /// The modifier flags held down now, as every event carries them.
    #[must_use]
    pub fn flags(&self) -> u64 {
        let mut flags = flag::NON_COALESCED | self.modifiers;
        for &(_, mask, bit) in MODIFIERS {
            if self.modifiers & bit != 0 {
                flags |= mask;
            }
        }
        if self.caps_lock {
            flags |= flag::CAPS_LOCK;
        }
        flags
    }

    /// The pointer moving from `from` to `to`: a drag while a button is held.
    #[must_use]
    pub fn pointer_moved(&self, from: Point, to: Point) -> Posted {
        let (kind, button, clicks) = match self.dragging() {
            Some((Button::Left, clicks)) => (kind::LEFT_DRAGGED, 0, clicks),
            Some((Button::Right, clicks)) => (kind::RIGHT_DRAGGED, 1, clicks),
            Some((other, clicks)) => (kind::OTHER_DRAGGED, button_number(other), clicks),
            None => (kind::MOVED, 0, 0),
        };
        Posted::Mouse {
            kind,
            at: to,
            button,
            clicks,
            delta: (whole(to.x - from.x), whole(to.y - from.y)),
            flags: self.flags(),
        }
    }

    /// The button a move drags with, and its click count: left before right before the
    /// rest, as macOS picks.
    fn dragging(&self) -> Option<(Button, i64)> {
        let held = |b: Button| self.buttons.iter().find(|(h, _)| *h == b).copied();
        held(Button::Left)
            .or_else(|| held(Button::Right))
            .or_else(|| {
                self.buttons
                    .iter()
                    .min_by_key(|(b, _)| button_number(*b))
                    .copied()
            })
    }

    /// A button pressed or released at `at`, the pointer's place, at `now`.
    ///
    /// A press of the same button within [`DOUBLE_CLICK`] of the last one, and within
    /// [`CLICK_SLOP`] of where it was, counts one more click in a row; its release carries
    /// the same count, so apps see double and triple clicks.
    pub fn button(&mut self, event: ButtonEvent, at: Point, now: Instant) -> Posted {
        let clicks = match event.press {
            Press::Down => {
                let clicks = match self.last_press {
                    Some(last)
                        if last.button == event.button
                            && now.saturating_duration_since(last.when) <= DOUBLE_CLICK
                            && distance(last.at, at) <= CLICK_SLOP =>
                    {
                        last.clicks + 1
                    }
                    _ => 1,
                };
                self.last_press = Some(LastPress {
                    button: event.button,
                    when: now,
                    at,
                    clicks,
                });
                self.buttons.retain(|(b, _)| *b != event.button);
                self.buttons.push((event.button, clicks));
                clicks
            }
            Press::Up => {
                let clicks = self
                    .buttons
                    .iter()
                    .find(|(b, _)| *b == event.button)
                    .map_or(1, |(_, clicks)| *clicks);
                self.buttons.retain(|(b, _)| *b != event.button);
                clicks
            }
        };
        let down = event.press == Press::Down;
        let kind = match (event.button, down) {
            (Button::Left, true) => kind::LEFT_DOWN,
            (Button::Left, false) => kind::LEFT_UP,
            (Button::Right, true) => kind::RIGHT_DOWN,
            (Button::Right, false) => kind::RIGHT_UP,
            (_, true) => kind::OTHER_DOWN,
            (_, false) => kind::OTHER_UP,
        };
        Posted::Mouse {
            kind,
            at,
            button: button_number(event.button),
            clicks,
            delta: (0, 0),
            flags: self.flags(),
        }
    }

    /// A key pressed or released, or `None` for a modifier pressed again while held, which
    /// changes nothing.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] for a key macOS has no code for.
    pub fn key(&mut self, event: KeyEvent) -> Result<Option<Posted>, PlatformError> {
        let code = key_code_of(event.key).ok_or(PlatformError::Unsupported(
            "a key macOS has no key code for",
        ))?;
        let down = event.press == Press::Down;
        if code == CAPS_LOCK {
            // Caps Lock turns on with one press and off with the next; its release changes
            // nothing, but is posted so the key comes up.
            if down {
                self.caps_lock = !self.caps_lock;
            }
            return Ok(Some(self.modifier(code, down)));
        }
        if let Some(&(_, _, bit)) = MODIFIERS.iter().find(|(c, _, _)| *c == code) {
            let held = self.modifiers & bit != 0;
            if down && held {
                return Ok(None);
            }
            if down {
                self.modifiers |= bit;
            } else {
                self.modifiers &= !bit;
            }
            return Ok(Some(self.modifier(code, down)));
        }
        let repeat = if down {
            let held = self.keys.contains(&code);
            if !held {
                self.keys.push(code);
            }
            held
        } else {
            self.keys.retain(|k| *k != code);
            false
        };
        Ok(Some(Posted::Key {
            code,
            down,
            modifier: false,
            repeat,
            flags: self.flags() | key_class(code),
        }))
    }

    /// A modifier's event, once the flags have changed.
    fn modifier(&self, code: KeyCode, down: bool) -> Posted {
        Posted::Key {
            code,
            down,
            modifier: true,
            repeat: false,
            flags: self.flags(),
        }
    }

    /// A turn of the wheel, or `None` when it is too small to post yet.
    ///
    /// Whole notches go as lines, a notch to a line, as a Mac's own wheel mouse sends them,
    /// so macOS scrolls them as it scrolls its own. A turn in parts of a notch, from a
    /// high-resolution wheel or a touchpad, goes as pixels, `pixels_per_line` to a notch,
    /// and what is left under a pixel waits for the next turn. Core Graphics' axes point
    /// the other way from the wire's horizontal one: positive scrolls left.
    pub fn wheel(&mut self, wheel: Wheel, pixels_per_line: f64) -> Option<Posted> {
        let flags = self.flags();
        if wheel.dx % NOTCH == 0 && wheel.dy % NOTCH == 0 {
            return (wheel.dx != 0 || wheel.dy != 0).then_some(Posted::Scroll {
                unit: ScrollUnit::Line,
                vertical: wheel.dy / NOTCH,
                horizontal: -(wheel.dx / NOTCH),
                flags,
            });
        }
        let per_line = per_line(pixels_per_line);
        let (rest_x, rest_y) = self.wheel_rest;
        let total_x = rest_x.saturating_add(wheel.dx.saturating_mul(per_line));
        let total_y = rest_y.saturating_add(wheel.dy.saturating_mul(per_line));
        self.wheel_rest = (total_x % NOTCH, total_y % NOTCH);
        let (dx, dy) = (total_x / NOTCH, total_y / NOTCH);
        (dx != 0 || dy != 0).then_some(Posted::Scroll {
            unit: ScrollUnit::Pixel,
            vertical: dy,
            horizontal: -dx,
            flags,
        })
    }
}

/// The button's number in Core Graphics: macOS's back and forward are buttons 3 and 4.
const fn button_number(button: Button) -> u32 {
    match button {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    }
}

/// Whole pixels to a line, at least 1. Core Graphics' default is 10.
fn per_line(pixels_per_line: f64) -> i32 {
    if pixels_per_line.is_finite() && pixels_per_line >= 1.0 {
        // In range: checked above and below a value no display reaches.
        pixels_per_line.min(1000.0).round() as i32
    } else {
        1
    }
}

/// `value` rounded to a whole number. A float to integer `as` saturates, and a pointer's
/// movement is far inside `i64`.
fn whole(value: f64) -> i64 {
    value.round() as i64
}

/// The distance between two points.
fn distance(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

#[cfg(test)]
mod tests {
    use jc_core::msg::ScanCode;

    use super::*;

    const ORIGIN: Point = Point { x: 0.0, y: 0.0 };
    const SHIFT: ScanCode = ScanCode(0x002A);
    const RIGHT_SHIFT: ScanCode = ScanCode(0x0036);
    const WINDOWS: ScanCode = ScanCode(0xE05B);
    const RIGHT_CTRL: ScanCode = ScanCode(0xE01D);
    const A: ScanCode = ScanCode(0x001E);
    const CAPS: ScanCode = ScanCode(0x003A);

    fn key(b: &mut EventBuilder, key: ScanCode, press: Press) -> Option<Posted> {
        b.key(KeyEvent { key, press }).expect("a mapped key")
    }

    fn key_flags(posted: Option<Posted>) -> (bool, bool, u64) {
        match posted {
            Some(Posted::Key {
                modifier,
                repeat,
                flags,
                ..
            }) => (modifier, repeat, flags),
            other => panic!("not a key: {other:?}"),
        }
    }

    fn mouse(posted: Posted) -> (u32, u32, i64, u64) {
        match posted {
            Posted::Mouse {
                kind,
                button,
                clicks,
                flags,
                ..
            } => (kind, button, clicks, flags),
            other => panic!("not the mouse: {other:?}"),
        }
    }

    fn press(
        b: &mut EventBuilder,
        button: Button,
        press: Press,
        at: Point,
        now: Instant,
    ) -> Posted {
        b.button(ButtonEvent { button, press }, at, now)
    }

    #[test]
    fn a_modifier_is_a_flags_change_carrying_its_side() {
        let mut b = EventBuilder::new();
        assert_eq!(
            key_flags(key(&mut b, SHIFT, Press::Down)),
            (
                true,
                false,
                flag::NON_COALESCED | flag::SHIFT | flag::LEFT_SHIFT
            )
        );
        assert_eq!(
            key_flags(key(&mut b, RIGHT_SHIFT, Press::Down)),
            (
                true,
                false,
                flag::NON_COALESCED | flag::SHIFT | flag::LEFT_SHIFT | flag::RIGHT_SHIFT
            )
        );
        // Shift stays on while the right one is still down.
        assert_eq!(
            key_flags(key(&mut b, SHIFT, Press::Up)),
            (
                true,
                false,
                flag::NON_COALESCED | flag::SHIFT | flag::RIGHT_SHIFT
            )
        );
        assert_eq!(
            key_flags(key(&mut b, RIGHT_SHIFT, Press::Up)),
            (true, false, flag::NON_COALESCED)
        );
    }

    #[test]
    fn a_held_modifier_repeating_posts_nothing() {
        let mut b = EventBuilder::new();
        assert!(key(&mut b, WINDOWS, Press::Down).is_some());
        assert_eq!(key(&mut b, WINDOWS, Press::Down), None);
        assert!(key(&mut b, WINDOWS, Press::Up).is_some());
    }

    #[test]
    fn keys_carry_the_modifiers_held_and_repeat_while_held() {
        let mut b = EventBuilder::new();
        key(&mut b, WINDOWS, Press::Down);
        key(&mut b, RIGHT_CTRL, Press::Down);
        let held = flag::NON_COALESCED
            | flag::COMMAND
            | flag::LEFT_COMMAND
            | flag::CONTROL
            | flag::RIGHT_CONTROL;
        assert_eq!(key_flags(key(&mut b, A, Press::Down)), (false, false, held));
        assert_eq!(key_flags(key(&mut b, A, Press::Down)), (false, true, held));
        assert_eq!(key_flags(key(&mut b, A, Press::Up)), (false, false, held));
        key(&mut b, WINDOWS, Press::Up);
        key(&mut b, RIGHT_CTRL, Press::Up);
        assert_eq!(
            key_flags(key(&mut b, A, Press::Down)),
            (false, false, flag::NON_COALESCED)
        );
    }

    #[test]
    fn caps_lock_toggles_on_each_press() {
        let mut b = EventBuilder::new();
        key(&mut b, CAPS, Press::Down);
        assert_eq!(b.flags(), flag::NON_COALESCED | flag::CAPS_LOCK);
        key(&mut b, CAPS, Press::Up);
        assert_eq!(b.flags(), flag::NON_COALESCED | flag::CAPS_LOCK);
        key(&mut b, CAPS, Press::Down);
        key(&mut b, CAPS, Press::Up);
        assert_eq!(b.flags(), flag::NON_COALESCED);
    }

    #[test]
    fn keypad_arrow_and_function_keys_carry_their_class() {
        let mut b = EventBuilder::new();
        let class = |b: &mut EventBuilder, code| key_flags(key(b, ScanCode(code), Press::Down)).2;
        assert_eq!(
            class(&mut b, 0x004F),
            flag::NON_COALESCED | flag::NUMERIC_PAD
        ); // keypad 1
        assert_eq!(
            class(&mut b, 0xE048),
            flag::NON_COALESCED | flag::NUMERIC_PAD | flag::FUNCTION
        ); // Up
        assert_eq!(class(&mut b, 0x003B), flag::NON_COALESCED | flag::FUNCTION); // F1
        assert_eq!(class(&mut b, 0xE053), flag::NON_COALESCED | flag::FUNCTION); // Delete
        assert_eq!(class(&mut b, 0x0010), flag::NON_COALESCED); // Q
    }

    #[test]
    fn a_key_with_no_mac_code_is_unsupported() {
        let mut b = EventBuilder::new();
        assert!(matches!(
            b.key(KeyEvent {
                key: ScanCode(0x00FF),
                press: Press::Down
            }),
            Err(PlatformError::Unsupported(_))
        ));
    }

    #[test]
    fn modifier_keys_released_on_leave_clear_their_flags() {
        // HeldInput releases what a peer left held in reverse order (R-INPUT-001); each
        // release must take its flag away, or the Mac keeps typing shortcuts.
        let mut b = EventBuilder::new();
        for code in [
            SHIFT,
            WINDOWS,
            RIGHT_CTRL,
            ScanCode(0x0038),
            ScanCode(0xE038),
        ] {
            key(&mut b, code, Press::Down);
        }
        for code in [
            ScanCode(0xE038),
            ScanCode(0x0038),
            RIGHT_CTRL,
            WINDOWS,
            SHIFT,
        ] {
            key(&mut b, code, Press::Up);
        }
        assert_eq!(b.flags(), flag::NON_COALESCED);
    }

    #[test]
    fn a_refused_post_leaves_nothing_held() {
        let mut b = EventBuilder::new();
        let denied = |_: &Posted| Err(PlatformError::Denied("no Accessibility"));
        let shift = |b: &mut EventBuilder| {
            b.key(KeyEvent {
                key: SHIFT,
                press: Press::Down,
            })
        };
        assert!(b.post_with(shift, denied).is_err());
        assert_eq!(b.flags(), flag::NON_COALESCED);
        let now = Instant::now();
        let click =
            |b: &mut EventBuilder| Ok(Some(press(b, Button::Left, Press::Down, ORIGIN, now)));
        assert!(b.post_with(click, denied).is_err());
        assert_eq!(
            b.pointer_moved(ORIGIN, ORIGIN),
            EventBuilder::new().pointer_moved(ORIGIN, ORIGIN)
        );

        // Once posting works, the same presses are held.
        assert!(b.post_with(shift, |_| Ok(())).is_ok());
        assert_eq!(
            b.flags(),
            flag::NON_COALESCED | flag::SHIFT | flag::LEFT_SHIFT
        );
        assert!(b.post_with(click, |_| Ok(())).is_ok());
        assert!(matches!(
            b.pointer_moved(ORIGIN, ORIGIN),
            Posted::Mouse {
                kind: kind::LEFT_DRAGGED,
                clicks: 1,
                ..
            }
        ));
    }

    #[test]
    fn each_button_has_its_own_events_and_number() {
        let mut b = EventBuilder::new();
        let now = Instant::now();
        let cases = [
            (Button::Left, kind::LEFT_DOWN, kind::LEFT_UP, 0),
            (Button::Right, kind::RIGHT_DOWN, kind::RIGHT_UP, 1),
            (Button::Middle, kind::OTHER_DOWN, kind::OTHER_UP, 2),
            (Button::Back, kind::OTHER_DOWN, kind::OTHER_UP, 3),
            (Button::Forward, kind::OTHER_DOWN, kind::OTHER_UP, 4),
        ];
        for (button, down, up, number) in cases {
            let at = Point {
                x: f64::from(number) * 100.0,
                y: 0.0,
            };
            assert_eq!(
                mouse(press(&mut b, button, Press::Down, at, now)),
                (down, number, 1, flag::NON_COALESCED),
                "{button:?}"
            );
            assert_eq!(
                mouse(press(&mut b, button, Press::Up, at, now)),
                (up, number, 1, flag::NON_COALESCED),
                "{button:?}"
            );
        }
    }

    #[test]
    fn quick_presses_in_place_count_double_and_triple_clicks() {
        let mut b = EventBuilder::new();
        let start = Instant::now();
        let step = Duration::from_millis(150);
        for (n, expected) in [1, 2, 3, 4].into_iter().enumerate() {
            let now = start + step * u32::try_from(n).expect("small");
            let at = Point {
                x: 1.0 * n as f64,
                y: 0.0,
            };
            assert_eq!(
                mouse(press(&mut b, Button::Left, Press::Down, at, now)).2,
                expected
            );
            assert_eq!(
                mouse(press(&mut b, Button::Left, Press::Up, at, now)).2,
                expected
            );
        }
    }

    #[test]
    fn a_slow_far_or_other_press_starts_a_new_count() {
        let mut b = EventBuilder::new();
        let now = Instant::now();
        let clicks = |b: &mut EventBuilder, button, at, now| {
            let n = mouse(press(b, button, Press::Down, at, now)).2;
            press(b, button, Press::Up, at, now);
            n
        };
        assert_eq!(clicks(&mut b, Button::Left, ORIGIN, now), 1);
        let late = now + DOUBLE_CLICK + Duration::from_millis(1);
        assert_eq!(clicks(&mut b, Button::Left, ORIGIN, late), 1);
        let far = Point { x: 10.0, y: 0.0 };
        assert_eq!(clicks(&mut b, Button::Left, far, late), 1);
        assert_eq!(clicks(&mut b, Button::Right, far, late), 1);
        assert_eq!(clicks(&mut b, Button::Left, far, late), 1);
    }

    #[test]
    fn a_release_with_no_press_is_a_single_click() {
        let mut b = EventBuilder::new();
        assert_eq!(
            mouse(press(
                &mut b,
                Button::Right,
                Press::Up,
                ORIGIN,
                Instant::now()
            )),
            (kind::RIGHT_UP, 1, 1, flag::NON_COALESCED)
        );
    }

    #[test]
    fn shift_click_carries_shift() {
        let mut b = EventBuilder::new();
        key(&mut b, SHIFT, Press::Down);
        let flags = mouse(press(
            &mut b,
            Button::Left,
            Press::Down,
            ORIGIN,
            Instant::now(),
        ))
        .3;
        assert_eq!(flags, flag::NON_COALESCED | flag::SHIFT | flag::LEFT_SHIFT);
    }

    #[test]
    fn moving_with_a_button_held_drags_with_it() {
        let mut b = EventBuilder::new();
        let now = Instant::now();
        let to = Point { x: 3.4, y: -2.6 };
        let moved = |b: &EventBuilder| match b.pointer_moved(ORIGIN, to) {
            Posted::Mouse {
                kind,
                button,
                clicks,
                delta,
                at,
                ..
            } => {
                assert_eq!(at, to);
                assert_eq!(delta, (3, -3));
                (kind, button, clicks)
            }
            other => panic!("not the mouse: {other:?}"),
        };
        assert_eq!(moved(&b), (kind::MOVED, 0, 0));
        press(&mut b, Button::Back, Press::Down, ORIGIN, now);
        assert_eq!(moved(&b), (kind::OTHER_DRAGGED, 3, 1));
        press(&mut b, Button::Middle, Press::Down, ORIGIN, now);
        assert_eq!(moved(&b), (kind::OTHER_DRAGGED, 2, 1));
        press(&mut b, Button::Right, Press::Down, ORIGIN, now);
        assert_eq!(moved(&b), (kind::RIGHT_DRAGGED, 1, 1));
        press(&mut b, Button::Left, Press::Down, ORIGIN, now);
        press(&mut b, Button::Left, Press::Up, ORIGIN, now);
        press(&mut b, Button::Left, Press::Down, ORIGIN, now);
        assert_eq!(moved(&b), (kind::LEFT_DRAGGED, 0, 2));
        for button in [Button::Left, Button::Right, Button::Middle, Button::Back] {
            press(&mut b, button, Press::Up, ORIGIN, now);
        }
        assert_eq!(moved(&b), (kind::MOVED, 0, 0));
    }

    fn scroll(posted: Option<Posted>) -> Option<(ScrollUnit, i32, i32)> {
        posted.map(|p| match p {
            Posted::Scroll {
                unit,
                vertical,
                horizontal,
                ..
            } => (unit, vertical, horizontal),
            other => panic!("not a scroll: {other:?}"),
        })
    }

    #[test]
    fn whole_notches_scroll_by_lines_up_and_right() {
        let mut b = EventBuilder::new();
        let mut wheel = |dx, dy| scroll(b.wheel(Wheel { dx, dy }, 10.0));
        assert_eq!(wheel(0, 0), None);
        assert_eq!(wheel(0, 120), Some((ScrollUnit::Line, 1, 0)));
        assert_eq!(wheel(0, -360), Some((ScrollUnit::Line, -3, 0)));
        // Right on the wire is negative on Core Graphics' second axis.
        assert_eq!(wheel(240, 0), Some((ScrollUnit::Line, 0, -2)));
        assert_eq!(wheel(-120, 120), Some((ScrollUnit::Line, 1, 1)));
    }

    #[test]
    fn parts_of_a_notch_scroll_by_pixels_and_add_up() {
        let mut b = EventBuilder::new();
        let mut wheel = |dx, dy| scroll(b.wheel(Wheel { dx, dy }, 10.0));
        // 30/120 of a 10-pixel line: 2.5 pixels.
        assert_eq!(wheel(0, 30), Some((ScrollUnit::Pixel, 2, 0)));
        assert_eq!(wheel(0, 30), Some((ScrollUnit::Pixel, 3, 0)));
        assert_eq!(wheel(0, 6), None);
        assert_eq!(wheel(0, 6), Some((ScrollUnit::Pixel, 1, 0)));
        assert_eq!(wheel(-60, 0), Some((ScrollUnit::Pixel, 0, 5)));
    }

    #[test]
    fn pixels_per_line_is_whole_and_at_least_one() {
        assert_eq!(per_line(10.0), 10);
        assert_eq!(per_line(12.6), 13);
        assert_eq!(per_line(0.2), 1);
        assert_eq!(per_line(f64::NAN), 1);
        assert_eq!(per_line(1e12), 1000);
    }

    #[test]
    fn scrolls_carry_the_modifiers_held() {
        let mut b = EventBuilder::new();
        key(&mut b, WINDOWS, Press::Down);
        match b.wheel(Wheel { dx: 0, dy: 120 }, 10.0) {
            Some(Posted::Scroll { flags, .. }) => {
                assert_eq!(
                    flags,
                    flag::NON_COALESCED | flag::COMMAND | flag::LEFT_COMMAND
                );
            }
            other => panic!("not a scroll: {other:?}"),
        }
    }
}
