//! Turning a peer's keys and buttons into the evdev codes libei takes.
//!
//! Keys travel as PC/AT scan codes, set 1 ([`ScanCode`]). For the keys without the `E0`
//! prefix up to F12 the evdev code equals the scan code, since the kernel's key numbers were
//! laid out from that set; the rest come from a table, which follows the kernel's
//! `atkbd` translation.

use jc_proto::msg::{Button, ScanCode};

/// The evdev code for `key`, or `None` for a key Linux has no code for.
pub(super) fn evdev_key(key: ScanCode) -> Option<u32> {
    let code = key.0;
    let evdev = match code {
        // Esc to F10, the keypad and F11, F12: the same numbers in both sets.
        0x0001..=0x0053 | 0x0056..=0x0058 => code,
        0x0054 => KEY_SYSRQ,
        0x0059 => 117,                            // KEY_KPEQUAL
        0x0064..=0x006E => 183 + (code - 0x0064), // KEY_F13 to KEY_F23
        0x0070 => 93,                             // KEY_KATAKANAHIRAGANA
        0x0073 => 89,                             // KEY_RO
        0x0076 => 194,                            // KEY_F24
        0x0079 => 92,                             // KEY_HENKAN
        0x007B => 94,                             // KEY_MUHENKAN
        0x007D => 124,                            // KEY_YEN
        0x007E => 121,                            // KEY_KPCOMMA
        0xE010 => 165,                            // KEY_PREVIOUSSONG
        0xE019 => 163,                            // KEY_NEXTSONG
        0xE01C => 96,                             // KEY_KPENTER
        0xE01D => 97,                             // KEY_RIGHTCTRL
        0xE020 => 113,                            // KEY_MUTE
        0xE021 => 140,                            // KEY_CALC
        0xE022 => 164,                            // KEY_PLAYPAUSE
        0xE024 => 166,                            // KEY_STOPCD
        0xE02E => 114,                            // KEY_VOLUMEDOWN
        0xE030 => 115,                            // KEY_VOLUMEUP
        0xE032 => 172,                            // KEY_HOMEPAGE
        0xE035 => 98,                             // KEY_KPSLASH
        0xE037 => KEY_SYSRQ,                      // Print Screen
        0xE038 => 100,                            // KEY_RIGHTALT
        0xE045 => 69,                             // KEY_NUMLOCK, as Windows reports it
        0xE047 => 102,                            // KEY_HOME
        0xE048 => 103,                            // KEY_UP
        0xE049 => 104,                            // KEY_PAGEUP
        0xE04B => 105,                            // KEY_LEFT
        0xE04D => 106,                            // KEY_RIGHT
        0xE04F => 107,                            // KEY_END
        0xE050 => 108,                            // KEY_DOWN
        0xE051 => 109,                            // KEY_PAGEDOWN
        0xE052 => 110,                            // KEY_INSERT
        0xE053 => 111,                            // KEY_DELETE
        0xE05B => 125,                            // KEY_LEFTMETA
        0xE05C => 126,                            // KEY_RIGHTMETA
        0xE05D => 127,                            // KEY_COMPOSE, the menu key
        0xE05E => 116,                            // KEY_POWER
        0xE05F => 142,                            // KEY_SLEEP
        0xE063 => 143,                            // KEY_WAKEUP
        0xE065 => 217,                            // KEY_SEARCH
        0xE066 => 156,                            // KEY_BOOKMARKS
        0xE067 => 173,                            // KEY_REFRESH
        0xE068 => 128,                            // KEY_STOP
        0xE069 => 159,                            // KEY_FORWARD
        0xE06A => 158,                            // KEY_BACK
        0xE06B => 157,                            // KEY_COMPUTER
        0xE06C => 155,                            // KEY_MAIL
        0xE06D => 226,                            // KEY_MEDIA
        0xE11D => 119,                            // KEY_PAUSE
        _ => return None,
    };
    Some(u32::from(evdev))
}

/// `KEY_SYSRQ`, which Linux uses for both Print Screen and Alt+Print Screen.
const KEY_SYSRQ: u16 = 99;

/// The evdev code for `button`: `BTN_LEFT` and the four after it.
pub(super) const fn evdev_button(button: Button) -> u32 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u16) -> Option<u32> {
        evdev_key(ScanCode(code))
    }

    #[test]
    fn the_main_block_keeps_its_number() {
        assert_eq!(key(0x0001), Some(1)); // Esc
        assert_eq!(key(0x001E), Some(30)); // A
        assert_eq!(key(0x002A), Some(42)); // left Shift
        assert_eq!(key(0x001D), Some(29)); // left Ctrl
        assert_eq!(key(0x0038), Some(56)); // left Alt
        assert_eq!(key(0x0039), Some(57)); // Space
        assert_eq!(key(0x0053), Some(83)); // keypad .
        assert_eq!(key(0x0056), Some(86)); // the ISO key left of Z
        assert_eq!(key(0x0057), Some(87)); // F11
        assert_eq!(key(0x0058), Some(88)); // F12
    }

    #[test]
    fn extended_keys_map_to_their_own_codes() {
        assert_eq!(key(0xE01D), Some(97)); // right Ctrl, not left Ctrl's 29
        assert_eq!(key(0xE038), Some(100)); // right Alt
        assert_eq!(key(0xE01C), Some(96)); // keypad Enter
        assert_eq!(key(0xE048), Some(103)); // Up
        assert_eq!(key(0xE053), Some(111)); // Delete
        assert_eq!(key(0xE05B), Some(125)); // left Super
        assert_eq!(key(0xE037), Some(99)); // Print Screen
        assert_eq!(key(0xE11D), Some(119)); // Pause
        assert_eq!(key(0x0064), Some(183)); // F13
        assert_eq!(key(0x006E), Some(193)); // F23
        assert_eq!(key(0x0076), Some(194)); // F24
    }

    #[test]
    fn unknown_keys_have_no_code() {
        assert_eq!(key(0x0000), None);
        assert_eq!(key(0x0055), None);
        assert_eq!(key(0xE001), None);
        assert_eq!(key(0xFFFF), None);
    }

    #[test]
    fn no_two_scan_codes_share_a_key_but_print_screen_and_num_lock() {
        let mut seen = std::collections::HashMap::new();
        for code in 0..=u16::MAX {
            if let Some(evdev) = key(code)
                && let Some(earlier) = seen.insert(evdev, code)
            {
                // Print Screen with and without Alt, and Num Lock with and without the E0
                // prefix Windows gives it, are one key each.
                assert!(
                    [[0x0054, 0xE037], [0x0045, 0xE045]].contains(&[earlier, code]),
                    "{earlier:#06x} and {code:#06x} both map to {evdev}"
                );
            }
        }
    }

    #[test]
    fn buttons_are_btn_left_onwards() {
        assert_eq!(evdev_button(Button::Left), 0x110);
        assert_eq!(evdev_button(Button::Right), 0x111);
        assert_eq!(evdev_button(Button::Middle), 0x112);
        assert_eq!(evdev_button(Button::Back), 0x113);
        assert_eq!(evdev_button(Button::Forward), 0x114);
    }
}
