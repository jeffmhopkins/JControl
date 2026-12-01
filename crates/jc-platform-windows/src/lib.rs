//! Input hooks and injection, clipboard and drag on Windows.
//!
//! Docs: CRATE-JC-PLATFORM-WINDOWS#overview

#![cfg(windows)]
#![expect(
    unsafe_code,
    reason = "wraps the Win32 API (windows-sys) behind safe types, R-RUST-005 and R-RUST-007"
)]

mod clipboard;

pub use clipboard::WindowsClipboard;
