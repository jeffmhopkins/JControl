//! The pairing store, screen layout, edge crossing, sessions and platform traits.
//!
//! Docs: CRATE-JC-CORE#overview

pub mod agents;
pub mod audit;
pub mod clipboard;
pub mod crossing;
pub mod drag;
pub mod layout;
pub mod pairing;
pub mod platform;
pub mod session;
pub mod settings;

/// The `jc-proto` messages, among them the types the platform traits take, so that a
/// platform crate depends only on `jc-core` (ARCHITECTURE › Boundaries).
pub use jc_proto::msg;
