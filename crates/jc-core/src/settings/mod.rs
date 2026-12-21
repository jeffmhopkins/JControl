//! The settings file and the pairing store.
//!
//! Settings are TOML in the user's config folder ([`settings_path`]), with a `schema` number
//! ([`SETTINGS_SCHEMA`]). A file at an older schema is migrated forward on load, never back;
//! one at a newer schema is refused and left as it is. The file holds this PC's name, one
//! entry per paired PC (its fingerprint, name and last address, and whether Command and Ctrl
//! swap for it, written only when off) and the screen layout
//! ([`Layout`], where each PC sits, this one included), then the agent switches and paired
//! agents ([`AgentSettings`], left out while they are as on install) and the folder received
//! files land in ([`TransferSettings`], left out until the user picks one). Each pairing's tag
//! secret is kept in the credential store ([`SecretStore`]), never in the file.
//!
//! ```toml
//! schema = 11
//! name = "Desk"
//!
//! [[paired]]
//! fingerprint = "<64 hex digits>"
//! name = "Laptop"
//! last_address = "192.168.1.20:47100"
//!
//! [[layout.pc]]
//! fingerprint = "<64 hex digits>"
//! x = 1920
//! y = 0
//!
//! [agents]
//! allow = true
//! screenshots = true
//!
//! [transfers]
//! landing = "D:\\Inbox"
//! ```

mod agents;
mod migrate;
pub(crate) mod paths;
pub mod schema;
mod secrets;
mod transfers;

use std::fs;
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::layout::Layout;

pub use agents::{
    AgentAbility, AgentLauncher, AgentMachine, AgentOrigin, AgentSettings, AgentSwitch,
    AgentSwitches, PairedAgent,
};
pub use paths::{SETTINGS_FILE, config_dir, settings_path};
pub use schema::SETTINGS_SCHEMA;
pub use secrets::{
    CREDENTIAL_SERVICE, MemorySecretStore, SecretStore, SecretStoreError, TAG_SECRET_LEN,
    TagSecret, tag_secret_account,
};
pub use transfers::{InvalidLanding, TransferSettings, checked_landing};

/// A PC's id: the SHA-256 fingerprint of its identity certificate. `jc_proto`'s, the one type
/// for it; the settings file writes it as 64 lowercase hex digits ([`fingerprint_hex`]).
pub use jc_proto::Fingerprint;

/// The settings file's text form of a [`Fingerprint`]: 64 hex digits, written lowercase and
/// read in either case. Use it as `#[serde(with = "fingerprint_hex")]`.
pub mod fingerprint_hex {
    use jc_net::identity::{FingerprintExt as _, parse_fingerprint};
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    use super::Fingerprint;

    /// Writes `fingerprint` as 64 lowercase hex digits.
    ///
    /// # Errors
    /// When the serializer fails.
    pub fn serialize<S: Serializer>(fingerprint: &Fingerprint, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&fingerprint.hex())
    }

    /// Reads 64 hex digits, in either case.
    ///
    /// # Errors
    /// When the text isn't 64 hex digits.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Fingerprint, D::Error> {
        let text = String::deserialize(d)?;
        parse_fingerprint(&text).map_err(D::Error::custom)
    }
}

/// A fingerprint as 64 lowercase hex digits, for messages.
pub(crate) fn hex(fingerprint: &Fingerprint) -> jc_net::identity::FingerprintHex {
    jc_net::identity::FingerprintExt::hex(fingerprint)
}

/// A PC this one is paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedPc {
    /// The PC's id, pinned at pairing.
    #[serde(with = "fingerprint_hex")]
    pub fingerprint: Fingerprint,
    /// The name the PC gave itself, as last seen.
    pub name: String,
    /// Where it was last reached, if it ever was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_address: Option<SocketAddr>,
    /// Whether Command and Ctrl swap while this PC's keyboard drives that one, when one of
    /// the two is a Mac and the other isn't (ADR-0023). On unless the user turned it off.
    #[serde(default = "on", skip_serializing_if = "is_on")]
    pub swap_command_ctrl: bool,
}

const fn on() -> bool {
    true
}

const fn is_on(value: &bool) -> bool {
    *value
}

impl PairedPc {
    /// A newly paired PC, never reached yet, with every per-PC switch as on install.
    #[must_use]
    pub fn new(fingerprint: Fingerprint, name: impl Into<String>) -> Self {
        Self {
            fingerprint,
            name: name.into(),
            last_address: None,
            swap_command_ctrl: true,
        }
    }
}

/// The settings, as held in memory. Its `schema` is always [`SETTINGS_SCHEMA`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// This PC's name, shown to other PCs.
    pub name: String,
    /// One entry per paired PC, each fingerprint at most once.
    #[serde(default)]
    paired: Vec<PairedPc>,
    /// Where each PC's monitors sit, this PC's included. A PC leaves it when it is unpaired.
    #[serde(default, skip_serializing_if = "Layout::is_empty")]
    pub layout: Layout,
    /// The agent switches and paired agents (ADR-0017), all off and empty on install.
    #[serde(default, skip_serializing_if = "AgentSettings::is_default")]
    pub agents: AgentSettings,
    /// Where received files land.
    #[serde(default, skip_serializing_if = "TransferSettings::is_default")]
    pub transfers: TransferSettings,
}

/// Settings read from a file or text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// The settings, at [`SETTINGS_SCHEMA`].
    pub settings: Settings,
    /// The older schema the file was migrated from, if it was. The caller saves the settings
    /// to write the migration back.
    pub migrated_from: Option<u32>,
}

/// Why settings text was refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidSettings {
    /// The text isn't TOML, or doesn't have the settings' shape.
    #[error("not valid settings TOML")]
    Toml(#[source] toml::de::Error),
    /// There is no `schema` number.
    #[error("no `schema` number")]
    MissingSchema,
    /// `schema` isn't a whole number of 1 or more.
    #[error("`schema` is not a whole number of 1 or more")]
    BadSchema,
    /// The file was written by a newer build. It is left as it is.
    #[error("schema {found} is newer than this build's schema {supported}")]
    NewerSchema {
        /// The file's schema.
        found: u32,
        /// [`SETTINGS_SCHEMA`].
        supported: u32,
    },
    /// A forward migration step failed.
    #[error("migrating from schema {from} failed: {reason}")]
    Migration {
        /// The schema the failing step starts from.
        from: u32,
        /// What the step couldn't do.
        reason: &'static str,
    },
    /// The same PC is listed twice.
    #[error("PC {} is listed twice", hex(.0))]
    DuplicatePairing(Fingerprint),
    /// The same agent is listed twice.
    #[error("agent {} is listed twice", hex(.0))]
    DuplicateAgent(Fingerprint),
}

/// A settings file failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// The environment names no config folder (`APPDATA` on Windows, `XDG_CONFIG_HOME` or
    /// `HOME` elsewhere).
    #[error("no config folder: the environment names none")]
    NoConfigDir,
    /// The file couldn't be read.
    #[error("cannot read settings file {path}")]
    Read {
        /// The settings file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
    /// The file couldn't be written.
    #[error("cannot write settings file {path}")]
    Write {
        /// The settings file.
        path: PathBuf,
        /// The I/O error.
        #[source]
        source: io::Error,
    },
    /// The file was read but refused.
    #[error("settings file {path} is refused")]
    Invalid {
        /// The settings file.
        path: PathBuf,
        /// Why.
        #[source]
        source: InvalidSettings,
    },
    /// The settings couldn't be encoded as TOML.
    #[error("cannot encode settings as TOML")]
    Encode(#[source] toml::ser::Error),
}

/// A pairing store failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PairingError {
    /// No PC with this fingerprint is paired.
    #[error("PC {} is not paired", hex(.0))]
    NotPaired(Fingerprint),
    /// The PC is paired but the credential store has no tag secret for it.
    #[error("no tag secret is stored for PC {}", hex(.0))]
    NoSecret(Fingerprint),
    /// The credential store holds something other than a tag secret for the PC.
    #[error("the stored tag secret for PC {} has the wrong length", hex(.0))]
    BadSecret(Fingerprint),
    /// The credential store failed.
    #[error("credential store failure")]
    Store(#[from] SecretStoreError),
}

impl Settings {
    /// Fresh settings for a PC named `name`, with nothing paired.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            paired: Vec::new(),
            layout: Layout::new(),
            agents: AgentSettings::default(),
            transfers: TransferSettings::default(),
        }
    }

    /// Reads settings from TOML text, migrating an older schema forward.
    ///
    /// # Errors
    /// When the text isn't valid settings, or its schema is newer than [`SETTINGS_SCHEMA`].
    pub fn from_toml(text: &str) -> Result<Loaded, InvalidSettings> {
        let mut table: toml::Table = text.parse().map_err(InvalidSettings::Toml)?;
        let found = migrate::migrate(&mut table)?;
        table.remove("schema");
        let settings: Self = toml::Value::Table(table)
            .try_into()
            .map_err(InvalidSettings::Toml)?;
        settings.check_unique()?;
        Ok(Loaded {
            settings,
            migrated_from: (found < SETTINGS_SCHEMA).then_some(found),
        })
    }

    /// The settings as TOML text at [`SETTINGS_SCHEMA`].
    ///
    /// # Errors
    /// When TOML can't encode a value.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        Ok(format!(
            "schema = {SETTINGS_SCHEMA}\n{}",
            toml::to_string(self)?
        ))
    }

    /// Loads the settings file at `path`, or `None` when there is none yet.
    ///
    /// # Errors
    /// When the file can't be read or is refused. A refused file is never changed.
    pub fn load(path: &Path) -> Result<Option<Loaded>, SettingsError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(SettingsError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        Self::from_toml(&text)
            .map(Some)
            .map_err(|source| SettingsError::Invalid {
                path: path.to_owned(),
                source,
            })
    }

    /// Saves the settings to `path`, creating its folder. The file is replaced whole: a
    /// temporary file beside it is written and renamed over it, so a crash leaves either the
    /// old file or the new one.
    ///
    /// # Errors
    /// When the settings can't be encoded or the file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        let text = self.to_toml().map_err(SettingsError::Encode)?;
        let write_err = |source| SettingsError::Write {
            path: path.to_owned(),
            source,
        };
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(write_err)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let written = (|| {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp, path)
        })();
        if let Err(source) = written {
            // Best effort: the temporary file is useless once the save has failed.
            let _ = fs::remove_file(&tmp);
            return Err(write_err(source));
        }
        Ok(())
    }

    /// The paired PCs, in the order they were paired.
    #[must_use]
    pub fn paired(&self) -> &[PairedPc] {
        &self.paired
    }

    /// The paired PC with this fingerprint.
    #[must_use]
    pub fn paired_pc(&self, fingerprint: &Fingerprint) -> Option<&PairedPc> {
        self.paired.iter().find(|pc| &pc.fingerprint == fingerprint)
    }

    /// Pairs with `pc`: stores its tag secret in `store`, then adds its entry. Pairing again
    /// with a PC already paired replaces its entry and secret, keeping its place.
    ///
    /// # Errors
    /// When the store can't be written; the settings are then unchanged.
    pub fn pair(
        &mut self,
        pc: PairedPc,
        secret: &TagSecret,
        store: &dyn SecretStore,
    ) -> Result<(), PairingError> {
        store.set(&tag_secret_account(&pc.fingerprint), secret.as_bytes())?;
        match self
            .paired
            .iter_mut()
            .find(|p| p.fingerprint == pc.fingerprint)
        {
            Some(existing) => *existing = pc,
            None => self.paired.push(pc),
        }
        Ok(())
    }

    /// Unpairs the PC with this fingerprint: deletes its tag secret from `store`, then removes
    /// its entry and its place in the layout, and returns the entry.
    ///
    /// # Errors
    /// [`PairingError::NotPaired`] when it isn't paired, or a store failure; either way the
    /// settings are unchanged, so unpairing can be tried again.
    pub fn unpair(
        &mut self,
        fingerprint: &Fingerprint,
        store: &dyn SecretStore,
    ) -> Result<PairedPc, PairingError> {
        let index = self
            .paired
            .iter()
            .position(|pc| &pc.fingerprint == fingerprint)
            .ok_or_else(|| PairingError::NotPaired(*fingerprint))?;
        store.delete(&tag_secret_account(fingerprint))?;
        self.layout.remove(fingerprint);
        Ok(self.paired.remove(index))
    }

    /// The tag secret shared with a paired PC, read from `store`.
    ///
    /// # Errors
    /// When the PC isn't paired, the store has no valid secret for it, or the store fails.
    pub fn tag_secret(
        &self,
        fingerprint: &Fingerprint,
        store: &dyn SecretStore,
    ) -> Result<TagSecret, PairingError> {
        if self.paired_pc(fingerprint).is_none() {
            return Err(PairingError::NotPaired(*fingerprint));
        }
        let bytes = store
            .get(&tag_secret_account(fingerprint))?
            .ok_or_else(|| PairingError::NoSecret(*fingerprint))?;
        let bytes: [u8; TAG_SECRET_LEN] = bytes
            .try_into()
            .map_err(|_| PairingError::BadSecret(*fingerprint))?;
        Ok(TagSecret::from_bytes(bytes))
    }

    /// Records the name a paired PC now gives itself.
    ///
    /// # Errors
    /// [`PairingError::NotPaired`] when it isn't paired.
    pub fn set_paired_name(
        &mut self,
        fingerprint: &Fingerprint,
        name: impl Into<String>,
    ) -> Result<(), PairingError> {
        self.paired_mut(fingerprint)?.name = name.into();
        Ok(())
    }

    /// Records the address a paired PC was last reached at.
    ///
    /// # Errors
    /// [`PairingError::NotPaired`] when it isn't paired.
    pub fn set_last_address(
        &mut self,
        fingerprint: &Fingerprint,
        address: SocketAddr,
    ) -> Result<(), PairingError> {
        self.paired_mut(fingerprint)?.last_address = Some(address);
        Ok(())
    }

    /// Turns a paired PC's Command and Ctrl switch on or off.
    ///
    /// # Errors
    /// [`PairingError::NotPaired`] when it isn't paired.
    pub fn set_command_ctrl_swap(
        &mut self,
        fingerprint: &Fingerprint,
        on: bool,
    ) -> Result<(), PairingError> {
        self.paired_mut(fingerprint)?.swap_command_ctrl = on;
        Ok(())
    }

    fn paired_mut(&mut self, fingerprint: &Fingerprint) -> Result<&mut PairedPc, PairingError> {
        self.paired
            .iter_mut()
            .find(|pc| &pc.fingerprint == fingerprint)
            .ok_or_else(|| PairingError::NotPaired(*fingerprint))
    }

    fn check_unique(&self) -> Result<(), InvalidSettings> {
        for (i, pc) in self.paired.iter().enumerate() {
            if self.paired[..i]
                .iter()
                .any(|p| p.fingerprint == pc.fingerprint)
            {
                return Err(InvalidSettings::DuplicatePairing(pc.fingerprint));
            }
        }
        self.agents.check_unique()
    }
}

#[cfg(test)]
mod tests;
