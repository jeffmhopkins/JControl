//! The wire messages, their encoding and `PROTOCOL_VERSION`.
//!
//! Docs: CRATE-JC-PROTO#overview

pub mod codec;
pub mod msg;
mod version;

pub use version::PROTOCOL_VERSION;
