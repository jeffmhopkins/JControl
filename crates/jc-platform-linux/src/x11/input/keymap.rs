//! Keys and buttons between the wire's names and X11's numbers.
//!
//! A key travels as its PC/AT scan code ([`ScanCode`]). An X server driven by evdev or
//! libinput numbers a key by its evdev key code plus 8, so the mapping goes through the evdev
//! code. For the main block, `1` (Esc) to `0x53` (keypad `.`) and F11 and F12, the scan code and
//! the evdev code are the same number; the table below covers the `E0` keys and the rest.

use jc_proto::msg::{Button, ScanCode};

/// X11 numbers a key by its evdev key code plus this.
const EVDEV_OFFSET: u16 = 8;

/// Scan codes outside the range where scan code and evdev code are equal, with their evdev
/// codes (`linux/input-event-codes.h`).
const TABLE: &[(u16, u16)] = &[
    (0x0059, 117), // keypad =
    (0x0064, 183), // F13
    (0x0065, 184), // F14
    (0x0066, 185), // F15
    (0x0067, 186), // F16
    (0x0068, 187), // F17
    (0x0069, 188), // F18
    (0x006A, 189), // F19
    (0x006B, 190), // F20
    (0x006C, 191), // F21
    (0x006D, 192), // F22
    (0x006E, 193), // F23
    (0x0070, 93),  // katakana/hiragana
    (0x0073, 89),  // ro
    (0x0076, 194), // F24
    (0x0079, 92),  // henkan
    (0x007B, 94),  // muhenkan
    (0x007D, 124), // yen
    (0xE010, 165), // previous track
    (0xE019, 163), // next track
    (0xE01C, 96),  // keypad Enter
    (0xE01D, 97),  // right Ctrl
    (0xE020, 113), // mute
    (0xE021, 140), // calculator
    (0xE022, 164), // play/pause
    (0xE024, 166), // stop
    (0xE02E, 114), // volume down
    (0xE030, 115), // volume up
    (0xE032, 172), // browser home
    (0xE035, 98),  // keypad /
    (0xE037, 99),  // Print Screen
    (0xE038, 100), // right Alt
    (0xE047, 102), // Home
    (0xE048, 103), // Up
    (0xE049, 104), // Page Up
    (0xE04B, 105), // Left
    (0xE04D, 106), // Right
    (0xE04F, 107), // End
    (0xE050, 108), // Down
    (0xE051, 109), // Page Down
    (0xE052, 110), // Insert
    (0xE053, 111), // Delete
    (0xE05B, 125), // left Super
    (0xE05C, 126), // right Super
    (0xE05D, 127), // Menu
    (0xE05E, 116), // power
    (0xE05F, 142), // sleep
    (0xE063, 143), // wake
    (0xE065, 217), // browser search
    (0xE066, 156), // browser favourites
    (0xE067, 173), // browser refresh
    (0xE068, 128), // browser stop
    (0xE069, 159), // browser forward
    (0xE06A, 158), // browser back
    (0xE06B, 157), // my computer
    (0xE06C, 155), // mail
    (0xE11D, 119), // Pause
];

/// Whether the scan code and the evdev code of this key are the same number.
const fn is_same_number(code: u16) -> bool {
    matches!(code, 0x01..=0x53 | 0x56..=0x58)
}

/// The evdev key code of `key`, or `None` for a key this table doesn't know.
fn evdev_of(key: ScanCode) -> Option<u16> {
    if is_same_number(key.0) {
        return Some(key.0);
    }
    TABLE
        .iter()
        .find(|(scan, _)| *scan == key.0)
        .map(|(_, evdev)| *evdev)
}

/// The scan code of the evdev key `evdev`, or `None` for a key this table doesn't know.
fn scan_of(evdev: u16) -> Option<ScanCode> {
    if is_same_number(evdev) {
        return Some(ScanCode(evdev));
    }
    TABLE
        .iter()
        .find(|(_, code)| *code == evdev)
        .map(|(scan, _)| ScanCode(*scan))
}

/// The X11 key code of `key`, or `None` for a key with no X11 key code here.
pub(crate) fn keycode_of(key: ScanCode) -> Option<u8> {
    evdev_of(key).and_then(|evdev| u8::try_from(evdev + EVDEV_OFFSET).ok())
}

/// The scan code of the X11 key code `keycode`, or `None` for a key with no scan code.
pub(crate) fn scan_code_of(keycode: u32) -> Option<ScanCode> {
    let evdev = keycode.checked_sub(u32::from(EVDEV_OFFSET))?;
    scan_of(u16::try_from(evdev).ok()?)
}

/// What an X11 pointer button number means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XButton {
    /// A real button.
    Button(Button),
    /// One notch of the wheel, as `(dx, dy)` in notches: X11 reports each notch as a click of
    /// buttons 4 to 7.
    Notch(i32, i32),
}

/// The X11 numbers of the wheel's notches: up, down, left, right.
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;
const WHEEL_LEFT: u8 = 6;
const WHEEL_RIGHT: u8 = 7;

/// What X11 button `number` is, or `None` for a button the wire has no name for.
pub(crate) const fn button_of(number: u32) -> Option<XButton> {
    Some(match number {
        1 => XButton::Button(Button::Left),
        2 => XButton::Button(Button::Middle),
        3 => XButton::Button(Button::Right),
        4 => XButton::Notch(0, 1),
        5 => XButton::Notch(0, -1),
        6 => XButton::Notch(-1, 0),
        7 => XButton::Notch(1, 0),
        8 => XButton::Button(Button::Back),
        9 => XButton::Button(Button::Forward),
        _ => return None,
    })
}

/// The X11 number of `button`.
pub(crate) const fn number_of(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

/// The X11 button that turns the wheel one notch in the direction of `delta` on an axis:
/// `vertical` picks up/down, otherwise left/right. Positive is up, or right.
pub(crate) const fn notch_button(vertical: bool, positive: bool) -> u8 {
    match (vertical, positive) {
        (true, true) => WHEEL_UP,
        (true, false) => WHEEL_DOWN,
        (false, true) => WHEEL_RIGHT,
        (false, false) => WHEEL_LEFT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_block_keeps_its_number_shifted_by_eight() {
        assert_eq!(keycode_of(ScanCode(0x01)), Some(9)); // Esc
        assert_eq!(keycode_of(ScanCode(0x1E)), Some(38)); // A
        assert_eq!(keycode_of(ScanCode(0x2A)), Some(50)); // left Shift
        assert_eq!(keycode_of(ScanCode(0x1D)), Some(37)); // left Ctrl
        assert_eq!(keycode_of(ScanCode(0x57)), Some(95)); // F11
        assert_eq!(keycode_of(ScanCode(0x58)), Some(96)); // F12
        assert_eq!(scan_code_of(38), Some(ScanCode(0x1E)));
    }

    #[test]
    fn extended_keys_map_to_their_own_evdev_codes() {
        assert_eq!(keycode_of(ScanCode(0xE01D)), Some(105)); // right Ctrl
        assert_eq!(keycode_of(ScanCode(0xE038)), Some(108)); // right Alt
        assert_eq!(keycode_of(ScanCode(0xE048)), Some(111)); // Up
        assert_eq!(keycode_of(ScanCode(0xE05B)), Some(133)); // left Super
        assert_eq!(keycode_of(ScanCode(0xE11D)), Some(127)); // Pause
        assert_eq!(scan_code_of(105), Some(ScanCode(0xE01D)));
        assert_eq!(scan_code_of(37), Some(ScanCode(0x001D)));
    }

    #[test]
    fn every_known_key_maps_both_ways() {
        let known = (0x01..=0x58)
            .filter(|code| is_same_number(*code))
            .chain(TABLE.iter().map(|(scan, _)| *scan));
        for scan in known {
            let keycode = keycode_of(ScanCode(scan)).expect("has a keycode");
            assert_eq!(scan_code_of(u32::from(keycode)), Some(ScanCode(scan)));
        }
    }

    #[test]
    fn the_table_has_no_duplicates_and_stays_out_of_the_shared_range() {
        for (i, (scan, evdev)) in TABLE.iter().enumerate() {
            assert!(!is_same_number(*scan), "{scan:#x}");
            assert!(!is_same_number(*evdev), "{evdev}");
            for (other_scan, other_evdev) in &TABLE[i + 1..] {
                assert_ne!(scan, other_scan);
                assert_ne!(evdev, other_evdev);
            }
        }
    }

    #[test]
    fn unknown_keys_have_no_mapping() {
        assert_eq!(keycode_of(ScanCode(0x0000)), None);
        assert_eq!(keycode_of(ScanCode(0x0054)), None);
        assert_eq!(keycode_of(ScanCode(0xE0FF)), None);
        assert_eq!(scan_code_of(0), None);
        assert_eq!(scan_code_of(8), None);
        assert_eq!(scan_code_of(255), None);
        assert_eq!(scan_code_of(u32::MAX), None);
    }

    #[test]
    fn buttons_map_both_ways_and_wheel_clicks_are_notches() {
        for button in [
            Button::Left,
            Button::Right,
            Button::Middle,
            Button::Back,
            Button::Forward,
        ] {
            assert_eq!(
                button_of(u32::from(number_of(button))),
                Some(XButton::Button(button))
            );
        }
        for (vertical, positive, notch) in [
            (true, true, XButton::Notch(0, 1)),
            (true, false, XButton::Notch(0, -1)),
            (false, true, XButton::Notch(1, 0)),
            (false, false, XButton::Notch(-1, 0)),
        ] {
            assert_eq!(
                button_of(u32::from(notch_button(vertical, positive))),
                Some(notch)
            );
        }
        assert_eq!(button_of(0), None);
        assert_eq!(button_of(10), None);
    }
}
