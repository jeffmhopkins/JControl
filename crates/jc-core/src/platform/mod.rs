//! The platform traits: what `jc-core` needs from an operating system, which
//! `jc-platform-windows`, `jc-platform-linux` and `jc-platform-macos` implement. `jc-core` never calls an OS API
//! itself; the binary hands it the implementations for its OS, and tests use the in-memory
//! fakes in `fake`, built only for this crate's tests and with the `fakes` feature.
//!
//! - [`InputCapture`] reports the local mouse and keyboard, and swallows them and hides the
//!   local pointer while the pointer is on another PC.
//! - [`InputInject`] plays a peer's input into this PC, and keeps its pointer shown while a
//!   peer controls it. [`HeldInput`] wraps one to release every key and button still held
//!   when control leaves (R-INPUT-001).
//! - [`Clipboard`] reads and writes the clipboard, and reports the user's copies.
//! - [`DragDrop`] tells which files the user is dragging, and ends a drag that left the PC.
//! - [`Displays`] reads the monitor list, and reports when it changes.
//! - [`ScreenCapture`] takes one still image of one monitor when an agent asks (ADR-0015),
//!   lists the windows on screen where the desktop allows it (ADR-0022), and captures or
//!   raises one of them (ADR-0025).
//!
//! Events reach `jc-core` through a [`Sink`]: a bounded channel whose sender never waits,
//! since it runs on a capture thread or in an OS hook (R-INPUT-002).

mod capture;
mod clipboard;
mod displays;
mod dragdrop;
#[cfg(any(test, feature = "fakes"))]
pub mod fake;
mod inject;
mod screen;
mod sink;

pub use capture::{CapturedEvent, InputCapture};
pub use clipboard::{Clipboard, ClipboardChanged, ClipboardContent};
pub use displays::{Displays, DisplaysChanged};
pub use dragdrop::DragDrop;
pub use inject::{HeldInput, InputInject};
pub use screen::{DesktopWindow, NO_WINDOW_LIST, ScreenCapture, Screenshot, WindowShot};
pub use sink::{Sink, sink};

/// Why a platform call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    /// This platform can't do it, such as reading a dragged file on a desktop without a way to.
    #[error("not supported on this platform: {0}")]
    Unsupported(&'static str),
    /// The user or the system refused it, such as a declined portal prompt.
    #[error("refused: {0}")]
    Denied(&'static str),
    /// Capture was not started, or was stopped.
    #[error("capture is not running")]
    NotRunning,
    /// The window an agent named isn't one it would be listed now, nor one of those
    /// minimized (ADR-0025): it closed, or it is one an agent isn't shown.
    #[error("no such window")]
    NoSuchWindow,
    /// The window an agent asked to capture is minimized, so it has nothing drawn to capture
    /// (ADR-0025).
    #[error("window is minimized")]
    Minimized,
    /// An OS call failed.
    #[error("{op} failed: {message}")]
    Os {
        /// What was being done, such as "SendInput".
        op: &'static str,
        /// The OS's error, as text.
        message: String,
    },
}
