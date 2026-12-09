//! Keys between the wire's scan codes and macOS's virtual key codes.
//!
//! A key travels as its PC/AT scan code ([`ScanCode`], set 1 with the `E0` prefix in the high
//! byte). macOS names a key by its virtual key code, the `kVK_*` constants of Carbon's
//! `Events.h`, which number a key by where it sits on an ANSI keyboard, not by what it types.
//!
//! The table follows the HID usage each scan code stands for, as macOS maps a PC keyboard
//! plugged into a Mac: the Windows key is Command, Alt is Option, Insert is Help, Num Lock is
//! the keypad's Clear, and Backspace and Delete are Delete and Forward Delete. Swapping
//! Command and Ctrl for a user who wants it is `jc-core`'s job, not this table's (M10-6).
//!
//! Print Screen, Scroll Lock and Pause have no key on a Mac. macOS reads them from a PC
//! keyboard as F13, F14 and F15, and so does [`key_code_of`]; [`scan_code_of`] gives those
//! keys back as F13 to F15, so each Mac key has one scan code.
//!
//! On an ISO keyboard the key left of 1 and the key right of left Shift report the codes
//! this table gives the backtick and the ISO section key; some Apple ISO keyboards report the
//! two the other way round. That needs a check on a real Mac (M10-18).

use jc_core::msg::ScanCode;

/// A macOS virtual key code (`CGKeyCode`).
pub type KeyCode = u16;

/// Each scan code with the virtual key code of the same key. Both columns are unique, so the
/// table maps both ways.
const TABLE: &[(u16, KeyCode)] = &[
    (0x0001, 0x35), // Esc: kVK_Escape
    (0x0002, 0x12), // 1
    (0x0003, 0x13), // 2
    (0x0004, 0x14), // 3
    (0x0005, 0x15), // 4
    (0x0006, 0x17), // 5
    (0x0007, 0x16), // 6
    (0x0008, 0x1A), // 7
    (0x0009, 0x1C), // 8
    (0x000A, 0x19), // 9
    (0x000B, 0x1D), // 0
    (0x000C, 0x1B), // -
    (0x000D, 0x18), // =
    (0x000E, 0x33), // Backspace: kVK_Delete
    (0x000F, 0x30), // Tab
    (0x0010, 0x0C), // Q
    (0x0011, 0x0D), // W
    (0x0012, 0x0E), // E
    (0x0013, 0x0F), // R
    (0x0014, 0x11), // T
    (0x0015, 0x10), // Y
    (0x0016, 0x20), // U
    (0x0017, 0x22), // I
    (0x0018, 0x1F), // O
    (0x0019, 0x23), // P
    (0x001A, 0x21), // [
    (0x001B, 0x1E), // ]
    (0x001C, 0x24), // Enter: kVK_Return
    (0x001D, 0x3B), // left Ctrl: kVK_Control
    (0x001E, 0x00), // A
    (0x001F, 0x01), // S
    (0x0020, 0x02), // D
    (0x0021, 0x03), // F
    (0x0022, 0x05), // G
    (0x0023, 0x04), // H
    (0x0024, 0x26), // J
    (0x0025, 0x28), // K
    (0x0026, 0x25), // L
    (0x0027, 0x29), // ;
    (0x0028, 0x27), // '
    (0x0029, 0x32), // `: kVK_ANSI_Grave
    (0x002A, 0x38), // left Shift
    (0x002B, 0x2A), // \
    (0x002C, 0x06), // Z
    (0x002D, 0x07), // X
    (0x002E, 0x08), // C
    (0x002F, 0x09), // V
    (0x0030, 0x0B), // B
    (0x0031, 0x2D), // N
    (0x0032, 0x2E), // M
    (0x0033, 0x2B), // ,
    (0x0034, 0x2F), // .
    (0x0035, 0x2C), // /
    (0x0036, 0x3C), // right Shift
    (0x0037, 0x43), // keypad *
    (0x0038, 0x3A), // left Alt: kVK_Option
    (0x0039, 0x31), // Space
    (0x003A, 0x39), // Caps Lock
    (0x003B, 0x7A), // F1
    (0x003C, 0x78), // F2
    (0x003D, 0x63), // F3
    (0x003E, 0x76), // F4
    (0x003F, 0x60), // F5
    (0x0040, 0x61), // F6
    (0x0041, 0x62), // F7
    (0x0042, 0x64), // F8
    (0x0043, 0x65), // F9
    (0x0044, 0x6D), // F10
    (0x0045, 0x47), // Num Lock: kVK_ANSI_KeypadClear
    (0x0047, 0x59), // keypad 7
    (0x0048, 0x5B), // keypad 8
    (0x0049, 0x5C), // keypad 9
    (0x004A, 0x4E), // keypad -
    (0x004B, 0x56), // keypad 4
    (0x004C, 0x57), // keypad 5
    (0x004D, 0x58), // keypad 6
    (0x004E, 0x45), // keypad +
    (0x004F, 0x53), // keypad 1
    (0x0050, 0x54), // keypad 2
    (0x0051, 0x55), // keypad 3
    (0x0052, 0x52), // keypad 0
    (0x0053, 0x41), // keypad .
    (0x0056, 0x0A), // ISO key right of left Shift: kVK_ISO_Section
    (0x0057, 0x67), // F11
    (0x0058, 0x6F), // F12
    (0x0059, 0x51), // keypad =
    (0x0064, 0x69), // F13
    (0x0065, 0x6B), // F14
    (0x0066, 0x71), // F15
    (0x0067, 0x6A), // F16
    (0x0068, 0x40), // F17
    (0x0069, 0x4F), // F18
    (0x006A, 0x50), // F19
    (0x006B, 0x5A), // F20
    (0x0070, 0x68), // katakana/hiragana: kVK_JIS_Kana
    (0x0073, 0x5E), // ro: kVK_JIS_Underscore
    (0x007D, 0x5D), // yen: kVK_JIS_Yen
    (0x007E, 0x5F), // keypad , (JIS): kVK_JIS_KeypadComma
    (0xE01C, 0x4C), // keypad Enter
    (0xE01D, 0x3E), // right Ctrl
    (0xE020, 0x4A), // mute
    (0xE02E, 0x49), // volume down
    (0xE030, 0x48), // volume up
    (0xE035, 0x4B), // keypad /
    (0xE038, 0x3D), // right Alt: kVK_RightOption
    (0xE047, 0x73), // Home
    (0xE048, 0x7E), // Up
    (0xE049, 0x74), // Page Up
    (0xE04B, 0x7B), // Left
    (0xE04D, 0x7C), // Right
    (0xE04F, 0x77), // End
    (0xE050, 0x7D), // Down
    (0xE051, 0x79), // Page Down
    (0xE052, 0x72), // Insert: kVK_Help
    (0xE053, 0x75), // Delete: kVK_ForwardDelete
    (0xE05B, 0x37), // left Windows: kVK_Command
    (0xE05C, 0x36), // right Windows: kVK_RightCommand
    (0xE05D, 0x6E), // Menu: kVK_ContextualMenu
];

/// Keys a Mac has no key for, with the virtual key code macOS reads them as from a PC
/// keyboard. One way only: the Mac key gives back the scan code in [`TABLE`].
const PC_ONLY: &[(u16, KeyCode)] = &[
    (0x0046, 0x6B), // Scroll Lock: F14
    (0xE037, 0x69), // Print Screen: F13
    (0xE11D, 0x71), // Pause: F15
];

/// The virtual key code macOS knows `key` by, or `None` for a key it has none for.
#[must_use]
pub fn key_code_of(key: ScanCode) -> Option<KeyCode> {
    TABLE
        .iter()
        .chain(PC_ONLY)
        .find(|(scan, _)| *scan == key.0)
        .map(|(_, code)| *code)
}

/// The scan code of the key macOS calls `code`, or `None` for a key with no scan code, such
/// as Fn.
#[must_use]
pub fn scan_code_of(code: KeyCode) -> Option<ScanCode> {
    TABLE
        .iter()
        .find(|(_, mac)| *mac == code)
        .map(|(scan, _)| ScanCode(*scan))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// `kVK_Function`: the Fn key, which a PC keyboard has no scan code for.
    const KVK_FUNCTION: KeyCode = 0x3F;

    #[test]
    fn each_column_of_the_table_is_unique() {
        let scans: HashSet<u16> = TABLE.iter().map(|(s, _)| *s).collect();
        let codes: HashSet<KeyCode> = TABLE.iter().map(|(_, c)| *c).collect();
        assert_eq!(scans.len(), TABLE.len());
        assert_eq!(codes.len(), TABLE.len());
    }

    #[test]
    fn every_table_key_maps_there_and_back() {
        for &(scan, code) in TABLE {
            assert_eq!(key_code_of(ScanCode(scan)), Some(code), "scan {scan:#06x}");
            assert_eq!(scan_code_of(code), Some(ScanCode(scan)), "code {code:#04x}");
        }
    }

    #[test]
    fn pc_only_keys_are_not_in_the_table_and_land_on_table_keys() {
        for &(scan, code) in PC_ONLY {
            assert!(TABLE.iter().all(|(s, _)| *s != scan), "{scan:#06x}");
            assert!(scan_code_of(code).is_some(), "{code:#04x}");
        }
    }

    #[test]
    fn letters_follow_the_ansi_positions() {
        // kVK_ANSI_A is 0, kVK_ANSI_Z is 6, kVK_ANSI_Q is 12.
        assert_eq!(key_code_of(ScanCode(0x1E)), Some(0x00));
        assert_eq!(key_code_of(ScanCode(0x2C)), Some(0x06));
        assert_eq!(key_code_of(ScanCode(0x10)), Some(0x0C));
    }

    #[test]
    fn pc_modifiers_land_on_their_mac_names() {
        assert_eq!(key_code_of(ScanCode(0xE05B)), Some(0x37)); // Windows: Command
        assert_eq!(key_code_of(ScanCode(0x38)), Some(0x3A)); // Alt: Option
        assert_eq!(key_code_of(ScanCode(0x1D)), Some(0x3B)); // Ctrl: Control
    }

    #[test]
    fn print_screen_reads_as_f13_and_f13_comes_back_as_f13() {
        assert_eq!(key_code_of(ScanCode(0xE037)), Some(0x69));
        assert_eq!(scan_code_of(0x69), Some(ScanCode(0x64)));
    }

    #[test]
    fn keys_without_a_counterpart_map_to_none() {
        assert_eq!(scan_code_of(KVK_FUNCTION), None);
        assert_eq!(key_code_of(ScanCode(0x00FF)), None);
    }
}
