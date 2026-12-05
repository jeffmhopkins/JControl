//! Input injection on GNOME Wayland: a RemoteDesktop portal session, with libei for the
//! pointer and the keyboard (ADR-0014).
//!
//! [`RemoteDesktopPortal::start`] asks the user once and keeps the portal's restore token in
//! the OS credential store through [`RestoreToken`], so later starts don't ask. [`WaylandInject::connect`] then speaks
//! libei on the socket the portal hands over, and implements [`InputInject`].
//!
//! GNOME draws the pointer for a libei pointer like a real mouse: its first motion shows the
//! pointer even on a PC with no mouse of its own, so [`InputInject::set_pointer_shown`]
//! sends a motion of nothing to show it at once.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#wayland-inject

mod ei;
#[cfg(test)]
mod fake_eis;
mod keys;
mod pointer;
mod portal;
mod token;

use std::time::Duration;

use jc_core::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Wheel};
use jc_core::platform::{InputInject, PlatformError};

pub use portal::RemoteDesktopPortal;
pub use token::{RESTORE_TOKEN_ACCOUNT, RestoreToken};

/// How long [`WaylandInject::connect`] waits for GNOME's devices.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Plays a peer's input into this GNOME Wayland session through libei.
///
/// Dropping it releases every key and button it still holds, then ends the libei connection
/// (R-INPUT-001).
#[derive(Debug)]
pub struct WaylandInject {
    // Field order matters: the libei connection closes, releasing what it holds, before the
    // portal session ends.
    sender: ei::EiSender,
    _portal: RemoteDesktopPortal,
}

impl WaylandInject {
    /// Connects to the libei socket of a started portal session, and waits up to
    /// [`CONNECT_TIMEOUT`] for GNOME's pointer and keyboard. Blocks, so call it on the input
    /// thread rather than an async task.
    ///
    /// # Errors
    /// [`PlatformError::Denied`] when GNOME ends the session, or [`PlatformError::Os`] when the
    /// socket was already taken, on a protocol error, or when the devices don't come in time.
    pub fn connect(mut portal: RemoteDesktopPortal) -> Result<Self, PlatformError> {
        let socket = portal.take_socket().ok_or_else(|| PlatformError::Os {
            op: "connecting to libei",
            message: "the portal's libei socket was already taken".to_owned(),
        })?;
        Ok(Self {
            sender: ei::EiSender::connect(socket, CONNECT_TIMEOUT)?,
            _portal: portal,
        })
    }

    /// Sets how many desktop pixels make one pixel of GNOME's stage, for
    /// [`InputInject::move_to`]: 1 (the default) when the stage is in physical pixels or
    /// monitors have mixed scales, or the common scale when GNOME lays monitors out in
    /// logical pixels and they all share it. The Wayland displays code reads it from GNOME.
    /// A value that is not a positive number is ignored.
    pub fn set_desktop_factor(&mut self, factor: f64) {
        self.sender.set_factor(factor);
    }

    /// Taps Escape, which makes GNOME cancel a drag in progress. Capture calls for it after
    /// a capture that swallowed a drag's button release ends
    /// (`capture::PortalCapture::set_drag_canceller`), so the drag doesn't stay live in its
    /// app.
    ///
    /// # Errors
    /// As [`InputInject::key`].
    pub fn cancel_drag(&mut self) -> Result<(), PlatformError> {
        self.sender.tap_escape()
    }
}

impl InputInject for WaylandInject {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.sender.move_to(at)
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        self.sender.motion(by)
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.sender.button(event)
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.sender.wheel(wheel)
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        self.sender.key(event)
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.sender.set_pointer_shown(shown)
    }
}
