//! The pairing store as the rest of the program uses it: the settings' paired PCs and their
//! tag secrets behind one lock, saved on every change, and the pins the transport trusts.
//!
//! A PC enters the store only through [`PairingStore::pair`], which
//! [`Peers`](crate::session::Peers) calls on the user's Approve (or, on the asking PC, on the
//! other PC's Approve on a connection it opened to pair), and leaves it through
//! [`PairingStore::unpair`], on the user's delete or the other PC's Unpair (R-NET-003). The
//! transport reads the same store as its [`Pins`], so a removed pairing is refused at once,
//! on open connections too.
//!
//! Each pairing's [`TagSecret`] is never sent: both PCs derive it from the TLS session they
//! paired over ([`tag_secret_of`]), so only those two hold it.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use jc_discovery::advert::{Advert, Found, MAX_NAME_LEN};
use jc_discovery::tag::Hour;
use jc_net::transport::{AgentLink, Connection, Pins, TransportError};
use jc_proto::{TAG_SECRET_LEN, TagSecret};

use crate::layout::Layout;
use crate::settings::{Fingerprint, PairedPc, PairingError, SecretStore, Settings, SettingsError};

/// The TLS exporter label the pairing's tag secret is derived under (RFC 8446 § 7.5).
pub const TAG_SECRET_LABEL: &[u8] = b"EXPORTER-jcontrol-pairing-tag-secret";

/// The tag secret two PCs agree when they pair: keying material exported from the TLS session
/// of the connection they paired over. Both ends get the same bytes; nobody else can.
///
/// # Errors
///
/// [`TransportError::KeyingMaterial`] if TLS can't export it.
pub fn tag_secret_of(connection: &Connection) -> Result<TagSecret, TransportError> {
    let mut bytes = [0; TAG_SECRET_LEN];
    connection.export_keying_material(&mut bytes, TAG_SECRET_LABEL, b"")?;
    Ok(TagSecret::from_bytes(bytes))
}

/// The TLS exporter context of a network agent's tag secret (ADR-0024), so it never equals
/// a PC pairing's even from the same session keys.
pub const AGENT_TAG_CONTEXT: &[u8] = b"agent";

/// The tag secret a PC and a network agent's machine agree when the agent is approved
/// (ADR-0024): keying material exported from their link's TLS session. The PC advertises an
/// hourly tag from it, so the agent finds the PC again without the PC's name on the wire.
///
/// # Errors
///
/// [`TransportError::KeyingMaterial`] if TLS can't export it.
pub fn agent_tag_secret_of(link: &AgentLink) -> Result<TagSecret, TransportError> {
    let mut bytes = [0; TAG_SECRET_LEN];
    link.export_keying_material(&mut bytes, TAG_SECRET_LABEL, AGENT_TAG_CONTEXT)?;
    Ok(TagSecret::from_bytes(bytes))
}

/// Why the pairing store couldn't change.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// The pairing, or its secret, couldn't be changed.
    #[error(transparent)]
    Pairing(#[from] PairingError),
    /// The change was made in memory, but the settings file couldn't be saved.
    #[error(transparent)]
    Save(#[from] SettingsError),
    /// The name is empty, or longer than an advertisement carries.
    #[error("a PC's name must be 1 to {MAX_NAME_LEN} bytes")]
    Name,
}

/// The settings and the credential store, shared by the transport and the pairing flow.
pub struct PairingStore {
    settings: RwLock<Settings>,
    secrets: Arc<dyn SecretStore + Send + Sync>,
    path: Option<PathBuf>,
}

impl std::fmt::Debug for PairingStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingStore")
            .field("paired", &self.read().paired().len())
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl PairingStore {
    /// A store over `settings`, keeping tag secrets in `secrets`. With a `path`, every change
    /// is saved there ([`Settings::save`]); without one, changes stay in memory.
    #[must_use]
    pub fn new(
        settings: Settings,
        secrets: Arc<dyn SecretStore + Send + Sync>,
        path: Option<PathBuf>,
    ) -> Self {
        Self {
            settings: RwLock::new(settings),
            secrets,
            path,
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, Settings> {
        self.settings.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Settings> {
        self.settings
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, settings: &Settings) -> Result<(), StoreError> {
        if let Some(path) = &self.path {
            settings.save(path)?;
        }
        Ok(())
    }

    /// A copy of the settings as they stand.
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.read().clone()
    }

    /// This PC's name.
    #[must_use]
    pub fn name(&self) -> String {
        self.read().name.clone()
    }

    /// Renames this PC, and saves. Other PCs see the new name the next time it advertises
    /// as discoverable or asks to pair.
    ///
    /// # Errors
    ///
    /// [`StoreError::Name`] for an empty name or one longer than an advertisement carries
    /// ([`MAX_NAME_LEN`] bytes), leaving the name as it was; [`StoreError::Save`] if the file
    /// can't be written, in which case the old name is restored.
    pub fn set_name(&self, name: &str) -> Result<(), StoreError> {
        let name = name.trim();
        if name.is_empty() || name.len() > MAX_NAME_LEN {
            return Err(StoreError::Name);
        }
        let mut settings = self.write();
        if settings.name == name {
            return Ok(());
        }
        let old = std::mem::replace(&mut settings.name, name.to_owned());
        if let Err(e) = self.save(&settings) {
            settings.name = old;
            return Err(e);
        }
        Ok(())
    }

    /// The screen layout, as last saved.
    #[must_use]
    pub fn layout(&self) -> Layout {
        self.read().layout.clone()
    }

    /// Replaces the screen layout, and saves.
    ///
    /// # Errors
    ///
    /// [`StoreError::Save`] if the file can't be written, in which case the old layout is
    /// restored.
    pub fn set_layout(&self, layout: Layout) -> Result<(), StoreError> {
        let mut settings = self.write();
        if settings.layout == layout {
            return Ok(());
        }
        let old = std::mem::replace(&mut settings.layout, layout);
        if let Err(e) = self.save(&settings) {
            settings.layout = old;
            return Err(e);
        }
        Ok(())
    }

    /// The folder the user chose for received files, if they chose one; until then files
    /// land in `Downloads/JControl`.
    #[must_use]
    pub fn landing_folder(&self) -> Option<PathBuf> {
        self.read().transfers.landing.clone()
    }

    /// Makes `folder` the landing folder, and saves.
    ///
    /// # Errors
    ///
    /// [`StoreError::Save`] if the file can't be written, in which case the old folder is
    /// restored.
    pub fn set_landing_folder(&self, folder: PathBuf) -> Result<(), StoreError> {
        let mut settings = self.write();
        if settings.transfers.landing.as_ref() == Some(&folder) {
            return Ok(());
        }
        let old = settings.transfers.landing.replace(folder);
        if let Err(e) = self.save(&settings) {
            settings.transfers.landing = old;
            return Err(e);
        }
        Ok(())
    }

    /// The paired PCs, in the order they were paired.
    #[must_use]
    pub fn paired(&self) -> Vec<PairedPc> {
        self.read().paired().to_vec()
    }

    /// The paired PC with this fingerprint.
    #[must_use]
    pub fn paired_pc(&self, fingerprint: &Fingerprint) -> Option<PairedPc> {
        self.read().paired_pc(fingerprint).cloned()
    }

    /// Pairs with `pc`, keeping `secret` in the credential store, and saves. All or nothing:
    /// if the pairing can't be saved, it is undone, so what this PC trusts never differs from
    /// what it would trust after a restart, and the caller can answer no.
    ///
    /// # Errors
    ///
    /// [`StoreError::Pairing`] if the credential store fails; [`StoreError::Save`] if the file
    /// can't be written. Either way the pairing is as it was before: a PC that wasn't paired
    /// isn't pinned, and one that was keeps its entry and, where it could be read, its secret.
    pub fn pair(&self, pc: PairedPc, secret: &TagSecret) -> Result<(), StoreError> {
        let mut settings = self.write();
        let fingerprint = pc.fingerprint;
        let before = settings.clone();
        let previous = settings.paired_pc(&fingerprint).cloned().map(|old| {
            let old_secret = settings.tag_secret(&fingerprint, self.secrets.as_ref());
            (old, old_secret)
        });
        settings.pair(pc, secret, self.secrets.as_ref())?;
        if let Err(e) = self.save(&settings) {
            // Best effort on the credential store: the entry itself is always restored.
            match previous {
                None => {
                    let _ = settings.unpair(&fingerprint, self.secrets.as_ref());
                }
                Some((old, Ok(old_secret))) => {
                    let _ = settings.pair(old, &old_secret, self.secrets.as_ref());
                }
                Some((_, Err(_))) => {}
            }
            *settings = before;
            return Err(e);
        }
        Ok(())
    }

    /// Deletes the pairing with `fingerprint` and its secret, and saves. The transport refuses
    /// the PC from this moment.
    ///
    /// # Errors
    ///
    /// As [`PairingStore::pair`]; [`PairingError::NotPaired`] if it isn't paired.
    pub fn unpair(&self, fingerprint: &Fingerprint) -> Result<PairedPc, StoreError> {
        let mut settings = self.write();
        let removed = settings.unpair(fingerprint, self.secrets.as_ref())?;
        self.save(&settings)?;
        Ok(removed)
    }

    /// Records where a paired PC was reached, and saves if that changed it.
    ///
    /// # Errors
    ///
    /// As [`PairingStore::pair`]; [`PairingError::NotPaired`] if it isn't paired.
    pub fn set_last_address(
        &self,
        fingerprint: &Fingerprint,
        address: SocketAddr,
    ) -> Result<(), StoreError> {
        let mut settings = self.write();
        let unchanged = settings
            .paired_pc(fingerprint)
            .is_some_and(|pc| pc.last_address == Some(address));
        if unchanged {
            return Ok(());
        }
        settings.set_last_address(fingerprint, address)?;
        self.save(&settings)
    }

    /// Turns a paired PC's Command and Ctrl switch on or off, and saves if that changed it.
    ///
    /// # Errors
    ///
    /// [`PairingError::NotPaired`] if it isn't paired; [`StoreError::Save`] if the file can't
    /// be written, in which case the switch is restored.
    pub fn set_command_ctrl_swap(
        &self,
        fingerprint: &Fingerprint,
        on: bool,
    ) -> Result<(), StoreError> {
        let mut settings = self.write();
        let before = settings
            .paired_pc(fingerprint)
            .map(|pc| pc.swap_command_ctrl)
            .ok_or(PairingError::NotPaired(*fingerprint))?;
        if before == on {
            return Ok(());
        }
        settings.set_command_ctrl_swap(fingerprint, on)?;
        if let Err(e) = self.save(&settings) {
            settings.set_command_ctrl_swap(fingerprint, before)?;
            return Err(e);
        }
        Ok(())
    }

    /// The tag secret shared with a paired PC.
    ///
    /// # Errors
    ///
    /// When it isn't paired, or the credential store has no valid secret for it.
    pub fn tag_secret(&self, fingerprint: &Fingerprint) -> Result<TagSecret, PairingError> {
        self.read().tag_secret(fingerprint, self.secrets.as_ref())
    }

    /// The paired PCs whose tag a found advertisement carries, for `hour` or an adjacent
    /// one. A pairing whose secret can't be read is skipped.
    #[must_use]
    pub fn recognise(&self, found: &Found, hour: Hour) -> Vec<Fingerprint> {
        let known: Vec<(Fingerprint, TagSecret)> = self
            .paired()
            .into_iter()
            .filter_map(|pc| {
                let secret = self.tag_secret(&pc.fingerprint).ok()?;
                Some((pc.fingerprint, secret))
            })
            .collect();
        found
            .sighting
            .recognise(known.iter().map(|(fp, secret)| (*fp, secret)), hour)
    }

    /// What this PC advertises for `hour`: its name and fingerprint while `discoverable`,
    /// otherwise one tag per pairing whose secret can be read (ADR-0014 › Discovery).
    #[must_use]
    pub fn advert(
        &self,
        fingerprint: Fingerprint,
        port: u16,
        discoverable: bool,
        hour: Hour,
    ) -> Advert {
        if discoverable {
            return Advert::Discoverable {
                name: self.name(),
                fingerprint,
                port,
            };
        }
        let mut secrets: Vec<TagSecret> = self
            .paired()
            .iter()
            .filter_map(|pc| self.tag_secret(&pc.fingerprint).ok())
            .collect();
        secrets.extend(
            self.agent_machines_here(&fingerprint)
                .iter()
                .filter_map(|machine| self.agent_machine_secret(machine)),
        );
        Advert::private(port, &secrets, hour)
    }

    /// The machines of the network agents approved on this PC, `me`, each once.
    fn agent_machines_here(&self, me: &Fingerprint) -> Vec<Fingerprint> {
        let mut machines: Vec<Fingerprint> = self
            .read()
            .agents
            .paired()
            .iter()
            .filter(|a| &a.pc == me)
            .filter_map(|a| a.machine.as_ref().map(|m| m.fingerprint))
            .collect();
        machines.sort_by_key(|m| m.0);
        machines.dedup();
        machines
    }

    /// Keeps the tag secret agreed with a network agent's `machine` in the credential
    /// store (ADR-0024).
    ///
    /// # Errors
    ///
    /// [`StoreError::Pairing`] if the credential store fails.
    pub fn set_agent_machine_secret(
        &self,
        machine: &Fingerprint,
        secret: &TagSecret,
    ) -> Result<(), StoreError> {
        self.secrets
            .set(
                &crate::settings::tag_secret_account(machine),
                secret.as_bytes(),
            )
            .map_err(|e| StoreError::Pairing(e.into()))
    }

    fn agent_machine_secret(&self, machine: &Fingerprint) -> Option<TagSecret> {
        let bytes = self
            .secrets
            .get(&crate::settings::tag_secret_account(machine))
            .ok()??;
        let bytes: [u8; TAG_SECRET_LEN] = bytes.try_into().ok()?;
        Some(TagSecret::from_bytes(bytes))
    }
}

impl Pins for PairingStore {
    fn is_pinned(&self, fingerprint: &Fingerprint) -> bool {
        self.read().paired_pc(fingerprint).is_some()
    }

    /// A machine that a network agent approved on this PC, `here`, runs on, while this PC
    /// allows agents and network agents (ADR-0024). A network agent connects only to the PC
    /// it paired with, so another PC's agents' machines are never taken, and with either
    /// switch off no agent machine gets past the handshake. The agent's own key is then
    /// checked against the machine it was approved with before anything is acted on.
    fn is_agent_machine(&self, fingerprint: &Fingerprint, here: &Fingerprint) -> bool {
        let settings = self.read();
        let switches = settings.agents.switches;
        switches.allow
            && switches.network
            && settings.agents.paired().iter().any(|a| {
                &a.pc == here
                    && a.machine
                        .as_ref()
                        .is_some_and(|m| &m.fingerprint == fingerprint)
            })
    }
}

/// A PC asking to pair, for the user to approve or decline ([`Peers::answer`]).
///
/// [`Peers::answer`]: crate::session::Peers::answer
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// Names this prompt in the answer.
    pub id: PromptId,
    /// The asking PC's name, as its user set it.
    pub name: String,
    /// The asking PC's fingerprint: the one its connection authenticated, which its request
    /// had to match. The prompt shows its short form (`jc_net`'s `FingerprintExt::short`).
    pub fingerprint: Fingerprint,
    /// Where it asks from.
    pub address: SocketAddr,
}

/// A [`Prompt`]'s id, unique for the life of the [`Peers`](crate::session::Peers) that made
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PromptId(pub(crate) u64);

/// The agent settings (ADR-0015), read and saved with the rest; the agent service reaches
/// them through [`AgentStore`](crate::agents::AgentStore).
impl PairingStore {
    /// The agent switches and paired agents as they stand.
    #[must_use]
    pub fn agent_settings(&self) -> crate::settings::AgentSettings {
        self.read().agents.clone()
    }

    /// Adds or replaces a paired agent, and saves.
    ///
    /// # Errors
    ///
    /// [`StoreError::Save`] if the file can't be written, in which case the agents are
    /// restored.
    pub fn pair_agent(&self, agent: crate::settings::PairedAgent) -> Result<(), StoreError> {
        let mut settings = self.write();
        let old = settings.agents.clone();
        settings.agents.pair(agent);
        if let Err(e) = self.save(&settings) {
            settings.agents = old;
            return Err(e);
        }
        Ok(())
    }

    /// Removes a paired agent, records it as removed, and saves, returning its entry, or
    /// `None` when it wasn't paired. Nothing is saved when it was already removed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Save`] if the file can't be written, in which case the agents are
    /// restored.
    pub fn remove_agent(
        &self,
        agent: &Fingerprint,
    ) -> Result<Option<crate::settings::PairedAgent>, StoreError> {
        let mut settings = self.write();
        let old = settings.agents.clone();
        let removed = settings.agents.remove(agent);
        if settings.agents == old {
            return Ok(removed);
        }
        if let Err(e) = self.save(&settings) {
            settings.agents = old;
            return Err(e);
        }
        // A machine no paired agent runs on any more has no tag to advertise. Best effort:
        // a secret left behind is never advertised, since only paired agents' are.
        if let Some(machine) = removed.as_ref().and_then(|a| a.machine.as_ref()) {
            let still_used = settings.agents.paired().iter().any(|a| {
                a.machine
                    .as_ref()
                    .is_some_and(|m| m.fingerprint == machine.fingerprint)
            });
            if !still_used {
                let _ = self
                    .secrets
                    .delete(&crate::settings::tag_secret_account(&machine.fingerprint));
            }
        }
        Ok(removed)
    }

    /// Sets this PC's agent switches (M9-6: the MCP page), and saves.
    ///
    /// # Errors
    ///
    /// [`StoreError::Save`] if the file can't be written, in which case the switches are
    /// restored.
    pub fn set_agent_switches(
        &self,
        switches: crate::settings::AgentSwitches,
    ) -> Result<(), StoreError> {
        let mut settings = self.write();
        let old = settings.agents.switches;
        settings.agents.switches = switches;
        if let Err(e) = self.save(&settings) {
            settings.agents.switches = old;
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
