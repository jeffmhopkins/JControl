//! Sessions with peers, and the pairing flow that makes them (PRODUCT › Pairing, ADR-0012,
//! ADR-0014).
//!
//! [`Peers`] runs on this PC's [`Endpoint`] and its [`PairingStore`]:
//!
//! - **Discoverable.** [`Peers::set_discoverable`] opens the discoverable window: the endpoint
//!   takes pairing requests, and [`Peers::advert`] gives the name-and-fingerprint advert. The
//!   window shuts by itself after a few minutes ([`Peers::tick`]) or once a PC pairs.
//! - **Ask to connect.** [`Peers::ask_to_pair`] connects to a discoverable PC with
//!   [`Endpoint::connect_to_pair`], sends a request with this PC's name and fingerprint, and
//!   waits for the answer.
//! - **Approve or decline.** An unpaired PC's request becomes an [`Event::PairRequest`] with a
//!   [`Prompt`]; the GUI answers with [`Peers::answer`]. On Approve each PC pins the other and
//!   both derive the pairing's tag secret from the TLS session ([`tag_secret_of`]), so no
//!   secret is sent and there is no code to type. Whether this PC is discoverable is checked
//!   when the request arrives, not when the user answers: a prompt that appeared inside the
//!   window still pairs if it is approved after the window shut. At most
//!   [`MAX_OPEN_PROMPTS`] prompts are open at once, and one per asking PC; a request beyond
//!   that is refused by closing its connection. If the pairing can't be stored on either
//!   side, neither side keeps it ([`PairingStore::pair`] undoes it; the asking PC tells the
//!   approving one to unpair).
//! - **Reconnect.** [`Peers::reconnect`] reaches a paired PC at the address it was last
//!   reached on, then at any address whose advertisement carries its hourly tag; the
//!   transport checks the pinned certificate either way.
//! - **Unpair.** [`Peers::unpair`] deletes the pairing and tells the other PC, which deletes
//!   it too ([`Event::Unpaired`]) and refuses this PC from then on.
//!
//! - **Network agents** (ADR-0024). Once [`Peers::take_agent_links`] is called, the accept
//!   loop also takes network agents' connections and hands each one on; the agent wiring
//!   serves it. [`Peers::set_agent_pairing`] lets an unknown machine connect, and makes the
//!   advertisement name this PC, as Discoverable does, so the agent can find it.
//!
//! Every connection the transport takes from an unpinned PC carries pairing messages only.
//! On top of that, the only one that counts from it is a request, on a connection it opened to
//! this PC while this PC is discoverable; an Approve or Decline counts only on a connection
//! this PC opened to pair ([`Opened::ToPair`]), so a stranger can't approve its own request.

pub mod input;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jc_discovery::advert::{Advert, Found, MAX_NAME_LEN};
use jc_discovery::tag::Hour;
use jc_discovery::window::{DEFAULT_DISCOVERABLE_FOR, DiscoverableWindow};
use jc_net::transport::{Accepted, AgentLink, Connection, Endpoint, Opened, TransportError};
use jc_proto::msg::{AgentLinkHello, LinkMismatch, Message, PairRequest, Pairing, Platform};
use tokio::sync::{mpsc, oneshot};

use crate::pairing::{PairingStore, Prompt, PromptId, StoreError, tag_secret_of};
use crate::settings::{Fingerprint, PairedPc, PairingError};

/// How long a connection attempt may take before the next address is tried.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long an unpaired PC has to send its request once connected.
const REQUEST_WAIT: Duration = Duration::from_secs(10);

/// How many pairing prompts may be open at once, so that while this PC is discoverable a
/// host on the network can't fill the screen with them.
pub const MAX_OPEN_PROMPTS: usize = 3;

/// How long a PC that sent a last message (Decline, Unpair) waits for the other PC to close,
/// so the message is delivered before the connection goes.
const LAST_WORD_WAIT: Duration = Duration::from_secs(2);

/// What happened, for the GUI and the rest of core. Read from the receiver
/// [`Peers::start`] returns.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// A PC asks to pair: show the prompt, then call [`Peers::answer`].
    PairRequest(Prompt),
    /// The asking PC went away before the prompt was answered: take the prompt down.
    PromptWithdrawn(PromptId),
    /// A PC was paired, on either side.
    Paired(PairedPc),
    /// A pairing was deleted, on this PC or by the other one.
    Unpaired(Fingerprint),
    /// A session with a paired PC opened.
    Connected {
        /// The paired PC.
        peer: Fingerprint,
        /// Its address.
        address: SocketAddr,
        /// The operating system it runs, as it said behind its hello.
        platform: Platform,
    },
    /// A session with a paired PC ended.
    Disconnected(Fingerprint),
    /// The discoverable window opened or shut.
    Discoverable(bool),
    /// Network agent pairing turned on or off (ADR-0024): the advert names this PC while on.
    AgentPairing(bool),
    /// A paired PC sent a message other than a pairing one.
    Received {
        /// The paired PC.
        from: Fingerprint,
        /// What it sent.
        message: Message,
    },
}

/// Why asking to pair didn't pair.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AskError {
    /// The other PC's user declined, or dismissed the prompt.
    #[error("the other PC declined")]
    Declined,
    /// The other PC couldn't be reached, refused the connection or closed it.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The other PC answered with something other than Approve or Decline.
    #[error("the other PC broke the pairing exchange")]
    Protocol,
    /// The other PC approved, but the pairing couldn't be stored.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Why a paired PC couldn't be reached.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReconnectError {
    /// It isn't paired.
    #[error(transparent)]
    NotPaired(#[from] PairingError),
    /// Neither its last address nor any address with its tag answered as it.
    #[error("the paired PC wasn't found")]
    NotFound,
}

/// A network agent's connection the accept loop took (ADR-0024).
#[derive(Debug)]
pub enum AgentIncoming {
    /// A machine connected and the hellos agreed: serve the agent on it.
    Link(AgentLink),
    /// A machine that speaks another protocol version was refused: log it.
    Refused {
        /// The machine's fingerprint.
        machine: Fingerprint,
        /// Where it connected from.
        address: SocketAddr,
        /// Both sides' versions.
        mismatch: LinkMismatch,
    },
}

/// Why the GUI's answer wasn't delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no open prompt has this id; the PC may have gone away")]
pub struct NoSuchPrompt;

/// This PC's peers: the pairing flow and the sessions with paired PCs. Clones share it.
///
/// Must be started and used inside a tokio runtime.
#[derive(Debug, Clone)]
pub struct Peers {
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    endpoint: Endpoint,
    store: Arc<PairingStore>,
    events: mpsc::UnboundedSender<Event>,
    connect_timeout: Duration,
    next_id: AtomicU64,
    state: Mutex<State>,
    /// This PC's agent link hello and where network agents' connections go, once taken.
    agents: Mutex<Option<(AgentLinkHello, mpsc::UnboundedSender<AgentIncoming>)>>,
}

#[derive(Debug, Default)]
struct State {
    window: DiscoverableWindow,
    prompts: HashMap<PromptId, OpenPrompt>,
    sessions: HashMap<Fingerprint, Session>,
}

/// A prompt the user hasn't answered: who asks, and where the answer goes.
#[derive(Debug)]
struct OpenPrompt {
    asker: Fingerprint,
    answer: oneshot::Sender<bool>,
}

/// One open session, with an id so its task removes only itself.
#[derive(Debug)]
struct Session {
    id: u64,
    connection: Connection,
}

impl Peers {
    /// Starts taking connections on `endpoint`, which must trust `store` as its pins (it was
    /// bound with it). Returns the events receiver.
    #[must_use]
    pub fn start(
        endpoint: Endpoint,
        store: Arc<PairingStore>,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        Self::start_with_timeout(endpoint, store, DEFAULT_CONNECT_TIMEOUT)
    }

    /// As [`Peers::start`], with how long each connection attempt may take.
    #[must_use]
    pub fn start_with_timeout(
        endpoint: Endpoint,
        store: Arc<PairingStore>,
        connect_timeout: Duration,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (events, receiver) = mpsc::unbounded_channel();
        endpoint.set_accepting_pairing(false);
        let peers = Self {
            shared: Arc::new(Shared {
                endpoint,
                store,
                events,
                connect_timeout,
                next_id: AtomicU64::new(0),
                state: Mutex::new(State::default()),
                agents: Mutex::new(None),
            }),
        };
        let accepting = peers.clone();
        tokio::spawn(async move { accepting.accept_loop().await });
        (peers, receiver)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, event: Event) {
        // Nobody listening is not an error: the events are information.
        let _ = self.shared.events.send(event);
    }

    fn next_id(&self) -> u64 {
        self.shared.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// The pairing store.
    #[must_use]
    pub fn store(&self) -> &Arc<PairingStore> {
        &self.shared.store
    }

    /// This PC's fingerprint.
    #[must_use]
    pub fn fingerprint(&self) -> Fingerprint {
        self.shared.endpoint.fingerprint()
    }

    /// The address this PC listens on.
    ///
    /// # Errors
    ///
    /// [`TransportError::Bind`] if the socket can't say.
    pub fn local_addr(&self) -> Result<SocketAddr, TransportError> {
        self.shared.endpoint.local_addr()
    }

    /// Closes every session and stops listening, as when the program exits. Prompts still
    /// open are withdrawn.
    pub fn close(&self) {
        self.shared.endpoint.close();
    }

    // ---- Discoverable -------------------------------------------------------------------

    /// Opens the discoverable window at `now` for [`DEFAULT_DISCOVERABLE_FOR`], or shuts it.
    /// While it is open, unpaired PCs may connect and ask to pair. Re-advertise
    /// ([`Peers::advert`]) after.
    pub fn set_discoverable(&self, on: bool, now: Instant) {
        self.set_discoverable_for(on, now, DEFAULT_DISCOVERABLE_FOR);
    }

    /// As [`Peers::set_discoverable`], open for `for_`.
    pub fn set_discoverable_for(&self, on: bool, now: Instant, for_: Duration) {
        {
            let mut state = self.state();
            if on {
                state.window.open(now, for_);
            } else {
                state.window.close();
            }
        }
        self.shared.endpoint.set_accepting_pairing(on);
        self.emit(Event::Discoverable(on));
    }

    /// Shuts the discoverable window once its time is up. Call it every few seconds and at
    /// the deadline [`Peers::discoverable_for`] gives. Returns whether it shut the window now;
    /// re-advertise if so.
    pub fn tick(&self, now: Instant) -> bool {
        let open = self.state().window.is_open(now);
        if open || !self.shared.endpoint.is_accepting_pairing() {
            return false;
        }
        self.shared.endpoint.set_accepting_pairing(false);
        self.emit(Event::Discoverable(false));
        true
    }

    /// Whether this PC is discoverable now: its window is open and requests are taken.
    #[must_use]
    pub fn is_discoverable(&self) -> bool {
        self.shared.endpoint.is_accepting_pairing()
    }

    /// How long the discoverable window has left at `now`; `None` when it is shut.
    #[must_use]
    pub fn discoverable_for(&self, now: Instant) -> Option<Duration> {
        self.state().window.remaining(now)
    }

    /// What to advertise for `hour`, on this PC's `port`: the name and fingerprint while
    /// this PC is discoverable or takes network agents' pairing requests, otherwise tags.
    #[must_use]
    pub fn advert(&self, port: u16, hour: Hour) -> Advert {
        let named = self.is_discoverable() || self.shared.endpoint.is_accepting_agent_pairing();
        self.shared
            .store
            .advert(self.fingerprint(), port, named, hour)
    }

    // ---- Network agents (ADR-0024) --------------------------------------------------------

    /// From now on, takes network agents' connections, answering each with `hello`, and
    /// hands each one to the receiver this returns. Before this is called, or after the
    /// receiver is dropped, an agent's connection is closed.
    pub fn take_agent_links(
        &self,
        hello: AgentLinkHello,
    ) -> mpsc::UnboundedReceiver<AgentIncoming> {
        let (sender, receiver) = mpsc::unbounded_channel();
        *self
            .shared
            .agents
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((hello, sender));
        receiver
    }

    /// Lets a machine that isn't pinned open an agent connection, so its agent can ask to
    /// pair, and names this PC in the advertisement while on. The agent wiring turns it on
    /// while Agent pairing is on and the network agents switch is on, and emits
    /// [`Event::AgentPairing`] on a change, for the advert to be renewed.
    pub fn set_agent_pairing(&self, on: bool) {
        if self.shared.endpoint.is_accepting_agent_pairing() != on {
            self.shared.endpoint.set_accepting_agent_pairing(on);
            self.emit(Event::AgentPairing(on));
        }
    }

    /// A PC paired: the window has served its purpose and shuts.
    fn window_served(&self) {
        let was_open = self.is_discoverable();
        self.state().window.paired();
        self.shared.endpoint.set_accepting_pairing(false);
        if was_open {
            self.emit(Event::Discoverable(false));
        }
    }

    // ---- Asking to pair -------------------------------------------------------------------

    /// Asks the discoverable PC `name` at `address`, advertising `fingerprint`, to pair, and
    /// waits for its user's answer. On Approve the PC is paired and a session with it opens.
    ///
    /// # Errors
    ///
    /// [`AskError::Declined`] if its user declined; [`AskError::Transport`] if it couldn't be
    /// reached, presented another certificate, or closed the connection;
    /// [`AskError::Protocol`] for an answer that isn't one; [`AskError::Store`] if the pairing
    /// couldn't be stored, in which case the other PC, which pinned this one before it
    /// approved, is told to unpair, as [`Peers::unpair`] would.
    pub async fn ask_to_pair(
        &self,
        address: SocketAddr,
        fingerprint: Fingerprint,
        name: String,
    ) -> Result<PairedPc, AskError> {
        let connection = self
            .shared
            .endpoint
            .connect_to_pair(address, fingerprint)
            .await?;
        let request = Message::Pairing(Pairing::Request(PairRequest {
            name: self.shared.store.name(),
            fingerprint: self.fingerprint(),
        }));
        connection.send(&request).await?;
        // This PC opened the connection to pair ([`Opened::ToPair`]), so here, and only here,
        // an unpinned PC's answer counts.
        match connection.recv().await? {
            Message::Pairing(Pairing::Approve) => {}
            Message::Pairing(Pairing::Decline) => {
                connection.close();
                return Err(AskError::Declined);
            }
            _ => {
                connection.close();
                return Err(AskError::Protocol);
            }
        }
        let pc = PairedPc {
            fingerprint: connection.peer(),
            name,
            last_address: Some(address),
            swap_command_ctrl: true,
        };
        let stored = tag_secret_of(&connection)
            .map_err(AskError::from)
            .and_then(|secret| Ok(self.shared.store.pair(pc.clone(), &secret)?));
        if let Err(e) = stored {
            say_last(&connection, Pairing::Unpair).await;
            return Err(e);
        }
        self.emit(Event::Paired(pc.clone()));
        self.add_session(connection);
        Ok(pc)
    }

    // ---- Taking requests ------------------------------------------------------------------

    async fn accept_loop(self) {
        while let Some(incoming) = self.shared.endpoint.accept().await {
            let peers = self.clone();
            let agents = self
                .shared
                .agents
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            tokio::spawn(async move {
                let hello = agents.as_ref().map(|(hello, _)| hello);
                // A failed handshake is the other side's problem: refused, or gone.
                let agent = match incoming.handshake_any(hello).await {
                    Ok(Accepted::Pc(connection)) => return peers.on_connection(connection).await,
                    Ok(Accepted::Agent(link)) => AgentIncoming::Link(link),
                    Ok(Accepted::AgentRefused {
                        machine,
                        address,
                        mismatch,
                    }) => AgentIncoming::Refused {
                        machine,
                        address,
                        mismatch,
                    },
                    Err(_) => return,
                };
                if let Some((_, sender)) = agents {
                    // Nobody taking it closes it, as dropping does.
                    let _ = sender.send(agent);
                }
            });
        }
    }

    async fn on_connection(&self, connection: Connection) {
        if connection.is_paired() {
            self.add_session(connection);
        } else {
            self.on_unpaired(connection).await;
        }
    }

    /// An unpinned PC connected, which the transport allows only while this PC takes pairing
    /// requests. The one thing that counts from it is a request whose fingerprint is the one
    /// its connection authenticated; anything else closes the connection and pins nothing.
    async fn on_unpaired(&self, connection: Connection) {
        let first = tokio::time::timeout(REQUEST_WAIT, connection.recv()).await;
        let request = match first {
            Ok(Ok(Message::Pairing(Pairing::Request(request))))
                if connection.opened() == Opened::ByPeer
                    && request.fingerprint == connection.peer()
                    && !request.name.is_empty()
                    && request.name.len() <= MAX_NAME_LEN
                    && self.is_discoverable() =>
            {
                request
            }
            _ => {
                connection.close();
                return;
            }
        };
        let (answer, answered) = oneshot::channel();
        let id = PromptId(self.next_id());
        let asker = connection.peer();
        let opened = {
            let mut state = self.state();
            let full = state.prompts.len() >= MAX_OPEN_PROMPTS
                || state.prompts.values().any(|p| p.asker == asker);
            if !full {
                state.prompts.insert(id, OpenPrompt { asker, answer });
            }
            !full
        };
        if !opened {
            connection.close();
            return;
        }
        self.emit(Event::PairRequest(Prompt {
            id,
            name: request.name.clone(),
            fingerprint: connection.peer(),
            address: connection.remote_address(),
        }));
        let approved = tokio::select! {
            answer = answered => answer.unwrap_or(false),
            _ = connection.closed() => {
                self.state().prompts.remove(&id);
                self.emit(Event::PromptWithdrawn(id));
                return;
            }
        };
        if approved {
            self.approve(connection, request.name).await;
        } else {
            decline(&connection).await;
        }
    }

    /// Answers the prompt `id`: `true` approves, `false` declines.
    ///
    /// # Errors
    ///
    /// [`NoSuchPrompt`] if the prompt was already answered or withdrawn.
    pub fn answer(&self, id: PromptId, approve: bool) -> Result<(), NoSuchPrompt> {
        let prompt = self.state().prompts.remove(&id).ok_or(NoSuchPrompt)?;
        prompt.answer.send(approve).map_err(|_| NoSuchPrompt)
    }

    /// The user approved: pin the asking PC, then tell it. Pinning first means everything it
    /// sends after reading the Approve is already accepted here.
    async fn approve(&self, connection: Connection, name: String) {
        let pc = PairedPc {
            fingerprint: connection.peer(),
            name,
            last_address: Some(connection.remote_address()),
            swap_command_ctrl: true,
        };
        let stored = tag_secret_of(&connection)
            .map_err(AskError::from)
            .and_then(|secret| Ok(self.shared.store.pair(pc.clone(), &secret)?));
        if stored.is_err() {
            // The store undid it, so nothing is kept and nothing is promised: the asking PC is
            // told no.
            decline(&connection).await;
            return;
        }
        if connection
            .send(&Message::Pairing(Pairing::Approve))
            .await
            .is_err()
        {
            // The asking PC is gone before it learned; it won't pin this one, so neither
            // side keeps a half pairing.
            let _ = self.shared.store.unpair(&pc.fingerprint);
            return;
        }
        self.window_served();
        self.emit(Event::Paired(pc));
        self.add_session(connection);
    }

    // ---- Sessions -------------------------------------------------------------------------

    /// Opens a session on a connection to a paired PC, replacing any other with it.
    ///
    /// When two PCs reach each other at once they hold two connections; both keep the one
    /// opened by the PC with the greater fingerprint, so they keep the same one. A session
    /// already closed, such as one to a PC that restarted, is always replaced.
    fn add_session(&self, connection: Connection) {
        let peer = connection.peer();
        let address = connection.remote_address();
        let id = self.next_id();
        let opener = |c: &Connection| match c.opened() {
            Opened::ByPeer => c.peer(),
            Opened::ToPaired | Opened::ToPair => self.fingerprint(),
        };
        let replaced = {
            let mut state = self.state();
            if let Some(old) = state.sessions.get(&peer)
                && !old.connection.is_closed()
                && opener(&old.connection).0 > opener(&connection).0
            {
                drop(state);
                connection.close();
                return;
            }
            state.sessions.insert(
                peer,
                Session {
                    id,
                    connection: connection.clone(),
                },
            )
        };
        if let Some(old) = replaced {
            old.connection.close();
        }
        // The address it was reached on: the next start tries it first. A failed save
        // only costs that shortcut.
        let _ = self.shared.store.set_last_address(&peer, address);
        let platform = connection.peer_platform();
        self.emit(Event::Connected {
            peer,
            address,
            platform,
        });
        let peers = self.clone();
        tokio::spawn(async move { peers.session_loop(id, connection).await });
    }

    async fn session_loop(self, id: u64, connection: Connection) {
        let peer = connection.peer();
        while let Ok(message) = connection.recv().await {
            match message {
                Message::Pairing(Pairing::Unpair) => {
                    // The other PC deleted the pairing: delete it here too, which unpins it,
                    // so this PC refuses it from now on.
                    if self.shared.store.unpair(&peer).is_ok() {
                        self.emit(Event::Unpaired(peer));
                    }
                    connection.close();
                    break;
                }
                // Already paired: a request or answer means nothing on a session.
                Message::Pairing(_) => {}
                message => self.emit(Event::Received {
                    from: peer,
                    message,
                }),
            }
        }
        let ended = {
            let mut state = self.state();
            if state.sessions.get(&peer).is_some_and(|s| s.id == id) {
                state.sessions.remove(&peer);
                true
            } else {
                false
            }
        };
        if ended {
            self.emit(Event::Disconnected(peer));
        }
    }

    /// The open session's connection to a paired PC, if there is one.
    #[must_use]
    pub fn connection(&self, peer: &Fingerprint) -> Option<Connection> {
        self.state()
            .sessions
            .get(peer)
            .map(|s| s.connection.clone())
    }

    /// The paired PCs a session is open with.
    #[must_use]
    pub fn connected(&self) -> Vec<Fingerprint> {
        self.state().sessions.keys().copied().collect()
    }

    /// Deletes the pairing with `peer`. If a session is open, the other PC is told, and
    /// deletes the pairing too; otherwise it learns when it next tries to connect and is
    /// refused.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the pairing couldn't be deleted, including when it isn't paired.
    pub async fn unpair(&self, peer: &Fingerprint) -> Result<PairedPc, StoreError> {
        // Unpin first, so nothing more from it is accepted while it is told.
        let removed = self.shared.store.unpair(peer)?;
        let session = self.state().sessions.remove(peer);
        if let Some(session) = session {
            let connection = session.connection;
            if connection
                .send(&Message::Pairing(Pairing::Unpair))
                .await
                .is_ok()
            {
                let _ = tokio::time::timeout(LAST_WORD_WAIT, connection.closed()).await;
            }
            connection.close();
            self.emit(Event::Disconnected(*peer));
        }
        self.emit(Event::Unpaired(*peer));
        Ok(removed)
    }

    // ---- Reconnecting -----------------------------------------------------------------------

    /// Reaches the paired PC `peer`: first at the address it was last reached on, then at the
    /// addresses of any advertisement in `found` that carries its tag for `hour`. Each attempt
    /// checks the pinned certificate. Does nothing if a session is already open.
    ///
    /// # Errors
    ///
    /// [`ReconnectError::NotPaired`] if it isn't paired, [`ReconnectError::NotFound`] if no
    /// address answered as it.
    pub async fn reconnect(
        &self,
        peer: &Fingerprint,
        found: &[Found],
        hour: Hour,
    ) -> Result<(), ReconnectError> {
        if self.connection(peer).is_some() {
            return Ok(());
        }
        let pc = self
            .shared
            .store
            .paired_pc(peer)
            .ok_or(PairingError::NotPaired(*peer))?;
        let tagged = found
            .iter()
            .filter(|f| self.shared.store.recognise(f, hour).contains(peer))
            .flat_map(|f| f.addresses.iter().map(|ip| SocketAddr::new(*ip, f.port)));
        let mut candidates: Vec<SocketAddr> = pc.last_address.into_iter().collect();
        for address in tagged {
            if !candidates.contains(&address) {
                candidates.push(address);
            }
        }
        for address in candidates {
            let attempt = tokio::time::timeout(
                self.shared.connect_timeout,
                self.shared.endpoint.connect(address, *peer),
            )
            .await;
            if let Ok(Ok(connection)) = attempt {
                self.add_session(connection);
                return Ok(());
            }
        }
        Err(ReconnectError::NotFound)
    }

    /// [`Peers::reconnect`] for every paired PC without a session, as at start. Returns the
    /// PCs that weren't reached.
    pub async fn reconnect_all(&self, found: &[Found], hour: Hour) -> Vec<Fingerprint> {
        let mut missed = Vec::new();
        for pc in self.shared.store.paired() {
            if self.reconnect(&pc.fingerprint, found, hour).await.is_err() {
                missed.push(pc.fingerprint);
            }
        }
        missed
    }
}

/// Tells the asking PC no, and gives the answer a moment to arrive before closing.
async fn decline(connection: &Connection) {
    say_last(connection, Pairing::Decline).await;
}

/// Sends a last pairing message, gives it a moment to arrive, then closes.
async fn say_last(connection: &Connection, last: Pairing) {
    if connection.send(&Message::Pairing(last)).await.is_ok() {
        let _ = tokio::time::timeout(LAST_WORD_WAIT, connection.closed()).await;
    }
    connection.close();
}
