//! The hello exchange: the first message each side sends on a new connection.
//!
//! Each PC sends [`Hello`] with its [`PROTOCOL_VERSION`] and reads the other's. A PC that
//! doesn't speak the other's version sends [`HelloRefused`], naming both versions, and
//! closes the connection; the other side shows that as a [`VersionMismatch`].
//!
//! Both messages are **frozen**: their encoding, and their place at the front of
//! [`Message`](super::Message), never change, so builds of any two versions can read each
//! other's hello and say why they can't talk.
//!
//! Right behind its [`Hello`], each PC sends its [`Platform`] (ADR-0023), so a Mac knows
//! when to swap Command and Ctrl. It is a message of its own, not a field of the hello, so
//! the hello stays frozen: a PC that refuses the hello never reads it.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::version::PROTOCOL_VERSION;

/// The first message on a connection: which protocol version the sender speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The sender's [`PROTOCOL_VERSION`].
    pub protocol_version: u32,
}

impl Hello {
    /// The hello this build sends.
    #[must_use]
    pub const fn ours() -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
        }
    }

    /// Checks a hello received from the other PC against this build's version.
    ///
    /// # Errors
    /// A [`VersionMismatch`] naming both versions when they differ. Send its
    /// [`refusal`](VersionMismatch::refusal) and close the connection.
    pub const fn check(&self) -> Result<(), VersionMismatch> {
        if self.protocol_version == PROTOCOL_VERSION {
            Ok(())
        } else {
            Err(VersionMismatch {
                ours: PROTOCOL_VERSION,
                theirs: self.protocol_version,
            })
        }
    }
}

/// The operating system a PC runs, sent right behind its [`Hello`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Platform {
    /// Windows.
    Windows,
    /// Linux, and any other desktop that isn't Windows or a Mac.
    Linux,
    /// macOS.
    Mac,
}

impl Platform {
    /// The platform this build runs on.
    #[must_use]
    pub const fn ours() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }

    /// Whether this is a Mac, whose Command key does what Ctrl does elsewhere.
    #[must_use]
    pub const fn is_mac(self) -> bool {
        matches!(self, Self::Mac)
    }
}

/// Sent in answer to a [`Hello`] whose version the sender doesn't speak, just before it
/// closes the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloRefused {
    /// The version the refusing PC speaks.
    pub speaks: u32,
    /// The version it received, and refused.
    pub received: u32,
}

impl HelloRefused {
    /// The mismatch as the PC that receives this refusal sees it.
    #[must_use]
    pub const fn mismatch(&self) -> VersionMismatch {
        VersionMismatch {
            ours: self.received,
            theirs: self.speaks,
        }
    }
}

/// Two PCs speak different protocol versions, seen from one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionMismatch {
    /// The version this PC speaks.
    pub ours: u32,
    /// The version the other PC speaks.
    pub theirs: u32,
}

impl VersionMismatch {
    /// The [`HelloRefused`] this PC sends the other one.
    #[must_use]
    pub const fn refusal(&self) -> HelloRefused {
        HelloRefused {
            speaks: self.ours,
            received: self.theirs,
        }
    }
}

impl fmt::Display for VersionMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "this PC speaks protocol version {} and the other PC speaks version {}; \
             update both to the same JControl version",
            self.ours, self.theirs
        )
    }
}

impl std::error::Error for VersionMismatch {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, encode};

    #[test]
    fn hello_round_trips() {
        let hello = Hello::ours();
        let bytes = encode(&hello).expect("encodes");
        assert_eq!(decode::<Hello>(&bytes), Ok(hello));
    }

    #[test]
    fn every_platform_round_trips() {
        for platform in [Platform::Windows, Platform::Linux, Platform::Mac] {
            let bytes = encode(&platform).expect("encodes");
            assert_eq!(decode::<Platform>(&bytes), Ok(platform));
        }
    }

    #[test]
    fn this_build_names_its_own_platform() {
        let ours = Platform::ours();
        assert_eq!(ours.is_mac(), cfg!(target_os = "macos"));
        assert_eq!(ours == Platform::Windows, cfg!(target_os = "windows"));
    }

    #[test]
    fn hello_refused_round_trips() {
        let refused = HelloRefused {
            speaks: 3,
            received: 300,
        };
        let bytes = encode(&refused).expect("encodes");
        assert_eq!(decode::<HelloRefused>(&bytes), Ok(refused));
    }

    #[test]
    fn our_own_version_is_accepted() {
        assert_eq!(Hello::ours().check(), Ok(()));
    }

    #[test]
    fn another_version_is_refused_naming_both() {
        let theirs = PROTOCOL_VERSION + 1;
        let mismatch = Hello {
            protocol_version: theirs,
        }
        .check()
        .expect_err("refused");
        assert_eq!(
            mismatch,
            VersionMismatch {
                ours: PROTOCOL_VERSION,
                theirs
            }
        );
        let text = mismatch.to_string();
        assert!(
            text.contains(&format!("version {PROTOCOL_VERSION}")),
            "{text}"
        );
        assert!(text.contains(&format!("version {theirs}")), "{text}");
    }

    #[test]
    fn the_refused_side_sees_the_same_two_versions_mirrored() {
        let at_refuser = VersionMismatch { ours: 2, theirs: 5 };
        let at_refused = at_refuser.refusal().mismatch();
        assert_eq!(at_refused, VersionMismatch { ours: 5, theirs: 2 });
    }
}
