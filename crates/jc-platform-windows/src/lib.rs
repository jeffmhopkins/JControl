//! Input hooks and injection, clipboard and drag on Windows.
//!
//! Docs: CRATE-JC-PLATFORM-WINDOWS#overview

#![cfg(windows)]
#![expect(unsafe_code, reason = "wraps the Win32 hook and display APIs")]

mod capture;
mod displays;

pub use capture::WindowsCapture;
pub use displays::WindowsDisplays;
