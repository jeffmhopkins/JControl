//! Tests against the real Windows clipboard. They replace what it holds, so they run on the
//! Windows CI runner, not on a desktop someone is using. One test, so that no two tests
//! write the clipboard at once.

use std::time::Duration;

use jc_core::platform::{Clipboard, ClipboardChanged, ClipboardContent, sink};

use super::{WindowsClipboard, convert};

/// How long to wait for a change notice before failing; it normally takes milliseconds.
const NOTICE: Duration = Duration::from_secs(10);

#[test]
fn the_clipboard_round_trips_text_images_and_files_and_reports_only_other_writers() {
    let mut ours = WindowsClipboard::new().expect("starts");
    let mut theirs = WindowsClipboard::new().expect("starts");
    let (changes, received) = sink(8);
    ours.watch(changes).expect("watches");

    // A peer's text, written by us, is read back and never reported as the user's copy.
    let from_peer = ClipboardContent::Text(String::from("from a peer: héllo 世界"));
    ours.write(&from_peer).expect("writes");
    assert_eq!(theirs.read().expect("reads"), Some(from_peer.clone()));
    // Our notice was posted when the write closed the clipboard, before this read's request,
    // so the thread has handled it by the time the read answers.
    assert_eq!(ours.read().expect("reads"), Some(from_peer));
    assert!(received.try_recv().is_err(), "our own write was reported");

    // Another app's copy is reported, once.
    let users_copy = ClipboardContent::Text(String::from("the user's copy"));
    theirs.write(&users_copy).expect("writes");
    assert_eq!(received.recv_timeout(NOTICE), Ok(ClipboardChanged));
    assert_eq!(ours.read().expect("reads"), Some(users_copy));
    assert!(received.try_recv().is_err(), "one copy was reported twice");

    // An image comes back as the same PNG.
    let png = convert::encode_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]).expect("encodes");
    let image = ClipboardContent::Png(png);
    theirs.write(&image).expect("writes");
    assert_eq!(received.recv_timeout(NOTICE), Ok(ClipboardChanged));
    assert_eq!(ours.read().expect("reads"), Some(image.clone()));

    // Files: a peer's landed files, written by us, read back as the same paths, not
    // reported, and not seen as text.
    let paths = vec![
        std::path::PathBuf::from(r"C:\Users\me\Downloads\JControl\report.pdf"),
        std::path::PathBuf::from(r"C:\Users\me\Downloads\JControl\été.jpg"),
    ];
    ours.write_files(&paths).expect("writes files");
    assert_eq!(theirs.read_files().expect("reads files"), Some(paths));
    assert_eq!(theirs.read().expect("reads"), None);
    assert!(
        received.try_recv().is_err(),
        "our own file write was reported"
    );
    theirs.write(&image).expect("writes");
    assert_eq!(received.recv_timeout(NOTICE), Ok(ClipboardChanged));
    assert_eq!(ours.read_files().expect("reads files"), None);

    // Dropping one clipboard leaves the other working.
    drop(theirs);
    assert!(ours.read().expect("reads").is_some());
}
