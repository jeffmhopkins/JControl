//! The PC a headless agent paired with (ADR-0024 › The headless build).
//!
//! At its first approval the agent pins the PC: its name, its certificate fingerprint, the
//! pairing-tag secret both ends derive from that link's TLS session, and the address it was
//! reached on. Later starts find the PC by its hourly tags, or at its last address, and
//! connect only to that fingerprint; the name is never looked up on the wire again.
//!
//! The record holds the tag secret, so it is a key file like the other two: mode `0600` in
//! the `0700` key folder, one file per PC name, under the maintainer's decision that extends
//! R-SEC-001's exception to it (option A on #193).

use std::net::SocketAddr;

use jc_net::identity::{FingerprintExt as _, parse_fingerprint};
use jc_proto::{Fingerprint, TAG_SECRET_LEN, TagSecret};
use zeroize::Zeroizing;

use super::keys::{KeyDir, KeyDirError};

/// The record's first line: its format.
const FORMAT: &str = "jcontrol-pinned-pc 1";

/// A pinned PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinnedPc {
    /// The PC's name when it was pinned, which `--remote <pc>` matches.
    pub(crate) name: String,
    /// Its certificate fingerprint: the only one the agent connects to.
    pub(crate) fingerprint: Fingerprint,
    /// The pairing-tag secret, to recognise its hourly tags.
    pub(crate) tag_secret: TagSecret,
    /// Where it was last reached, tried when no tag is heard.
    pub(crate) last_address: Option<SocketAddr>,
}

/// Why a pinned record couldn't be read or written.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PinError {
    /// The key folder refused.
    #[error(transparent)]
    Dir(#[from] KeyDirError),
    /// The file isn't a record this version wrote.
    #[error("the pinned PC record for {0} is malformed; delete it to pair again")]
    Malformed(String),
}

/// The secret store account for the PC named `name`.
fn account(name: &str) -> String {
    format!("pinned-pc:{}", name.trim().to_lowercase())
}

impl PinnedPc {
    /// The record's text: the format line, then one field per line. The secret is hex.
    fn encode(&self) -> Zeroizing<String> {
        let secret: String = self
            .tag_secret
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let address = self.last_address.map(|a| a.to_string()).unwrap_or_default();
        Zeroizing::new(format!(
            "{FORMAT}\n{}\n{}\n{secret}\n{address}\n",
            self.name,
            self.fingerprint.hex()
        ))
    }

    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != FORMAT {
            return None;
        }
        let name = lines.next()?.to_owned();
        let fingerprint = parse_fingerprint(lines.next()?).ok()?;
        let hex = lines.next()?;
        if hex.len() != TAG_SECRET_LEN * 2 {
            return None;
        }
        let mut secret = Zeroizing::new([0u8; TAG_SECRET_LEN]);
        for (i, byte) in secret.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        let last_address = match lines.next().unwrap_or_default() {
            "" => None,
            address => Some(address.parse().ok()?),
        };
        Some(Self {
            name,
            fingerprint,
            tag_secret: TagSecret::from_bytes(*secret),
            last_address,
        })
    }

    /// The record for the PC named `name`, ignoring case; `None` when it isn't pinned.
    ///
    /// # Errors
    ///
    /// [`PinError`] when the folder refuses or the record is malformed.
    pub(crate) fn load(dir: &KeyDir, name: &str) -> Result<Option<Self>, PinError> {
        let Some(bytes) = dir.read(&dir.file_for(&account(name)))? else {
            return Ok(None);
        };
        std::str::from_utf8(&bytes)
            .ok()
            .and_then(Self::decode)
            .map(Some)
            .ok_or_else(|| PinError::Malformed(name.to_owned()))
    }

    /// Writes the record, replacing any for the same name.
    ///
    /// # Errors
    ///
    /// [`PinError::Dir`] when the folder refuses.
    pub(crate) fn save(&self, dir: &KeyDir) -> Result<(), PinError> {
        dir.write(
            &dir.file_for(&account(&self.name)),
            self.encode().as_bytes(),
        )?;
        Ok(())
    }

    /// Deletes the record for `name`, such as when the PC removed this agent.
    ///
    /// # Errors
    ///
    /// [`PinError::Dir`] when the folder refuses.
    pub(crate) fn forget(dir: &KeyDir, name: &str) -> Result<(), PinError> {
        dir.remove(&dir.file_for(&account(name)))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn desk() -> PinnedPc {
        PinnedPc {
            name: "Desk PC".into(),
            fingerprint: Fingerprint([7; 32]),
            tag_secret: TagSecret::from_bytes([0xa5; 32]),
            last_address: Some(SocketAddr::from(([192, 168, 1, 20], 47000))),
        }
    }

    #[test]
    fn a_pinned_pc_is_kept_0600_and_found_by_its_name_in_any_case() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let dir = KeyDir::at(scratch.path().join("keys"));
        assert_eq!(PinnedPc::load(&dir, "Desk PC").expect("load"), None);
        desk().save(&dir).expect("save");
        let file = dir.file_for(&account("desk pc"));
        let mode = std::fs::metadata(&file).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(PinnedPc::load(&dir, "desk pc").expect("load"), Some(desk()));
        dir.check().expect("the record passes the folder's check");
        PinnedPc::forget(&dir, "DESK PC").expect("forget");
        assert_eq!(PinnedPc::load(&dir, "Desk PC").expect("load"), None);
    }

    #[test]
    fn a_pc_with_no_known_address_round_trips() {
        let pc = PinnedPc {
            last_address: None,
            ..desk()
        };
        assert_eq!(PinnedPc::decode(&pc.encode()), Some(pc));
    }

    #[test]
    fn a_malformed_record_is_an_error_never_a_pairing() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let dir = KeyDir::at(scratch.path().join("keys"));
        desk().save(&dir).expect("save");
        let file = dir.file_for(&account("Desk PC"));
        std::fs::write(&file, "jcontrol-pinned-pc 1\nDesk PC\nnot hex\n").expect("write");
        assert!(matches!(
            PinnedPc::load(&dir, "Desk PC"),
            Err(PinError::Malformed(_))
        ));
        assert_eq!(PinnedPc::decode("something else"), None);
    }

    #[test]
    fn the_record_never_debugs_its_secret() {
        assert!(!format!("{:?}", desk()).contains("a5"));
    }
}
