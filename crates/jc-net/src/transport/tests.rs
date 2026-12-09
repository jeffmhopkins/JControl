//! What the public API can't reach: a peer that speaks another protocol version, and a peer
//! that breaks the rules the API enforces on its own side.

use std::sync::Arc;

use jc_proto::PROTOCOL_VERSION;
use jc_proto::msg::{Hello, Message, Platform, VersionMismatch};

use super::*;

fn endpoint(pins: &PinSet) -> Endpoint {
    let identity = Identity::generate().unwrap();
    Endpoint::bind(
        "127.0.0.1:0".parse().unwrap(),
        &identity,
        Arc::new(pins.clone()),
    )
    .unwrap()
}

/// Two endpoints that pin each other: (client, server).
fn paired() -> (Endpoint, Endpoint) {
    let (client_pins, server_pins) = (PinSet::new(), PinSet::new());
    let (client, server) = (endpoint(&client_pins), endpoint(&server_pins));
    client_pins.pin(server.fingerprint());
    server_pins.pin(client.fingerprint());
    (client, server)
}

/// Accepts one connection with the server speaking `ours`.
fn accept_speaking(
    server: &Endpoint,
    ours: Hello,
) -> tokio::task::JoinHandle<Result<Connection, TransportError>> {
    let server = server.clone();
    tokio::spawn(async move {
        let mut incoming = server.accept().await.unwrap();
        incoming.ours = ours;
        incoming.handshake().await
    })
}

fn closed_with(error: &ConnectionError, code: VarInt) -> bool {
    matches!(error, ConnectionError::ApplicationClosed(close) if close.error_code == code)
}

const NEWER: Hello = Hello {
    protocol_version: PROTOCOL_VERSION + 1,
};

#[tokio::test]
async fn a_newer_client_is_refused_and_both_sides_name_both_versions() {
    let (client, server) = paired();
    let accepted = accept_speaking(&server, Hello::ours());
    let at_client = client
        .connect_with_hello(
            server.local_addr().unwrap(),
            server.fingerprint(),
            Opened::ToPaired,
            (NEWER, Platform::ours()),
        )
        .await;
    let at_server = accepted.await.unwrap();
    assert!(matches!(
        at_server,
        Err(TransportError::VersionMismatch(VersionMismatch { ours, theirs }))
            if ours == PROTOCOL_VERSION && theirs == PROTOCOL_VERSION + 1
    ));
    assert!(
        matches!(
            at_client,
            Err(TransportError::VersionMismatch(VersionMismatch { ours, theirs }))
                if ours == PROTOCOL_VERSION + 1 && theirs == PROTOCOL_VERSION
        ),
        "{at_client:?}"
    );
}

#[tokio::test]
async fn each_side_learns_the_platform_the_other_sent_behind_its_hello() {
    let (client, server) = paired();
    let accepted = {
        let server = server.clone();
        tokio::spawn(async move {
            let mut incoming = server.accept().await.unwrap();
            incoming.platform = Platform::Windows;
            incoming.handshake().await
        })
    };
    let to_server = client
        .connect_with_hello(
            server.local_addr().unwrap(),
            server.fingerprint(),
            Opened::ToPaired,
            (Hello::ours(), Platform::Mac),
        )
        .await
        .unwrap();
    let to_client = accepted.await.unwrap().unwrap();
    assert_eq!(to_server.peer_platform(), Platform::Windows);
    assert_eq!(to_client.peer_platform(), Platform::Mac);
}

#[tokio::test]
async fn a_platform_after_the_handshake_is_refused_and_closes_the_connection() {
    let (client, server) = paired();
    let accepted = accept_speaking(&server, Hello::ours());
    let to_server = client
        .connect(server.local_addr().unwrap(), server.fingerprint())
        .await
        .unwrap();
    let to_client = accepted.await.unwrap().unwrap();

    assert!(matches!(
        to_server.send(&Message::Platform(Platform::Mac)).await,
        Err(TransportError::Protocol(_))
    ));
    // Stepping around the API's check: the receiver closes on it.
    to_server
        .inner
        .send
        .lock()
        .await
        .send(&Message::Platform(Platform::Mac))
        .await
        .unwrap();
    assert!(matches!(
        to_client.recv().await,
        Err(TransportError::Protocol(_))
    ));
    assert!(closed_with(&to_server.closed().await, CLOSE_PROTOCOL));
}

#[tokio::test]
async fn a_newer_server_is_refused_by_the_client() {
    let (client, server) = paired();
    let accepted = accept_speaking(&server, NEWER);
    let at_client = client
        .connect(server.local_addr().unwrap(), server.fingerprint())
        .await;
    // The server refuses the client's hello first: the client learns both versions from it.
    assert!(
        matches!(
            at_client,
            Err(TransportError::VersionMismatch(VersionMismatch { ours, theirs }))
                if ours == PROTOCOL_VERSION && theirs == PROTOCOL_VERSION + 1
        ),
        "{at_client:?}"
    );
    assert!(matches!(
        accepted.await.unwrap(),
        Err(TransportError::VersionMismatch(_))
    ));
}

#[tokio::test]
async fn a_transfer_from_an_unpaired_pc_is_refused_and_closes_the_connection() {
    let (asker_pins, discoverable_pins) = (PinSet::new(), PinSet::new());
    let (asker, discoverable) = (endpoint(&asker_pins), endpoint(&discoverable_pins));
    discoverable.set_accepting_pairing(true);
    let accepted = accept_speaking(&discoverable, Hello::ours());
    let to_discoverable = asker
        .connect_to_pair(
            discoverable.local_addr().unwrap(),
            discoverable.fingerprint(),
        )
        .await
        .unwrap();
    let to_asker = accepted.await.unwrap().unwrap();

    // The asker steps around its own API's check and opens a stream anyway.
    let (mut send, _recv) = to_discoverable.inner.quinn.open_bi().await.unwrap();
    send.write_all(b"keystrokes").await.unwrap();
    let refused = to_asker.accept_transfer().await;
    assert!(
        matches!(refused, Err(TransportError::Unpaired(fp)) if fp == asker.fingerprint()),
        "{refused:?}"
    );
    assert!(closed_with(&to_discoverable.closed().await, CLOSE_UNPAIRED));
}

#[tokio::test]
async fn a_second_hello_closes_the_connection() {
    let (client, server) = paired();
    let accepted = accept_speaking(&server, Hello::ours());
    let to_server = client
        .connect(server.local_addr().unwrap(), server.fingerprint())
        .await
        .unwrap();
    let to_client = accepted.await.unwrap().unwrap();

    to_server
        .inner
        .send
        .lock()
        .await
        .send(&Message::Hello(Hello::ours()))
        .await
        .unwrap();
    assert!(matches!(
        to_client.recv().await,
        Err(TransportError::Protocol(_))
    ));
    assert!(closed_with(&to_server.closed().await, CLOSE_PROTOCOL));
}

#[tokio::test]
async fn a_frame_that_doesnt_decode_closes_the_connection() {
    let (client, server) = paired();
    let accepted = accept_speaking(&server, Hello::ours());
    let to_server = client
        .connect(server.local_addr().unwrap(), server.fingerprint())
        .await
        .unwrap();
    let to_client = accepted.await.unwrap().unwrap();

    // A frame announcing 2 bytes that aren't a message.
    let mut control = to_server.inner.send.lock().await;
    control
        .stream
        .write_all(&[2, 0, 0, 0, 0xff, 0xff])
        .await
        .unwrap();
    drop(control);
    assert!(matches!(
        to_client.recv().await,
        Err(TransportError::Codec(_))
    ));
    assert!(closed_with(&to_server.closed().await, CLOSE_PROTOCOL));
}

#[tokio::test]
async fn a_message_other_than_pairing_from_an_unpaired_pc_is_refused_and_closes() {
    let (asker_pins, discoverable_pins) = (PinSet::new(), PinSet::new());
    let (asker, discoverable) = (endpoint(&asker_pins), endpoint(&discoverable_pins));
    discoverable.set_accepting_pairing(true);
    let accepted = accept_speaking(&discoverable, Hello::ours());
    let to_discoverable = asker
        .connect_to_pair(
            discoverable.local_addr().unwrap(),
            discoverable.fingerprint(),
        )
        .await
        .unwrap();
    let to_asker = accepted.await.unwrap().unwrap();

    // The asker steps around its own API's check and sends its monitors anyway.
    to_discoverable
        .inner
        .send
        .lock()
        .await
        .send(&Message::Monitors(jc_proto::msg::Monitors(Vec::new())))
        .await
        .unwrap();
    let refused = to_asker.recv().await;
    assert!(
        matches!(refused, Err(TransportError::Unpaired(fp)) if fp == asker.fingerprint()),
        "{refused:?}"
    );
    assert!(closed_with(&to_discoverable.closed().await, CLOSE_UNPAIRED));
}

/// A client like ours in every way but its key exchange, which offers only `groups`.
async fn connect_offering(
    client: &Endpoint,
    server: &Endpoint,
    groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>,
) -> Result<quinn::Connection, quinn::ConnectionError> {
    let provider = Arc::new(rustls::crypto::CryptoProvider {
        kx_groups: groups,
        ..suite::provider()
    });
    let verifier = ExpectedServer {
        expected: server.fingerprint(),
        require_pinned: true,
        pins: Arc::clone(&client.pins),
        provider: Arc::clone(&provider),
    };
    connect_with_tls(client, server, provider, Arc::new(verifier)).await
}

/// Connects from `client`'s socket and certificate with `provider` and `verifier`.
async fn connect_with_tls(
    client: &Endpoint,
    server: &Endpoint,
    provider: Arc<rustls::crypto::CryptoProvider>,
    verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
) -> Result<quinn::Connection, quinn::ConnectionError> {
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![client.cert.clone()], client.key.clone_key())
        .unwrap();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let quic = QuicClientConfig::with_initial(Arc::new(tls), initial_suite().unwrap()).unwrap();
    let config = quinn::ClientConfig::new(Arc::new(quic));
    client
        .quinn
        .connect_with(config, server.local_addr().unwrap(), CERT_NAME)
        .unwrap()
        .await
}

/// A provider like ours whose only cipher suite is AES-128-GCM, the Initial packets' suite.
fn aes_128_only() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::CryptoProvider {
        cipher_suites: vec![rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256],
        ..suite::provider()
    })
}

/// A server verifier that checks the signature but not the transcript's hash, so the test
/// shows the server's own check.
#[derive(Debug)]
struct AnyHash(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyHash {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![suite::SIGNATURE_SCHEME]
    }
}

/// `future`'s output, or a panic if it takes over 10 s: a handshake that should have been
/// refused but wasn't would otherwise wait on its peer's `Hello` until the idle timeout.
async fn within_a_while<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(10), future)
        .await
        .expect("refused within 10 s")
}

#[tokio::test]
async fn a_client_offering_only_aes_128_is_refused_by_the_server() {
    let (client, server) = paired();
    let accepted = accept_speaking(&server, Hello::ours());
    let provider = aes_128_only();
    let verifier = Arc::new(AnyHash(Arc::clone(&provider)));
    // The client's side of the handshake ends with its own CertificateVerify, which the
    // server checks after the client has finished, so the server's refusal comes as a close.
    let at_client = within_a_while(async {
        match connect_with_tls(&client, &server, provider, verifier).await {
            Ok(conn) => conn.closed().await,
            Err(e) => e,
        }
    })
    .await;
    assert!(
        matches!(
            &at_client,
            quinn::ConnectionError::ConnectionClosed(close)
                if close.reason.as_ref() == b"peer is incompatible: NoCipherSuitesInCommon"
        ),
        "{at_client:?}"
    );
    assert!(matches!(
        accepted.await.unwrap(),
        Err(TransportError::Connection(_))
    ));
    // The same client with our suites connects, so the suite is what was refused.
    let accepted = accept_speaking(&server, Hello::ours());
    let ours = suite::shared_provider();
    let verifier = Arc::new(AnyHash(Arc::clone(&ours)));
    assert!(
        connect_with_tls(&client, &server, ours, verifier)
            .await
            .is_ok()
    );
    accepted.abort();
}

#[tokio::test]
async fn a_server_choosing_aes_128_is_refused_by_the_client() {
    let pins = PinSet::new();
    let client = endpoint(&pins);
    let identity = Identity::generate().unwrap();
    pins.pin(identity.fingerprint());
    let mut tls = rustls::ServerConfig::builder_with_provider(aes_128_only())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(identity.cert_der().to_vec())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                identity.private_key_der().to_vec(),
            )),
        )
        .unwrap();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let quic = QuicServerConfig::with_initial(Arc::new(tls), initial_suite().unwrap()).unwrap();
    let server = quinn::Endpoint::server(
        quinn::ServerConfig::with_crypto(Arc::new(quic)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    let accepting = {
        let server = server.clone();
        tokio::spawn(async move { server.accept().await.unwrap().await })
    };
    let refused =
        within_a_while(client.connect(server.local_addr().unwrap(), identity.fingerprint())).await;
    assert!(
        matches!(
            &refused,
            Err(TransportError::Connection(ConnectionError::TransportError(e)))
                if e.to_string().contains("NoCipherSuitesInCommon")
        ),
        "{refused:?}"
    );
    accepting.abort();
}

#[tokio::test]
async fn a_client_offering_only_classical_key_exchange_is_refused() {
    use rustls::crypto::aws_lc_rs::kx_group;
    let (client, server) = paired();
    let accepted = accept_speaking(&server, Hello::ours());
    let classical = vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];
    let at_client = connect_offering(&client, &server, classical).await;
    assert!(
        matches!(
            &at_client,
            Err(quinn::ConnectionError::ConnectionClosed(close))
                if close.reason.as_ref() == b"peer is incompatible: NoKxGroupsInCommon"
        ),
        "{at_client:?}"
    );
    assert!(matches!(
        accepted.await.unwrap(),
        Err(TransportError::Connection(_))
    ));
    // The same client with the hybrid group connects, so the group is what was refused.
    let accepted = accept_speaking(&server, Hello::ours());
    let hybrid = vec![kx_group::X25519MLKEM768];
    assert!(connect_offering(&client, &server, hybrid).await.is_ok());
    accepted.abort();
}

#[tokio::test]
async fn a_pc_not_taking_pairing_requests_answers_so_it_is_not_unanswered() {
    let client = endpoint(&PinSet::new());
    let server = endpoint(&PinSet::new());
    let accepting = {
        let server = server.clone();
        tokio::spawn(async move {
            while let Some(incoming) = server.accept().await {
                let _ = incoming.handshake().await;
            }
        })
    };
    let error = client
        .connect_to_pair(server.local_addr().unwrap(), server.fingerprint())
        .await
        .expect_err("the server isn't taking pairing requests");
    assert!(!error.is_unanswered(), "{error:?}");
    accepting.abort();
}

#[test]
fn only_a_timeout_counts_as_unanswered() {
    assert!(TransportError::Connection(ConnectionError::TimedOut).is_unanswered());
    assert!(
        TransportError::Read(quinn::ReadError::ConnectionLost(ConnectionError::TimedOut))
            .is_unanswered()
    );
    assert!(
        TransportError::Write(quinn::WriteError::ConnectionLost(ConnectionError::TimedOut))
            .is_unanswered()
    );
    assert!(!TransportError::Connection(ConnectionError::LocallyClosed).is_unanswered());
    assert!(!TransportError::ControlStreamEnded.is_unanswered());
}

// ---- network agents (ADR-0024) ----

fn agent_machine() -> (Identity, AgentEndpoint) {
    let identity = Identity::generate().unwrap();
    let endpoint = AgentEndpoint::client_on("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
    (identity, endpoint)
}

fn pc_hello() -> AgentLinkHello {
    AgentLinkHello::ours("0.1.5", "Desk-PC")
}

fn machine_hello() -> AgentLinkHello {
    AgentLinkHello::ours("0.1.5", "jbrain")
}

/// Accepts one connection, taking agents.
fn accept_any(server: &Endpoint) -> tokio::task::JoinHandle<Result<Accepted, TransportError>> {
    let server = server.clone();
    tokio::spawn(async move {
        let incoming = server.accept().await.unwrap();
        incoming.handshake_any(Some(&pc_hello())).await
    })
}

#[tokio::test]
async fn an_unknown_machine_connects_only_while_agent_pairing_is_on() {
    let server = endpoint(&PinSet::new());
    let (_, machine) = agent_machine();
    let addr = server.local_addr().unwrap();

    let accepted = accept_any(&server);
    let refused = machine
        .connect(addr, server.fingerprint(), &machine_hello())
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(accepted.await.unwrap().is_err());

    server.set_accepting_agent_pairing(true);
    let accepted = accept_any(&server);
    let link = machine
        .connect(addr, server.fingerprint(), &machine_hello())
        .await
        .expect("connects");
    assert_eq!(link.peer(), server.fingerprint());
    assert_eq!(link.hello().name, "Desk-PC");
    match accepted.await.unwrap().expect("accepted") {
        Accepted::Agent(at_pc) => {
            assert_eq!(at_pc.hello().name, "jbrain");
            assert_eq!(at_pc.hello().release, "0.1.5");
        }
        _ => panic!("an agent connection came back as something else"),
    }
    // Agent pairing doesn't let an unknown PC in on the PC protocol.
    let (stranger, _) = paired();
    let accepted = accept_any(&server);
    let _ = stranger
        .connect(server.local_addr().unwrap(), server.fingerprint())
        .await;
    assert!(matches!(
        accepted.await.unwrap(),
        Err(TransportError::Unpaired(_) | TransportError::Connection(_))
    ));
}

#[tokio::test]
async fn a_pinned_machine_connects_with_agent_pairing_off_but_not_as_a_pc() {
    let pins = PinSet::new();
    let server = endpoint(&pins);
    let (identity, machine) = agent_machine();
    pins.set_agent_machines([identity.fingerprint()]);
    let accepted = accept_any(&server);
    machine
        .connect(
            server.local_addr().unwrap(),
            server.fingerprint(),
            &machine_hello(),
        )
        .await
        .expect("connects");
    match accepted.await.unwrap().expect("accepted") {
        Accepted::Agent(link) => assert_eq!(link.peer(), identity.fingerprint()),
        _ => panic!("came back as something else"),
    }
    // A PC that doesn't take agents closes an agent connection.
    let server2 = server.clone();
    let plain = tokio::spawn(async move { server2.accept().await.unwrap().handshake().await });
    let _ = machine
        .connect(
            server.local_addr().unwrap(),
            server.fingerprint(),
            &machine_hello(),
        )
        .await;
    assert!(plain.await.unwrap().is_err());
}

#[tokio::test]
async fn the_agent_checks_the_pcs_certificate() {
    let server = endpoint(&PinSet::new());
    server.set_accepting_agent_pairing(true);
    let (_, machine) = agent_machine();
    let _accepted = accept_any(&server);
    let wrong = machine
        .connect(
            server.local_addr().unwrap(),
            Fingerprint([7; 32]),
            &machine_hello(),
        )
        .await;
    assert!(
        matches!(wrong, Err(TransportError::Connection(_))),
        "{wrong:?}"
    );
}

#[tokio::test]
async fn a_protocol_mismatch_names_both_releases_on_both_sides() {
    let server = endpoint(&PinSet::new());
    server.set_accepting_agent_pairing(true);
    let (_, machine) = agent_machine();
    let accepted = accept_any(&server);
    let older = AgentLinkHello {
        protocol_version: PROTOCOL_VERSION - 1,
        release: "0.1.3".into(),
        name: "jbrain".into(),
    };
    let at_machine = machine
        .connect(server.local_addr().unwrap(), server.fingerprint(), &older)
        .await;
    let Err(TransportError::LinkMismatch(mismatch)) = at_machine else {
        panic!("{at_machine:?}");
    };
    assert_eq!(mismatch.ours.release, "0.1.3");
    assert_eq!(mismatch.theirs.release, "0.1.5");
    assert_eq!(mismatch.theirs.name, "Desk-PC");
    let Ok(Accepted::AgentRefused {
        mismatch: at_pc, ..
    }) = accepted.await.unwrap()
    else {
        panic!("the PC accepted another version");
    };
    assert_eq!(at_pc.theirs.release, "0.1.3");
    assert!(at_pc.to_string().contains("update the other side"));
}
