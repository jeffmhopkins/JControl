//! The clipboard against a real X server: each test starts its own `Xvfb`, which the CI
//! runners (GitHub-hosted Ubuntu) have.

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use jc_core::platform::{Clipboard as _, ClipboardContent, sink};

use super::X11Clipboard;

/// A private `Xvfb` for one test, stopped when dropped.
pub(crate) struct Xvfb {
    child: Child,
    /// Its display name, such as `:93`.
    pub(crate) display: String,
}

impl Xvfb {
    /// Starts one on a display number it picks itself, and waits until it is ready.
    pub(crate) fn start() -> Self {
        let mut child = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-nolisten",
                "tcp",
                "-screen",
                "0",
                "1280x800x24",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the X11 tests need Xvfb on the PATH");
        // Xvfb writes its display number, then a newline, once it accepts connections.
        let mut number = String::new();
        BufReader::new(child.stdout.take().expect("piped"))
            .read_line(&mut number)
            .expect("Xvfb started");
        let display = format!(":{}", number.trim());
        assert!(display.len() > 1, "Xvfb did not start");
        Self { child, display }
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn png(len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend((0..len).map(|i| (i % 251) as u8));
    bytes
}

#[test]
fn a_copy_on_one_client_reads_on_another_and_is_reported_there_only() {
    let x = Xvfb::start();
    let mut a = X11Clipboard::connect(Some(&x.display)).unwrap();
    let mut b = X11Clipboard::connect(Some(&x.display)).unwrap();
    let (a_sink, a_changes) = sink(8);
    let (b_sink, b_changes) = sink(8);
    a.watch(a_sink).unwrap();
    b.watch(b_sink).unwrap();

    assert_eq!(b.read().unwrap(), None, "nothing is on a new clipboard");

    let text = ClipboardContent::Text(String::from("héllo ✓"));
    a.write(&text).unwrap();
    assert_eq!(a.read().unwrap(), Some(text.clone()), "its own write");
    assert!(b_changes.recv_timeout(Duration::from_secs(2)).is_ok());
    assert_eq!(b.read().unwrap(), Some(text.clone()));
    assert_eq!(
        a_changes.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout),
        "a write of its own is never reported"
    );

    // B takes the clipboard back: A gives up its write and reads B's.
    let image = ClipboardContent::Png(png(100));
    b.write(&image).unwrap();
    assert!(a_changes.recv_timeout(Duration::from_secs(2)).is_ok());
    assert_eq!(a.read().unwrap(), Some(image));
}

#[test]
fn a_copy_too_large_for_one_request_goes_in_incr_chunks() {
    let x = Xvfb::start();
    let mut a = X11Clipboard::connect(Some(&x.display)).unwrap();
    let mut b = X11Clipboard::connect(Some(&x.display)).unwrap();
    assert!(a.shared.chunk < 3 * 1024 * 1024);
    let image = ClipboardContent::Png(png(3 * 1024 * 1024));
    a.write(&image).unwrap();
    assert_eq!(b.read().unwrap(), Some(image));
}

#[test]
fn a_dropped_clipboard_gives_up_the_selection() {
    let x = Xvfb::start();
    let mut a = X11Clipboard::connect(Some(&x.display)).unwrap();
    let mut b = X11Clipboard::connect(Some(&x.display)).unwrap();
    a.write(&ClipboardContent::Text(String::from("bye")))
        .unwrap();
    drop(a);
    assert_eq!(b.read().unwrap(), None);
}

#[test]
fn copied_files_read_on_another_client_and_are_not_text() {
    let x = Xvfb::start();
    let mut a = X11Clipboard::connect(Some(&x.display)).unwrap();
    let mut b = X11Clipboard::connect(Some(&x.display)).unwrap();
    let (a_sink, a_changes) = sink(8);
    a.watch(a_sink).unwrap();

    let paths = vec![
        std::path::PathBuf::from("/home/me/Downloads/JControl/report.pdf"),
        std::path::PathBuf::from("/home/me/Été/photo 1.jpg"),
    ];
    a.write_files(&paths).unwrap();
    assert_eq!(
        a.read_files().unwrap(),
        Some(paths.clone()),
        "its own write"
    );
    assert_eq!(a.read().unwrap(), None, "files aren't text");
    assert_eq!(b.read_files().unwrap(), Some(paths));
    assert_eq!(b.read().unwrap(), None);
    assert_eq!(
        a_changes.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout),
        "a write of its own is never reported"
    );

    // Text replaces the files.
    b.write(&ClipboardContent::Text(String::from("now text")))
        .unwrap();
    assert!(a_changes.recv_timeout(Duration::from_secs(2)).is_ok());
    assert_eq!(a.read_files().unwrap(), None);
}
