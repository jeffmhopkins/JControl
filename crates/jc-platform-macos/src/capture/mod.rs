//! Reading this Mac's own mouse and keyboard with a Core Graphics event tap, and swallowing
//! them while the pointer is on another PC.
//!
//! [`route`] decodes each event and decides where it goes; it is plain logic, built and
//! tested on every OS. The tap itself compiles only on macOS: listening needs the Input
//! Monitoring permission, and swallowing needs Accessibility.

pub mod route;

#[cfg(target_os = "macos")]
mod tap;

#[cfg(target_os = "macos")]
pub use tap::MacCapture;
