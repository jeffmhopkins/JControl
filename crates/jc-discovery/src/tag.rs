//! Hourly pairing tags (ADR-0014 › Discovery).
//!
//! While a PC is not discoverable it advertises one tag per pairing instead of its name and
//! fingerprint. A tag is the first [`TAG_LEN`] bytes of
//! `HMAC-SHA256(secret, TAG_CONTEXT || hour)`, where `hour` is the number of whole hours
//! since the Unix epoch as a big-endian `u64` and `secret` is the [`TagSecret`] the two PCs
//! agreed when they paired (`jc_proto`'s, the one type for it). Only a PC holding the secret can compute or recognise the
//! tag, and it changes every hour, so it can't be used to track the PC over time.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use jc_proto::TagSecret;

use crate::error::{Error, Result};

/// How many bytes of the HMAC a tag keeps: 64 bits, enough that a stranger's tag matching a
/// pairing by chance is negligible, short enough that many fit in one advertisement.
pub const TAG_LEN: usize = 8;

/// Domain separation for the tag HMAC, so the pairing secret's other uses never collide
/// with it.
pub const TAG_CONTEXT: &[u8] = b"jcontrol/discovery/tag/v1";

/// Seconds in one tag period.
const HOUR_SECS: u64 = 3600;

/// A whole hour since the Unix epoch: the period one tag is valid for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hour(pub u64);

impl Hour {
    /// The hour `time` falls in.
    ///
    /// # Errors
    /// [`Error::ClockBeforeEpoch`] when `time` is earlier than the Unix epoch.
    pub fn at(time: SystemTime) -> Result<Self> {
        let secs = time
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::ClockBeforeEpoch)?
            .as_secs();
        Ok(Self(secs / HOUR_SECS))
    }

    /// When this hour ends and the next tag takes over.
    #[must_use]
    pub fn end(self) -> SystemTime {
        let secs = self.0.saturating_add(1).saturating_mul(HOUR_SECS);
        UNIX_EPOCH + std::time::Duration::from_secs(secs)
    }

    fn prev(self) -> Option<Self> {
        self.0.checked_sub(1).map(Self)
    }

    fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// One pairing's tag for one hour.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PairingTag([u8; TAG_LEN]);

impl PairingTag {
    /// The tag `secret` gives for `hour`.
    #[must_use]
    pub fn of(secret: &TagSecret, hour: Hour) -> Self {
        // HMAC zero-pads a key shorter than the hash's 64-byte block, so this key is the same
        // HMAC key as the 32-byte secret, without the fallible variable-length constructor.
        let mut key = [0u8; 64];
        key[..32].copy_from_slice(secret.as_bytes());
        let mut mac = <Hmac<Sha256> as KeyInit>::new(&key.into());
        mac.update(TAG_CONTEXT);
        mac.update(&hour.0.to_be_bytes());
        let digest = mac.finalize().into_bytes();
        let mut tag = [0u8; TAG_LEN];
        tag.copy_from_slice(&digest[..TAG_LEN]);
        Self(tag)
    }

    /// Whether this is `secret`'s tag for `hour` or an adjacent hour. The adjacent hours
    /// cover a peer whose clock is a little off, or a tag heard just as the hour turned.
    #[must_use]
    pub fn is_from(&self, secret: &TagSecret, hour: Hour) -> bool {
        [hour.prev(), Some(hour), hour.next()]
            .into_iter()
            .flatten()
            .any(|h| Self::of(secret, h) == *self)
    }

    /// The tag's bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; TAG_LEN] {
        &self.0
    }

    /// The tag as lowercase hex, its form in the TXT record.
    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode(&self.0)
    }

    /// Parses a tag from its TXT form; `None` unless it is exactly [`TAG_LEN`] bytes of hex.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        crate::hex::decode_array(text).map(Self)
    }
}

impl fmt::Debug for PairingTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PairingTag({})", self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn secret(seed: u8) -> TagSecret {
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = seed.wrapping_add(u8::try_from(i).unwrap_or(0));
        }
        TagSecret::from_bytes(bytes)
    }

    #[test]
    fn tag_matches_reference_hmac() {
        // python3: hmac.new(bytes(range(32)),
        //     b"jcontrol/discovery/tag/v1" + (491234).to_bytes(8, "big"),
        //     hashlib.sha256).hexdigest()[:16]
        assert_eq!(
            PairingTag::of(&secret(0), Hour(491_234)).to_hex(),
            "c2843d96c4210952"
        );
    }

    #[test]
    fn tag_changes_every_hour_and_per_secret() {
        let s = secret(0);
        let tag = |s: &TagSecret, h| PairingTag::of(s, Hour(h));
        assert_ne!(tag(&s, 10), tag(&s, 11));
        assert_ne!(tag(&s, 10), tag(&secret(1), 10));
        assert_eq!(tag(&s, 10), tag(&s, 10));
    }

    #[test]
    fn recognises_adjacent_hours_only() {
        let s = secret(7);
        let now = Hour(1000);
        let tag = |h| PairingTag::of(&s, Hour(h));
        assert!(tag(999).is_from(&s, now));
        assert!(tag(1000).is_from(&s, now));
        assert!(tag(1001).is_from(&s, now));
        assert!(!tag(998).is_from(&s, now));
        assert!(!tag(1002).is_from(&s, now));
        assert!(!tag(1000).is_from(&secret(8), now));
    }

    #[test]
    fn recognises_at_the_ends_of_the_range() {
        let s = secret(3);
        assert!(PairingTag::of(&s, Hour(0)).is_from(&s, Hour(0)));
        assert!(PairingTag::of(&s, Hour(u64::MAX)).is_from(&s, Hour(u64::MAX)));
    }

    #[test]
    fn hour_from_time() {
        let t = UNIX_EPOCH + Duration::from_secs(7200 + 3599);
        let hour = Hour::at(t).unwrap();
        assert_eq!(hour, Hour(2));
        assert_eq!(hour.end(), UNIX_EPOCH + Duration::from_secs(10_800));
        assert!(matches!(
            Hour::at(UNIX_EPOCH - Duration::from_secs(1)),
            Err(Error::ClockBeforeEpoch)
        ));
    }

    #[test]
    fn tag_hex_round_trip() {
        let tag = PairingTag::of(&secret(9), Hour(5));
        assert_eq!(PairingTag::from_hex(&tag.to_hex()), Some(tag));
        assert_eq!(PairingTag::from_hex("00"), None);
        assert_eq!(PairingTag::from_hex("zz843d96c4210952"), None);
    }
}
