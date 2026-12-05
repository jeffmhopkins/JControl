//! Transfers on real `jc-net` transfer streams between two endpoints on loopback.
//!
//! Loopback only, as R-NET-001 allows.

use std::path::PathBuf;
use std::sync::Arc;

use jc_net::identity::Identity;
use jc_net::transport::{Connection, Endpoint, PinSet, TransportError};
use jc_transfer::{IncomingTransfer, Landing, TransferControl, send_file};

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
}

/// Two paired PCs, connected: (sender's connection, receiver's connection).
async fn connected() -> (Pc, Pc, Connection, Connection) {
    let (a, b) = (Pc::new(), Pc::new());
    a.pins.pin(b.endpoint.fingerprint());
    b.pins.pin(a.endpoint.fingerprint());
    let server = b.endpoint.clone();
    let accepted = tokio::spawn(async move {
        server
            .accept()
            .await
            .expect("endpoint open")
            .handshake()
            .await
    });
    let to_b = a
        .endpoint
        .connect(
            b.endpoint.local_addr().expect("address"),
            b.endpoint.fingerprint(),
        )
        .await
        .expect("connects");
    let to_a = accepted.await.expect("accept task").expect("handshake");
    (a, b, to_b, to_a)
}

fn source(dir: &std::path::Path, name: &str, len: usize) -> (PathBuf, Vec<u8>) {
    let path = dir.join(name);
    let bytes: Vec<u8> = (0..len).map(|i| (i * 7 % 253) as u8).collect();
    std::fs::write(&path, &bytes).expect("writes the source");
    (path, bytes)
}

#[tokio::test]
async fn two_files_cross_one_connection_on_streams_of_their_own() {
    let (_a, _b, to_b, to_a) = connected().await;
    let src = tempfile::tempdir().expect("scratch folder");
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let (first, first_bytes) = source(src.path(), "first.bin", 2_000_000);
    let (second, second_bytes) = source(src.path(), "second.bin", 300_000);

    let send = |path: PathBuf| {
        let conn = to_b.clone();
        async move {
            let stream = conn.open_transfer().await.expect("opens");
            send_file(stream.send, stream.recv, &path, &TransferControl::new()).await
        }
    };
    let receive = || {
        let conn = to_a.clone();
        let landing = landing.clone();
        async move {
            let stream = conn.accept_transfer().await.expect("accepts");
            let incoming = IncomingTransfer::read_offer(stream.recv, stream.send)
                .await
                .expect("offer");
            incoming.land(&landing, &TransferControl::new()).await
        }
    };
    let (sent_first, sent_second, got_one, got_two) =
        tokio::join!(send(first), send(second), receive(), receive());
    sent_first.expect("first sent");
    sent_second.expect("second sent");
    got_one.expect("landed");
    got_two.expect("landed");

    assert_eq!(
        std::fs::read(out.path().join("first.bin")).expect("reads"),
        first_bytes
    );
    assert_eq!(
        std::fs::read(out.path().join("second.bin")).expect("reads"),
        second_bytes
    );
}

/// R-NET-003: a PC that isn't paired gets no transfer stream, so no file of its lands.
#[tokio::test]
async fn an_unpaired_pc_cannot_start_a_transfer() {
    let (asker, discoverable) = (Pc::new(), Pc::new());
    discoverable.endpoint.set_accepting_pairing(true);
    let server = discoverable.endpoint.clone();
    let accepted = tokio::spawn(async move {
        server
            .accept()
            .await
            .expect("endpoint open")
            .handshake()
            .await
    });
    let to_discoverable = asker
        .endpoint
        .connect_to_pair(
            discoverable.endpoint.local_addr().expect("address"),
            discoverable.endpoint.fingerprint(),
        )
        .await
        .expect("connects to pair");
    let _to_asker = accepted.await.expect("accept task").expect("handshake");

    let opened = to_discoverable.open_transfer().await;
    assert!(matches!(opened, Err(TransportError::Unpaired(_))));
}
