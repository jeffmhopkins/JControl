//! The wire messages, their encoding and `PROTOCOL_VERSION`.
//!
//! Docs: CRATE-JC-PROTO#overview

pub mod codec;
pub mod ids;
pub mod msg;
mod version;

pub use ids::{TAG_SECRET_LEN, TagSecret};
pub use msg::{FINGERPRINT_LEN, Fingerprint};
pub use version::PROTOCOL_VERSION;
