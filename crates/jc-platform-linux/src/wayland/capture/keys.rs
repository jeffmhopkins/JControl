//! Linux input codes, as libei reports them, to `jc-proto`'s keys and buttons.
//!
//! libei reports keys as evdev key codes (`KEY_*` in `linux/input-event-codes.h`) and buttons
//! as `BTN_*` codes. Keys travel as PC/AT set 1 scan codes ([`ScanCode`]). Evdev codes 1 to
//! 88 are the set 1 make codes themselves; the rest are listed here.

use jc_proto::msg::{Button, ScanCode};

/// The set 1 scan code of an evdev key code, or `None` for a key with no scan code, which is
/// then not sent.
#[must_use]
pub fn scan_code(evdev: u32) -> Option<ScanCode> {
    let code: u16 = match evdev {
        // KEY_ESC (1) to KEY_KPDOT (83): the same numbers as the set 1 make codes.
        1..=83 => u16::try_from(evdev).ok()?,
        86 => 0x56,    // KEY_102ND
        87 => 0x57,    // KEY_F11
        88 => 0x58,    // KEY_F12
        89 => 0x73,    // KEY_RO
        92 => 0x79,    // KEY_HENKAN
        93 => 0x70,    // KEY_KATAKANAHIRAGANA
        94 => 0x7B,    // KEY_MUHENKAN
        96 => 0xE01C,  // KEY_KPENTER
        97 => 0xE01D,  // KEY_RIGHTCTRL
        98 => 0xE035,  // KEY_KPSLASH
        99 => 0xE037,  // KEY_SYSRQ (Print Screen)
        100 => 0xE038, // KEY_RIGHTALT
        102 => 0xE047, // KEY_HOME
        103 => 0xE048, // KEY_UP
        104 => 0xE049, // KEY_PAGEUP
        105 => 0xE04B, // KEY_LEFT
        106 => 0xE04D, // KEY_RIGHT
        107 => 0xE04F, // KEY_END
        108 => 0xE050, // KEY_DOWN
        109 => 0xE051, // KEY_PAGEDOWN
        110 => 0xE052, // KEY_INSERT
        111 => 0xE053, // KEY_DELETE
        113 => 0xE020, // KEY_MUTE
        114 => 0xE02E, // KEY_VOLUMEDOWN
        115 => 0xE030, // KEY_VOLUMEUP
        116 => 0xE05E, // KEY_POWER
        117 => 0x59,   // KEY_KPEQUAL
        119 => 0xE11D, // KEY_PAUSE
        121 => 0x7E,   // KEY_KPCOMMA
        124 => 0x7D,   // KEY_YEN
        125 => 0xE05B, // KEY_LEFTMETA
        126 => 0xE05C, // KEY_RIGHTMETA
        127 => 0xE05D, // KEY_COMPOSE (the menu key)
        128 => 0xE068, // KEY_STOP
        140 => 0xE021, // KEY_CALC
        142 => 0xE05F, // KEY_SLEEP
        143 => 0xE063, // KEY_WAKEUP
        155 => 0xE06C, // KEY_MAIL
        156 => 0xE066, // KEY_BOOKMARKS
        157 => 0xE06B, // KEY_COMPUTER
        158 => 0xE06A, // KEY_BACK
        159 => 0xE069, // KEY_FORWARD
        163 => 0xE019, // KEY_NEXTSONG
        164 => 0xE022, // KEY_PLAYPAUSE
        165 => 0xE010, // KEY_PREVIOUSSONG
        166 => 0xE024, // KEY_STOPCD
        172 => 0xE032, // KEY_HOMEPAGE
        173 => 0xE067, // KEY_REFRESH
        // KEY_F13 (183) to KEY_F23 (193): 0x64 to 0x6E.
        183..=193 => 0x64 + u16::try_from(evdev - 183).ok()?,
        194 => 0x76,   // KEY_F24
        217 => 0xE065, // KEY_SEARCH
        226 => 0xE06D, // KEY_MEDIA
        _ => return None,
    };
    Some(ScanCode(code))
}

/// The button of a `BTN_*` code, or `None` for a button JControl doesn't carry.
#[must_use]
pub const fn button(code: u32) -> Option<Button> {
    match code {
        0x110 => Some(Button::Left),            // BTN_LEFT
        0x111 => Some(Button::Right),           // BTN_RIGHT
        0x112 => Some(Button::Middle),          // BTN_MIDDLE
        0x113 | 0x116 => Some(Button::Back),    // BTN_SIDE, BTN_BACK
        0x114 | 0x115 => Some(Button::Forward), // BTN_EXTRA, BTN_FORWARD
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_block_keeps_its_numbers() {
        assert_eq!(scan_code(1), Some(ScanCode(0x01))); // Esc
        assert_eq!(scan_code(30), Some(ScanCode(0x1E))); // A
        assert_eq!(scan_code(29), Some(ScanCode(0x1D))); // left Ctrl
        assert_eq!(scan_code(83), Some(ScanCode(0x53))); // keypad .
        assert_eq!(scan_code(88), Some(ScanCode(0x58))); // F12
    }

    #[test]
    fn extended_keys_carry_the_e0_prefix() {
        let right_ctrl = scan_code(97).expect("mapped");
        assert_eq!(right_ctrl, ScanCode(0xE01D));
        assert!(right_ctrl.is_extended());
        assert_eq!(scan_code(103), Some(ScanCode(0xE048))); // up
        assert_eq!(scan_code(125), Some(ScanCode(0xE05B))); // left Super
        assert_eq!(scan_code(119), Some(ScanCode(0xE11D))); // Pause
        assert!(!ScanCode(0xE11D).is_extended());
    }

    #[test]
    fn the_high_function_keys_follow_set_1() {
        assert_eq!(scan_code(183), Some(ScanCode(0x64))); // F13
        assert_eq!(scan_code(193), Some(ScanCode(0x6E))); // F23
        assert_eq!(scan_code(194), Some(ScanCode(0x76))); // F24
    }

    #[test]
    fn unknown_keys_are_not_sent() {
        assert_eq!(scan_code(0), None);
        assert_eq!(scan_code(84), None);
        assert_eq!(scan_code(0x2ff), None);
    }

    #[test]
    fn every_mapped_key_has_its_own_scan_code() {
        let mut seen = std::collections::HashSet::new();
        for evdev in 0..0x300 {
            if let Some(code) = scan_code(evdev) {
                assert!(seen.insert(code), "evdev {evdev} repeats {code:?}");
            }
        }
    }

    #[test]
    fn buttons_map_and_side_buttons_have_both_names() {
        assert_eq!(button(0x110), Some(Button::Left));
        assert_eq!(button(0x111), Some(Button::Right));
        assert_eq!(button(0x112), Some(Button::Middle));
        assert_eq!(button(0x113), Some(Button::Back));
        assert_eq!(button(0x116), Some(Button::Back));
        assert_eq!(button(0x114), Some(Button::Forward));
        assert_eq!(button(0x115), Some(Button::Forward));
        assert_eq!(button(0x117), None);
    }
}
