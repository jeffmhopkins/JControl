//! The X11 wiring (M6-3): `jc-platform-linux`'s X11 backends, handed to the app through
//! [`crate::platform`] when the desktop session is X11.
//!
//! - **No prompts.** Unlike GNOME Wayland's portals, X11 asks nothing: every backend connects
//!   to `$DISPLAY` when the core wires input and the clipboard, and works at once.
//! - **Connections.** Input opens two connections, one for capture's events and grabs and
//!   one for injection and the pointer's visibility; the monitor list and the clipboard each
//!   open their own, so a slow clipboard transfer never holds up input (R-INPUT-002).
//! - **Drags.** Files dragged off this PC are read by [`X11DragDrop`], an XDND drop window
//!   put under the pointer as it leaves with a button held ([`drag`]); the transfer wiring
//!   runs its look off the runtime, since it can take
//!   [`LOOK_WAIT`](jc_platform_linux::x11::drag::LOOK_WAIT).
//! - **Agents** ([`agents`], M9-8) get their own injector, screenshot and monitor
//!   connections; the user's own input reaches them through the capture as on Windows.
//! - **Edges.** The capture sees every edge itself, so a layout change needs nothing here.
//! - **The pointer.** The capture hides the local pointer while it swallows input and the
//!   injector shows it while a peer drives this PC; both go through one X client, so the PC
//!   the pointer is on always shows it, and the X server shows it again when JControl exits.

use jc_core::platform::PlatformError;
use jc_platform_linux::x11::clipboard::X11Clipboard;
use jc_platform_linux::x11::displays::X11Displays;
use jc_platform_linux::x11::drag::X11DragDrop;
use jc_platform_linux::x11::input::X11Input;
use jc_platform_linux::x11::screen::X11Screen;

use crate::platform::{Input, OsClipboard};

/// The X11 input backend: XInput2 capture, XTest injection and RandR monitors, on
/// `$DISPLAY`.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] naming an extension the X server lacks, or
/// [`PlatformError::Os`] when it can't be reached.
pub(crate) fn input() -> Result<Input, PlatformError> {
    let input = X11Input::connect(None)?;
    let displays = X11Displays::connect(None)?;
    Ok(Input::new(input.capture(), input.inject(), displays))
}

/// What agents act through on X11 (M9-8): an XTest injector of its own, `GetImage`
/// screenshots and RandR monitors, each on its own connection. The capture's XInput2 raw
/// events see the user's own input whatever has the focus, and leave out XTest's keys and
/// buttons, so no idle clock is needed.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] naming what the X server lacks, or [`PlatformError::Os`]
/// when it can't be reached.
pub(crate) fn agents() -> Result<crate::platform::AgentBackend, PlatformError> {
    Ok(crate::platform::AgentBackend::new(
        X11Input::connect(None)?.inject(),
        X11Screen::connect(None)?,
        X11Displays::connect(None)?,
        None,
    ))
}

/// The X11 clipboard: the `CLIPBOARD` selection on `$DISPLAY`, text and images.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] without XFixes, or [`PlatformError::Os`] when the X server
/// can't be reached.
pub(crate) fn clipboard() -> Result<OsClipboard, PlatformError> {
    Ok(OsClipboard::new(X11Clipboard::connect(None)?))
}

/// The X11 drag reader: the files of an XDND drag leaving this PC.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] without XTest, or [`PlatformError::Os`] when the X server
/// can't be reached or the reader's window or thread could not be made.
pub(crate) fn drag() -> Result<X11DragDrop, PlatformError> {
    X11DragDrop::connect(None)
}
