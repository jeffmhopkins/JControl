//! Input on X11: XInput2 raw events for capture, XTest for injection, and XFixes to hide the
//! local pointer.
//!
//! [`X11Input::connect`] opens two connections to the X server, one for capture's events and
//! grabs and one for injection, and hands out an [`X11Capture`] and an [`X11Inject`]. The
//! pointer's visibility goes through the injection connection for both, so that one X client
//! owns it: the PC the pointer is on always shows it, even while its
//! capture would hide it ([`cursor`]). XFixes counts a hide per client and the X server drops a
//! client's hide when its connection closes, so the pointer is shown again after JControl
//! exits, crashes or is killed. The grabs that swallow input end the same way.

mod capture;
mod cursor;
mod inject;
mod keymap;
pub(crate) mod thread;

use std::fmt::Display;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jc_core::platform::PlatformError;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::Window;
use x11rb::protocol::{randr, xfixes, xinput, xtest};
use x11rb::rust_connection::RustConnection;

pub use capture::X11Capture;
pub use inject::X11Inject;

use cursor::{Change, Visibility};

/// The XInput version asked for: 2.2, whose raw events reach the root window even while a
/// grab is active.
const XINPUT_VERSION: (u16, u16) = (2, 2);
/// The XFixes version asked for: 4.0 has `HideCursor` and `ShowCursor`.
const XFIXES_VERSION: (u32, u32) = (4, 0);
/// The RandR version asked for: 1.5 has `GetMonitors`.
pub(crate) const RANDR_VERSION: (u32, u32) = (1, 5);

/// Makes a [`PlatformError::Os`] for the X11 call `op` from its error.
pub(crate) fn os_error<E: Display>(op: &'static str) -> impl FnOnce(E) -> PlatformError {
    move |error| PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

/// Opens a connection to the X server `display`, or to `$DISPLAY` when `None`, and returns
/// it with its default screen's root window.
pub(crate) fn open(display: Option<&str>) -> Result<(RustConnection, Window), PlatformError> {
    let (conn, screen) = RustConnection::connect(display).map_err(os_error("XOpenDisplay"))?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|screen| screen.root)
        .ok_or(PlatformError::Os {
            op: "XOpenDisplay",
            message: String::from("the default screen is missing"),
        })?;
    Ok((conn, root))
}

/// Checks that the X server has `extension`, by its X11 name.
pub(crate) fn require(
    conn: &RustConnection,
    extension: &'static str,
    unsupported: &'static str,
) -> Result<(), PlatformError> {
    match conn
        .extension_information(extension)
        .map_err(os_error("QueryExtension"))?
    {
        Some(_) => Ok(()),
        None => Err(PlatformError::Unsupported(unsupported)),
    }
}

/// Negotiates XInput 2.2 on `conn`.
fn require_xinput(conn: &RustConnection) -> Result<(), PlatformError> {
    require(conn, xinput::X11_EXTENSION_NAME, "XInput 2.2")?;
    let version =
        xinput::ConnectionExt::xinput_xi_query_version(conn, XINPUT_VERSION.0, XINPUT_VERSION.1)
            .map_err(os_error("XIQueryVersion"))?
            .reply()
            .map_err(os_error("XIQueryVersion"))?;
    if (version.major_version, version.minor_version) < XINPUT_VERSION {
        return Err(PlatformError::Unsupported("XInput 2.2"));
    }
    Ok(())
}

/// Negotiates RandR 1.5 on `conn`.
pub(crate) fn require_randr(conn: &RustConnection) -> Result<(), PlatformError> {
    require(conn, randr::X11_EXTENSION_NAME, "RandR")?;
    let version = randr::ConnectionExt::randr_query_version(conn, RANDR_VERSION.0, RANDR_VERSION.1)
        .map_err(os_error("RRQueryVersion"))?
        .reply()
        .map_err(os_error("RRQueryVersion"))?;
    if (version.major_version, version.minor_version) < RANDR_VERSION {
        return Err(PlatformError::Unsupported("RandR 1.5"));
    }
    Ok(())
}

/// The connection and state that capture and injection share.
#[derive(Debug)]
struct Shared {
    /// Injection and the pointer's visibility: one X client, so its hide and show balance.
    conn: Arc<RustConnection>,
    /// Capture: raw events, the grabs, and the capture thread's pointer queries and warps.
    capture_conn: Arc<RustConnection>,
    root: Window,
    /// The XTest devices: input they report was injected, by JControl or another tool.
    xtest_devices: Vec<u16>,
    visibility: Mutex<Visibility>,
}

impl Shared {
    fn visibility(&self) -> MutexGuard<'_, Visibility> {
        self.visibility
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Updates the pointer's visibility with `ask`, and tells the X server if it changed.
    fn update_visibility(
        &self,
        ask: impl FnOnce(&mut Visibility) -> Option<Change>,
    ) -> Result<(), PlatformError> {
        let mut visibility = self.visibility();
        let Some(change) = ask(&mut visibility) else {
            return Ok(());
        };
        let sent = match change {
            Change::Hide => xfixes::ConnectionExt::xfixes_hide_cursor(&*self.conn, self.root)
                .map(drop)
                .map_err(os_error("XFixesHideCursor")),
            Change::Show => xfixes::ConnectionExt::xfixes_show_cursor(&*self.conn, self.root)
                .map(drop)
                .map_err(os_error("XFixesShowCursor")),
        }
        .and_then(|()| self.conn.flush().map_err(os_error("XFlush")));
        if sent.is_err() {
            visibility.failed(change);
        }
        sent
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // Closing the connection would show the pointer too; this only makes it immediate.
        let _ = self.update_visibility(Visibility::reset);
    }
}

/// The connections to the X server for input, from which the capture and the injector come.
#[derive(Debug, Clone)]
pub struct X11Input {
    shared: Arc<Shared>,
}

impl X11Input {
    /// Connects to the X server `display`, or to `$DISPLAY` when `None`, and checks that it
    /// has XInput 2.2, XTest, XFixes 4 and RandR 1.5.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] naming a missing extension, or [`PlatformError::Os`]
    /// when the X server can't be reached.
    pub fn connect(display: Option<&str>) -> Result<Self, PlatformError> {
        let (conn, root) = open(display)?;

        require_xinput(&conn)?;
        require(&conn, xtest::X11_EXTENSION_NAME, "XTest")?;
        require(&conn, xfixes::X11_EXTENSION_NAME, "XFixes 4")?;
        let version =
            xfixes::ConnectionExt::xfixes_query_version(&conn, XFIXES_VERSION.0, XFIXES_VERSION.1)
                .map_err(os_error("XFixesQueryVersion"))?
                .reply()
                .map_err(os_error("XFixesQueryVersion"))?;
        if version.major_version < XFIXES_VERSION.0 {
            return Err(PlatformError::Unsupported("XFixes 4"));
        }
        require_randr(&conn)?;

        // The capture thread's own connection, so its pointer queries and warps never wait
        // behind injection's traffic. XInput and RandR versions are per client.
        let (capture_conn, _) = open(display)?;
        require_xinput(&capture_conn)?;
        require_randr(&capture_conn)?;

        let devices = xinput::ConnectionExt::xinput_xi_query_device(&conn, xinput::Device::ALL)
            .map_err(os_error("XIQueryDevice"))?
            .reply()
            .map_err(os_error("XIQueryDevice"))?;
        let xtest_devices = devices
            .infos
            .iter()
            .filter(|info| is_xtest_device(&info.name))
            .map(|info| info.deviceid)
            .collect();

        Ok(Self {
            shared: Arc::new(Shared {
                conn: Arc::new(conn),
                capture_conn: Arc::new(capture_conn),
                root,
                xtest_devices,
                visibility: Mutex::new(Visibility::default()),
            }),
        })
    }

    /// A capture of the local mouse and keyboard. Make one per process.
    #[must_use]
    pub fn capture(&self) -> X11Capture {
        X11Capture::new(Arc::clone(&self.shared))
    }

    /// An injector into this X server.
    #[must_use]
    pub fn inject(&self) -> X11Inject {
        X11Inject::new(Arc::clone(&self.shared))
    }
}

/// Whether the input device named `name` is one of the X server's XTest devices, such as
/// "Virtual core XTEST pointer", through which injected input arrives.
fn is_xtest_device(name: &[u8]) -> bool {
    name.windows(5).any(|word| word == b"XTEST")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_x_servers_xtest_devices_are_told_apart() {
        assert!(is_xtest_device(b"Virtual core XTEST pointer"));
        assert!(is_xtest_device(b"Virtual core XTEST keyboard"));
        assert!(!is_xtest_device(b"Virtual core pointer"));
        assert!(!is_xtest_device(b"Logitech USB Receiver"));
        assert!(!is_xtest_device(b""));
    }
}
