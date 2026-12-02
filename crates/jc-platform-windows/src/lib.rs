//! Input hooks and injection, clipboard and drag on Windows.
//!
//! Docs: CRATE-JC-PLATFORM-WINDOWS#overview

#![cfg(windows)]
#![expect(unsafe_code, reason = "safe wrappers over Win32 calls")]

mod capture;
mod displays;
pub mod inject;

pub use capture::WindowsCapture;
pub use displays::WindowsDisplays;
pub use inject::WindowsInject;
