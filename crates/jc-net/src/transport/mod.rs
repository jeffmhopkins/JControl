//! The QUIC transport between two PCs (ADR-0014, R-NET-001, R-NET-003).
//!
//! One [`Endpoint`] per PC both listens and connects. Every connection is mutual TLS 1.3 on
//! the two PCs' self-signed certificates ([`Identity`]), each side accepting the other only by
//! fingerprint ([`verify`]):
//!
//! - [`Endpoint::connect`] reaches a paired PC: its certificate must be the pinned one.
//! - [`Endpoint::connect_to_pair`] reaches a discoverable PC to ask to pair: its certificate
//!   must be the one it advertised, pinned or not.
//! - [`Endpoint::accept`] takes a paired PC, or an unpaired one only while
//!   [`Endpoint::set_accepting_pairing`] is on.
//!
//! On every connection the client opens one ordered **control stream**, and both sides
//! exchange [`Hello`]s on it first (M1-2's handshake): a PC that doesn't speak the other's
//! [`PROTOCOL_VERSION`](jc_proto::PROTOCOL_VERSION) sends [`HelloRefused`] and closes, and both
//! sides return [`TransportError::VersionMismatch`]. Right behind its hello each side sends its
//! [`Platform`], which a PC that refused the hello never reads ([`Connection::peer_platform`]).
//! After that the control stream carries
//! [`Message`]s in order. Each file transfer gets a **stream of its own**
//! ([`Connection::open_transfer`], [`Connection::accept_transfer`]), so a large file never holds
//! up the control stream.
//!
//! A connection to a PC that isn't pinned, which only a pairing request makes, carries pairing
//! messages and nothing else: [`Connection::send`] refuses anything else, [`Connection::recv`]
//! closes the connection on it, and no transfer stream opens. Pins are checked at each of
//! these, not just at the handshake, so Approve opens a connection up and Unpair shuts it.
//!
//! Which pairing messages an unpinned peer may send depends on who opened the connection
//! ([`Connection::opened`]): on one it opened to this PC, only a request to pair means
//! anything; an Approve or Decline counts only on a connection this PC opened with
//! [`Endpoint::connect_to_pair`]. The transport passes every pairing message on, and core
//! applies that rule.
//!
//! The same endpoint also takes **network agents** (ADR-0024): an agent on another machine on
//! the LAN, connecting with [`AGENT_ALPN`] instead of [`ALPN`]. [`Incoming::handshake_any`]
//! tells the two apart and hands an agent's connection back as an [`AgentLink`]; see
//! [`agent`] for what it carries.
//!
//! [`HelloRefused`]: jc_proto::msg::HelloRefused

mod agent;
mod control;
mod lan;
mod suite;
mod verify;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use jc_proto::codec::CodecError;
use jc_proto::msg::{AgentLinkHello, Hello, LinkMismatch, Message, Platform, VersionMismatch};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::sync::Mutex;

pub use agent::{AGENT_ALPN, AgentEndpoint, AgentLink, AgentLinkHandle, AgentStream};
pub use lan::{Network, is_local};
pub use quinn::{ConnectionError, RecvStream, SendStream, VarInt};
pub use verify::{PinSet, Pins};

use crate::identity::{CERT_NAME, Fingerprint, Identity, fingerprint_of};
use control::{ControlRecv, ControlSend, HelloOutcome, check_hello, recv_platform};
use verify::{ExpectedServer, PinnedClients};

/// The ALPN protocol id both sides require, so nothing else that speaks QUIC is mistaken for
/// JControl. The version is in the [`Hello`], not here, so two versions can still say why
/// they can't talk.
pub const ALPN: &[u8] = b"jcontrol";

/// The application close code for an ordinary close.
pub const CLOSE_DONE: VarInt = VarInt::from_u32(0);
/// The close code after a [`HelloRefused`](jc_proto::msg::HelloRefused).
pub const CLOSE_VERSION_MISMATCH: VarInt = VarInt::from_u32(1);
/// The close code when an unpinned PC sends something other than a pairing message, or tries
/// to open a transfer.
pub const CLOSE_UNPAIRED: VarInt = VarInt::from_u32(2);
/// The close code when the peer breaks the protocol: a frame that doesn't decode, a second
/// hello, a stream that ends.
pub const CLOSE_PROTOCOL: VarInt = VarInt::from_u32(3);

/// How long a connection may go without hearing from the peer before it closes.
const IDLE_TIMEOUT_MS: u32 = 30_000;
/// How often an otherwise quiet connection sends a keep-alive, well inside the idle timeout.
const KEEP_ALIVE: Duration = Duration::from_secs(10);

/// Why the transport couldn't do what was asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The endpoint's socket couldn't be bound.
    #[error("could not open the network socket")]
    Bind(#[source] std::io::Error),
    /// The TLS configuration couldn't be built from this PC's identity.
    #[error("could not set up TLS with this PC's certificate")]
    Tls(#[from] rustls::Error),
    /// The QUIC configuration couldn't be built from the TLS one.
    #[error("could not set up QUIC")]
    Quic(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The address isn't on the local network (R-NET-001), so no connection is made to it or
    /// taken from it.
    #[error("{0} is not on the local network")]
    NotLocal(SocketAddr),
    /// The connection couldn't be started.
    #[error("could not start the connection")]
    Connect(#[from] quinn::ConnectError),
    /// The connection failed or closed, including a TLS handshake that refused a certificate.
    #[error("the connection failed")]
    Connection(#[from] quinn::ConnectionError),
    /// Writing to a stream failed.
    #[error("could not write to the other PC")]
    Write(#[from] quinn::WriteError),
    /// Reading from a stream failed.
    #[error("could not read from the other PC")]
    Read(#[from] quinn::ReadError),
    /// A message couldn't be encoded, or the peer's couldn't be decoded.
    #[error("bad message on the control stream")]
    Codec(#[from] CodecError),
    /// The two PCs speak different protocol versions.
    #[error(transparent)]
    VersionMismatch(VersionMismatch),
    /// A network agent and a PC speak different protocol versions (ADR-0024); the error
    /// names both sides' releases.
    #[error(transparent)]
    LinkMismatch(LinkMismatch),
    /// The peer isn't pinned, and the message or transfer needs a paired PC (R-NET-003).
    #[error("{0:?} is not paired with this PC")]
    Unpaired(Fingerprint),
    /// The peer ended the control stream.
    #[error("the other PC ended the control stream")]
    ControlStreamEnded,
    /// The peer broke the protocol.
    #[error("the other PC broke the protocol: {0}")]
    Protocol(&'static str),
    /// Keying material couldn't be exported from the connection's TLS session.
    #[error("could not export keying material from the TLS session")]
    KeyingMaterial,
}

impl TransportError {
    /// Whether the other PC never answered, so the connection timed out: nothing came back
    /// from its address, which is what a firewall dropping the packets looks like. A PC that
    /// answered and refused, such as one no longer taking pairing requests, is not this.
    #[must_use]
    pub const fn is_unanswered(&self) -> bool {
        matches!(
            self,
            Self::Connection(ConnectionError::TimedOut)
                | Self::Write(quinn::WriteError::ConnectionLost(ConnectionError::TimedOut))
                | Self::Read(quinn::ReadError::ConnectionLost(ConnectionError::TimedOut))
        )
    }
}

/// Who opened a [`Connection`], and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Opened {
    /// This PC opened it with [`Endpoint::connect`], to a paired PC.
    ToPaired,
    /// This PC opened it with [`Endpoint::connect_to_pair`], to ask a discoverable PC to pair.
    /// The only kind of connection on which an unpinned peer's Approve or Decline counts.
    ToPair,
    /// The other PC opened it, and this one accepted it ([`Endpoint::accept`]).
    ByPeer,
}

/// This PC's QUIC endpoint: listens for other PCs and connects to them.
///
/// Must be created and used inside a tokio runtime. Clones share the endpoint.
#[derive(Clone)]
pub struct Endpoint {
    quinn: quinn::Endpoint,
    fingerprint: Fingerprint,
    cert: CertificateDer<'static>,
    key: Arc<PrivateKeyDer<'static>>,
    pins: Arc<dyn Pins>,
    accepting_pairing: Arc<AtomicBool>,
    accepting_agent_pairing: Arc<AtomicBool>,
    interfaces: Arc<RwLock<Vec<Network>>>,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("fingerprint", &self.fingerprint)
            .field("accepting_pairing", &self.is_accepting_pairing())
            .finish_non_exhaustive()
    }
}

impl Endpoint {
    /// Opens the endpoint on `addr` with this PC's `identity`, trusting the PCs in `pins`.
    ///
    /// It starts with pairing requests off ([`Endpoint::set_accepting_pairing`]).
    ///
    /// # Errors
    ///
    /// [`TransportError::Bind`] if the socket can't be opened, and [`TransportError::Tls`] or
    /// [`TransportError::Quic`] if the identity can't be used for TLS.
    pub fn bind(
        addr: SocketAddr,
        identity: &Identity,
        pins: Arc<dyn Pins>,
    ) -> Result<Self, TransportError> {
        let provider = suite::shared_provider();
        let cert = CertificateDer::from(identity.cert_der().to_vec());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            identity.private_key_der().to_vec(),
        ));
        let accepting_pairing = Arc::new(AtomicBool::new(false));
        let accepting_agent_pairing = Arc::new(AtomicBool::new(false));

        let verifier = PinnedClients {
            pins: Arc::clone(&pins),
            accepting_pairing: Arc::clone(&accepting_pairing),
            accepting_agent_pairing: Arc::clone(&accepting_agent_pairing),
            here: identity.fingerprint(),
            provider: Arc::clone(&provider),
        };
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(Arc::new(verifier))
            .with_single_cert(vec![cert.clone()], key.clone_key())?;
        tls.alpn_protocols = vec![ALPN.to_vec(), AGENT_ALPN.to_vec()];
        // Pick by our own order, AES-256-GCM first, never the client's (see `suite`).
        tls.ignore_client_order = true;
        let quic = QuicServerConfig::with_initial(Arc::new(tls), initial_suite()?)
            .map_err(|e| TransportError::Quic(Box::new(e)))?;
        let mut server = quinn::ServerConfig::with_crypto(Arc::new(quic));
        server.transport_config(transport_config());

        let quinn = quinn::Endpoint::server(server, addr).map_err(TransportError::Bind)?;
        Ok(Self {
            quinn,
            fingerprint: identity.fingerprint(),
            cert,
            key: Arc::new(key),
            pins,
            accepting_pairing,
            accepting_agent_pairing,
            interfaces: Arc::default(),
            provider,
        })
    }

    /// The address the endpoint listens on.
    ///
    /// # Errors
    ///
    /// [`TransportError::Bind`] if the socket can't say.
    pub fn local_addr(&self) -> Result<SocketAddr, TransportError> {
        self.quinn.local_addr().map_err(TransportError::Bind)
    }

    /// This PC's id, the fingerprint other PCs pin.
    #[must_use]
    pub const fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    /// Turns pairing requests on or off: while on, an unpinned PC's handshake succeeds, and its
    /// connection carries pairing messages only. Core turns it on while this PC is
    /// discoverable. Turning it off doesn't close connections already made.
    pub fn set_accepting_pairing(&self, on: bool) {
        self.accepting_pairing.store(on, Ordering::SeqCst);
    }

    /// Whether pairing requests are on.
    #[must_use]
    pub fn is_accepting_pairing(&self) -> bool {
        self.accepting_pairing.load(Ordering::SeqCst)
    }

    /// Turns network agent pairing on or off (ADR-0024): while on, a machine whose identity
    /// isn't pinned may open an agent connection, so its agent can ask to pair. Core turns it
    /// on while Agent pairing is on and the network agents switch allows them. A PC
    /// connection from an unpinned PC still needs [`Endpoint::set_accepting_pairing`].
    pub fn set_accepting_agent_pairing(&self, on: bool) {
        self.accepting_agent_pairing.store(on, Ordering::SeqCst);
    }

    /// Whether network agent pairing is on.
    #[must_use]
    pub fn is_accepting_agent_pairing(&self) -> bool {
        self.accepting_agent_pairing.load(Ordering::SeqCst)
    }

    /// Sets the subnets of this PC's network interfaces, which count as local besides
    /// R-NET-001's fixed ranges ([`is_local`]).
    pub fn set_interface_networks(&self, networks: Vec<Network>) {
        *self
            .interfaces
            .write()
            .unwrap_or_else(PoisonError::into_inner) = networks;
    }

    fn check_local(&self, addr: SocketAddr) -> Result<(), TransportError> {
        let interfaces = self
            .interfaces
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if is_local(addr.ip(), &interfaces) {
            Ok(())
        } else {
            Err(TransportError::NotLocal(addr))
        }
    }

    /// Connects to the paired PC `peer` at `addr`.
    ///
    /// # Errors
    ///
    /// [`TransportError::NotLocal`] for an address off the local network,
    /// [`TransportError::Connection`] if the handshake fails, which includes a certificate
    /// other than `peer`'s, `peer` not being pinned, and the other PC not pinning this one,
    /// and [`TransportError::VersionMismatch`] if the two speak different protocol versions.
    pub async fn connect(
        &self,
        addr: SocketAddr,
        peer: Fingerprint,
    ) -> Result<Connection, TransportError> {
        self.connect_with_hello(
            addr,
            peer,
            Opened::ToPaired,
            (Hello::ours(), Platform::ours()),
        )
        .await
    }

    /// Connects to the discoverable PC at `addr` to ask to pair, accepting only the certificate
    /// whose fingerprint it advertised, `advertised`. The connection carries pairing messages
    /// only, until each side pins the other.
    ///
    /// # Errors
    ///
    /// As [`Endpoint::connect`], except that `advertised` needn't be pinned; the other PC
    /// refuses the handshake if it isn't taking pairing requests.
    pub async fn connect_to_pair(
        &self,
        addr: SocketAddr,
        advertised: Fingerprint,
    ) -> Result<Connection, TransportError> {
        self.connect_with_hello(
            addr,
            advertised,
            Opened::ToPair,
            (Hello::ours(), Platform::ours()),
        )
        .await
    }

    async fn connect_with_hello(
        &self,
        addr: SocketAddr,
        expected: Fingerprint,
        opened: Opened,
        (ours, platform): (Hello, Platform),
    ) -> Result<Connection, TransportError> {
        self.check_local(addr)?;
        let verifier = ExpectedServer {
            expected,
            require_pinned: opened == Opened::ToPaired,
            pins: Arc::clone(&self.pins),
            provider: Arc::clone(&self.provider),
        };
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::clone(&self.provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key())?;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let quic = QuicClientConfig::with_initial(Arc::new(tls), initial_suite()?)
            .map_err(|e| TransportError::Quic(Box::new(e)))?;
        let mut client = quinn::ClientConfig::new(Arc::new(quic));
        client.transport_config(transport_config());

        let conn = self.quinn.connect_with(client, addr, CERT_NAME)?.await?;
        let peer = peer_fingerprint(&conn)?;
        let (send, recv) = conn.open_bi().await?;
        let (mut send, mut recv) = (ControlSend::new(send), ControlRecv::new(recv));
        let handshake = async {
            send.send(&Message::Hello(ours)).await?;
            // Sent at once: a PC that refuses the hello closes without reading it.
            send.send(&Message::Platform(platform)).await?;
            let first = recv.recv().await?;
            match check_hello(first, ours, &mut send).await? {
                HelloOutcome::Agreed(_) => recv_platform(&mut recv).await,
                refused @ HelloOutcome::Refused(_) => Ok(refused),
            }
        };
        let outcome = handshake.await;
        let control = (send, recv);
        Connection::finish_handshake(conn, peer, opened, Arc::clone(&self.pins), control, outcome)
    }

    /// Waits for the next PC to connect. Returns `None` once the endpoint is closed.
    ///
    /// Finish each with [`Incoming::handshake`], on a task of its own so a slow peer doesn't
    /// hold up the next.
    pub async fn accept(&self) -> Option<Incoming> {
        let incoming = self.quinn.accept().await?;
        Some(Incoming {
            incoming,
            endpoint: self.clone(),
            ours: Hello::ours(),
            platform: Platform::ours(),
        })
    }

    /// Closes every connection and stops listening.
    pub fn close(&self) {
        self.quinn.close(CLOSE_DONE, b"");
    }

    /// Waits until every connection has finished closing.
    pub async fn wait_idle(&self) {
        self.quinn.wait_idle().await;
    }
}

/// A PC connecting to this one, before the handshake.
#[derive(Debug)]
pub struct Incoming {
    incoming: quinn::Incoming,
    endpoint: Endpoint,
    ours: Hello,
    platform: Platform,
}

impl Incoming {
    /// The address the PC connects from.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.incoming.remote_address()
    }

    /// Runs the TLS handshake and the hello exchange.
    ///
    /// # Errors
    ///
    /// [`TransportError::NotLocal`] for a PC off the local network, which is refused before
    /// the handshake; [`TransportError::Connection`] if the handshake fails, which includes a
    /// PC that isn't pinned while pairing requests are off; and
    /// [`TransportError::VersionMismatch`] if the two speak different protocol versions.
    pub async fn handshake(self) -> Result<Connection, TransportError> {
        match self.handshake_any(None).await? {
            Accepted::Pc(connection) => Ok(connection),
            Accepted::Agent(_) | Accepted::AgentRefused { .. } => {
                Err(TransportError::Protocol("an agent connection"))
            }
        }
    }

    /// As [`Incoming::handshake`], but also takes a network agent's connection (ADR-0024)
    /// when `agents` gives this PC's [`AgentLinkHello`]; with `None`, an agent connection is
    /// closed.
    ///
    /// # Errors
    ///
    /// As [`Incoming::handshake`]; for an agent connection, also
    /// [`TransportError::Unpaired`] for a machine that isn't pinned while network agent
    /// pairing is off. An agent that speaks another protocol version is refused and closed,
    /// and comes back as [`Accepted::AgentRefused`], so the PC can log who it was.
    pub async fn handshake_any(
        self,
        agents: Option<&AgentLinkHello>,
    ) -> Result<Accepted, TransportError> {
        let Self {
            incoming,
            endpoint,
            ours,
            platform,
        } = self;
        let addr = incoming.remote_address();
        if let Err(e) = endpoint.check_local(addr) {
            incoming.refuse();
            return Err(e);
        }
        let conn = incoming.await?;
        let peer = peer_fingerprint(&conn)?;
        let is_agent = conn
            .handshake_data()
            .and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
            .and_then(|data| data.protocol)
            .is_some_and(|alpn| alpn == AGENT_ALPN);
        // The TLS verifier takes a client that is a pinned PC, a pinned agent machine, or
        // anyone while either kind of pairing is on; each ALPN takes only its own kind.
        if is_agent {
            let Some(hello) = agents else {
                conn.close(CLOSE_UNPAIRED, b"");
                return Err(TransportError::Protocol("an agent connection"));
            };
            if !endpoint.pins.is_agent_machine(&peer, &endpoint.fingerprint)
                && !endpoint.is_accepting_agent_pairing()
            {
                conn.close(CLOSE_UNPAIRED, b"");
                return Err(TransportError::Unpaired(peer));
            }
            return match agent::accept_link(conn, peer, hello).await {
                Ok(link) => Ok(Accepted::Agent(link)),
                Err(TransportError::LinkMismatch(mismatch)) => Ok(Accepted::AgentRefused {
                    machine: peer,
                    address: addr,
                    mismatch,
                }),
                Err(e) => Err(e),
            };
        }
        if !endpoint.pins.is_pinned(&peer) && !endpoint.is_accepting_pairing() {
            conn.close(CLOSE_UNPAIRED, b"");
            return Err(TransportError::Unpaired(peer));
        }
        let (send, recv) = conn.accept_bi().await?;
        let (mut send, mut recv) = (ControlSend::new(send), ControlRecv::new(recv));
        let handshake = async {
            let first = recv.recv().await?;
            let outcome = check_hello(first, ours, &mut send).await?;
            if matches!(outcome, HelloOutcome::Refused(_)) {
                return Ok(outcome);
            }
            send.send(&Message::Hello(ours)).await?;
            send.send(&Message::Platform(platform)).await?;
            recv_platform(&mut recv).await
        };
        let outcome = handshake.await;
        let control = (send, recv);
        Connection::finish_handshake(conn, peer, Opened::ByPeer, endpoint.pins, control, outcome)
            .map(Accepted::Pc)
    }
}

/// What [`Incoming::handshake_any`] accepted.
#[derive(Debug)]
pub enum Accepted {
    /// A PC: paired, or asking to pair.
    Pc(Connection),
    /// A network agent's machine (ADR-0024).
    Agent(AgentLink),
    /// A network agent's machine that speaks another protocol version: it was told so, with
    /// this PC's versions, and the connection is closed.
    AgentRefused {
        /// The machine's fingerprint.
        machine: Fingerprint,
        /// Where it connected from.
        address: SocketAddr,
        /// Both sides' versions.
        mismatch: LinkMismatch,
    },
}

/// QUIC's Initial-packet suite ([`suite::initial_suite`]).
fn initial_suite() -> Result<rustls::quic::Suite, TransportError> {
    suite::initial_suite().ok_or_else(|| {
        TransportError::Quic(Box::from(
            "the TLS provider has no AES-128-GCM for QUIC's Initial packets",
        ))
    })
}

/// The transport settings both sides use.
fn transport_config() -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config
        .max_idle_timeout(Some(VarInt::from_u32(IDLE_TIMEOUT_MS).into()))
        .keep_alive_interval(Some(KEEP_ALIVE));
    Arc::new(config)
}

/// The fingerprint of the certificate the peer authenticated with.
fn peer_fingerprint(conn: &quinn::Connection) -> Result<Fingerprint, TransportError> {
    let certs = conn
        .peer_identity()
        .and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok());
    match certs.as_deref().and_then(|certs| certs.first()) {
        Some(cert) => Ok(fingerprint_of(cert)),
        None => {
            // TLS made the client authenticate, so this can't happen; refuse if it does.
            conn.close(CLOSE_PROTOCOL, b"no certificate");
            Err(TransportError::Protocol("no peer certificate"))
        }
    }
}

/// Whether `message` belongs to the hello exchange, which only the handshake sends.
/// Whether `message` belongs to the hello exchange, which only the handshake sends: a hello,
/// its refusal, or the platform sent right behind it.
const fn is_hello(message: &Message) -> bool {
    matches!(
        message,
        Message::Hello(_) | Message::HelloRefused(_) | Message::Platform(_)
    )
}

/// A connection to another PC, after the hello exchange. Clones share the connection.
#[derive(Debug, Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    quinn: quinn::Connection,
    peer: Fingerprint,
    platform: Platform,
    opened: Opened,
    pins: Arc<dyn Pins>,
    send: Mutex<ControlSend>,
    recv: Mutex<ControlRecv>,
}

/// A stream of its own for one file transfer. What it carries is the transfer protocol's
/// (M4-1).
#[derive(Debug)]
pub struct Transfer {
    /// The sending half. Call `finish` when done.
    pub send: SendStream,
    /// The receiving half.
    pub recv: RecvStream,
}

impl Connection {
    /// Closes the connection on a failed hello exchange, or wraps it.
    fn finish_handshake(
        quinn: quinn::Connection,
        peer: Fingerprint,
        opened: Opened,
        pins: Arc<dyn Pins>,
        (send, recv): (ControlSend, ControlRecv),
        outcome: Result<HelloOutcome, TransportError>,
    ) -> Result<Self, TransportError> {
        match outcome {
            Ok(HelloOutcome::Agreed(platform)) => Ok(Self {
                inner: Arc::new(Inner {
                    quinn,
                    peer,
                    platform,
                    opened,
                    pins,
                    send: Mutex::new(send),
                    recv: Mutex::new(recv),
                }),
            }),
            Ok(HelloOutcome::Refused(e)) => {
                quinn.close(CLOSE_VERSION_MISMATCH, b"protocol version");
                Err(e)
            }
            Err(e) => {
                quinn.close(CLOSE_PROTOCOL, b"hello");
                Err(e)
            }
        }
    }

    /// The other PC's id: the fingerprint of the certificate it authenticated with.
    #[must_use]
    pub fn peer(&self) -> Fingerprint {
        self.inner.peer
    }

    /// The operating system the other PC runs, as it said right behind its hello.
    #[must_use]
    pub fn peer_platform(&self) -> Platform {
        self.inner.platform
    }

    /// The other PC's address.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.inner.quinn.remote_address()
    }

    /// Who opened the connection. An unpinned peer's Approve or Decline counts only on
    /// [`Opened::ToPair`].
    #[must_use]
    pub fn opened(&self) -> Opened {
        self.inner.opened
    }

    /// Fills `out` with keying material exported from the connection's TLS session (RFC
    /// 8446 § 7.5) under `label` and `context`. Both PCs get the same bytes, and nobody else
    /// can compute them, so two PCs can agree a secret without sending it.
    ///
    /// # Errors
    ///
    /// [`TransportError::KeyingMaterial`] if TLS can't export that much.
    pub fn export_keying_material(
        &self,
        out: &mut [u8],
        label: &[u8],
        context: &[u8],
    ) -> Result<(), TransportError> {
        self.inner
            .quinn
            .export_keying_material(out, label, context)
            .map_err(|_| TransportError::KeyingMaterial)
    }

    /// Whether the other PC is pinned now. Until it is, the connection carries pairing
    /// messages only.
    #[must_use]
    pub fn is_paired(&self) -> bool {
        self.inner.pins.is_pinned(&self.inner.peer)
    }

    fn require_paired(&self) -> Result<(), TransportError> {
        if self.is_paired() {
            Ok(())
        } else {
            Err(TransportError::Unpaired(self.inner.peer))
        }
    }

    /// Sends `message` on the control stream, after every message sent before it.
    ///
    /// # Errors
    ///
    /// [`TransportError::Unpaired`] for anything but a pairing message while the other PC
    /// isn't pinned, [`TransportError::Protocol`] for a hello, which only the handshake sends,
    /// and [`TransportError::Write`] if the connection has failed.
    pub async fn send(&self, message: &Message) -> Result<(), TransportError> {
        if is_hello(message) {
            return Err(TransportError::Protocol("a hello is sent only once"));
        }
        if !matches!(message, Message::Pairing(_)) {
            self.require_paired()?;
        }
        self.inner.send.lock().await.send(message).await
    }

    /// Receives the next message on the control stream.
    ///
    /// While the other PC isn't pinned, only pairing messages come through, and every kind
    /// does: the caller decides what one means. A request counts only on a connection the
    /// other PC opened, and an Approve or Decline only on one this PC opened with
    /// [`Endpoint::connect_to_pair`] ([`Connection::opened`]); otherwise a stranger could
    /// approve its own request.
    ///
    /// # Errors
    ///
    /// [`TransportError::Unpaired`] if a PC that isn't pinned sends anything but a pairing
    /// message, and [`TransportError::Protocol`] for a second hello; both close the
    /// connection. [`TransportError::Read`] or [`TransportError::ControlStreamEnded`] once the
    /// connection or the stream has ended, and [`TransportError::Codec`] for a frame that
    /// doesn't decode, which also closes it.
    pub async fn recv(&self) -> Result<Message, TransportError> {
        let received = self.inner.recv.lock().await.recv().await;
        let message = match received {
            Err(e @ TransportError::Codec(_)) => return Err(self.close_with(CLOSE_PROTOCOL, e)),
            other => other?,
        };
        if is_hello(&message) {
            return Err(self.close_with(CLOSE_PROTOCOL, TransportError::Protocol("a second hello")));
        }
        if !matches!(message, Message::Pairing(_))
            && let Err(e) = self.require_paired()
        {
            return Err(self.close_with(CLOSE_UNPAIRED, e));
        }
        Ok(message)
    }

    fn close_with(&self, code: VarInt, error: TransportError) -> TransportError {
        self.inner.quinn.close(code, b"");
        error
    }

    /// Opens a stream for one file transfer. The other PC sees it only once something is
    /// written to it.
    ///
    /// # Errors
    ///
    /// [`TransportError::Unpaired`] while the other PC isn't pinned, and
    /// [`TransportError::Connection`] if the connection has failed.
    pub async fn open_transfer(&self) -> Result<Transfer, TransportError> {
        self.require_paired()?;
        let (send, recv) = self.inner.quinn.open_bi().await?;
        Ok(Transfer { send, recv })
    }

    /// Waits for the other PC to open a transfer stream.
    ///
    /// # Errors
    ///
    /// [`TransportError::Unpaired`] if the other PC isn't pinned, which also closes the
    /// connection, and [`TransportError::Connection`] once the connection has ended.
    pub async fn accept_transfer(&self) -> Result<Transfer, TransportError> {
        let (send, recv) = self.inner.quinn.accept_bi().await?;
        if let Err(e) = self.require_paired() {
            return Err(self.close_with(CLOSE_UNPAIRED, e));
        }
        Ok(Transfer { send, recv })
    }

    /// Closes the connection, telling the other PC it was an ordinary close.
    pub fn close(&self) {
        self.inner.quinn.close(CLOSE_DONE, b"");
    }

    /// Whether the connection has closed, from either side.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner.quinn.close_reason().is_some()
    }

    /// Waits for the connection to close, from either side, and says why.
    pub async fn closed(&self) -> ConnectionError {
        self.inner.quinn.closed().await
    }
}

#[cfg(test)]
mod tests;
