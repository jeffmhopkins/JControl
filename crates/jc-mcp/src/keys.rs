//! Key names, as an agent writes them in `key_press`, and their scan codes.
//!
//! A chord is key names joined by `+`, such as `ctrl+shift+t` or `enter`. Keys travel as
//! PC/AT scan codes ([`ScanCode`]), the same on every layout, so `ctrl+z` is the key where
//! Z is on a US keyboard. Text goes through `type_text` instead, which follows the PC's own
//! layout.

use jc_proto::msg::ScanCode;

/// The most keys one chord presses.
pub const MAX_CHORD_KEYS: usize = 6;

/// Why a chord can't be pressed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChordError {
    /// The chord names no key.
    #[error("name at least one key, such as \"enter\" or \"ctrl+c\"")]
    Empty,
    /// A name isn't a key this crate knows.
    #[error(
        "\"{0}\" isn't a key name; use names such as ctrl, shift, alt, win, enter, tab, a, 1, f5, left"
    )]
    Unknown(String),
    /// A key appears twice.
    #[error("\"{0}\" appears twice in the chord")]
    Repeated(String),
    /// More than [`MAX_CHORD_KEYS`] keys.
    #[error("a chord presses at most {MAX_CHORD_KEYS} keys")]
    TooMany,
}

/// The scan codes of a chord such as `ctrl+shift+t`, in the order given. Names are matched
/// without regard to case or surrounding spaces.
///
/// # Errors
///
/// [`ChordError`] if the chord is empty, too long, repeats a key, or names an unknown key.
pub fn parse_chord(chord: &str) -> Result<Vec<ScanCode>, ChordError> {
    if chord.trim().is_empty() {
        return Err(ChordError::Empty);
    }
    let mut keys = Vec::new();
    for name in chord.split('+') {
        let name = name.trim().to_ascii_lowercase();
        let code = scan_code(&name).ok_or_else(|| ChordError::Unknown(name.clone()))?;
        if keys.contains(&code) {
            return Err(ChordError::Repeated(name));
        }
        keys.push(code);
    }
    if keys.len() > MAX_CHORD_KEYS {
        return Err(ChordError::TooMany);
    }
    Ok(keys)
}

/// The scan code of one lowercase key name.
fn scan_code(name: &str) -> Option<ScanCode> {
    let code = match name {
        "ctrl" | "control" | "lctrl" => 0x1D,
        "rctrl" => 0xE01D,
        "shift" | "lshift" => 0x2A,
        "rshift" => 0x36,
        "alt" | "option" | "lalt" => 0x38,
        "ralt" | "altgr" => 0xE038,
        "win" | "windows" | "super" | "meta" | "cmd" | "command" => 0xE05B,
        "rwin" => 0xE05C,
        "menu" | "apps" => 0xE05D,
        "esc" | "escape" => 0x01,
        "tab" => 0x0F,
        "enter" | "return" => 0x1C,
        "space" => 0x39,
        "backspace" => 0x0E,
        "capslock" => 0x3A,
        "delete" | "del" => 0xE053,
        "insert" | "ins" => 0xE052,
        "home" => 0xE047,
        "end" => 0xE04F,
        "pageup" | "pgup" => 0xE049,
        "pagedown" | "pgdn" => 0xE051,
        "up" | "arrowup" => 0xE048,
        "down" | "arrowdown" => 0xE050,
        "left" | "arrowleft" => 0xE04B,
        "right" | "arrowright" => 0xE04D,
        "printscreen" | "prtsc" => 0xE037,
        "-" | "minus" => 0x0C,
        "=" | "equal" | "equals" => 0x0D,
        "[" => 0x1A,
        "]" => 0x1B,
        ";" | "semicolon" => 0x27,
        "'" | "quote" => 0x28,
        "`" | "backquote" | "grave" => 0x29,
        "\\" | "backslash" => 0x2B,
        "," | "comma" => 0x33,
        "." | "period" => 0x34,
        "/" | "slash" => 0x35,
        _ => {
            return single_char(name)
                .or_else(|| function_key(name))
                .map(ScanCode);
        }
    };
    Some(ScanCode(code))
}

/// A letter or digit.
fn single_char(name: &str) -> Option<u16> {
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    const ROWS: [(&str, u16); 3] = [("qwertyuiop", 0x10), ("asdfghjkl", 0x1E), ("zxcvbnm", 0x2C)];
    if let Some(code) = ROWS.iter().find_map(|(row, first)| {
        row.chars()
            .position(|k| k == c)
            .and_then(|i| u16::try_from(i).ok())
            .map(|i| first + i)
    }) {
        return Some(code);
    }
    match c {
        '0' => Some(0x0B),
        '1'..='9' => c
            .to_digit(10)
            .and_then(|d| u16::try_from(d).ok())
            .map(|d| d + 1),
        _ => None,
    }
}

/// F1 to F12.
fn function_key(name: &str) -> Option<u16> {
    let n: u16 = name.strip_prefix('f')?.parse().ok()?;
    match n {
        1..=10 => Some(0x3A + n),
        11 => Some(0x57),
        12 => Some(0x58),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(chord: &str) -> Vec<u16> {
        parse_chord(chord)
            .expect("parses")
            .into_iter()
            .map(|c| c.0)
            .collect()
    }

    #[test]
    fn common_chords_have_their_set_1_codes() {
        assert_eq!(codes("ctrl+c"), [0x1D, 0x2E]);
        assert_eq!(codes("Ctrl + Shift + T"), [0x1D, 0x2A, 0x14]);
        assert_eq!(codes("alt+f4"), [0x38, 0x3E]);
        assert_eq!(codes("win+r"), [0xE05B, 0x13]);
        assert_eq!(codes("enter"), [0x1C]);
        assert_eq!(codes("f11"), [0x57]);
        assert_eq!(codes("f12"), [0x58]);
        assert_eq!(codes("0"), [0x0B]);
        assert_eq!(codes("1"), [0x02]);
        assert_eq!(codes("9"), [0x0A]);
        assert_eq!(codes("a"), [0x1E]);
        assert_eq!(codes("l"), [0x26]);
        assert_eq!(codes("m"), [0x32]);
        assert_eq!(codes("p"), [0x19]);
        assert_eq!(codes("delete"), [0xE053]);
        assert_eq!(codes("left"), [0xE04B]);
    }

    #[test]
    fn extended_keys_carry_the_e0_prefix() {
        for name in ["rctrl", "ralt", "home", "end", "up", "pagedown", "win"] {
            assert!(codes(name)[0] & 0xFF00 == 0xE000, "{name}");
        }
    }

    #[test]
    fn bad_chords_say_what_is_wrong() {
        assert_eq!(parse_chord(" "), Err(ChordError::Empty));
        assert_eq!(
            parse_chord("ctrl+banana"),
            Err(ChordError::Unknown("banana".into()))
        );
        assert_eq!(
            parse_chord("ctrl+"),
            Err(ChordError::Unknown(String::new()))
        );
        assert_eq!(parse_chord("f13"), Err(ChordError::Unknown("f13".into())));
        assert_eq!(
            parse_chord("ctrl+control"),
            Err(ChordError::Repeated("control".into()))
        );
        assert_eq!(
            parse_chord("ctrl+shift+alt+win+a+b+c"),
            Err(ChordError::TooMany)
        );
    }
}
