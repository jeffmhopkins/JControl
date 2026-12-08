//! What the public API can't reach: a peer that speaks another protocol version, and a peer
//! that breaks the rules the API enforces on its own side.

use std::sync::Arc;

use jc_proto::PROTOCOL_VERSION;
use jc_proto::msg::{Hello, Message, VersionMismatch};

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
            NEWER,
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
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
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
