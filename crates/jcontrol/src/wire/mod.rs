//! Wiring the crates together: the core thread that answers the window's commands and sends
//! it updates (ARCHITECTURE › Process model). Each wiring row adds its module here.
//!
//! Shared-append: rows add lines here, never change or remove another row's.

pub(crate) mod agents;
pub(crate) mod clipboard;
pub(crate) mod input;
pub(crate) mod layout;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
pub(crate) mod pairing;
pub(crate) mod transfer;
#[cfg(target_os = "linux")]
pub(crate) mod x11;
