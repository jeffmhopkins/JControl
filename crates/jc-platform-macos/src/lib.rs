//! Input, displays, clipboard, screen and drag on macOS (ADR-0023).
//!
//! The key map and the monitor geometry are plain functions, built and tested on every OS so
//! Linux CI checks them. The code that calls macOS compiles only there.
//!
//! Docs: CRATE-JC-PLATFORM-MACOS#overview

pub mod capture;
pub mod clipboard;
pub mod drag;
pub mod geometry;
pub mod inject;
pub mod keymap;
pub mod screen;

#[cfg(target_os = "macos")]
mod displays;

#[cfg(target_os = "macos")]
pub use displays::MacDisplays;

#[cfg(target_os = "macos")]
pub use capture::MacCapture;
#[cfg(target_os = "macos")]
pub use clipboard::MacClipboard;
#[cfg(target_os = "macos")]
pub use drag::MacDragDrop;
#[cfg(target_os = "macos")]
pub use inject::MacInject;
#[cfg(target_os = "macos")]
pub use screen::MacScreen;
