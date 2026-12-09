//! `PROTOCOL_VERSION`: the one number two PCs compare in their [`Hello`](crate::msg::Hello).
//!
//! It changes only through the `protocol` serial lane, to the value that lane's slot grants
//! (R-NET-002). Any change to a message's meaning or encoding changes it.

/// The wire protocol this build speaks.
///
/// Two PCs talk only when theirs are equal; there is no compatibility promise before 1.0
/// (ADR-0013).
pub const PROTOCOL_VERSION: u32 = 14;
