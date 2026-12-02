//! The canonical ids two PCs share, used by every crate that handles them: a PC's
//! [`Fingerprint`] and a pairing's [`TagSecret`].
//!
//! Neither is a message by itself. [`Fingerprint`] travels inside
//! [`PairRequest`](crate::msg::PairRequest), and [`TagSecret`] never crosses the wire: each PC
//! derives it from the TLS session it paired over.

use core::fmt;

pub use crate::msg::{FINGERPRINT_LEN, Fingerprint};

/// Bytes in a [`TagSecret`].
pub const TAG_SECRET_LEN: usize = 32;

/// The secret two paired PCs share, from which each makes and recognises the other's hourly
/// discovery tags (ADR-0014 › Discovery).
///
/// It is kept in the OS credential store, never in the settings file, logs or error messages
/// (R-SEC-001), so its [`Debug`](fmt::Debug) form never shows the bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct TagSecret([u8; TAG_SECRET_LEN]);

impl TagSecret {
    /// Wraps the secret's bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; TAG_SECRET_LEN]) -> Self {
        Self(bytes)
    }

    /// The secret's bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; TAG_SECRET_LEN] {
        &self.0
    }
}

impl fmt::Debug for TagSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TagSecret(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_secret_never_debugs_its_bytes() {
        let shown = format!("{:?}", TagSecret::from_bytes([0xab; TAG_SECRET_LEN]));
        assert_eq!(shown, "TagSecret(..)");
    }

    #[test]
    fn a_tag_secret_keeps_its_bytes() {
        let bytes = [7; TAG_SECRET_LEN];
        assert_eq!(TagSecret::from_bytes(bytes).as_bytes(), &bytes);
    }
}
