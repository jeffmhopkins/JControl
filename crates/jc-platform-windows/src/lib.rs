//! Input hooks and injection, the monitor list, clipboard, drag and screenshots on Windows.
//!
//! Docs: CRATE-JC-PLATFORM-WINDOWS#overview

#![cfg(windows)]
#![expect(unsafe_code, reason = "safe wrappers over Win32 calls")]

mod capture;
mod clipboard;
pub mod conflicts;
pub mod console;
mod devices;
mod displays;
mod drag;
pub mod elevation;
pub mod inject;
mod screen;
pub mod secure;

pub use capture::WindowsCapture;
pub use clipboard::WindowsClipboard;
pub use displays::{WindowsDisplays, monitor_dpi};
pub use drag::WindowsDragDrop;
pub use inject::WindowsInject;
pub use screen::WindowsScreen;
