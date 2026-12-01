//! Linux desktop integration: the tray icon, the Secret Service store, and what the
//! first-start page needs to know.
//!
//! The tray speaks the StatusNotifierItem and dbusmenu protocols over `zbus` 6 itself.
//! ADR-0014 names `tray-icon`, which this crate uses on Windows, but on Linux `tray-icon`
//! pulls in `ksni` (Unlicense, which ADR-0011's list doesn't hold) and `zbus` 5, whose
//! `zvariant` and `zbus_names` fail `cargo deny` as unmaintained. `zbus` 6 is already in the
//! tree through `secret-service` 6 (issue #24). GNOME shows the item through the
//! AppIndicator extension, which Ubuntu ships turned on.

mod dbusmenu;
mod png;
#[expect(
    dead_code,
    reason = "the wiring rows hand the store to jc-core's settings"
)]
pub(crate) mod secrets;
mod sni;
pub(crate) mod tray;
