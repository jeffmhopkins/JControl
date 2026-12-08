//! The opening of a network agent's connection (ADR-0024): the first frame each side sends.
//!
//! An agent on another machine on the LAN (`jcontrol mcp --remote`) connects to a PC's QUIC
//! endpoint with the agent ALPN id, opens one stream, and sends an [`AgentLinkOpen::Hello`]
//! naming its [`PROTOCOL_VERSION`], its release and its machine's name. The PC answers with
//! its own hello, or with [`AgentLinkOpen::Refused`] naming its versions when they differ,
//! and closes. After the two hellos, the stream carries `jcontrol mcp`'s relay frames, as the
//! local channel does.
//!
//! [`AgentLinkOpen`] is **frozen**, like [`Hello`](super::Hello): its encoding never changes,
//! so a remote agent and a PC of any two versions can still say which side to update.

use core::fmt;

use serde::{Deserialize, Serialize};

use crate::version::PROTOCOL_VERSION;

/// The longest machine or PC name an agent link hello carries, in bytes; a longer one is
/// cut by its sender and refused by its receiver.
pub const MAX_LINK_NAME_LEN: usize = 64;

/// The longest release string an agent link hello carries, in bytes.
pub const MAX_RELEASE_LEN: usize = 32;

/// Who a side of an agent link is, and what it speaks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLinkHello {
    /// The sender's [`PROTOCOL_VERSION`].
    pub protocol_version: u32,
    /// The sender's JControl release, such as `0.1.4`.
    pub release: String,
    /// The sender's machine name: the agent's machine, or the PC. Untrusted text.
    pub name: String,
}

impl AgentLinkHello {
    /// This build's hello, with its `release` and machine `name`, each cut to its limit.
    #[must_use]
    pub fn ours(release: &str, name: &str) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            release: cut(release, MAX_RELEASE_LEN),
            name: cut(name, MAX_LINK_NAME_LEN),
        }
    }

    /// Whether its fields are within their limits.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.release.len() <= MAX_RELEASE_LEN
            && self.name.len() <= MAX_LINK_NAME_LEN
            && !self
                .release
                .chars()
                .chain(self.name.chars())
                .any(char::is_control)
    }

    /// Checks the other side's hello against this one.
    ///
    /// # Errors
    ///
    /// A [`LinkMismatch`] naming both sides' versions when their protocols differ.
    pub fn check(&self, theirs: &Self) -> Result<(), LinkMismatch> {
        if self.protocol_version == theirs.protocol_version {
            Ok(())
        } else {
            Err(LinkMismatch {
                ours: self.clone(),
                theirs: theirs.clone(),
            })
        }
    }
}

/// The first frame each side of an agent link sends. Frozen: never reorder or change it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentLinkOpen {
    /// The sender's hello.
    Hello(AgentLinkHello),
    /// The sender doesn't speak the other side's protocol version: its own hello, just
    /// before it closes the connection.
    Refused(AgentLinkHello),
}

/// The two sides of an agent link speak different protocol versions, seen from one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkMismatch {
    /// This side's hello.
    pub ours: AgentLinkHello,
    /// The other side's hello.
    pub theirs: AgentLinkHello,
}

impl fmt::Display for LinkMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let newer = if self.ours.protocol_version < self.theirs.protocol_version {
            "update this side"
        } else {
            "update the other side"
        };
        write!(
            f,
            "{} runs JControl {} (protocol {}) and {} runs JControl {} (protocol {}); \
             they must match: {newer}",
            shown(&self.ours.name, "this machine"),
            shown(&self.ours.release, "?"),
            self.ours.protocol_version,
            shown(&self.theirs.name, "the other side"),
            shown(&self.theirs.release, "?"),
            self.theirs.protocol_version,
        )
    }
}

impl std::error::Error for LinkMismatch {}

/// `text` as a message may show it: control characters, such as a line break a refused
/// hello could carry into a log, become `?`, and an empty text is `empty`.
fn shown(text: &str, empty: &str) -> String {
    if text.is_empty() {
        return empty.to_owned();
    }
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// `text` cut to at most `max` bytes, at a character boundary.
fn cut(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, encode};

    #[test]
    fn both_frames_round_trip() {
        for open in [
            AgentLinkOpen::Hello(AgentLinkHello::ours("0.1.4", "jbrain")),
            AgentLinkOpen::Refused(AgentLinkHello::ours("0.1.5", "Desk-PC")),
        ] {
            let bytes = encode(&open).expect("encodes");
            assert_eq!(decode::<AgentLinkOpen>(&bytes), Ok(open));
        }
    }

    #[test]
    fn the_encoding_is_frozen() {
        let open = AgentLinkOpen::Hello(AgentLinkHello {
            protocol_version: 12,
            release: "0.1.4".into(),
            name: "jb".into(),
        });
        // Variant 0, then the version as a varint, then two length-prefixed strings.
        assert_eq!(
            encode(&open).expect("encodes"),
            [0, 12, 5, b'0', b'.', b'1', b'.', b'4', 2, b'j', b'b']
        );
    }

    #[test]
    fn a_mismatch_names_both_releases_and_protocols_and_which_side_to_update() {
        let ours = AgentLinkHello {
            protocol_version: 12,
            release: "0.1.5".into(),
            name: "jbrain".into(),
        };
        let theirs = AgentLinkHello {
            protocol_version: 13,
            release: "0.1.6".into(),
            name: "Desk-PC".into(),
        };
        let text = ours.check(&theirs).expect_err("refused").to_string();
        for part in [
            "jbrain",
            "0.1.5",
            "protocol 12",
            "Desk-PC",
            "0.1.6",
            "protocol 13",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert!(text.ends_with("update this side"), "{text}");
        assert_eq!(ours.check(&ours.clone()), Ok(()));
    }

    #[test]
    fn a_hello_with_a_line_break_is_invalid_and_never_breaks_the_message() {
        let ours = AgentLinkHello::ours("0.1.5", "jbrain");
        let theirs = AgentLinkHello {
            protocol_version: ours.protocol_version + 1,
            release: "0.1.6\nforged".into(),
            name: "Desk\r\nPC".into(),
        };
        assert!(!theirs.is_valid());
        let text = ours.check(&theirs).expect_err("refused").to_string();
        assert!(!text.contains(['\n', '\r']), "{text}");
        assert!(
            text.contains("Desk??PC") && text.contains("0.1.6?forged"),
            "{text}"
        );
    }

    #[test]
    fn long_names_are_cut_at_a_character_boundary() {
        let hello = AgentLinkHello::ours("0.1.4", &"é".repeat(40));
        assert!(hello.name.len() <= MAX_LINK_NAME_LEN);
        assert!(hello.is_valid());
        assert_eq!(hello.name, "é".repeat(32));
    }
}
