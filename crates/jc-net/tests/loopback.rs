//! Two endpoints on loopback: the transport's public behaviour end to end (M1-4).
//!
//! Loopback only, as R-NET-001 allows; no other network, and no timers.

use std::net::SocketAddr;
use std::sync::Arc;

use jc_net::identity::{Fingerprint, Identity};
use jc_net::transport::{
    CLOSE_DONE, CLOSE_UNPAIRED, Connection, ConnectionError, Endpoint, Opened, PinSet,
    TransportError, VarInt,
};
use jc_proto::msg::{Hello, Message, Monitors, PairRequest, Pairing};

/// One PC: its endpoint on a free loopback port, and the pins it trusts.
struct Pc {
    endpoint: Endpoint,
    pins: PinSet,
}

impl Pc {
    fn new() -> Self {
        let identity = Identity::generate().expect("identity");
        let pins = PinSet::new();
        let endpoint = Endpoint::bind(
            "127.0.0.1:0".parse().expect("address"),
            &identity,
            Arc::new(pins.clone()),
        )
        .expect("bind");
        Self { endpoint, pins }
    }

    fn id(&self) -> Fingerprint {
        self.endpoint.fingerprint()
    }

    fn addr(&self) -> SocketAddr {
        self.endpoint.local_addr().expect("local address")
    }

    /// Accepts the next connection on a task of its own.
    fn accept_one(&self) -> tokio::task::JoinHandle<Result<Connection, TransportError>> {
        let endpoint = self.endpoint.clone();
        tokio::spawn(async move {
            endpoint
                .accept()
                .await
                .expect("endpoint open")
                .handshake()
                .await
        })
    }
}

/// Two PCs that pin each other.
fn paired() -> (Pc, Pc) {
    let (a, b) = (Pc::new(), Pc::new());
    a.pins.pin(b.id());
    b.pins.pin(a.id());
    (a, b)
}

/// Two paired PCs, connected: (client side, server side).
async fn connected() -> (Pc, Pc, Connection, Connection) {
    let (client, server) = paired();
    let accepted = server.accept_one();
    let to_server = client
        .endpoint
        .connect(server.addr(), server.id())
        .await
        .expect("connects");
    let to_client = accepted.await.expect("accept task").expect("handshake");
    (client, server, to_server, to_client)
}

fn request(name: &str, from: &Pc) -> Message {
    Message::Pairing(Pairing::Request(PairRequest {
        name: name.to_owned(),
        fingerprint: from.id(),
    }))
}

fn closed_with(error: &ConnectionError, code: VarInt) -> bool {
    matches!(error, ConnectionError::ApplicationClosed(close) if close.error_code == code)
}

#[tokio::test]
async fn paired_pcs_connect_and_see_each_others_ids() {
    let (client, server, to_server, to_client) = connected().await;
    assert_eq!(to_server.peer(), server.id());
    assert_eq!(to_client.peer(), client.id());
    assert!(to_server.is_paired() && to_client.is_paired());
    assert_eq!(to_client.remote_address(), client.addr());
}

#[tokio::test]
async fn the_control_stream_keeps_messages_in_order_both_ways() {
    let (_client, _server, to_server, to_client) = connected().await;
    let sent = [
        Message::Monitors(Monitors(Vec::new())),
        Message::Pairing(Pairing::Approve),
        Message::Pairing(Pairing::Decline),
        Message::Pairing(Pairing::Unpair),
    ];
    for message in &sent {
        to_server.send(message).await.unwrap();
        to_client.send(message).await.unwrap();
    }
    for expected in &sent {
        assert_eq!(&to_client.recv().await.unwrap(), expected);
        assert_eq!(&to_server.recv().await.unwrap(), expected);
    }
}

#[tokio::test]
async fn each_transfer_gets_its_own_stream_both_ways() {
    let (_client, _server, to_server, to_client) = connected().await;

    // Two transfers from the client, the second finished first, and one from the server.
    let mut first = to_server.open_transfer().await.unwrap();
    let mut second = to_server.open_transfer().await.unwrap();
    first.send.write_all(b"first file").await.unwrap();
    second.send.write_all(b"second file").await.unwrap();
    second.send.finish().unwrap();
    let mut back = to_client.open_transfer().await.unwrap();
    back.send.write_all(b"from the server").await.unwrap();
    back.send.finish().unwrap();
    // A control message while the first transfer is still open.
    to_server
        .send(&Message::Pairing(Pairing::Approve))
        .await
        .unwrap();
    assert_eq!(
        to_client.recv().await.unwrap(),
        Message::Pairing(Pairing::Approve)
    );
    first.send.finish().unwrap();

    let mut got_first = to_client.accept_transfer().await.unwrap();
    let mut got_second = to_client.accept_transfer().await.unwrap();
    assert_eq!(
        got_second.recv.read_to_end(1024).await.unwrap(),
        b"second file"
    );
    assert_eq!(
        got_first.recv.read_to_end(1024).await.unwrap(),
        b"first file"
    );
    let mut got_back = to_server.accept_transfer().await.unwrap();
    assert_eq!(
        got_back.recv.read_to_end(1024).await.unwrap(),
        b"from the server"
    );

    // Streams are two-way: the receiver answers on the same one.
    got_first.send.write_all(b"ack").await.unwrap();
    got_first.send.finish().unwrap();
    assert_eq!(first.recv.read_to_end(1024).await.unwrap(), b"ack");
}

#[tokio::test]
async fn an_unpaired_pc_is_refused_while_pairing_requests_are_off() {
    let (stranger, server) = (Pc::new(), Pc::new());
    // The stranger even pins the server: it's the server's pins that count.
    stranger.pins.pin(server.id());
    let accepted = server.accept_one();
    let connected = stranger.endpoint.connect(server.addr(), server.id()).await;
    assert!(connected.is_err(), "{connected:?}");
    assert!(matches!(
        accepted.await.unwrap(),
        Err(TransportError::Connection(_))
    ));
}

#[tokio::test]
async fn connect_refuses_a_pc_that_isnt_pinned() {
    let (client, server) = (Pc::new(), Pc::new());
    server.pins.pin(client.id());
    let accepted = server.accept_one();
    let connected = client.endpoint.connect(server.addr(), server.id()).await;
    assert!(
        matches!(connected, Err(TransportError::Connection(_))),
        "{connected:?}"
    );
    assert!(accepted.await.unwrap().is_err());
}

#[tokio::test]
async fn the_client_refuses_a_certificate_it_wasnt_told_to_expect() {
    let (client, server, impostor) = (Pc::new(), Pc::new(), Pc::new());
    server.endpoint.set_accepting_pairing(true);
    client.pins.pin(impostor.id());
    let accepted = server.accept_one();
    // The server's certificate isn't the one advertised, so pinned or not, it's refused.
    let connected = client
        .endpoint
        .connect_to_pair(server.addr(), impostor.id())
        .await;
    assert!(
        matches!(connected, Err(TransportError::Connection(_))),
        "{connected:?}"
    );
    assert!(accepted.await.unwrap().is_err());
}

#[tokio::test]
async fn a_pairing_request_gets_through_and_nothing_else_does() {
    let (asker, discoverable) = (Pc::new(), Pc::new());
    discoverable.endpoint.set_accepting_pairing(true);
    assert!(discoverable.endpoint.is_accepting_pairing());
    let accepted = discoverable.accept_one();
    let to_discoverable = asker
        .endpoint
        .connect_to_pair(discoverable.addr(), discoverable.id())
        .await
        .unwrap();
    let to_asker = accepted.await.unwrap().unwrap();
    assert!(!to_discoverable.is_paired() && !to_asker.is_paired());

    // The request, and the answer, are pairing messages: they go through.
    to_discoverable
        .send(&request("laptop", &asker))
        .await
        .unwrap();
    let got = to_asker.recv().await.unwrap();
    assert_eq!(got, request("laptop", &asker));
    // The receiver checks the claimed fingerprint against the authenticated one.
    assert_eq!(to_asker.peer(), asker.id());
    to_asker
        .send(&Message::Pairing(Pairing::Decline))
        .await
        .unwrap();
    assert_eq!(
        to_discoverable.recv().await.unwrap(),
        Message::Pairing(Pairing::Decline)
    );

    // Nothing but pairing messages is sent to an unpaired PC.
    let monitors = Message::Monitors(Monitors(Vec::new()));
    for conn in [&to_discoverable, &to_asker] {
        assert!(matches!(
            conn.send(&monitors).await,
            Err(TransportError::Unpaired(_))
        ));
    }

    // No transfer opens either way.
    for conn in [&to_discoverable, &to_asker] {
        assert!(matches!(
            conn.open_transfer().await,
            Err(TransportError::Unpaired(_))
        ));
    }
}

#[tokio::test]
async fn each_side_knows_who_opened_the_connection() {
    let (_client, _server, to_server, to_client) = connected().await;
    assert_eq!(to_server.opened(), Opened::ToPaired);
    assert_eq!(to_client.opened(), Opened::ByPeer);

    let (asker, discoverable) = (Pc::new(), Pc::new());
    discoverable.endpoint.set_accepting_pairing(true);
    let accepted = discoverable.accept_one();
    let to_discoverable = asker
        .endpoint
        .connect_to_pair(discoverable.addr(), discoverable.id())
        .await
        .unwrap();
    let to_asker = accepted.await.unwrap().unwrap();
    assert_eq!(to_discoverable.opened(), Opened::ToPair);
    assert_eq!(to_asker.opened(), Opened::ByPeer);
}

#[tokio::test]
async fn both_sides_export_the_same_keying_material_and_other_connections_differ() {
    let (_client, _server, to_server, to_client) = connected().await;
    let export = |conn: &Connection, label: &[u8]| {
        let mut out = [0; 32];
        conn.export_keying_material(&mut out, label, b"").unwrap();
        out
    };
    let ours = export(&to_server, b"EXPORTER-test");
    assert_eq!(ours, export(&to_client, b"EXPORTER-test"));
    assert_ne!(ours, export(&to_server, b"EXPORTER-other"));

    let (_client, _server, again, _) = connected().await;
    assert_ne!(ours, export(&again, b"EXPORTER-test"));
}

#[tokio::test]
async fn approve_opens_a_pairing_connection_up() {
    let (asker, discoverable) = (Pc::new(), Pc::new());
    discoverable.endpoint.set_accepting_pairing(true);
    let accepted = discoverable.accept_one();
    let to_discoverable = asker
        .endpoint
        .connect_to_pair(discoverable.addr(), discoverable.id())
        .await
        .unwrap();
    let to_asker = accepted.await.unwrap().unwrap();

    // Approve: each side pins the other.
    discoverable.pins.pin(asker.id());
    asker.pins.pin(discoverable.id());
    assert!(to_discoverable.is_paired() && to_asker.is_paired());
    let mut transfer = to_discoverable.open_transfer().await.unwrap();
    transfer.send.write_all(b"now allowed").await.unwrap();
    transfer.send.finish().unwrap();
    let mut got = to_asker.accept_transfer().await.unwrap();
    assert_eq!(got.recv.read_to_end(64).await.unwrap(), b"now allowed");
}

#[tokio::test]
async fn after_unpair_the_other_side_refuses_transfers_and_closes() {
    let (client, server, to_server, to_client) = connected().await;
    // The server's user deletes the pairing; the client still pins the server.
    assert!(server.pins.unpin(&client.id()));
    assert!(!to_client.is_paired());
    assert!(to_server.is_paired());

    let mut transfer = to_server.open_transfer().await.unwrap();
    transfer.send.write_all(b"after unpair").await.unwrap();
    let refused = to_client.accept_transfer().await;
    assert!(
        matches!(refused, Err(TransportError::Unpaired(fp)) if fp == client.id()),
        "{refused:?}"
    );
    assert!(closed_with(&to_server.closed().await, CLOSE_UNPAIRED));

    // And it can't connect again.
    let accepted = server.accept_one();
    assert!(
        client
            .endpoint
            .connect(server.addr(), server.id())
            .await
            .is_err()
    );
    assert!(accepted.await.unwrap().is_err());
}

#[tokio::test]
async fn an_address_off_the_local_network_is_never_contacted() {
    let pc = Pc::new();
    let internet: SocketAddr = "8.8.8.8:4433".parse().unwrap();
    pc.pins.pin(pc.id());
    assert!(matches!(
        pc.endpoint.connect(internet, pc.id()).await,
        Err(TransportError::NotLocal(addr)) if addr == internet
    ));
    assert!(matches!(
        pc.endpoint.connect_to_pair(internet, pc.id()).await,
        Err(TransportError::NotLocal(_))
    ));
}

#[tokio::test]
async fn a_hello_is_never_sent_after_the_handshake() {
    let (_client, _server, to_server, _to_client) = connected().await;
    let hello = Message::Hello(Hello::ours());
    assert!(matches!(
        to_server.send(&hello).await,
        Err(TransportError::Protocol(_))
    ));
}

#[tokio::test]
async fn closing_tells_the_other_side() {
    let (_client, _server, to_server, to_client) = connected().await;
    assert!(!to_server.is_closed() && !to_client.is_closed());
    to_server.close();
    assert!(to_server.is_closed());
    assert!(closed_with(&to_client.closed().await, CLOSE_DONE));
    assert!(to_client.is_closed());
    assert!(to_client.recv().await.is_err());
}
