//! Input hooks and injection, clipboard and drag on Windows.
//!
//! Docs: CRATE-JC-PLATFORM-WINDOWS#overview

#![cfg(windows)]
#![expect(unsafe_code, reason = "wraps Win32 calls in safe types")]

mod clipboard;

pub use clipboard::WindowsClipboard;
