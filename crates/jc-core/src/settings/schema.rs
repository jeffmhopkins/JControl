//! The settings file's `schema` number: the `settings-schema` serial lane.
//!
//! Changing the number goes through the lane (`lanes.toml`, and
//! `docs/runbooks/serial-lanes.md`): a PR that changes the file's shape sets it to the base's
//! value plus one once it holds the slot, and adds a forward step in
//! [`super::migrate`] when the old shape doesn't load as the new one.

/// The settings file schema this build writes, and the newest one it can load.
pub const SETTINGS_SCHEMA: u32 = 11;
