//! A PC's id: the SHA-256 fingerprint of its certificate, and the short form people compare.

use std::fmt;
use std::str::FromStr;

use ring::digest::{SHA256, digest};

/// The number of bytes in a [`Fingerprint`].
pub const FINGERPRINT_LEN: usize = 32;

/// A PC's id: the SHA-256 digest of its certificate's DER encoding.
///
/// Its [`Display`](fmt::Display) form is the canonical one, 64 lowercase hex characters, for
/// storing and logging. People compare the [`ShortFingerprint`] from [`Fingerprint::short`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint([u8; FINGERPRINT_LEN]);

impl Fingerprint {
    /// The fingerprint of a certificate, given its DER encoding.
    #[must_use]
    pub fn of_certificate(cert_der: &[u8]) -> Self {
        let mut bytes = [0; FINGERPRINT_LEN];
        bytes.copy_from_slice(digest(&SHA256, cert_der).as_ref());
        Self(bytes)
    }

    /// A fingerprint from its raw digest bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; FINGERPRINT_LEN]) -> Self {
        Self(bytes)
    }

    /// The raw digest bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; FINGERPRINT_LEN] {
        &self.0
    }

    /// The form people compare between two screens: 8 hex characters and four colour squares.
    #[must_use]
    pub fn short(&self) -> ShortFingerprint {
        let [a, b, c, d, e, f, g, h, ..] = self.0;
        ShortFingerprint {
            hex: [a, b, c, d],
            swatches: [e, f, g, h].map(Swatch::from_byte),
        }
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

/// Why a string isn't a [`Fingerprint`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseFingerprintError {
    /// The string isn't 64 characters long.
    #[error("a fingerprint is 64 hex characters, this has {0}")]
    Length(usize),
    /// The string holds a character that isn't a hex digit.
    #[error("a fingerprint holds only hex digits, found {0:?}")]
    NotHex(char),
}

impl FromStr for Fingerprint {
    type Err = ParseFingerprintError;

    /// Parses the canonical form, 64 hex characters in either case.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let chars = s.chars().count();
        if chars != FINGERPRINT_LEN * 2 {
            return Err(ParseFingerprintError::Length(chars));
        }
        let nibble = |c: char| {
            c.to_digit(16)
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(ParseFingerprintError::NotHex(c))
        };
        let mut bytes = [0; FINGERPRINT_LEN];
        let mut it = s.chars();
        for byte in &mut bytes {
            // The length check above guarantees two characters per byte.
            let (Some(hi), Some(lo)) = (it.next(), it.next()) else {
                return Err(ParseFingerprintError::Length(chars));
            };
            *byte = (nibble(hi)? << 4) | nibble(lo)?;
        }
        Ok(Self(bytes))
    }
}

/// The short form of a [`Fingerprint`] that people compare: 8 hex characters in two groups,
/// plus four colour squares (design/gui-decisions.md #3).
///
/// The hex characters are the fingerprint's first 4 bytes. The squares come from the next 4,
/// so they add 12 bits the text doesn't show, rather than repeating it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortFingerprint {
    hex: [u8; 4],
    swatches: [Swatch; 4],
}

impl ShortFingerprint {
    /// The four colour squares, left to right.
    #[must_use]
    pub const fn swatches(&self) -> [Swatch; 4] {
        self.swatches
    }
}

/// `5B20 E7D1`: uppercase, two groups of four, one space between.
impl fmt::Display for ShortFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d] = self.hex;
        write!(f, "{a:02X}{b:02X} {c:02X}{d:02X}")
    }
}

/// One colour square of a [`ShortFingerprint`].
///
/// The eight colours are the Okabe-Ito palette, chosen to stay distinct for people with the
/// common forms of colour blindness. Each also has a name, for screen readers and for reading
/// the squares aloud. A GUI draws each square with an outline, so [`Swatch::Black`] still shows
/// on a dark theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Swatch {
    /// `#000000`
    Black,
    /// `#E69F00`
    Orange,
    /// `#56B4E9`
    SkyBlue,
    /// `#009E73`
    Green,
    /// `#F0E442`
    Yellow,
    /// `#0072B2`
    Blue,
    /// `#D55E00`
    Vermilion,
    /// `#CC79A7`
    Pink,
}

impl Swatch {
    /// Every swatch, in palette order.
    pub const ALL: [Self; 8] = [
        Self::Black,
        Self::Orange,
        Self::SkyBlue,
        Self::Green,
        Self::Yellow,
        Self::Blue,
        Self::Vermilion,
        Self::Pink,
    ];

    /// The swatch for one fingerprint byte: its top three bits pick the colour.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        Self::ALL[(byte >> 5) as usize]
    }

    /// The colour as sRGB `[red, green, blue]`.
    #[must_use]
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Self::Black => [0x00, 0x00, 0x00],
            Self::Orange => [0xE6, 0x9F, 0x00],
            Self::SkyBlue => [0x56, 0xB4, 0xE9],
            Self::Green => [0x00, 0x9E, 0x73],
            Self::Yellow => [0xF0, 0xE4, 0x42],
            Self::Blue => [0x00, 0x72, 0xB2],
            Self::Vermilion => [0xD5, 0x5E, 0x00],
            Self::Pink => [0xCC, 0x79, 0xA7],
        }
    }

    /// The colour's name in English, for screen readers and for reading it aloud.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::Orange => "orange",
            Self::SkyBlue => "sky blue",
            Self::Green => "green",
            Self::Yellow => "yellow",
            Self::Blue => "blue",
            Self::Vermilion => "vermilion",
            Self::Pink => "pink",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Fingerprint {
        let mut bytes = [0; FINGERPRINT_LEN];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::try_from(i).unwrap();
        }
        bytes[..8].copy_from_slice(&[0x5B, 0x20, 0xE7, 0xD1, 0x00, 0x3F, 0x80, 0xFF]);
        Fingerprint::from_bytes(bytes)
    }

    #[test]
    fn of_certificate_is_sha256_of_the_der() {
        // SHA-256("abc"), FIPS 180-2 appendix B.1.
        assert_eq!(
            Fingerprint::of_certificate(b"abc").to_string(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn canonical_form_round_trips() {
        let fp = sample();
        let text = fp.to_string();
        assert_eq!(text.len(), 64);
        assert!(text.starts_with("5b20e7d1003f80ff08090a"));
        assert_eq!(text.parse::<Fingerprint>(), Ok(fp));
        assert_eq!(text.to_uppercase().parse::<Fingerprint>(), Ok(fp));
    }

    #[test]
    fn parse_rejects_wrong_length_and_non_hex() {
        assert_eq!(
            "abcd".parse::<Fingerprint>(),
            Err(ParseFingerprintError::Length(4))
        );
        let mut text = sample().to_string();
        text.replace_range(10..11, "g");
        assert_eq!(
            text.parse::<Fingerprint>(),
            Err(ParseFingerprintError::NotHex('g'))
        );
        // 64 bytes but fewer characters: counted in characters, not bytes.
        let wide = "é".repeat(32);
        assert_eq!(
            wide.parse::<Fingerprint>(),
            Err(ParseFingerprintError::Length(32))
        );
    }

    #[test]
    fn short_form_is_two_groups_of_four_uppercase() {
        assert_eq!(sample().short().to_string(), "5B20 E7D1");
    }

    #[test]
    fn swatches_come_from_the_bytes_after_the_hex() {
        // 0x00 → 0, 0x3F → 1, 0x80 → 4, 0xFF → 7.
        assert_eq!(
            sample().short().swatches(),
            [Swatch::Black, Swatch::Orange, Swatch::Yellow, Swatch::Pink]
        );
    }

    #[test]
    fn every_byte_maps_to_a_swatch_and_each_is_used_evenly() {
        let mut counts = [0_u32; 8];
        for byte in 0..=u8::MAX {
            let swatch = Swatch::from_byte(byte);
            let index = Swatch::ALL.iter().position(|s| *s == swatch).unwrap();
            counts[index] += 1;
        }
        assert_eq!(counts, [32; 8]);
    }

    #[test]
    fn swatch_colours_and_names_are_distinct() {
        for (i, a) in Swatch::ALL.iter().enumerate() {
            for b in &Swatch::ALL[i + 1..] {
                assert_ne!(a.rgb(), b.rgb());
                assert_ne!(a.name(), b.name());
            }
        }
    }

    #[test]
    fn debug_shows_the_canonical_form() {
        assert_eq!(
            format!("{:?}", sample()),
            format!("Fingerprint({})", sample())
        );
    }
}
