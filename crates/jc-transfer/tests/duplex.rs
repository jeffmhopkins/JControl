//! Sender and receiver over an in-memory stream: the transfer protocol end to end, without a
//! network.

use std::path::{Path, PathBuf};

use jc_proto::codec::{decode_frame, encode_frame};
use jc_proto::msg::{Chunk, MAX_CHUNK_LEN, Offer, TransferFrame, TransferReply};
use jc_transfer::{
    Failure, IncomingTransfer, Landing, Progress, Refusal, Side, TransferControl, TransferError,
    send_file,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf, duplex, split};

type Halves = (ReadHalf<DuplexStream>, WriteHalf<DuplexStream>);

/// Two connected stream ends, each split into its (read, write) halves.
fn stream() -> (Halves, Halves) {
    let (a, b) = duplex(64 * 1024);
    (split(a), split(b))
}

/// A file of `len` bytes that aren't all the same, in a new scratch folder.
fn source(name: &str, len: usize) -> (TempDir, PathBuf, Vec<u8>) {
    let dir = tempfile::tempdir().expect("scratch folder");
    let path = dir.path().join(name);
    let bytes: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(&path, &bytes).expect("writes the source");
    (dir, path, bytes)
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Sends `path` from one end and lands it at the other.
async fn transfer(
    path: &Path,
    landing: &Landing,
    sending: &TransferControl,
    receiving: &TransferControl,
) -> (Result<(), TransferError>, Result<PathBuf, TransferError>) {
    let ((a_read, a_write), (b_read, b_write)) = stream();
    let send = send_file(a_write, a_read, path, sending);
    let receive = async {
        let incoming = IncomingTransfer::read_offer(b_read, b_write).await?;
        incoming.land(landing, receiving).await
    };
    tokio::join!(send, receive)
}

#[tokio::test]
async fn a_file_lands_whole_with_its_name_and_progress() {
    let (_src, path, bytes) = source("report.bin", 3 * MAX_CHUNK_LEN + 12_345);
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path().join("JControl"));
    let (sending, receiving) = (TransferControl::new(), TransferControl::new());

    let (sent, landed) = transfer(&path, &landing, &sending, &receiving).await;
    sent.expect("sent");
    let landed = landed.expect("landed");

    assert_eq!(landed, landing.dir().join("report.bin"));
    assert_eq!(std::fs::read(&landed).expect("reads"), bytes);
    assert_eq!(names_in(landing.dir()), ["report.bin"]);
    let total = bytes.len() as u64;
    let whole = Progress { done: total, total };
    assert_eq!(sending.progress(), whole);
    assert_eq!(receiving.progress(), whole);
}

#[tokio::test]
async fn an_empty_file_lands() {
    let (_src, path, _) = source("empty.txt", 0);
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let control = TransferControl::new();
    let (sent, landed) = transfer(&path, &landing, &control, &TransferControl::new()).await;
    sent.expect("sent");
    let landed = landed.expect("landed");
    assert_eq!(std::fs::read(landed).expect("reads"), b"");
    assert!((control.progress().fraction() - 1.0).abs() < f64::EPSILON);
}

#[tokio::test]
async fn a_file_never_replaces_another() {
    let (_src, path, bytes) = source("photo.jpg", 1000);
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    std::fs::write(out.path().join("photo.jpg"), b"mine").expect("writes");
    std::fs::write(out.path().join("photo (1).jpg"), b"mine too").expect("writes");

    let (sent, landed) = transfer(
        &path,
        &landing,
        &TransferControl::new(),
        &TransferControl::new(),
    )
    .await;
    sent.expect("sent");
    assert_eq!(landed.expect("landed"), out.path().join("photo (2).jpg"));
    assert_eq!(
        std::fs::read(out.path().join("photo.jpg")).expect("reads"),
        b"mine"
    );
    assert_eq!(
        std::fs::read(out.path().join("photo (1).jpg")).expect("reads"),
        b"mine too"
    );
    assert_eq!(
        std::fs::read(out.path().join("photo (2).jpg")).expect("reads"),
        bytes
    );
}

/// Plays the sender's side by hand, so a test can send what a real sender wouldn't.
async fn hand_sender(
    frames: Vec<TransferFrame>,
    landing: &Landing,
) -> (Result<PathBuf, TransferError>, Vec<TransferReply>) {
    let ((a_read, mut a_write), (b_read, b_write)) = stream();
    let receive = async {
        let incoming = IncomingTransfer::read_offer(b_read, b_write).await?;
        incoming.land(landing, &TransferControl::new()).await
    };
    let send = async move {
        for frame in &frames {
            let bytes = encode_frame(frame).expect("encodes");
            if a_write.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = a_write.shutdown().await;
        let mut replies = Vec::new();
        let mut buf = Vec::new();
        let mut a_read = a_read;
        a_read.read_to_end(&mut buf).await.expect("reads replies");
        let mut rest = buf.as_slice();
        while let Some((reply, used)) = decode_frame::<TransferReply>(rest).expect("decodes") {
            replies.push(reply);
            rest = &rest[used..];
        }
        replies
    };
    tokio::join!(receive, send)
}

fn offer(name: &str, size: u64) -> TransferFrame {
    TransferFrame::Offer(Offer {
        name: name.to_owned(),
        size,
    })
}

#[tokio::test]
async fn an_offered_path_lands_as_a_plain_name_inside_the_folder() {
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path().join("in"));
    let frames = vec![
        offer("../../outside.txt", 2),
        TransferFrame::Chunk(Chunk(b"hi".to_vec())),
    ];
    let (landed, replies) = hand_sender(frames, &landing).await;
    assert_eq!(landed.expect("landed"), landing.dir().join("outside.txt"));
    assert_eq!(replies, [TransferReply::Accept, TransferReply::Done]);
    assert_eq!(names_in(out.path()), ["in"]);
}

#[tokio::test]
async fn a_name_with_nothing_safe_left_is_refused() {
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let (landed, replies) = hand_sender(vec![offer("..", 0)], &landing).await;
    assert!(matches!(landed, Err(TransferError::BadName)));
    assert_eq!(replies, [TransferReply::Refuse(Refusal::BadName)]);
    assert!(names_in(out.path()).is_empty());
}

#[tokio::test]
async fn more_bytes_than_offered_fails_and_leaves_nothing() {
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let frames = vec![
        offer("liar.bin", 3),
        TransferFrame::Chunk(Chunk(b"four".to_vec())),
    ];
    let (landed, replies) = hand_sender(frames, &landing).await;
    assert!(matches!(landed, Err(TransferError::Protocol(_))));
    assert_eq!(
        replies,
        [
            TransferReply::Accept,
            TransferReply::Failed(Failure::Protocol)
        ]
    );
    assert!(names_in(out.path()).is_empty());
}

#[tokio::test]
async fn a_stream_that_ends_early_leaves_nothing() {
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let frames = vec![
        offer("short.bin", 10),
        TransferFrame::Chunk(Chunk(b"four".to_vec())),
    ];
    let (landed, replies) = hand_sender(frames, &landing).await;
    assert!(matches!(landed, Err(TransferError::Ended)));
    assert_eq!(replies, [TransferReply::Accept]);
    assert!(names_in(out.path()).is_empty());
}

#[tokio::test]
async fn a_transfer_must_open_with_an_offer() {
    let ((_a_read, mut a_write), (b_read, b_write)) = stream();
    let frame = encode_frame(&TransferFrame::Chunk(Chunk(vec![1]))).expect("encodes");
    a_write.write_all(&frame).await.expect("writes");
    let incoming = IncomingTransfer::read_offer(b_read, b_write).await;
    assert!(matches!(incoming, Err(TransferError::Protocol(_))));
}

#[tokio::test]
async fn the_sender_cancels_and_the_receiver_deletes_its_part() {
    let (_src, path, _) = source("big.bin", 4 * MAX_CHUNK_LEN);
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let sending = TransferControl::new();
    sending.cancel();
    let (sent, landed) = transfer(&path, &landing, &sending, &TransferControl::new()).await;
    assert!(
        matches!(sent, Err(TransferError::Cancelled(Side::Local))),
        "{sent:?}"
    );
    assert!(
        matches!(landed, Err(TransferError::Cancelled(Side::Peer))),
        "{landed:?}"
    );
    assert!(names_in(out.path()).is_empty());
}

#[tokio::test]
async fn the_receiver_cancels_mid_file_and_the_sender_stops() {
    let (_src, path, _) = source("big.bin", 64 * MAX_CHUNK_LEN);
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let receiving = TransferControl::new();
    let canceller = receiving.clone();
    let mut progress = receiving.watch_progress();
    // Cancel once the first chunk has arrived, so the cancel is mid-file.
    tokio::spawn(async move {
        let _ = progress.wait_for(|p| p.done > 0).await;
        canceller.cancel();
    });
    let (sent, landed) = transfer(&path, &landing, &TransferControl::new(), &receiving).await;
    assert!(
        matches!(landed, Err(TransferError::Cancelled(Side::Local))),
        "{landed:?}"
    );
    assert!(
        matches!(sent, Err(TransferError::Cancelled(Side::Peer))),
        "{sent:?}"
    );
    assert!(names_in(out.path()).is_empty());
}

#[tokio::test]
async fn an_unreadable_file_is_an_error_before_anything_is_sent() {
    let dir = tempfile::tempdir().expect("scratch folder");
    let ((a_read, a_write), _other) = stream();
    let sent = send_file(
        a_write,
        a_read,
        &dir.path().join("missing"),
        &TransferControl::new(),
    )
    .await;
    assert!(matches!(sent, Err(TransferError::File(_))));
}

#[tokio::test]
async fn a_frame_after_the_offered_size_fails_and_leaves_nothing() {
    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path());
    let frames = vec![
        offer("exact.bin", 2),
        TransferFrame::Chunk(Chunk(b"ok".to_vec())),
        TransferFrame::Chunk(Chunk(b"more".to_vec())),
    ];
    let (landed, replies) = hand_sender(frames, &landing).await;
    assert!(
        matches!(landed, Err(TransferError::Protocol(_))),
        "{landed:?}"
    );
    assert_eq!(
        replies,
        [
            TransferReply::Accept,
            TransferReply::Failed(Failure::Protocol)
        ]
    );
    assert!(names_in(out.path()).is_empty());
}

/// A receiver that accepts and then stops reading can't hold a cancel up.
#[tokio::test]
async fn the_sender_cancels_while_the_receiver_has_stopped_reading() {
    let (_src, path, _) = source("big.bin", 64 * MAX_CHUNK_LEN);
    let ((a_read, a_write), (mut b_read, mut b_write)) = stream();
    let control = TransferControl::new();
    let canceller = control.clone();
    let progress = control.watch_progress();
    let stalled_receiver = async move {
        // Read the offer, accept, then read nothing more.
        let mut header = [0_u8; 4];
        b_read.read_exact(&mut header).await.expect("header");
        let mut body = vec![0; u32::from_le_bytes(header) as usize];
        b_read.read_exact(&mut body).await.expect("offer");
        let accept = encode_frame(&TransferReply::Accept).expect("encodes");
        b_write.write_all(&accept).await.expect("accepts");
        // The first chunk is bigger than the stream's buffer, so by now the sender is stuck
        // writing it.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(progress.borrow().done, 0, "the first chunk can't have gone");
        canceller.cancel();
        // Keep both halves open, so only the cancel can end the send.
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        drop((b_read, b_write));
    };
    let sent = tokio::select! {
        sent = send_file(a_write, a_read, &path, &control) => sent,
        () = stalled_receiver => panic!("the sender never noticed the cancel"),
    };
    assert!(
        matches!(sent, Err(TransferError::Cancelled(Side::Local))),
        "{sent:?}"
    );
}
