use jc_proto::TagSecret;

use super::*;
use crate::platform::fake::FakeClipboard;
use crate::settings::{MemorySecretStore, PairedPc, Settings};

const A: Fingerprint = Fingerprint([0xA; 32]);
const B: Fingerprint = Fingerprint([0xB; 32]);
const C: Fingerprint = Fingerprint([0xC; 32]);
const STRANGER: Fingerprint = Fingerprint([0xE; 32]);

/// A PNG's signature and a few bytes: the core never decodes the image.
fn png(len: usize) -> Vec<u8> {
    let mut bytes = PNG_SIGNATURE.to_vec();
    bytes.extend((0..len.saturating_sub(PNG_SIGNATURE.len())).map(|i| (i % 251) as u8));
    bytes
}

fn text(s: &str) -> ClipboardContent {
    ClipboardContent::Text(s.to_owned())
}

/// A store with `peers` paired.
fn store(peers: &[Fingerprint]) -> Arc<PairingStore> {
    let store = PairingStore::new(
        Settings::new("Desk"),
        Arc::new(MemorySecretStore::new()),
        None,
    );
    for &peer in peers {
        store
            .pair(
                PairedPc {
                    fingerprint: peer,
                    name: String::from("peer"),
                    last_address: None,
                },
                &TagSecret::from_bytes([1; 32]),
            )
            .expect("pairs");
    }
    Arc::new(store)
}

/// One PC: its fake clipboard and its sync, paired with `peers`.
fn pc(peers: &[Fingerprint]) -> (FakeClipboard, ClipboardSync<FakeClipboard>) {
    let fake = FakeClipboard::default();
    (fake.clone(), ClipboardSync::new(fake, store(peers)))
}

fn clipboard_messages(outgoing: Outgoing) -> Vec<ClipboardMessage> {
    outgoing
        .messages
        .into_iter()
        .map(|message| match message {
            Message::Clipboard(message) => message,
            other => panic!("not a clipboard message: {other:?}"),
        })
        .collect()
}

/// Delivers `outgoing` to `to`, as PC `from`, and returns whether the copy was applied.
fn deliver(
    outgoing: Outgoing,
    from: Fingerprint,
    to: &mut ClipboardSync<FakeClipboard>,
) -> Result<bool, SyncError> {
    let mut applied = false;
    for message in clipboard_messages(outgoing) {
        applied = to.receive(from, message)?;
    }
    Ok(applied)
}

#[test]
fn a_local_copy_goes_to_the_active_peer_and_pastes_there() {
    let (a_clip, mut a) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A]);
    assert_eq!(a.set_active(Some(B)).expect("sets"), None);

    a_clip.user_copies(text("hello from A"));
    let outgoing = a.local_changed().expect("reads").expect("sent to B");
    assert_eq!(outgoing.to, B);
    assert!(deliver(outgoing, A, &mut b).expect("applies"));
    assert_eq!(b_clip.content(), Some(text("hello from A")));
}

#[test]
fn an_image_goes_in_chunks_and_arrives_whole() {
    let (a_clip, mut a) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A]);
    a.set_active(Some(B)).expect("sets");
    let image = png(CLIPBOARD_CHUNK_LEN * 2 + 10);

    a_clip.user_copies(ClipboardContent::Png(image.clone()));
    let outgoing = a.local_changed().expect("reads").expect("sent");
    let messages = clipboard_messages(outgoing.clone());
    assert_eq!(messages.len(), 4, "a start and three chunks");
    assert!(matches!(
        messages[0],
        ClipboardMessage::Start(ClipboardStart {
            format: ClipboardFormat::Png,
            ..
        })
    ));
    for message in &messages[1..] {
        let ClipboardMessage::Chunk(chunk) = message else {
            panic!("a chunk");
        };
        assert!(chunk.bytes.len() <= CLIPBOARD_CHUNK_LEN);
    }

    let mut applied = Vec::new();
    for message in messages {
        applied.push(b.receive(A, message).expect("takes"));
    }
    assert_eq!(
        applied,
        [false, false, false, true],
        "applied only once whole"
    );
    assert_eq!(b_clip.content(), Some(ClipboardContent::Png(image)));
}

#[test]
fn empty_text_is_a_start_alone() {
    let (a_clip, mut a) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A]);
    a.set_active(Some(B)).expect("sets");
    a_clip.user_copies(text(""));
    let outgoing = a.local_changed().expect("reads").expect("sent");
    assert_eq!(outgoing.messages.len(), 1);
    assert!(deliver(outgoing, A, &mut b).expect("applies"));
    assert_eq!(b_clip.content(), Some(text("")));
}

#[test]
fn a_copy_made_with_no_active_peer_goes_once_one_is_active() {
    let (a_clip, mut a) = pc(&[B]);
    a_clip.user_copies(text("copied before crossing"));
    assert_eq!(a.local_changed().expect("reads"), None, "no peer yet");

    let outgoing = a
        .set_active(Some(B))
        .expect("reads")
        .expect("sent on crossing");
    assert_eq!(outgoing.to, B);
    assert_eq!(a.set_active(None).expect("sets"), None);
    assert_eq!(
        a.set_active(Some(B)).expect("sets"),
        None,
        "B already has it"
    );

    a.forget(&B);
    assert!(
        a.set_active(Some(B)).expect("reads").is_some(),
        "after a reconnect B gets it again"
    );
}

#[test]
fn nothing_is_sent_when_the_clipboard_holds_nothing_shared() {
    let (_, mut a) = pc(&[B]);
    a.set_active(Some(B)).expect("sets");
    assert_eq!(a.local_changed().expect("reads"), None);
}

#[test]
fn a_copy_over_the_limit_is_not_sent() {
    let (a_clip, mut a) = pc(&[B]);
    a.set_active(Some(B)).expect("sets");
    let len = usize::try_from(MAX_CLIPBOARD_LEN).expect("fits") + 1;
    a_clip.user_copies(ClipboardContent::Png(png(len)));
    assert!(matches!(
        a.local_changed(),
        Err(SyncError::TooLarge { len: l }) if l == len
    ));
    assert_eq!(
        a.set_active(Some(B)).expect("sets"),
        None,
        "not retried on every crossing"
    );
}

#[test]
fn a_start_over_the_limit_is_refused() {
    let (b_clip, mut b) = pc(&[A]);
    let start = ClipboardMessage::Start(ClipboardStart {
        id: 0,
        format: ClipboardFormat::Png,
        len: MAX_CLIPBOARD_LEN + 1,
    });
    assert!(matches!(b.receive(A, start), Err(SyncError::Protocol(_))));
    let chunk = ClipboardMessage::Chunk(ClipboardChunk {
        id: 0,
        bytes: png(16),
    });
    assert!(matches!(b.receive(A, chunk), Err(SyncError::Protocol(_))));
    assert_eq!(b_clip.content(), None);
}

/// R-NET-003: clipboard data from a PC that isn't paired is refused.
#[test]
fn a_copy_from_an_unpaired_pc_is_refused() {
    let (stranger_clip, mut stranger) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A]);
    stranger.set_active(Some(B)).expect("sets");
    stranger_clip.user_copies(text("let me in"));
    let outgoing = stranger.local_changed().expect("reads").expect("built");

    for message in clipboard_messages(outgoing) {
        assert!(matches!(
            b.receive(STRANGER, message),
            Err(SyncError::NotPaired(fp)) if fp == STRANGER
        ));
    }
    assert_eq!(b_clip.content(), None);
}

#[test]
fn a_peer_unpaired_mid_copy_is_refused_and_its_part_dropped() {
    let (a_clip, mut a) = pc(&[B]);
    let store = store(&[A]);
    let b_clip = FakeClipboard::default();
    let mut b = ClipboardSync::new(b_clip.clone(), Arc::clone(&store));
    a.set_active(Some(B)).expect("sets");
    a_clip.user_copies(ClipboardContent::Png(png(CLIPBOARD_CHUNK_LEN + 1)));
    let mut messages = clipboard_messages(a.local_changed().expect("reads").expect("sent"));
    let last = messages.pop().expect("a chunk");
    for message in messages {
        assert!(!b.receive(A, message).expect("takes"));
    }

    store.unpair(&A).expect("unpairs");
    assert!(matches!(b.receive(A, last), Err(SyncError::NotPaired(_))));
    assert_eq!(b_clip.content(), None);
}

#[test]
fn nothing_is_sent_to_an_unpaired_peer() {
    let (a_clip, mut a) = pc(&[]);
    a.set_active(Some(B)).expect("nothing waits yet");
    a_clip.user_copies(text("secret"));
    assert!(matches!(a.local_changed(), Err(SyncError::NotPaired(fp)) if fp == B));
}

#[test]
fn a_peer_copy_is_never_sent_back() {
    let (a_clip, mut a) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A]);
    a.set_active(Some(B)).expect("sets");
    b.set_active(Some(A)).expect("sets");

    a_clip.user_copies(text("from A"));
    let outgoing = a.local_changed().expect("reads").expect("sent");
    assert!(deliver(outgoing, A, &mut b).expect("applies"));

    // The platform doesn't report its own write, so B sends nothing. If one did report it,
    // the change is the copy just applied, and still nothing goes back.
    assert_eq!(b.set_active(Some(A)).expect("sets"), None);
    b_clip.user_copies(text("from A"));
    assert_eq!(b.local_changed().expect("reads"), None);

    // The user's own next copy on B does go to A.
    b_clip.user_copies(text("from B"));
    let outgoing = b.local_changed().expect("reads").expect("sent");
    assert!(deliver(outgoing, B, &mut a).expect("applies"));
    assert_eq!(a_clip.content(), Some(text("from B")));
}

#[test]
fn a_peer_copy_cancels_a_waiting_local_copy() {
    let (a_clip, mut a) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A]);
    b_clip.user_copies(text("B's old copy"));
    assert_eq!(b.local_changed().expect("reads"), None, "B has no peer yet");

    a.set_active(Some(B)).expect("sets");
    a_clip.user_copies(text("A's copy"));
    let outgoing = a.local_changed().expect("reads").expect("sent");
    assert!(deliver(outgoing, A, &mut b).expect("applies"));

    // When control goes back to A, B's clipboard holds A's copy: nothing is sent.
    assert_eq!(b.set_active(Some(A)).expect("sets"), None);
}

#[test]
fn a_new_start_replaces_an_unfinished_copy() {
    let (b_clip, mut b) = pc(&[A]);
    let first = ClipboardMessage::Start(ClipboardStart {
        id: 1,
        format: ClipboardFormat::Text,
        len: 10,
    });
    assert!(!b.receive(A, first).expect("takes"));
    let half = ClipboardMessage::Chunk(ClipboardChunk {
        id: 1,
        bytes: b"hello".to_vec(),
    });
    assert!(!b.receive(A, half).expect("takes"));

    let second = ClipboardMessage::Start(ClipboardStart {
        id: 2,
        format: ClipboardFormat::Text,
        len: 3,
    });
    assert!(!b.receive(A, second).expect("takes"));
    let stale = ClipboardMessage::Chunk(ClipboardChunk {
        id: 1,
        bytes: b"world".to_vec(),
    });
    assert!(matches!(b.receive(A, stale), Err(SyncError::Protocol(_))));
    assert_eq!(b_clip.content(), None);
}

#[test]
fn two_peers_send_at_once_without_mixing() {
    let (a_clip, mut a) = pc(&[B]);
    let (c_clip, mut c) = pc(&[B]);
    let (b_clip, mut b) = pc(&[A, C]);
    a.set_active(Some(B)).expect("sets");
    c.set_active(Some(B)).expect("sets");
    a_clip.user_copies(ClipboardContent::Png(png(CLIPBOARD_CHUNK_LEN + 5)));
    c_clip.user_copies(ClipboardContent::Png(png(CLIPBOARD_CHUNK_LEN + 9)));
    let from_a = clipboard_messages(a.local_changed().expect("reads").expect("sent"));
    let from_c = clipboard_messages(c.local_changed().expect("reads").expect("sent"));
    assert_eq!(from_a.len(), 3);
    assert_eq!(from_c.len(), 3);

    let mut applied = Vec::new();
    for (a_message, c_message) in from_a.into_iter().zip(from_c) {
        applied.push(b.receive(A, a_message).expect("takes from A"));
        applied.push(b.receive(C, c_message).expect("takes from C"));
    }
    assert_eq!(applied, [false, false, false, false, true, true]);
    assert_eq!(
        b_clip.content(),
        Some(ClipboardContent::Png(png(CLIPBOARD_CHUNK_LEN + 9)))
    );
}

#[test]
fn a_broken_exchange_is_refused_and_nothing_applied() {
    let cases: [(ClipboardFormat, u32, Vec<Vec<u8>>, &str); 4] = [
        (
            ClipboardFormat::Text,
            2,
            vec![vec![0xff, 0xfe]],
            "text that isn't UTF-8",
        ),
        (
            ClipboardFormat::Png,
            4,
            vec![b"GIF8".to_vec()],
            "an image that isn't a PNG",
        ),
        (
            ClipboardFormat::Text,
            2,
            vec![b"abc".to_vec()],
            "more bytes than announced",
        ),
        (
            ClipboardFormat::Text,
            4,
            vec![b"ab".to_vec(), b"abc".to_vec()],
            "more bytes than announced",
        ),
    ];
    for (format, len, chunks, why) in cases {
        let (b_clip, mut b) = pc(&[A]);
        b.receive(
            A,
            ClipboardMessage::Start(ClipboardStart { id: 4, format, len }),
        )
        .expect("starts");
        let mut result = Ok(false);
        for bytes in chunks {
            result = b.receive(A, ClipboardMessage::Chunk(ClipboardChunk { id: 4, bytes }));
            if result.is_err() {
                break;
            }
        }
        assert!(
            matches!(result, Err(SyncError::Protocol(got)) if got == why),
            "{why}: {result:?}"
        );
        assert_eq!(b_clip.content(), None, "{why}");
    }
}

#[test]
fn a_chunk_over_the_chunk_limit_is_refused() {
    let (b_clip, mut b) = pc(&[A]);
    let len = u32::try_from(CLIPBOARD_CHUNK_LEN).expect("fits") + 1;
    let start = ClipboardMessage::Start(ClipboardStart {
        id: 2,
        format: ClipboardFormat::Png,
        len,
    });
    assert!(!b.receive(A, start).expect("starts"));
    let chunk = ClipboardMessage::Chunk(ClipboardChunk {
        id: 2,
        bytes: png(CLIPBOARD_CHUNK_LEN + 1),
    });
    assert!(matches!(
        b.receive(A, chunk),
        Err(SyncError::Protocol("a chunk over the chunk limit"))
    ));
    assert_eq!(b_clip.content(), None);
}

#[test]
fn a_chunk_without_a_start_is_refused() {
    let (_, mut b) = pc(&[A]);
    let chunk = ClipboardMessage::Chunk(ClipboardChunk {
        id: 0,
        bytes: b"x".to_vec(),
    });
    assert!(matches!(b.receive(A, chunk), Err(SyncError::Protocol(_))));
}

#[test]
fn an_unshared_write_cancels_a_waiting_copy_and_is_never_sent() {
    let (a_clip, mut a) = pc(&[B, C]);
    a.set_active(Some(B)).expect("sets");
    a_clip.user_copies(text("for B"));
    assert!(a.local_changed().expect("reads").is_some());
    // An agent puts a secret on A's clipboard; then the pointer goes to C.
    a.write_unshared(&text("secret")).expect("writes");
    assert_eq!(a_clip.content(), Some(text("secret")));
    assert_eq!(a.set_active(Some(C)).expect("sets"), None);
    assert_eq!(a.set_active(None).expect("sets"), None);
    assert_eq!(a.set_active(Some(B)).expect("sets"), None);
}

#[test]
fn an_unshared_write_reported_as_a_change_is_not_sent() {
    let (_a_clip, mut a) = pc(&[B]);
    a.set_active(Some(B)).expect("sets");
    a.write_unshared(&ClipboardContent::Png(png(100)))
        .expect("writes");
    // A platform that reports its own writes reports this one.
    assert_eq!(a.local_changed().expect("reads"), None);
}
