//! Input hooks and injection, clipboard and drag on Windows.
//!
//! Docs: CRATE-JC-PLATFORM-WINDOWS#overview

#![cfg(windows)]
#![expect(unsafe_code, reason = "safe wrappers over Win32 calls")]

mod clipboard;
pub mod inject;

pub use clipboard::WindowsClipboard;
pub use inject::WindowsInject;
