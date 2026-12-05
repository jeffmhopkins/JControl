//! Loopback throughput of one file over a `jc-net` transfer stream. The product bar is 80% of
//! the link's speed for one large file (PRODUCT › Performance bars).
//!
//! Loopback has no link, so the same bytes written raw on a stream of the same connection
//! stand in for it. Three runs, each alone:
//!
//! - **raw stream:** the stand-in link speed;
//! - **protocol:** `send_file` from disk to a receiver that checks the frames and drops the
//!   data, which is the transfer protocol's own cost against the link;
//! - **to disk:** `send_file` to `IncomingTransfer::land`, the whole path. Both PCs' work and
//!   both files share this one machine's cores and disk here, so on a small machine this is
//!   bound by them, not by the link; the M4 demo measures it between two PCs.
//!
//! `cargo bench -p jc-transfer` sends 1 GiB; under `cargo test --benches` it sends 16 MiB,
//! only to check it still runs. Set `JC_BENCH_MIB` to choose the size, and `TMPDIR` to
//! choose the disk.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jc_net::identity::Identity;
use jc_net::transport::{Connection, Endpoint, PinSet, RecvStream};
use jc_proto::codec::{FRAME_HEADER_LEN, decode, encode_frame};
use jc_proto::msg::{TransferFrame, TransferReply, chunk_data};
use jc_transfer::{IncomingTransfer, Landing, TransferControl, send_file};

const MIB: u64 = 1024 * 1024;

fn main() {
    let benching = std::env::args().any(|arg| arg == "--bench");
    let mib = std::env::var("JC_BENCH_MIB")
        .ok()
        .and_then(|mib| mib.parse::<u64>().ok())
        .unwrap_or(if benching { 1024 } else { 16 });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(run(mib * MIB));
}

async fn run(size: u64) {
    let (_a, _b, to_b, to_a) = connected().await;
    let src = tempfile::tempdir().expect("scratch folder");
    let out = tempfile::tempdir().expect("scratch folder");
    let path = src.path().join("bench.bin");
    write_source(&path, size);

    let raw = raw_stream(&to_b, &to_a, size).await;
    let protocol = to_sink(&to_b, &to_a, &path, size).await;
    let file = file_transfer(&to_b, &to_a, &path, &Landing::new(out.path())).await;

    let speed = |took: Duration| size as f64 / MIB as f64 / took.as_secs_f64();
    let raw = speed(raw);
    println!("size:       {} MiB", size / MIB);
    println!("raw stream: {raw:.0} MiB/s");
    for (name, took) in [("protocol:  ", protocol), ("to disk:   ", file)] {
        let speed = speed(took);
        println!(
            "{name} {speed:.0} MiB/s, {:.0}% of the raw stream (bar: 80%)",
            100.0 * speed / raw
        );
    }
}

fn write_source(path: &Path, size: u64) {
    let block: Vec<u8> = (0..MIB).map(|i| (i * 13 % 251) as u8).collect();
    let mut file = std::fs::File::create(path).expect("creates the source");
    let mut left = size;
    while left > 0 {
        let n = left.min(MIB);
        std::io::Write::write_all(&mut file, &block[..n as usize]).expect("writes the source");
        left -= n;
    }
}

/// The same number of bytes written raw on one stream and read to the end.
async fn raw_stream(to_b: &Connection, to_a: &Connection, size: u64) -> Duration {
    let start = Instant::now();
    let send = async {
        let mut stream = to_b.open_transfer().await.expect("opens");
        let block = vec![0x5A_u8; 256 * 1024];
        let mut left = size;
        while left > 0 {
            let n = left.min(block.len() as u64);
            stream
                .send
                .write_all(&block[..n as usize])
                .await
                .expect("writes");
            left -= n;
        }
        stream.send.finish().expect("finishes");
        let _ = stream.send.stopped().await;
    };
    let receive = async {
        let mut stream = to_a.accept_transfer().await.expect("accepts");
        let mut buf = vec![0_u8; 256 * 1024];
        let mut got = 0_u64;
        while let Some(n) = stream.recv.read(&mut buf).await.expect("reads") {
            got += n as u64;
        }
        assert_eq!(got, size);
    };
    tokio::join!(send, receive);
    start.elapsed()
}

/// `send_file` to a receiver that checks each frame and drops the data.
async fn to_sink(to_b: &Connection, to_a: &Connection, path: &Path, size: u64) -> Duration {
    let start = Instant::now();
    let send = async {
        let stream = to_b.open_transfer().await.expect("opens");
        send_file(stream.send, stream.recv, path, &TransferControl::new())
            .await
            .expect("sent");
    };
    let receive = async {
        let mut stream = to_a.accept_transfer().await.expect("accepts");
        let mut body = read_body(&mut stream.recv).await;
        assert!(matches!(
            decode::<TransferFrame>(&body).expect("offer"),
            TransferFrame::Offer(_)
        ));
        let accept = encode_frame(&TransferReply::Accept).expect("encodes");
        stream.send.write_all(&accept).await.expect("writes");
        let mut got = 0_u64;
        while got < size {
            body = read_body(&mut stream.recv).await;
            let data = chunk_data(&body).expect("decodes").expect("a chunk");
            got += data.len() as u64;
        }
        let done = encode_frame(&TransferReply::Done).expect("encodes");
        stream.send.write_all(&done).await.expect("writes");
        stream.send.finish().expect("finishes");
        let _ = stream.send.stopped().await;
    };
    tokio::join!(send, receive);
    start.elapsed()
}

async fn read_body(recv: &mut RecvStream) -> Vec<u8> {
    let mut header = [0_u8; FRAME_HEADER_LEN];
    recv.read_exact(&mut header).await.expect("reads a header");
    let mut body = vec![0; u32::from_le_bytes(header) as usize];
    recv.read_exact(&mut body).await.expect("reads a body");
    body
}

async fn file_transfer(
    to_b: &Connection,
    to_a: &Connection,
    path: &Path,
    landing: &Landing,
) -> Duration {
    let start = Instant::now();
    let send = async {
        let stream = to_b.open_transfer().await.expect("opens");
        send_file(stream.send, stream.recv, path, &TransferControl::new())
            .await
            .expect("sent");
    };
    let receive = async {
        let stream = to_a.accept_transfer().await.expect("accepts");
        IncomingTransfer::read_offer(stream.recv, stream.send)
            .await
            .expect("offer")
            .land(landing, &TransferControl::new())
            .await
            .expect("landed");
    };
    tokio::join!(send, receive);
    start.elapsed()
}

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
