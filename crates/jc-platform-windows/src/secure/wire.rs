//! What the user's JControl and the helper say over the pipe: length-prefixed frames, each one
//! request and one answer. The helper decodes every request strictly and refuses anything but
//! well-formed input events (ADR-0030).
//!
//! A frame is its body's length as two bytes, little-endian, then the body. A request body is
//! a tag and its payload:
//!
//! | Tag | Request | Payload | Answer |
//! |---|---|---|---|
//! | 1 | hello | this build's version, UTF-8 | 1, then the helper's version |
//! | 2 | inject | 1 to [`MAX_RECORDS`] records of 17 bytes | one [`Status`] byte |
//! | 3 | Ctrl+Alt+Del | none | one [`Status`] byte |
//!
//! A record is a kind byte (0 mouse, 1 key) and four little-endian 32-bit fields: for the
//! mouse `dx`, `dy`, `mouseData`, `dwFlags`; for a key `wVk`, `wScan`, `dwFlags`, zero.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP,
};

use crate::inject::Injection;

/// The most records one inject request carries.
pub(super) const MAX_RECORDS: usize = 64;

/// The longest body a frame carries: a full inject request.
pub(super) const MAX_BODY: usize = 1 + MAX_RECORDS * RECORD;

/// The longest version string a hello carries.
const MAX_VERSION: usize = 64;

/// One record's size.
const RECORD: usize = 17;

const HELLO: u8 = 1;
const INJECT: u8 = 2;
const SAS: u8 = 3;

/// Every mouse flag `jc-platform-windows`' injection uses; the helper refuses any other.
const MOUSE_FLAGS: u32 = MOUSEEVENTF_MOVE
    | MOUSEEVENTF_ABSOLUTE
    | MOUSEEVENTF_VIRTUALDESK
    | MOUSEEVENTF_LEFTDOWN
    | MOUSEEVENTF_LEFTUP
    | MOUSEEVENTF_RIGHTDOWN
    | MOUSEEVENTF_RIGHTUP
    | MOUSEEVENTF_MIDDLEDOWN
    | MOUSEEVENTF_MIDDLEUP
    | MOUSEEVENTF_XDOWN
    | MOUSEEVENTF_XUP
    | MOUSEEVENTF_WHEEL
    | MOUSEEVENTF_HWHEEL;

/// Every key flag the injection uses: keys go by scan code.
const KEY_FLAGS: u32 = KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP;

/// A request, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Request {
    Hello(String),
    Inject(Vec<Injection>),
    Sas,
}

/// The answer to an inject or Ctrl+Alt+Del request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Status {
    /// Done.
    Done = 0,
    /// Windows refused it.
    Refused = 1,
    /// The request wasn't one the helper takes.
    Malformed = 2,
}

impl Status {
    pub(super) fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Done),
            1 => Some(Self::Refused),
            2 => Some(Self::Malformed),
            _ => None,
        }
    }
}

/// `body` in a frame.
pub(super) fn frame(body: &[u8]) -> Vec<u8> {
    let len = u16::try_from(body.len()).unwrap_or(u16::MAX);
    let mut out = Vec::with_capacity(2 + body.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body[..usize::from(len)]);
    out
}

/// A hello's body.
pub(super) fn hello(version: &str) -> Vec<u8> {
    let mut body = vec![HELLO];
    body.extend_from_slice(&version.as_bytes()[..version.len().min(MAX_VERSION)]);
    body
}

/// A Ctrl+Alt+Del request's body.
pub(super) fn sas() -> Vec<u8> {
    vec![SAS]
}

/// An inject request's body for at most [`MAX_RECORDS`] records; the caller splits longer
/// runs.
pub(super) fn inject(records: &[Injection]) -> Vec<u8> {
    let mut body = Vec::with_capacity(1 + records.len() * RECORD);
    body.push(INJECT);
    for record in records.iter().take(MAX_RECORDS) {
        let (kind, fields) = match *record {
            Injection::Mouse {
                dx,
                dy,
                data,
                flags,
            } => (0_u8, [dx.cast_unsigned(), dy.cast_unsigned(), data, flags]),
            Injection::Key { vk, scan, flags } => {
                (1_u8, [u32::from(vk), u32::from(scan), flags, 0])
            }
        };
        body.push(kind);
        for field in fields {
            body.extend_from_slice(&field.to_le_bytes());
        }
    }
    body
}

/// Decodes a request's body, or `None` for anything the helper doesn't take.
pub(super) fn decode(body: &[u8]) -> Option<Request> {
    let (&tag, rest) = body.split_first()?;
    match tag {
        HELLO if rest.len() <= MAX_VERSION => {
            Some(Request::Hello(String::from_utf8(rest.to_vec()).ok()?))
        }
        INJECT if !rest.is_empty() && rest.len() % RECORD == 0 => {
            let records = rest
                .chunks_exact(RECORD)
                .map(record)
                .collect::<Option<Vec<_>>>()?;
            (records.len() <= MAX_RECORDS).then_some(Request::Inject(records))
        }
        SAS if rest.is_empty() => Some(Request::Sas),
        _ => None,
    }
}

fn record(bytes: &[u8]) -> Option<Injection> {
    let field = |i: usize| {
        let at = 1 + i * 4;
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let (a, b, c, d) = (field(0)?, field(1)?, field(2)?, field(3)?);
    match bytes.first()? {
        0 if d & !MOUSE_FLAGS == 0 && d != 0 => Some(Injection::Mouse {
            dx: a.cast_signed(),
            dy: b.cast_signed(),
            data: c,
            flags: d,
        }),
        1 if c & !KEY_FLAGS == 0 && c & KEYEVENTF_SCANCODE != 0 && d == 0 => Some(Injection::Key {
            vk: u16::try_from(a).ok()?,
            scan: u16::try_from(b).ok()?,
            flags: c,
        }),
        _ => None,
    }
}

/// A hello's answer: [`HELLO`] then the helper's version.
pub(super) fn hello_answer(body: &[u8]) -> Option<String> {
    let (&tag, rest) = body.split_first()?;
    (tag == HELLO && rest.len() <= MAX_VERSION)
        .then(|| String::from_utf8(rest.to_vec()).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(flags: u32) -> Injection {
        Injection::Key {
            vk: 0,
            scan: 0x1d,
            flags,
        }
    }

    #[test]
    fn requests_round_trip() {
        let records = vec![
            Injection::Mouse {
                dx: -5,
                dy: 70_000,
                data: 120,
                flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_WHEEL,
            },
            key(KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY),
        ];
        assert_eq!(decode(&inject(&records)), Some(Request::Inject(records)));
        assert_eq!(
            decode(&hello("1.2.3")),
            Some(Request::Hello("1.2.3".into()))
        );
        assert_eq!(decode(&sas()), Some(Request::Sas));
        assert_eq!(hello_answer(&hello("0.1.8")).as_deref(), Some("0.1.8"));
    }

    #[test]
    fn the_helper_refuses_anything_but_input_events() {
        // Unknown tag, an empty inject, a ragged record, a trailing byte on Ctrl+Alt+Del.
        assert_eq!(decode(&[9]), None);
        assert_eq!(decode(&[INJECT]), None);
        assert_eq!(decode(&[INJECT, 0, 0]), None);
        assert_eq!(decode(&[SAS, 0]), None);
        assert_eq!(decode(&[]), None);
        // A key typed by Unicode character rather than scan code, and a key with no
        // scan-code flag at all.
        assert_eq!(decode(&inject(&[key(0x0004 | KEYEVENTF_SCANCODE)])), None);
        assert_eq!(decode(&inject(&[key(0)])), None);
        // A mouse record with no flags, or one the injection never uses. Its flags are the
        // record's fourth field: after the tag, the kind and three fields, bytes 14 to 17.
        let mut body = inject(&[Injection::Mouse {
            dx: 0,
            dy: 0,
            data: 0,
            flags: MOUSEEVENTF_MOVE,
        }]);
        body[14..18].copy_from_slice(&0_u32.to_le_bytes());
        assert_eq!(decode(&body), None);
        body[14..18].copy_from_slice(&0x2000_u32.to_le_bytes());
        assert_eq!(decode(&body), None);
        // Too many records.
        let mut many = vec![INJECT];
        for _ in 0..=MAX_RECORDS {
            many.extend_from_slice(&inject(&[key(KEYEVENTF_SCANCODE)])[1..]);
        }
        assert_eq!(decode(&many), None);
    }

    #[test]
    fn frames_carry_their_length() {
        assert_eq!(frame(&[7, 8, 9]), vec![3, 0, 7, 8, 9]);
        assert!(inject(&[key(KEYEVENTF_SCANCODE); MAX_RECORDS]).len() <= MAX_BODY);
    }
}
