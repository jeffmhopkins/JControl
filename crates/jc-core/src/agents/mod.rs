//! The agent service (ADR-0015): an approved AI agent's requests, acted on here or relayed
//! to a paired PC, with every target checking its own switches.
//!
//! [`AgentService`] holds the rules and no I/O, so they are tested without a network or an
//! OS. The app hands it the platform's [`InputInject`] and [`ScreenCapture`], the
//! [`AgentStore`] (the settings), the [`AuditLog`], and every event it needs; it answers by
//! pushing [`Output`]s: messages to send to a peer, finished requests for `jcontrol mcp`, and
//! the start and end of an agent's control for the banner.
//!
//! - **Host.** `jcontrol mcp` hands each tool call to [`AgentService::request`] on the PC
//!   the agent runs on. The agent must be approved here. A call for this PC is acted on at
//!   once; one for a connected paired PC goes to it as an [`AgentRequest`], and its reply,
//!   a screenshot's chunks included, comes back as [`Output::Completed`]. `list_pcs` is
//!   answered here ([`AgentService::list_pcs`]).
//! - **Target.** Every request is checked on the PC it acts on, each time: the agent must be
//!   in this PC's list as approved on the PC the request came from, and this PC's own
//!   switches must allow it ([`AgentSwitches::refusing`]: "Allow agents", then "Agents on my
//!   other PCs" for a request from another PC, then the action's own switch). A refusal
//!   names the switch. Each request acted on or refused is written to the audit log, with
//!   sizes only: never pixels or typed text.
//! - **The user wins.** While an agent acts, this PC is under its control
//!   ([`Output::ControlStarted`]). The user's own mouse or keyboard ([`AgentService::user_input`],
//!   which `Ctrl+Alt+Esc` reaches like any other key), or the banner's Stop
//!   ([`AgentService::stop`]), ends it at once: every key and button the agent holds is
//!   released (R-INPUT-001), and agents are refused with
//!   [`AgentRefusal::StoppedByUser`] until the user has been idle for [`USER_QUIET`].
//!   Control also ends after [`CONTROL_IDLE`] with no request ([`AgentService::tick`]).
//! - **Approval and removal.** An agent approved here is announced to every paired PC
//!   ([`Agent::Approved`]), and again each time one connects, so a PC that was away learns
//!   it. Removing an agent on any PC removes it here and tells every connected peer
//!   ([`Agent::Removed`]); a PC forwards a removal only when it changed its own settings, so
//!   it can't loop. A removal is kept in the settings (`AgentSettings::is_removed`), so it
//!   outlives a restart: it is repeated to each PC that connects, and a peer announcing the
//!   agent again is ignored. A removed key is never approved again
//!   ([`ApproveError::Removed`]): the agent pairs again with a fresh key, so no older removal
//!   on a PC that was away can undo the new approval. A peer's removal is recorded only for
//!   an agent paired here. An agent approved here keeps this PC as its host whatever a peer
//!   announces.
//! - **Clipboard and files** (ADR-0019). `set_clipboard` writes the target's clipboard
//!   through the [`AgentClipboard`] the app hands the service
//!   ([`AgentService::set_clipboard`]); without one it fails. `send_file` is checked on the
//!   target like any request, and answered [`AgentResult::FileAccepted`] with the target's
//!   landing folder ([`AgentStore::landing_folder`]); the service moves no file bytes. The
//!   app, holding the file's path on the host, then sends it as a dragged file goes, or
//!   copies it into this PC's own landing folder when this PC is the target.
//! - **Audit log.** The service is the log's one writer: it appends each entry and prunes
//!   old ones ([`AgentService::prune_audit`]) from the same owner, since a prune rewrites
//!   the file and would lose an append made meanwhile.

mod typing;
mod windows;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use jc_proto::msg::{
    Agent, AgentAction, AgentRefusal, AgentReply, AgentRequest, AgentWindow, ApprovedAgent,
    ApprovedMachine, Button, ButtonEvent, KeyEvent, MAX_AGENT_CLIPBOARD_LEN,
    MAX_AGENT_FILE_NAME_LEN, MAX_CHORD_KEYS, MAX_CLIPBOARD_LEN, MAX_SCREENSHOT_LEN,
    MAX_TYPED_TEXT_LEN, Message, Monitor, MonitorPoint, Monitors, Position, Press,
    SCREENSHOT_CHUNK_LEN, ScreenshotChunk, ScreenshotStart, WindowPlace,
};

use crate::audit::{
    AuditAction, AuditEntry, AuditLog, AuditMachine, AuditOutcome, AuditTarget, ImageSize,
};
use crate::pairing::StoreError;
use crate::platform::{
    HeldInput, InputInject, PlatformError, ScreenCapture, Screenshot, WindowShot,
};
use crate::settings::{
    AgentAbility, AgentLauncher, AgentMachine, AgentSettings, AgentSwitch, Fingerprint, PairedAgent,
};

/// The longest agent name kept, in bytes. A longer one from a peer or from `jcontrol mcp`
/// is cut at a character boundary before it is stored, shown or logged.
pub const MAX_AGENT_NAME_LEN: usize = 64;

/// The longest network agent address kept, in bytes: an IPv6 address with a zone fits.
pub const MAX_ADDRESS_LEN: usize = 64;

/// The longest failure reason passed on to an agent, in bytes; a longer one is cut.
pub const MAX_REASON_LEN: usize = 200;

/// How long an agent keeps control of this PC after its last request.
pub const CONTROL_IDLE: Duration = Duration::from_secs(10);

/// After the user's own input or Stop, how long agents stay refused once the user is idle.
pub const USER_QUIET: Duration = Duration::from_secs(3);

/// The most clicks one [`AgentAction::MouseClick`] makes: a triple click.
pub const MAX_CLICKS: u8 = 3;

/// How long the host waits for a peer's answer to a request before failing it.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// The longest landing folder passed on to an agent, in bytes; a longer one is cut.
pub const MAX_FOLDER_LEN: usize = 1024;

/// How many steps a drag moves the pointer in, so apps that track motion see it move.
const DRAG_STEPS: i32 = 8;

/// Where the service reads and saves the agent settings: the pairing store in the app, a
/// [`MemoryAgentStore`] in tests.
pub trait AgentStore: Send + Sync {
    /// The switches and paired agents as they stand.
    fn agent_settings(&self) -> AgentSettings;
    /// Adds or replaces an agent, and saves.
    ///
    /// # Errors
    /// [`StoreError::Save`] when the settings couldn't be saved; the change is undone.
    fn pair_agent(&self, agent: PairedAgent) -> Result<(), StoreError>;
    /// Removes an agent and saves, returning its entry, or `None` when it wasn't paired.
    ///
    /// # Errors
    /// [`StoreError::Save`] when the settings couldn't be saved; the change is undone.
    fn remove_agent(&self, agent: &Fingerprint) -> Result<Option<PairedAgent>, StoreError>;
    /// This PC's name.
    fn name(&self) -> String;
    /// A paired PC's name, or `None` when the PC isn't paired.
    fn paired_pc_name(&self, pc: &Fingerprint) -> Option<String>;
    /// Where files sent to this PC land: the folder the user chose, or else the default.
    /// `None` when there is none, and then this PC refuses `send_file` (ADR-0019).
    fn landing_folder(&self) -> Option<PathBuf> {
        None
    }
}

/// Writes text to this PC's clipboard for `set_clipboard` (ADR-0019). The app hands the
/// service one through [`AgentService::set_clipboard`]; it writes as a copy from a paired
/// PC is written, so the shared clipboard doesn't send it on.
pub trait AgentClipboard: Send {
    /// Puts `text` on the clipboard.
    ///
    /// # Errors
    /// [`PlatformError`] when the clipboard couldn't be written.
    fn write_text(&mut self, text: &str) -> Result<(), PlatformError>;

    /// Puts the image `png`, a PNG file, on the clipboard.
    ///
    /// # Errors
    /// [`PlatformError`] when the clipboard couldn't be written.
    fn write_png(&mut self, png: &[u8]) -> Result<(), PlatformError>;
}

impl AgentStore for crate::pairing::PairingStore {
    fn agent_settings(&self) -> AgentSettings {
        Self::agent_settings(self)
    }

    fn pair_agent(&self, agent: PairedAgent) -> Result<(), StoreError> {
        Self::pair_agent(self, agent)
    }

    fn remove_agent(&self, agent: &Fingerprint) -> Result<Option<PairedAgent>, StoreError> {
        Self::remove_agent(self, agent)
    }

    fn name(&self) -> String {
        Self::name(self)
    }

    fn paired_pc_name(&self, pc: &Fingerprint) -> Option<String> {
        self.paired_pc(pc).map(|p| p.name)
    }

    fn landing_folder(&self) -> Option<PathBuf> {
        Self::landing_folder(self)
            .or_else(|| jc_transfer::Landing::in_downloads().map(|l| l.dir().to_path_buf()))
    }
}

/// An [`AgentStore`] in memory, for tests here and in the crates above.
#[cfg(any(test, feature = "fakes"))]
#[derive(Debug, Default)]
pub struct MemoryAgentStore {
    state: std::sync::Mutex<MemoryState>,
}

#[cfg(any(test, feature = "fakes"))]
#[derive(Debug, Default)]
struct MemoryState {
    name: String,
    agents: AgentSettings,
    pcs: HashMap<Fingerprint, String>,
    landing: Option<PathBuf>,
}

#[cfg(any(test, feature = "fakes"))]
impl MemoryAgentStore {
    /// A store for a PC named `name`, paired with `pcs` (fingerprint and name), with the
    /// agent settings `agents`.
    #[must_use]
    pub fn new(name: &str, pcs: &[(Fingerprint, &str)], agents: AgentSettings) -> Self {
        Self {
            state: std::sync::Mutex::new(MemoryState {
                name: name.to_owned(),
                agents,
                pcs: pcs
                    .iter()
                    .map(|(pc, name)| (*pc, (*name).to_owned()))
                    .collect(),
                landing: None,
            }),
        }
    }

    /// Sets the landing folder `send_file` names.
    pub fn set_landing_folder(&self, folder: Option<PathBuf>) {
        self.lock().landing = folder;
    }

    /// Changes the switches, as this PC's settings window would.
    pub fn set_switches(&self, switches: crate::settings::AgentSwitches) {
        self.lock().agents.switches = switches;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(any(test, feature = "fakes"))]
impl AgentStore for MemoryAgentStore {
    fn agent_settings(&self) -> AgentSettings {
        self.lock().agents.clone()
    }

    fn pair_agent(&self, agent: PairedAgent) -> Result<(), StoreError> {
        self.lock().agents.pair(agent);
        Ok(())
    }

    fn remove_agent(&self, agent: &Fingerprint) -> Result<Option<PairedAgent>, StoreError> {
        Ok(self.lock().agents.remove(agent))
    }

    fn name(&self) -> String {
        self.lock().name.clone()
    }

    fn paired_pc_name(&self, pc: &Fingerprint) -> Option<String> {
        self.lock().pcs.get(pc).cloned()
    }

    fn landing_folder(&self) -> Option<PathBuf> {
        self.lock().landing.clone()
    }
}

/// Why [`AgentService::approve_here`] didn't approve an agent.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ApproveError {
    /// The key was removed on one of the user's PCs and stays removed: pair with a fresh key.
    #[error("this agent key was removed; pair the agent again with a new key")]
    Removed,
    /// The settings couldn't be saved.
    #[error(transparent)]
    Save(StoreError),
}

/// Names one tool call from `jcontrol mcp`, so its [`Output::Completed`] finds the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket(pub u64);

/// What came of an agent's request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentResult {
    /// Done.
    Done,
    /// The target's monitors.
    Monitors(Monitors),
    /// The screenshot.
    Screenshot(Screenshot),
    /// One window's screenshot, and where it lies (ADR-0025).
    WindowShot {
        /// The image.
        shot: Screenshot,
        /// Where it lies on the target's monitors.
        place: WindowPlace,
    },
    /// The target's windows, topmost first (ADR-0022).
    Windows(Vec<AgentWindow>),
    /// Refused, naming the switch when one refused.
    Refused(AgentRefusal),
    /// Allowed, but it failed, or the target couldn't be reached.
    Failed(String),
    /// The target takes the file `send_file` offered: send it now. Holds the target's
    /// landing folder as it spells it, or an empty string when it named none.
    FileAccepted {
        /// The landing folder.
        folder: String,
    },
}

/// A PC an agent can name, as [`AgentService::list_pcs`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPc {
    /// The PC's fingerprint, which the agent names it by.
    pub pc: Fingerprint,
    /// Its name.
    pub name: String,
    /// Whether it is the PC the agent runs on.
    pub this_pc: bool,
}

/// What the service asks of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Send this message on the session with `to`, in the order given.
    Send {
        /// The peer.
        to: Fingerprint,
        /// The message.
        message: Message,
    },
    /// A request from `jcontrol mcp` finished: hand the result back to it.
    Completed {
        /// The request.
        ticket: Ticket,
        /// What came of it.
        result: AgentResult,
    },
    /// An agent took control of this PC: show the accent border, the banner naming it with
    /// Stop, and the tray dot.
    ControlStarted {
        /// The agent.
        agent: Fingerprint,
        /// Its name, as paired.
        name: String,
        /// The PC it runs on.
        from: Fingerprint,
    },
    /// The agent's control ended: take the border, banner and dot down.
    ControlEnded {
        /// The agent.
        agent: Fingerprint,
    },
    /// The paired agents changed: refresh the MCP page.
    AgentsChanged,
    /// The settings or the audit log couldn't be written. The request was still answered.
    WriteFailed(String),
}

/// The agent in control of this PC.
#[derive(Debug, Clone, Copy)]
struct Control {
    agent: Fingerprint,
    from: Fingerprint,
    until: Instant,
}

/// A request sent to a peer, waiting for its reply.
#[derive(Debug)]
struct Pending {
    ticket: Ticket,
    deadline: Instant,
    image: Option<Incoming>,
}

/// A screenshot arriving from a peer.
#[derive(Debug)]
struct Incoming {
    width: u32,
    height: u32,
    /// Where it lies, for a window's screenshot; `None` for a monitor's.
    place: Option<WindowPlace>,
    len: usize,
    bytes: Vec<u8>,
}

/// An image a peer's agent is sending for this PC's clipboard, arriving in chunks.
#[derive(Debug)]
struct Upload {
    id: u32,
    agent: Fingerprint,
    len: usize,
    bytes: Vec<u8>,
    deadline: Instant,
}

/// The agent service on one PC. See the [module docs](self).
pub struct AgentService<I: InputInject, S: ScreenCapture> {
    me: Fingerprint,
    store: Arc<dyn AgentStore>,
    audit: AuditLog,
    inject: HeldInput<I>,
    screen: S,
    monitors: Monitors,
    connected: HashSet<Fingerprint>,
    next_id: u32,
    pending: HashMap<(Fingerprint, u32), Pending>,
    control: Option<Control>,
    quiet_until: Option<Instant>,
    clipboard: Option<Box<dyn AgentClipboard>>,
    /// The image each peer's agent is sending here, at most one per peer.
    uploads: HashMap<Fingerprint, Upload>,
}

impl<I: InputInject, S: ScreenCapture> std::fmt::Debug for AgentService<I, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentService")
            .field("connected", &self.connected.len())
            .field("pending", &self.pending.len())
            .field("control", &self.control.map(|c| c.agent))
            .finish_non_exhaustive()
    }
}

impl<I: InputInject, S: ScreenCapture> AgentService<I, S> {
    /// The service on the PC `me`, acting through `inject` and `screen`, with its settings in
    /// `store` and its log in `audit`. It knows no monitors and no connected peer yet.
    pub fn new(
        me: Fingerprint,
        store: Arc<dyn AgentStore>,
        audit: AuditLog,
        inject: I,
        screen: S,
    ) -> Self {
        Self {
            me,
            store,
            audit,
            inject: HeldInput::new(inject),
            screen,
            monitors: Monitors(Vec::new()),
            connected: HashSet::new(),
            next_id: 0,
            pending: HashMap::new(),
            control: None,
            quiet_until: None,
            clipboard: None,
            uploads: HashMap::new(),
        }
    }

    /// The clipboard `set_clipboard` writes on this PC. Until it is set, or when this PC's
    /// clipboard can't be used, `set_clipboard` fails here.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn AgentClipboard>) {
        self.clipboard = Some(clipboard);
    }

    /// This PC's monitors, as [`Displays`](crate::platform::Displays) last listed them. A
    /// request's monitor index counts in this list.
    pub fn set_monitors(&mut self, monitors: Monitors) {
        self.monitors = monitors;
    }

    /// The agent in control of this PC, if any.
    #[must_use]
    pub fn controlled_by(&self) -> Option<Fingerprint> {
        self.control.map(|c| c.agent)
    }

    // ---- host: requests from `jcontrol mcp` ----

    /// `list_pcs` for `agent`: this PC and every connected paired PC, or
    /// [`AgentRefusal::NotApproved`] when the agent isn't approved on this PC.
    ///
    /// # Errors
    /// [`AgentRefusal::NotApproved`], also written to the audit log.
    pub fn list_pcs(
        &mut self,
        agent: Fingerprint,
        out: &mut Vec<Output>,
    ) -> Result<Vec<AgentPc>, AgentRefusal> {
        let approved = self.hosted(&agent);
        let outcome = if approved.is_some() {
            AuditOutcome::Done
        } else {
            AuditOutcome::NotApproved
        };
        self.log(
            agent,
            approved.map(|a| a.name),
            self.me,
            (AuditAction::ListPcs, None),
            outcome,
            out,
        );
        if outcome != AuditOutcome::Done {
            return Err(AgentRefusal::NotApproved);
        }
        let mut pcs = vec![AgentPc {
            pc: self.me,
            name: self.store.name(),
            this_pc: true,
        }];
        let mut peers: Vec<_> = self.connected.iter().copied().collect();
        peers.sort_by_key(|pc| pc.0);
        pcs.extend(peers.into_iter().filter_map(|pc| {
            self.store.paired_pc_name(&pc).map(|name| AgentPc {
                pc,
                name,
                this_pc: false,
            })
        }));
        Ok(pcs)
    }

    /// A tool call from `agent`, for the PC `target`. Its result comes as an
    /// [`Output::Completed`] carrying `ticket`: at once for this PC, or when the peer
    /// answers.
    pub fn request(
        &mut self,
        ticket: Ticket,
        agent: Fingerprint,
        target: Fingerprint,
        action: AgentAction,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        if target == self.me {
            let result = self.act(self.me, agent, action, now, out);
            out.push(Output::Completed { ticket, result });
            return;
        }
        if self.hosted(&agent).is_none() {
            self.log(
                agent,
                None,
                self.me,
                audit_action(&action, None),
                AuditOutcome::NotApproved,
                out,
            );
            out.push(Output::Completed {
                ticket,
                result: AgentResult::Refused(AgentRefusal::NotApproved),
            });
            return;
        }
        if !self.connected.contains(&target) {
            out.push(Output::Completed {
                ticket,
                result: AgentResult::Failed(String::from("that PC is not connected")),
            });
            return;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.pending.insert(
            (target, id),
            Pending {
                ticket,
                deadline: now + REPLY_TIMEOUT,
                image: None,
            },
        );
        out.push(Output::Send {
            to: target,
            message: Message::Agent(Agent::Request(AgentRequest { id, agent, action })),
        });
    }

    /// `set_clipboard` with an image from `agent`, for the PC `target` (ADR-0019): `png` is
    /// written here at once, or sent to the peer as a [`AgentAction::SetClipboardImage`]
    /// request and its chunks. Its result comes as an [`Output::Completed`] carrying
    /// `ticket`.
    pub fn request_image(
        &mut self,
        ticket: Ticket,
        agent: Fingerprint,
        target: Fingerprint,
        png: Vec<u8>,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        let len = u32::try_from(png.len()).unwrap_or(u32::MAX);
        let action = AgentAction::SetClipboardImage { len };
        if target == self.me {
            let result = match self.admit(self.me, agent, &action, now, out) {
                Ok(name) => self.paste_image(self.me, agent, name, &png, now, out),
                Err(result) => result,
            };
            out.push(Output::Completed { ticket, result });
            return;
        }
        if len == 0 || len > MAX_CLIPBOARD_LEN {
            out.push(Output::Completed {
                ticket,
                result: AgentResult::Refused(AgentRefusal::TooLarge),
            });
            return;
        }
        let id = self.next_id;
        self.request(ticket, agent, target, action, now, out);
        // Sent only when the request was: its id is the one the request took.
        if self.pending.contains_key(&(target, id)) {
            for bytes in png.chunks(SCREENSHOT_CHUNK_LEN) {
                out.push(Output::Send {
                    to: target,
                    message: Message::Agent(Agent::ClipboardChunk(ScreenshotChunk {
                        id,
                        bytes: bytes.to_vec(),
                    })),
                });
            }
        }
    }

    // ---- approval and removal ----

    /// This PC's user approved `agent`, which runs on this PC and was started by `launcher`:
    /// record it, bound to that launcher (ADR-0018), and tell every connected peer. Peers
    /// aren't told the launcher: only this PC sees the agent's connections.
    ///
    /// # Errors
    /// [`ApproveError::Removed`] when the fingerprint was removed, here or on a paired PC: a
    /// removed key stays removed everywhere, so `jcontrol mcp` makes a fresh key and asks
    /// again. Check [`AgentService::is_removed`] before showing the pairing prompt.
    pub fn approve_here(
        &mut self,
        agent: Fingerprint,
        name: &str,
        launcher: AgentLauncher,
        out: &mut Vec<Output>,
    ) -> Result<(), ApproveError> {
        if self.is_removed(&agent) {
            return Err(ApproveError::Removed);
        }
        let name = cap(name, MAX_AGENT_NAME_LEN);
        let entry = PairedAgent {
            fingerprint: agent,
            name: name.clone(),
            pc: self.me,
            pc_name: self.store.name(),
            launcher: Some(launcher),
            machine: None,
        };
        self.pair_here(entry, out)
    }

    /// The user approved the network agent `agent` (ADR-0024), named `name`, running on
    /// `machine`, on this PC's prompt: pin it to that machine, with this PC as the one it
    /// connects to, and announce it to every connected peer.
    ///
    /// # Errors
    ///
    /// As [`AgentService::approve_here`].
    pub fn approve_network(
        &mut self,
        agent: Fingerprint,
        name: &str,
        machine: AgentMachine,
        out: &mut Vec<Output>,
    ) -> Result<(), ApproveError> {
        if self.is_removed(&agent) {
            return Err(ApproveError::Removed);
        }
        let entry = PairedAgent {
            fingerprint: agent,
            name: cap(name, MAX_AGENT_NAME_LEN),
            pc: self.me,
            pc_name: self.store.name(),
            launcher: None,
            machine: Some(AgentMachine {
                fingerprint: machine.fingerprint,
                name: cap(&machine.name, MAX_AGENT_NAME_LEN),
                address: cap(&machine.address, MAX_ADDRESS_LEN),
            }),
        };
        self.pair_here(entry, out)
    }

    /// A network agent approved here connected again from `address`: record it, so the
    /// MCP page and the audit log show where it is now, and tell the peers.
    pub fn network_agent_seen(&mut self, agent: Fingerprint, address: &str, out: &mut Vec<Output>) {
        let Some(mut entry) = self.hosted(&agent) else {
            return;
        };
        let Some(machine) = entry.machine.as_mut() else {
            return;
        };
        let address = cap(address, MAX_ADDRESS_LEN);
        if machine.address == address {
            return;
        }
        machine.address = address;
        if let Err(e) = self.pair_here(entry, out) {
            out.push(Output::WriteFailed(e.to_string()));
        }
    }

    fn pair_here(&mut self, entry: PairedAgent, out: &mut Vec<Output>) -> Result<(), ApproveError> {
        let approved = announced(&entry);
        self.store.pair_agent(entry).map_err(ApproveError::Save)?;
        out.push(Output::AgentsChanged);
        for peer in self.peers() {
            out.push(Output::Send {
                to: peer,
                message: Message::Agent(Agent::Approved(approved.clone())),
            });
        }
        Ok(())
    }

    /// Whether this agent key was removed, here or on a paired PC. A removed key is never
    /// approved again; the agent pairs with a fresh key instead.
    #[must_use]
    pub fn is_removed(&self, agent: &Fingerprint) -> bool {
        self.store.agent_settings().is_removed(agent)
    }

    /// This PC's user removed `agent`: remove it here, end its control, and tell every
    /// connected peer, and every peer that connects later while this runs.
    pub fn remove(&mut self, agent: Fingerprint, out: &mut Vec<Output>) {
        self.forget(agent, None, out);
    }

    // ---- sessions ----

    /// A session with a paired PC opened: announce the agents approved here, and repeat
    /// every removal this PC knows of.
    pub fn connected(&mut self, peer: Fingerprint, out: &mut Vec<Output>) {
        self.connected.insert(peer);
        let settings = self.store.agent_settings();
        for agent in settings.paired() {
            if agent.pc == self.me {
                out.push(Output::Send {
                    to: peer,
                    message: Message::Agent(Agent::Approved(announced(agent))),
                });
            }
        }
        for agent in settings.removed() {
            out.push(Output::Send {
                to: peer,
                message: Message::Agent(Agent::Removed(*agent)),
            });
        }
    }

    /// The session with `peer` ended: its pending requests fail, and an agent from it in
    /// control here loses control.
    pub fn disconnected(&mut self, peer: Fingerprint, out: &mut Vec<Output>) {
        self.connected.remove(&peer);
        let mut gone: Vec<_> = self
            .pending
            .keys()
            .filter(|(to, _)| *to == peer)
            .copied()
            .collect();
        gone.sort_by_key(|(_, id)| *id);
        for key in gone {
            if let Some(pending) = self.pending.remove(&key) {
                out.push(Output::Completed {
                    ticket: pending.ticket,
                    result: AgentResult::Failed(String::from("the connection to that PC closed")),
                });
            }
        }
        self.uploads.remove(&peer);
        if self.control.is_some_and(|c| c.from == peer) {
            self.end_control(out);
        }
    }

    /// A paired PC sent an agent message.
    pub fn received(
        &mut self,
        from: Fingerprint,
        message: Agent,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        if self.store.paired_pc_name(&from).is_none() {
            return;
        }
        match message {
            Agent::Request(AgentRequest {
                id,
                agent,
                action: action @ AgentAction::SetClipboardImage { len },
            }) => match self.admit(from, agent, &action, now, out) {
                Ok(_) => {
                    // A newer image from the same PC replaces one still arriving.
                    self.uploads.insert(
                        from,
                        Upload {
                            id,
                            agent,
                            len: usize::try_from(len).unwrap_or(usize::MAX),
                            bytes: Vec::new(),
                            deadline: now + REPLY_TIMEOUT,
                        },
                    );
                }
                Err(result) => reply(from, id, result, out),
            },
            Agent::Request(request) => {
                let result = self.act(from, request.agent, request.action, now, out);
                reply(from, request.id, result, out);
            }
            Agent::ClipboardChunk(chunk) => self.upload_chunk(from, chunk, now, out),
            Agent::Reply(reply) => self.replied(from, reply, out),
            Agent::ScreenshotChunk(chunk) => self.chunk(from, chunk, out),
            Agent::Approved(approved) => self.approved_on(from, approved, out),
            Agent::Removed(agent) => self.forget(agent, Some(from), out),
        }
    }

    // ---- the user ----

    /// The user's own mouse or keyboard was used on this PC (any captured event but a lost
    /// capture), or a paired PC's user sent input to it: an agent in control loses it at
    /// once, and agents stay refused until the user has been idle for [`USER_QUIET`].
    ///
    /// Only the user's own input counts: the app never passes on input the OS marks as
    /// injected (`LLMHF_INJECTED` and `LLKHF_INJECTED` on Windows), which includes the
    /// agent's own, or every action would end its own control.
    pub fn user_input(&mut self, now: Instant, out: &mut Vec<Output>) {
        self.quiet_until = Some(now + USER_QUIET);
        if self.control.is_some() {
            self.end_control(out);
        }
    }

    /// The banner's Stop or `Ctrl+Alt+Esc`: the same as the user's own input.
    pub fn stop(&mut self, now: Instant, out: &mut Vec<Output>) {
        self.user_input(now, out);
    }

    /// Ends an agent's control once [`CONTROL_IDLE`] has passed since its last request, and
    /// fails each request a peer hasn't answered within [`REPLY_TIMEOUT`].
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Output>) {
        let mut late: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(key, _)| *key)
            .collect();
        late.sort_by_key(|(_, id)| *id);
        for (peer, id) in late {
            self.fail_pending(peer, id, "that PC didn't answer in time", out);
        }
        if self.control.is_some_and(|c| now >= c.until) {
            self.end_control(out);
        }
        // The host has failed it by now; its bytes aren't kept.
        self.uploads.retain(|_, u| now < u.deadline);
    }

    /// Deletes audit entries older than [`RETENTION`](crate::audit::RETENTION) as of `now`.
    /// The app calls it here, never on the log directly: a prune rewrites the file, so it
    /// runs on the same owner as every append, and none is lost to it. Returns how many
    /// entries went.
    ///
    /// # Errors
    /// The log couldn't be read or rewritten.
    pub fn prune_audit(&mut self, now: SystemTime) -> Result<usize, crate::audit::AuditError> {
        self.audit.prune(now)
    }

    // ---- inside ----

    fn peers(&self) -> Vec<Fingerprint> {
        let mut peers: Vec<_> = self.connected.iter().copied().collect();
        peers.sort_by_key(|pc| pc.0);
        peers
    }

    /// The agent's entry when it is approved on this PC itself.
    fn hosted(&self, agent: &Fingerprint) -> Option<PairedAgent> {
        self.store
            .agent_settings()
            .paired_agent(agent)
            .filter(|a| a.pc == self.me)
            .cloned()
    }

    fn approved_on(&mut self, from: Fingerprint, approved: ApprovedAgent, out: &mut Vec<Output>) {
        let settings = self.store.agent_settings();
        // A removed agent stays removed until this PC's own user approves it again, and an
        // agent approved here keeps this PC as its host whatever a peer says.
        if settings.is_removed(&approved.agent)
            || settings
                .paired_agent(&approved.agent)
                .is_some_and(|a| a.pc == self.me)
        {
            return;
        }
        let entry = PairedAgent {
            fingerprint: approved.agent,
            name: cap(&approved.name, MAX_AGENT_NAME_LEN),
            pc: from,
            pc_name: self.store.paired_pc_name(&from).unwrap_or_default(),
            launcher: None,
            machine: approved.machine.map(|m| AgentMachine {
                fingerprint: m.fingerprint,
                name: cap(&m.name, MAX_AGENT_NAME_LEN),
                address: cap(&m.address, MAX_ADDRESS_LEN),
            }),
        };
        if settings.paired_agent(&approved.agent) == Some(&entry) {
            return;
        }
        match self.store.pair_agent(entry) {
            Ok(()) => out.push(Output::AgentsChanged),
            Err(e) => out.push(Output::WriteFailed(e.to_string())),
        }
    }

    /// Removes `agent`, recording the removal in the settings so it outlives a restart.
    /// With `from`, the removal came from that peer: it is passed on only when it changed
    /// this PC's settings, and not back to `from`.
    fn forget(&mut self, agent: Fingerprint, from: Option<Fingerprint>, out: &mut Vec<Output>) {
        let was_paired = self.store.agent_settings().paired_agent(&agent).is_some();
        // From a peer, only an agent paired here counts: that bounds what a peer can make
        // this PC record, and a removal this PC already acted on isn't passed on again.
        if from.is_some() && !was_paired {
            return;
        }
        match self.store.remove_agent(&agent) {
            Ok(_) if was_paired => out.push(Output::AgentsChanged),
            Ok(_) => {}
            Err(e) => out.push(Output::WriteFailed(e.to_string())),
        }
        if self.control.is_some_and(|c| c.agent == agent) {
            self.end_control(out);
        }
        for peer in self.peers() {
            if Some(peer) != from {
                out.push(Output::Send {
                    to: peer,
                    message: Message::Agent(Agent::Removed(agent)),
                });
            }
        }
    }

    fn replied(&mut self, from: Fingerprint, reply: AgentReply, out: &mut Vec<Output>) {
        let (id, result) = match reply {
            AgentReply::Done { id } => (id, AgentResult::Done),
            AgentReply::Monitors { id, monitors } => (id, AgentResult::Monitors(monitors)),
            AgentReply::Refused { id, refusal } => (id, AgentResult::Refused(refusal)),
            AgentReply::Failed { id, reason } => {
                (id, AgentResult::Failed(cap(&reason, MAX_REASON_LEN)))
            }
            AgentReply::FileAccepted { id, folder } => (
                id,
                AgentResult::FileAccepted {
                    folder: cap(&folder, MAX_FOLDER_LEN),
                },
            ),
            AgentReply::Screenshot(start) => {
                self.screenshot_started(from, start, None, out);
                return;
            }
            AgentReply::WindowScreenshot { start, place } => {
                self.screenshot_started(from, start, Some(place), out);
                return;
            }
            AgentReply::Windows { id, windows } => {
                if windows::valid(&windows) {
                    (id, AgentResult::Windows(windows))
                } else {
                    (
                        id,
                        AgentResult::Failed(String::from("the other PC sent a bad window list")),
                    )
                }
            }
        };
        if let Some(pending) = self.pending.remove(&(from, id)) {
            out.push(Output::Completed {
                ticket: pending.ticket,
                result,
            });
        }
    }

    fn screenshot_started(
        &mut self,
        from: Fingerprint,
        start: ScreenshotStart,
        place: Option<WindowPlace>,
        out: &mut Vec<Output>,
    ) {
        let Some(pending) = self.pending.get_mut(&(from, start.id)) else {
            return;
        };
        let len = usize::try_from(start.len).unwrap_or(usize::MAX);
        if start.len > MAX_SCREENSHOT_LEN || pending.image.is_some() {
            self.fail_pending(from, start.id, "the other PC sent a bad screenshot", out);
            return;
        }
        pending.image = Some(Incoming {
            width: start.width,
            height: start.height,
            place,
            len,
            bytes: Vec::with_capacity(len.min(SCREENSHOT_CHUNK_LEN * 16)),
        });
        self.finish_image(from, start.id, out);
    }

    fn chunk(&mut self, from: Fingerprint, chunk: ScreenshotChunk, out: &mut Vec<Output>) {
        let Some(pending) = self.pending.get_mut(&(from, chunk.id)) else {
            return;
        };
        let fits = pending.image.as_ref().is_some_and(|image| {
            chunk.bytes.len() <= SCREENSHOT_CHUNK_LEN
                && image.bytes.len() + chunk.bytes.len() <= image.len
        });
        if !fits {
            self.fail_pending(from, chunk.id, "the other PC sent a bad screenshot", out);
            return;
        }
        if let Some(image) = pending.image.as_mut() {
            image.bytes.extend_from_slice(&chunk.bytes);
        }
        self.finish_image(from, chunk.id, out);
    }

    fn finish_image(&mut self, from: Fingerprint, id: u32, out: &mut Vec<Output>) {
        let done = self
            .pending
            .get(&(from, id))
            .and_then(|p| p.image.as_ref())
            .is_some_and(|image| image.bytes.len() == image.len);
        if !done {
            return;
        }
        if let Some(Pending {
            ticket,
            image: Some(image),
            ..
        }) = self.pending.remove(&(from, id))
        {
            let shot = Screenshot {
                width: image.width,
                height: image.height,
                png: image.bytes,
            };
            let result = match image.place {
                Some(place) => AgentResult::WindowShot { shot, place },
                None => AgentResult::Screenshot(shot),
            };
            out.push(Output::Completed { ticket, result });
        }
    }

    /// The next bytes of an image a peer's agent sends for this PC's clipboard: once all are
    /// in, it is written and answered. Bytes for no image under way, or past its length, end
    /// it with a failure.
    fn upload_chunk(
        &mut self,
        from: Fingerprint,
        chunk: ScreenshotChunk,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        let Some(upload) = self.uploads.get_mut(&from).filter(|u| u.id == chunk.id) else {
            return;
        };
        if chunk.bytes.len() > SCREENSHOT_CHUNK_LEN
            || upload.bytes.len() + chunk.bytes.len() > upload.len
        {
            self.uploads.remove(&from);
            reply(
                from,
                chunk.id,
                AgentResult::Failed(String::from("the image arrived broken")),
                out,
            );
            return;
        }
        upload.bytes.extend_from_slice(&chunk.bytes);
        if upload.bytes.len() < upload.len {
            return;
        }
        if let Some(upload) = self.uploads.remove(&from) {
            // Checked again: the user may have turned the switch off, or taken control back,
            // while the image arrived.
            let action = AgentAction::SetClipboardImage {
                len: u32::try_from(upload.len).unwrap_or(u32::MAX),
            };
            let result = match self.admit(from, upload.agent, &action, now, out) {
                Ok(name) => self.paste_image(from, upload.agent, name, &upload.bytes, now, out),
                Err(result) => result,
            };
            reply(from, upload.id, result, out);
        }
    }

    fn fail_pending(&mut self, from: Fingerprint, id: u32, why: &str, out: &mut Vec<Output>) {
        if let Some(pending) = self.pending.remove(&(from, id)) {
            out.push(Output::Completed {
                ticket: pending.ticket,
                result: AgentResult::Failed(why.to_owned()),
            });
        }
    }

    /// Checks and acts on a request on this PC, `from` being the PC it came from (this one
    /// for a local request), and logs it.
    fn act(
        &mut self,
        from: Fingerprint,
        agent: Fingerprint,
        action: AgentAction,
        now: Instant,
        out: &mut Vec<Output>,
    ) -> AgentResult {
        let name = match self.admit(from, agent, &action, now, out) {
            Ok(name) => name,
            Err(result) => return result,
        };
        if !matches!(action, AgentAction::ListMonitors | AgentAction::ListWindows) {
            self.take_control(agent, name.clone().unwrap_or_default(), from, now, out);
        }
        let result = self.perform(&action);
        let size = match &result {
            AgentResult::Screenshot(shot) | AgentResult::WindowShot { shot, .. } => {
                Some(ImageSize {
                    width: shot.width,
                    height: shot.height,
                })
            }
            _ => None,
        };
        let count = match &result {
            AgentResult::Windows(windows) => u32::try_from(windows.len()).ok(),
            _ => None,
        };
        let outcome = match &result {
            AgentResult::Done
            | AgentResult::Monitors(_)
            | AgentResult::Screenshot(_)
            | AgentResult::WindowShot { .. }
            | AgentResult::Windows(_)
            | AgentResult::FileAccepted { .. } => AuditOutcome::Done,
            AgentResult::Refused(_) | AgentResult::Failed(_) => AuditOutcome::Failed,
        };
        let (logged, monitor) = audit_action(&action, size);
        let logged = match logged {
            AuditAction::ListWindows { .. } => AuditAction::ListWindows { count },
            other => other,
        };
        self.log(agent, name, from, (logged, monitor), outcome, out);
        result
    }

    /// Checks a request on this PC before anything is done: the agent approved on `from`,
    /// this PC's switches, the user's quiet time and the action's limits. A refusal or a
    /// failed check is logged here. Returns the agent's name as paired.
    fn admit(
        &mut self,
        from: Fingerprint,
        agent: Fingerprint,
        action: &AgentAction,
        now: Instant,
        out: &mut Vec<Output>,
    ) -> Result<Option<String>, AgentResult> {
        let action = action.clone();
        let settings = self.store.agent_settings();
        let entry = settings
            .paired_agent(&agent)
            .filter(|a| a.pc == from)
            .cloned();
        let (refused, outcome) = match &entry {
            None => (Some(AgentRefusal::NotApproved), AuditOutcome::NotApproved),
            Some(entry) => match settings
                .switches
                .refusing(ability(&action), entry.origin(&self.me))
            {
                Some(switch) => (Some(refusal(switch)), AuditOutcome::Refused(switch)),
                None if self.quiet_until.is_some_and(|q| now < q) => {
                    (Some(AgentRefusal::StoppedByUser), AuditOutcome::Failed)
                }
                None => (None, AuditOutcome::Done),
            },
        };
        let name = entry.map(|a| a.name);
        if let Some(refusal) = refused {
            self.log(agent, name, from, audit_action(&action, None), outcome, out);
            return Err(AgentResult::Refused(refusal));
        }
        if let Err(result) = self.check(&action) {
            self.log(
                agent,
                name,
                from,
                audit_action(&action, None),
                AuditOutcome::Failed,
                out,
            );
            return Err(result);
        }
        Ok(name)
    }

    /// Puts the PNG `png` on this PC's clipboard for `agent`, whose request from `from` was
    /// admitted, and logs it with the image's size.
    fn paste_image(
        &mut self,
        from: Fingerprint,
        agent: Fingerprint,
        name: Option<String>,
        png: &[u8],
        now: Instant,
        out: &mut Vec<Output>,
    ) -> AgentResult {
        let action = AgentAction::SetClipboardImage {
            len: u32::try_from(png.len()).unwrap_or(u32::MAX),
        };
        let Some(size) = png_size(png) else {
            self.log(
                agent,
                name,
                from,
                audit_action(&action, None),
                AuditOutcome::Failed,
                out,
            );
            return AgentResult::Failed(String::from("the image isn't a PNG file"));
        };
        self.take_control(agent, name.clone().unwrap_or_default(), from, now, out);
        let result = match self.clipboard.as_mut() {
            Some(clipboard) => match clipboard.write_png(png) {
                Ok(()) => AgentResult::Done,
                Err(e) => failed(&e),
            },
            None => AgentResult::Failed(String::from("JControl can't use this PC's clipboard")),
        };
        let outcome = if result == AgentResult::Done {
            AuditOutcome::Done
        } else {
            AuditOutcome::Failed
        };
        self.log(
            agent,
            name,
            from,
            (AuditAction::SetClipboardImage { size: Some(size) }, None),
            outcome,
            out,
        );
        result
    }

    fn take_control(
        &mut self,
        agent: Fingerprint,
        name: String,
        from: Fingerprint,
        now: Instant,
        out: &mut Vec<Output>,
    ) {
        let until = now + CONTROL_IDLE;
        match &mut self.control {
            Some(control) if control.agent == agent && control.from == from => {
                control.until = until;
            }
            _ => {
                if self.control.is_some() {
                    self.end_control(out);
                }
                self.control = Some(Control { agent, from, until });
                out.push(Output::ControlStarted { agent, name, from });
            }
        }
    }

    fn end_control(&mut self, out: &mut Vec<Output>) {
        if let Some(control) = self.control.take() {
            // R-INPUT-001: nothing the agent pressed stays down. A failed release is
            // dropped from the held list either way, so it can't be retried forever.
            let _released = self.inject.release_all();
            out.push(Output::ControlEnded {
                agent: control.agent,
            });
        }
    }

    /// Refuses or fails `action` before it takes control or injects anything: a monitor or
    /// point off this PC, a limit passed, or text with a character that can't be typed.
    fn check(&self, action: &AgentAction) -> Result<(), AgentResult> {
        let on_screen = |point: &MonitorPoint| {
            self.position(*point)
                .map(|_| ())
                .ok_or(AgentResult::Refused(AgentRefusal::NoSuchMonitor))
        };
        let too_large = Err(AgentResult::Refused(AgentRefusal::TooLarge));
        match action {
            AgentAction::ListMonitors
            | AgentAction::ListWindows
            | AgentAction::ScreenshotWindow { .. }
            | AgentAction::FocusWindow { .. } => Ok(()),
            AgentAction::Screenshot { monitor } => self
                .monitor(*monitor)
                .map(|_| ())
                .ok_or(AgentResult::Refused(AgentRefusal::NoSuchMonitor)),
            AgentAction::MouseMove { to } => on_screen(to),
            AgentAction::MouseClick { at, count, .. } => {
                if *count == 0 || *count > MAX_CLICKS {
                    return too_large;
                }
                on_screen(at)
            }
            AgentAction::MouseDrag { from, to, .. } => on_screen(from).and_then(|()| on_screen(to)),
            AgentAction::Scroll { at, .. } => on_screen(at),
            AgentAction::KeyPress { keys } => {
                if keys.is_empty() || keys.len() > MAX_CHORD_KEYS {
                    return too_large;
                }
                Ok(())
            }
            AgentAction::TypeText { text } => {
                if text.0.len() > MAX_TYPED_TEXT_LEN {
                    return too_large;
                }
                typing::strokes(&text.0).map(|_| ()).ok_or_else(|| {
                    AgentResult::Failed(String::from(
                        "the text has a character JControl can't type yet: only printable \
                         ASCII, tabs and line breaks, typed as on a US keyboard layout",
                    ))
                })
            }
            AgentAction::SetClipboard { text } => {
                if text.0.len() > MAX_AGENT_CLIPBOARD_LEN {
                    return too_large;
                }
                if self.clipboard.is_none() {
                    return Err(AgentResult::Failed(String::from(
                        "JControl can't use this PC's clipboard",
                    )));
                }
                Ok(())
            }
            AgentAction::SetClipboardImage { len } => {
                if *len == 0 || *len > MAX_CLIPBOARD_LEN {
                    return too_large;
                }
                if self.clipboard.is_none() {
                    return Err(AgentResult::Failed(String::from(
                        "JControl can't use this PC's clipboard",
                    )));
                }
                Ok(())
            }
            AgentAction::SendFile { name, .. } => {
                if name.is_empty() || name.len() > MAX_AGENT_FILE_NAME_LEN {
                    return too_large;
                }
                if jc_transfer::safe_name(name).is_none() {
                    return Err(AgentResult::Failed(String::from(
                        "the file's name can't be used on that PC",
                    )));
                }
                if self.store.landing_folder().is_none() {
                    return Err(AgentResult::Failed(String::from(
                        "that PC has no folder to land files in",
                    )));
                }
                Ok(())
            }
        }
    }

    /// Does the allowed `action` on this PC; [`AgentService::check`] has passed it.
    fn perform(&mut self, action: &AgentAction) -> AgentResult {
        let outcome = match action {
            AgentAction::ListMonitors => return AgentResult::Monitors(self.monitors.clone()),
            AgentAction::ListWindows => {
                return match self.screen.windows() {
                    Ok(listed) => AgentResult::Windows(windows::place(listed, &self.monitors.0)),
                    Err(e) => failed(&e),
                };
            }
            AgentAction::ScreenshotWindow { window } => return self.window_shot(*window),
            AgentAction::FocusWindow { window } => {
                return match self.screen.focus_window(*window) {
                    Ok(()) => AgentResult::Done,
                    Err(e) => window_failed(&e),
                };
            }
            AgentAction::Screenshot { monitor } => {
                let Some(monitor) = self.monitor(*monitor).cloned() else {
                    return AgentResult::Refused(AgentRefusal::NoSuchMonitor);
                };
                return match self.screen.capture(&monitor) {
                    Ok(shot) if shot.png.len() > MAX_SCREENSHOT_LEN as usize => {
                        AgentResult::Failed(String::from("the screenshot is too large to send"))
                    }
                    Ok(shot) => AgentResult::Screenshot(shot),
                    Err(e) => failed(&e),
                };
            }
            AgentAction::MouseMove { to } => match self.position(*to) {
                Some(at) => self.inject.move_to(at),
                None => return AgentResult::Refused(AgentRefusal::NoSuchMonitor),
            },
            AgentAction::MouseClick { at, button, count } => {
                if *count == 0 || *count > MAX_CLICKS {
                    return AgentResult::Refused(AgentRefusal::TooLarge);
                }
                let Some(at) = self.position(*at) else {
                    return AgentResult::Refused(AgentRefusal::NoSuchMonitor);
                };
                self.click(at, *button, *count)
            }
            AgentAction::MouseDrag { from, to, button } => {
                let (Some(from), Some(to)) = (self.position(*from), self.position(*to)) else {
                    return AgentResult::Refused(AgentRefusal::NoSuchMonitor);
                };
                self.drag(from, to, *button)
            }
            AgentAction::Scroll { at, wheel } => match self.position(*at) {
                Some(at) => self
                    .inject
                    .move_to(at)
                    .and_then(|()| self.inject.wheel(*wheel)),
                None => return AgentResult::Refused(AgentRefusal::NoSuchMonitor),
            },
            AgentAction::KeyPress { keys } => {
                if keys.is_empty() || keys.len() > MAX_CHORD_KEYS {
                    return AgentResult::Refused(AgentRefusal::TooLarge);
                }
                self.chord(keys)
            }
            AgentAction::TypeText { text } => {
                if text.0.len() > MAX_TYPED_TEXT_LEN {
                    return AgentResult::Refused(AgentRefusal::TooLarge);
                }
                let Some(strokes) = typing::strokes(&text.0) else {
                    return AgentResult::Failed(String::from(
                        "the text has a character JControl can't type yet: only printable \
                         ASCII, tabs and line breaks, typed as on a US keyboard layout",
                    ));
                };
                self.type_strokes(&strokes)
            }
            AgentAction::SetClipboard { text } => {
                if text.0.len() > MAX_AGENT_CLIPBOARD_LEN {
                    return AgentResult::Refused(AgentRefusal::TooLarge);
                }
                return match self.clipboard.as_mut() {
                    Some(clipboard) => match clipboard.write_text(&text.0) {
                        Ok(()) => AgentResult::Done,
                        Err(e) => failed(&e),
                    },
                    None => {
                        AgentResult::Failed(String::from("JControl can't use this PC's clipboard"))
                    }
                };
            }
            // Its bytes come in chunks, and `paste_image` writes them; never reached.
            AgentAction::SetClipboardImage { .. } => {
                return AgentResult::Failed(String::from("the image didn't arrive"));
            }
            AgentAction::SendFile { .. } => {
                return match self.store.landing_folder() {
                    Some(folder) => AgentResult::FileAccepted {
                        folder: cap(&folder.display().to_string(), MAX_FOLDER_LEN),
                    },
                    None => {
                        AgentResult::Failed(String::from("that PC has no folder to land files in"))
                    }
                };
            }
        };
        match outcome {
            Ok(()) => AgentResult::Done,
            Err(e) => {
                // R-INPUT-001: a half-done action leaves nothing held.
                let _released = self.inject.release_all();
                failed(&e)
            }
        }
    }

    /// Captures window `id` and places its image on this PC's monitors (ADR-0025).
    fn window_shot(&mut self, id: u64) -> AgentResult {
        let WindowShot { shot, origin } = match self.screen.capture_window(id) {
            Ok(captured) => captured,
            Err(e) => return window_failed(&e),
        };
        if shot.png.len() > MAX_SCREENSHOT_LEN as usize {
            return AgentResult::Failed(String::from("the screenshot is too large to send"));
        }
        match windows::locate(origin, shot.width, shot.height, &self.monitors.0) {
            Some(place) => AgentResult::WindowShot { shot, place },
            None => AgentResult::Failed(String::from("the window is on no monitor")),
        }
    }

    fn monitor(&self, index: u16) -> Option<&Monitor> {
        self.monitors.0.get(usize::from(index))
    }

    /// The point on this PC's desktop, or `None` when the monitor doesn't exist or the
    /// point is off it.
    fn position(&self, point: MonitorPoint) -> Option<Position> {
        let monitor = self.monitor(point.monitor)?;
        if point.x >= monitor.width || point.y >= monitor.height {
            return None;
        }
        Some(Position {
            x: monitor.origin.x.checked_add(i32::try_from(point.x).ok()?)?,
            y: monitor.origin.y.checked_add(i32::try_from(point.y).ok()?)?,
        })
    }

    fn press(&mut self, button: Button, press: Press) -> Result<(), PlatformError> {
        self.inject.button(ButtonEvent { button, press })
    }

    fn click(&mut self, at: Position, button: Button, count: u8) -> Result<(), PlatformError> {
        self.inject.move_to(at)?;
        for _ in 0..count {
            self.press(button, Press::Down)?;
            self.press(button, Press::Up)?;
        }
        Ok(())
    }

    fn drag(&mut self, from: Position, to: Position, button: Button) -> Result<(), PlatformError> {
        self.inject.move_to(from)?;
        self.press(button, Press::Down)?;
        for step in 1..=DRAG_STEPS {
            let x = i64::from(from.x)
                + (i64::from(to.x) - i64::from(from.x)) * i64::from(step) / i64::from(DRAG_STEPS);
            let y = i64::from(from.y)
                + (i64::from(to.y) - i64::from(from.y)) * i64::from(step) / i64::from(DRAG_STEPS);
            // Both lie between two i32 values, so they fit.
            let at = Position {
                x: i32::try_from(x).unwrap_or(to.x),
                y: i32::try_from(y).unwrap_or(to.y),
            };
            self.inject.move_to(at)?;
        }
        self.press(button, Press::Up)
    }

    fn chord(&mut self, keys: &[jc_proto::msg::ScanCode]) -> Result<(), PlatformError> {
        for key in keys {
            self.inject.key(KeyEvent {
                key: *key,
                press: Press::Down,
            })?;
        }
        for key in keys.iter().rev() {
            self.inject.key(KeyEvent {
                key: *key,
                press: Press::Up,
            })?;
        }
        Ok(())
    }

    fn type_strokes(&mut self, strokes: &[typing::Stroke]) -> Result<(), PlatformError> {
        for stroke in strokes {
            if stroke.shift {
                self.chord(&[typing::SHIFT, stroke.key])?;
            } else {
                self.chord(&[stroke.key])?;
            }
        }
        Ok(())
    }

    /// Appends one audit line: `what` is the action and the monitor it names.
    fn log(
        &self,
        agent: Fingerprint,
        name: Option<String>,
        source_pc: Fingerprint,
        (action, monitor): (AuditAction, Option<u16>),
        outcome: AuditOutcome,
        out: &mut Vec<Output>,
    ) {
        let machine = self
            .store
            .agent_settings()
            .paired_agent(&agent)
            .and_then(|a| a.machine.clone())
            .map(|m| AuditMachine {
                name: m.name,
                address: m.address,
            });
        let entry = AuditEntry {
            time: SystemTime::now(),
            agent,
            agent_name: name.unwrap_or_default(),
            machine,
            source_pc,
            action,
            target: AuditTarget {
                pc: self.me,
                monitor: monitor.map(u32::from),
            },
            outcome,
        };
        if let Err(e) = self.audit.append(&entry) {
            out.push(Output::WriteFailed(e.to_string()));
        }
    }
}

/// The announcement of `agent`, approved on this PC, to a peer.
fn announced(agent: &PairedAgent) -> ApprovedAgent {
    ApprovedAgent {
        agent: agent.fingerprint,
        name: agent.name.clone(),
        machine: agent.machine.as_ref().map(|m| ApprovedMachine {
            fingerprint: m.fingerprint,
            name: m.name.clone(),
            address: m.address.clone(),
        }),
    }
}

/// The reply messages that answer request `id` from `to` with `result`.
fn reply(to: Fingerprint, id: u32, result: AgentResult, out: &mut Vec<Output>) {
    let send = |out: &mut Vec<Output>, message| {
        out.push(Output::Send {
            to,
            message: Message::Agent(message),
        });
    };
    let reply = match result {
        AgentResult::Done => AgentReply::Done { id },
        AgentResult::Monitors(monitors) => AgentReply::Monitors { id, monitors },
        AgentResult::Windows(windows) => AgentReply::Windows { id, windows },
        AgentResult::Refused(refusal) => AgentReply::Refused { id, refusal },
        AgentResult::Failed(reason) => AgentReply::Failed {
            id,
            reason: cap(&reason, MAX_REASON_LEN),
        },
        AgentResult::FileAccepted { folder } => AgentReply::FileAccepted {
            id,
            folder: cap(&folder, MAX_FOLDER_LEN),
        },
        AgentResult::Screenshot(shot) => {
            send_image(out, id, &shot, None, send);
            return;
        }
        AgentResult::WindowShot { shot, place } => {
            send_image(out, id, &shot, Some(place), send);
            return;
        }
    };
    send(out, Agent::Reply(reply));
}

/// A screenshot's start, a monitor's or (with `place`) a window's, then its chunks.
fn send_image(
    out: &mut Vec<Output>,
    id: u32,
    shot: &Screenshot,
    place: Option<WindowPlace>,
    send: impl Fn(&mut Vec<Output>, Agent),
) {
    // `perform` refuses an image over MAX_SCREENSHOT_LEN, so the length fits.
    let len = u32::try_from(shot.png.len()).unwrap_or(MAX_SCREENSHOT_LEN);
    let start = ScreenshotStart {
        id,
        width: shot.width,
        height: shot.height,
        len,
    };
    send(
        out,
        Agent::Reply(match place {
            Some(place) => AgentReply::WindowScreenshot { start, place },
            None => AgentReply::Screenshot(start),
        }),
    );
    for bytes in shot.png.chunks(SCREENSHOT_CHUNK_LEN) {
        send(
            out,
            Agent::ScreenshotChunk(ScreenshotChunk {
                id,
                bytes: bytes.to_vec(),
            }),
        );
    }
}

/// The ability behind `action`'s switch.
const fn ability(action: &AgentAction) -> AgentAbility {
    match action {
        AgentAction::ListMonitors => AgentAbility::List,
        AgentAction::Screenshot { .. }
        | AgentAction::ListWindows
        | AgentAction::ScreenshotWindow { .. } => AgentAbility::Screenshot,
        AgentAction::MouseMove { .. }
        | AgentAction::FocusWindow { .. }
        | AgentAction::MouseClick { .. }
        | AgentAction::MouseDrag { .. }
        | AgentAction::Scroll { .. } => AgentAbility::Mouse,
        AgentAction::KeyPress { .. } | AgentAction::TypeText { .. } => AgentAbility::Keyboard,
        AgentAction::SetClipboard { .. } | AgentAction::SetClipboardImage { .. } => {
            AgentAbility::Clipboard
        }
        AgentAction::SendFile { .. } => AgentAbility::Files,
    }
}

/// The refusal that names `switch`.
const fn refusal(switch: AgentSwitch) -> AgentRefusal {
    match switch {
        AgentSwitch::Allow => AgentRefusal::AgentsOff,
        AgentSwitch::Screenshots => AgentRefusal::ScreenshotsOff,
        AgentSwitch::Mouse => AgentRefusal::MouseOff,
        AgentSwitch::Keyboard => AgentRefusal::KeyboardOff,
        AgentSwitch::OtherPcs => AgentRefusal::OtherPcsOff,
        AgentSwitch::Clipboard => AgentRefusal::ClipboardOff,
        AgentSwitch::Files => AgentRefusal::FilesOff,
        AgentSwitch::Network => AgentRefusal::NetworkOff,
    }
}

/// The audit log's action for `action`, with sizes only, and the monitor it names.
fn audit_action(action: &AgentAction, size: Option<ImageSize>) -> (AuditAction, Option<u16>) {
    match action {
        AgentAction::ListMonitors => (AuditAction::ListMonitors, None),
        AgentAction::Screenshot { monitor } => (AuditAction::Screenshot { size }, Some(*monitor)),
        AgentAction::MouseMove { to } => (AuditAction::MouseMove, Some(to.monitor)),
        AgentAction::MouseClick { at, .. } => (AuditAction::MouseClick, Some(at.monitor)),
        AgentAction::MouseDrag { from, .. } => (AuditAction::MouseDrag, Some(from.monitor)),
        AgentAction::Scroll { at, .. } => (AuditAction::Scroll, Some(at.monitor)),
        AgentAction::KeyPress { .. } => (AuditAction::KeyPress, None),
        AgentAction::TypeText { text } => (
            AuditAction::TypeText {
                chars: u32::try_from(text.0.chars().count()).unwrap_or(u32::MAX),
            },
            None,
        ),
        AgentAction::SetClipboard { text } => (
            AuditAction::SetClipboard {
                chars: u32::try_from(text.0.chars().count()).unwrap_or(u32::MAX),
            },
            None,
        ),
        AgentAction::SendFile { len, .. } => (AuditAction::SendFile { bytes: *len }, None),
        AgentAction::SetClipboardImage { .. } => (AuditAction::SetClipboardImage { size }, None),
        AgentAction::ListWindows => (AuditAction::ListWindows { count: None }, None),
        AgentAction::ScreenshotWindow { .. } => (AuditAction::ScreenshotWindow { size }, None),
        AgentAction::FocusWindow { .. } => (AuditAction::FocusWindow, None),
    }
}

fn failed(error: &PlatformError) -> AgentResult {
    AgentResult::Failed(cap(&error.to_string(), MAX_REASON_LEN))
}

/// [`failed`] for a window tool: a window the platform wouldn't list is refused as
/// [`AgentRefusal::NoSuchWindow`].
fn window_failed(error: &PlatformError) -> AgentResult {
    match error {
        PlatformError::NoSuchWindow => AgentResult::Refused(AgentRefusal::NoSuchWindow),
        _ => failed(error),
    }
}

/// `text` cut to at most `max` bytes at a character boundary, with control characters
/// dropped, since it is shown and logged.
fn cap(text: &str, max: usize) -> String {
    let mut capped = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if capped.len() + c.len_utf8() > max {
            break;
        }
        capped.push(c);
    }
    capped
}

/// The width and height a PNG file's header gives, or `None` when `png` isn't a PNG file.
fn png_size(png: &[u8]) -> Option<ImageSize> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    if png.get(..8)? != SIGNATURE || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?))
    };
    Some(ImageSize {
        width: word(16)?,
        height: word(20)?,
    })
}
