//! Network agent connections (ADR-0024): an agent on another machine on the LAN reaching a
//! PC's MCP tools over the PC's own QUIC endpoint.
//!
//! The connection uses the same suite as two PCs, mutual TLS 1.3 on self-signed P-384
//! certificates, but its own ALPN id, [`AGENT_ALPN`], so the endpoint tells it from a PC's at
//! the handshake. The agent's machine authenticates with its own identity, the TLS client
//! certificate; the PC pins that machine's fingerprint when its user approves the agent.
//!
//! - The **PC** accepts one with [`Incoming::handshake_any`](super::Incoming::handshake_any):
//!   only from a pinned agent machine ([`Pins::is_agent_machine`](super::Pins::is_agent_machine)),
//!   or from any machine while network agent pairing is on
//!   ([`Endpoint::set_accepting_agent_pairing`](super::Endpoint::set_accepting_agent_pairing)).
//! - The **agent** connects with [`AgentEndpoint::connect`], accepting only the PC
//!   certificate it expects: the one the PC advertised while Agent pairing was on, and the
//!   pinned one after.
//!
//! The agent opens one stream. Each side first sends an [`AgentLinkOpen`] frame: its hello,
//! or a refusal naming its versions when the protocols differ, after which the refusing
//! side closes ([`TransportError::LinkMismatch`]). After the hellos the stream is the
//! caller's, as an [`AgentStream`]: `jcontrol mcp`'s relay frames go over it, as over the
//! local channel. Nothing else ever crosses an agent connection: no PC message, no
//! clipboard, no input, no transfer stream.

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};
use std::task::{Context, Poll};

use jc_proto::codec::{decode_frame, encode_frame};
use jc_proto::msg::{AgentLinkHello, AgentLinkOpen, LinkMismatch};
use quinn::crypto::rustls::QuicClientConfig;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::verify::{ExpectedServer, PinSet};
use super::{
    CERT_NAME, CLOSE_PROTOCOL, CLOSE_VERSION_MISMATCH, Network, TransportError, initial_suite,
    is_local, peer_fingerprint, suite, transport_config,
};
use crate::identity::{Fingerprint, Identity};

/// The ALPN protocol id of a network agent's connection (ADR-0024). A PC's own connections
/// use [`ALPN`](super::ALPN).
pub const AGENT_ALPN: &[u8] = b"jcontrol-agent";

/// The longest [`AgentLinkOpen`] frame either side reads, in bytes: two short strings and a
/// version. Anything longer breaks the protocol.
const MAX_OPEN_FRAME: usize = 512;

/// The bytes read at a time while waiting for the opening frame.
const READ_CHUNK: usize = 256;

/// A network agent's connection, after the hellos.
#[derive(Debug)]
pub struct AgentLink {
    quinn: quinn::Connection,
    peer: Fingerprint,
    theirs: AgentLinkHello,
    stream: AgentStream,
}

impl AgentLink {
    /// The other side's fingerprint: on the PC, the agent machine's identity; on the agent,
    /// the PC's.
    #[must_use]
    pub const fn peer(&self) -> Fingerprint {
        self.peer
    }

    /// The other side's hello: its name, its release and its protocol version.
    #[must_use]
    pub const fn hello(&self) -> &AgentLinkHello {
        &self.theirs
    }

    /// The other side's address.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.quinn.remote_address()
    }

    /// Fills `out` with keying material exported from the link's TLS session (RFC 8446
    /// § 7.5), as [`Connection::export_keying_material`](super::Connection::export_keying_material)
    /// does for two PCs: both sides get the same bytes, and nobody else can.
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
        self.quinn
            .export_keying_material(out, label, context)
            .map_err(|_| TransportError::KeyingMaterial)
    }

    /// Splits the link into the stream that carries the relay frames, and a handle that
    /// closes the connection or waits for it to close. Dropping the handle and the stream
    /// closes the connection.
    #[must_use]
    pub fn into_parts(self) -> (AgentStream, AgentLinkHandle) {
        (self.stream, AgentLinkHandle { quinn: self.quinn })
    }
}

/// Closes a network agent's connection, or waits for it to close. Clones share it.
#[derive(Debug, Clone)]
pub struct AgentLinkHandle {
    quinn: quinn::Connection,
}

impl AgentLinkHandle {
    /// Closes the connection at once, as when the PC's network switch turns off or the user
    /// removes the agent.
    pub fn close(&self) {
        self.quinn.close(super::CLOSE_DONE, b"");
    }

    /// Waits for the connection to close, from either side.
    pub async fn closed(&self) -> quinn::ConnectionError {
        self.quinn.closed().await
    }

    /// As [`AgentLink::export_keying_material`], after the link was split: the agent
    /// derives the tag secret once the PC approves it, on the same connection.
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
        self.quinn
            .export_keying_material(out, label, context)
            .map_err(|_| TransportError::KeyingMaterial)
    }

    /// Whether `other` handles the same connection.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        self.quinn.stable_id() == other.quinn.stable_id()
    }
}

/// The stream of a network agent's connection, readable and writable as one.
#[derive(Debug)]
pub struct AgentStream {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    /// Bytes read past the opening frame, handed out before reading more.
    early: Vec<u8>,
}

impl AsyncRead for AgentStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.early.is_empty() {
            let n = self.early.len().min(buf.remaining());
            buf.put_slice(self.early.get(..n).unwrap_or_default());
            self.early.drain(..n);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for AgentStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx)
    }
}

impl AgentStream {
    /// Finishes this side of the stream and waits until the peer has acknowledged every byte
    /// written to it, or the connection closes from either side. Await it, under a timeout,
    /// before [`AgentLinkHandle::close`] when the last frame matters, such as the status that
    /// turns a network agent away: closing the connection throws away stream data the peer
    /// hasn't acknowledged yet.
    pub async fn finish(mut self) {
        if self.send.finish().is_ok() {
            let _ = self.send.stopped().await;
        }
    }
}

/// Reads one opening frame, returning it with any bytes read past it.
async fn read_open(
    recv: &mut quinn::RecvStream,
) -> Result<(AgentLinkOpen, Vec<u8>), TransportError> {
    let mut buf = Vec::new();
    let mut chunk = [0; READ_CHUNK];
    loop {
        if let Some((open, used)) = decode_frame::<AgentLinkOpen>(&buf)? {
            let rest = buf.split_off(used);
            return Ok((open, rest));
        }
        if buf.len() > MAX_OPEN_FRAME {
            return Err(TransportError::Protocol(
                "the agent link's hello is too long",
            ));
        }
        match recv.read(&mut chunk).await? {
            Some(n) => buf.extend_from_slice(chunk.get(..n).unwrap_or_default()),
            None => return Err(TransportError::ControlStreamEnded),
        }
    }
}

async fn write_open(
    send: &mut quinn::SendStream,
    open: &AgentLinkOpen,
) -> Result<(), TransportError> {
    let frame = encode_frame(open)?;
    send.write_all(&frame).await?;
    Ok(())
}

/// Sends our refusal, lets it reach the other side, and closes.
async fn refuse(quinn: &quinn::Connection, send: &mut quinn::SendStream, ours: &AgentLinkHello) {
    let _ = write_open(send, &AgentLinkOpen::Refused(ours.clone())).await;
    if send.finish().is_ok() {
        let _ = send.stopped().await;
    }
    quinn.close(CLOSE_VERSION_MISMATCH, b"protocol version");
}

/// The PC's side of the hellos, on an agent connection it accepted from `peer`.
pub(super) async fn accept_link(
    quinn: quinn::Connection,
    peer: Fingerprint,
    ours: &AgentLinkHello,
) -> Result<AgentLink, TransportError> {
    let (mut send, mut recv) = quinn.accept_bi().await?;
    let outcome = async {
        let (open, early) = read_open(&mut recv).await?;
        match open {
            AgentLinkOpen::Hello(theirs) if theirs.is_valid() => Ok((theirs, early)),
            _ => Err(TransportError::Protocol(
                "the agent's first frame wasn't a hello",
            )),
        }
    }
    .await;
    let (theirs, early) = match outcome {
        Ok(ok) => ok,
        Err(e) => {
            quinn.close(CLOSE_PROTOCOL, b"agent hello");
            return Err(e);
        }
    };
    if let Err(mismatch) = ours.check(&theirs) {
        refuse(&quinn, &mut send, ours).await;
        return Err(TransportError::LinkMismatch(mismatch));
    }
    if let Err(e) = write_open(&mut send, &AgentLinkOpen::Hello(ours.clone())).await {
        quinn.close(CLOSE_PROTOCOL, b"agent hello");
        return Err(e);
    }
    Ok(AgentLink {
        quinn,
        peer,
        theirs,
        stream: AgentStream { send, recv, early },
    })
}

/// A network agent's own QUIC endpoint, on the machine it runs on: it only connects.
///
/// Must be created and used inside a tokio runtime. Clones share the endpoint.
#[derive(Clone)]
pub struct AgentEndpoint {
    quinn: quinn::Endpoint,
    cert: CertificateDer<'static>,
    key: Arc<PrivateKeyDer<'static>>,
    provider: Arc<CryptoProvider>,
    interfaces: Arc<RwLock<Vec<Network>>>,
}

impl std::fmt::Debug for AgentEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentEndpoint").finish_non_exhaustive()
    }
}

impl AgentEndpoint {
    /// Opens a client-only endpoint on an ephemeral port, authenticating as the machine
    /// `identity`.
    ///
    /// # Errors
    ///
    /// [`TransportError::Bind`] if no socket can be opened.
    pub fn client(identity: &Identity) -> Result<Self, TransportError> {
        Self::client_on(SocketAddr::from(([0, 0, 0, 0], 0)), identity)
    }

    /// As [`AgentEndpoint::client`], on `addr`.
    ///
    /// # Errors
    ///
    /// [`TransportError::Bind`] if the socket can't be opened.
    pub fn client_on(addr: SocketAddr, identity: &Identity) -> Result<Self, TransportError> {
        let quinn = quinn::Endpoint::client(addr).map_err(TransportError::Bind)?;
        Ok(Self {
            quinn,
            cert: CertificateDer::from(identity.cert_der().to_vec()),
            key: Arc::new(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                identity.private_key_der().to_vec(),
            ))),
            provider: suite::shared_provider(),
            interfaces: Arc::default(),
        })
    }

    /// Sets the subnets of this machine's network interfaces, which count as local besides
    /// R-NET-001's fixed ranges ([`is_local`]).
    pub fn set_interface_networks(&self, networks: Vec<Network>) {
        *self
            .interfaces
            .write()
            .unwrap_or_else(PoisonError::into_inner) = networks;
    }

    /// Connects to the PC `pc` at `addr`, accepting only its certificate, and exchanges
    /// hellos with `ours`.
    ///
    /// # Errors
    ///
    /// [`TransportError::NotLocal`] for an address off the local network;
    /// [`TransportError::Connection`] if the handshake fails, which includes a PC whose
    /// certificate isn't `pc`'s, and a PC that doesn't take this machine (not approved, or
    /// agent pairing off); [`TransportError::LinkMismatch`] when the two speak different
    /// protocol versions, naming both sides' releases.
    pub async fn connect(
        &self,
        addr: SocketAddr,
        pc: Fingerprint,
        ours: &AgentLinkHello,
    ) -> Result<AgentLink, TransportError> {
        {
            let interfaces = self
                .interfaces
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if !is_local(addr.ip(), &interfaces) {
                return Err(TransportError::NotLocal(addr));
            }
        }
        let verifier = ExpectedServer {
            expected: pc,
            require_pinned: false,
            pins: Arc::new(PinSet::new()),
            provider: Arc::clone(&self.provider),
        };
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::clone(&self.provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key())?;
        tls.alpn_protocols = vec![AGENT_ALPN.to_vec()];
        let quic = QuicClientConfig::with_initial(Arc::new(tls), initial_suite()?)
            .map_err(|e| TransportError::Quic(Box::new(e)))?;
        let mut client = quinn::ClientConfig::new(Arc::new(quic));
        client.transport_config(transport_config());

        let quinn = self.quinn.connect_with(client, addr, CERT_NAME)?.await?;
        let peer = peer_fingerprint(&quinn)?;
        let (mut send, mut recv) = quinn.open_bi().await?;
        let outcome = async {
            write_open(&mut send, &AgentLinkOpen::Hello(ours.clone())).await?;
            read_open(&mut recv).await
        }
        .await;
        let (open, early) = match outcome {
            Ok(ok) => ok,
            Err(e) => {
                quinn.close(CLOSE_PROTOCOL, b"agent hello");
                return Err(e);
            }
        };
        let theirs = match open {
            AgentLinkOpen::Hello(theirs) if theirs.is_valid() => theirs,
            AgentLinkOpen::Refused(theirs) => {
                quinn.close(CLOSE_VERSION_MISMATCH, b"protocol version");
                return Err(TransportError::LinkMismatch(LinkMismatch {
                    ours: ours.clone(),
                    theirs,
                }));
            }
            AgentLinkOpen::Hello(_) => {
                quinn.close(CLOSE_PROTOCOL, b"agent hello");
                return Err(TransportError::Protocol("the PC's hello is malformed"));
            }
        };
        if let Err(mismatch) = ours.check(&theirs) {
            // A PC that answers a hello of another version with its own is broken: say so
            // as the mismatch it is.
            quinn.close(CLOSE_VERSION_MISMATCH, b"protocol version");
            return Err(TransportError::LinkMismatch(mismatch));
        }
        Ok(AgentLink {
            quinn,
            peer,
            theirs,
            stream: AgentStream { send, recv, early },
        })
    }

    /// Closes every connection.
    pub fn close(&self) {
        self.quinn.close(super::CLOSE_DONE, b"");
    }
}
