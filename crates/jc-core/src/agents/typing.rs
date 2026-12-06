//! Turning an agent's text into key presses.
//!
//! [`InputInject`](crate::platform::InputInject) plays keys by scan code, and the target PC's
//! own keyboard layout turns them into characters. This table is the US layout's, so text
//! types as written on a PC set to a US (or US-International without dead keys) layout. A
//! character the table lacks, which is anything outside printable ASCII, a tab and a line
//! break, isn't typed: the request fails before any key goes down.

use jc_proto::msg::ScanCode;

/// The left Shift key.
pub(super) const SHIFT: ScanCode = ScanCode(0x2A);

/// One character's key: its scan code and whether Shift is held for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stroke {
    pub(super) key: ScanCode,
    pub(super) shift: bool,
}

/// The key that types `c` on a US layout, or `None` when there is none.
pub(super) fn stroke(c: char) -> Option<Stroke> {
    let plain = |code: u16| {
        Some(Stroke {
            key: ScanCode(code),
            shift: false,
        })
    };
    let shifted = |code: u16| {
        Some(Stroke {
            key: ScanCode(code),
            shift: true,
        })
    };
    if c.is_ascii_lowercase() {
        return plain(letter(c));
    }
    if c.is_ascii_uppercase() {
        return shifted(letter(c.to_ascii_lowercase()));
    }
    match c {
        '1'..='9' => plain(0x02 + u16::from(c as u8 - b'1')),
        '0' => plain(0x0B),
        '!' => shifted(0x02),
        '@' => shifted(0x03),
        '#' => shifted(0x04),
        '$' => shifted(0x05),
        '%' => shifted(0x06),
        '^' => shifted(0x07),
        '&' => shifted(0x08),
        '*' => shifted(0x09),
        '(' => shifted(0x0A),
        ')' => shifted(0x0B),
        '-' => plain(0x0C),
        '_' => shifted(0x0C),
        '=' => plain(0x0D),
        '+' => shifted(0x0D),
        '\t' => plain(0x0F),
        '[' => plain(0x1A),
        '{' => shifted(0x1A),
        ']' => plain(0x1B),
        '}' => shifted(0x1B),
        '\n' => plain(0x1C),
        ';' => plain(0x27),
        ':' => shifted(0x27),
        '\'' => plain(0x28),
        '"' => shifted(0x28),
        '`' => plain(0x29),
        '~' => shifted(0x29),
        '\\' => plain(0x2B),
        '|' => shifted(0x2B),
        ',' => plain(0x33),
        '<' => shifted(0x33),
        '.' => plain(0x34),
        '>' => shifted(0x34),
        '/' => plain(0x35),
        '?' => shifted(0x35),
        ' ' => plain(0x39),
        _ => None,
    }
}

/// The scan code of a lowercase ASCII letter.
fn letter(c: char) -> u16 {
    const ROWS: [(&str, u16); 3] = [("qwertyuiop", 0x10), ("asdfghjkl", 0x1E), ("zxcvbnm", 0x2C)];
    ROWS.iter()
        .find_map(|(row, first)| {
            row.find(c)
                .and_then(|i| u16::try_from(i).ok())
                .map(|i| first + i)
        })
        .unwrap_or(0)
}

/// The strokes that type `text`, or `None` when a character has none. `\r\n` and a lone
/// `\r` type as one Enter.
pub(super) fn strokes(text: &str) -> Option<Vec<Stroke>> {
    let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
    normalised.chars().map(stroke).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_symbols_have_keys() {
        assert_eq!(
            stroke('a'),
            Some(Stroke {
                key: ScanCode(0x1E),
                shift: false
            })
        );
        assert_eq!(
            stroke('M'),
            Some(Stroke {
                key: ScanCode(0x32),
                shift: true
            })
        );
        assert_eq!(stroke('p').map(|s| s.key), Some(ScanCode(0x19)));
        assert_eq!(stroke('1').map(|s| s.key), Some(ScanCode(0x02)));
        assert_eq!(stroke('9').map(|s| s.key), Some(ScanCode(0x0A)));
        assert_eq!(
            stroke('?').map(|s| (s.key, s.shift)),
            Some((ScanCode(0x35), true))
        );
    }

    #[test]
    fn every_printable_ascii_character_types() {
        for byte in 0x20_u8..0x7F {
            assert!(stroke(char::from(byte)).is_some(), "{:?}", char::from(byte));
        }
    }

    #[test]
    fn a_character_off_the_layout_types_nothing() {
        assert_eq!(strokes("naïve"), None);
        assert_eq!(strokes("a\r\nb").map(|s| s.len()), Some(3));
    }
}
