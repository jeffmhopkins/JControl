//! The secure-desktop helper (ADR-0030): a Windows service, running as `SYSTEM` from
//! `%ProgramFiles%\JControl\jcontrol-secure.exe`, that the user turns on from This PC.
//!
//! - [`service`]: the service itself. In session 0 it starts one [`helper`] process in the
//!   console session, with its own `SYSTEM` token, while a user is signed in there, and calls
//!   `SendSAS` for Ctrl+Alt+Del when that helper asks.
//! - [`helper`]: runs in the user's session, follows whichever desktop has input (the normal
//!   one, the lock screen, a UAC prompt) and injects what the user's JControl hands it over a
//!   named pipe only that user can open. It reads no screen, clipboard, file or window.
//! - [`Client`]: the user's JControl's end of that pipe. [`crate::WindowsInject`] uses it only
//!   while the input desktop isn't the normal one or the foreground window runs elevated.
//! - [`install`]: installs and removes the service, run elevated (`jcontrol secure install`).
//!
//! Without the service installed nothing here runs, and the client finds no pipe.

mod client;
pub mod helper;
pub mod install;
pub mod service;
mod sys;
mod wire;

pub(crate) use client::input_on_default_desktop;
pub use client::{Client, Probe};
pub use install::installed;

/// The service's name in the Service Control Manager.
pub const SERVICE_NAME: &str = "JControlSecure";

/// The service's program, in [`install::folder`].
pub const PROGRAM: &str = "jcontrol-secure.exe";

/// The argument the service's command line starts `jcontrol-secure.exe` with.
pub const SERVICE_ARG: &str = "secure-service";

/// The argument the service starts each session's helper with.
pub const HELPER_ARG: &str = "secure-helper";

/// This build's version. The client and the helper refuse each other unless theirs match,
/// so an update replaces both (ADR-0030).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The helper's pipe for the session `session`.
fn pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\JControlSecure-{session}")
}

/// The event the helper sets to ask the service for Ctrl+Alt+Del. Only `SYSTEM` can open it.
const SAS_EVENT: &str = r"Global\JControlSecureSas";
