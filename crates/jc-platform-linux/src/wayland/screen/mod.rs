//! [`ScreenCapture`] on Wayland, GNOME and KDE Plasma alike: the Screenshot portal, asked for
//! one still image each time an agent asks, never a stream (ADR-0018).
//!
//! The portal takes the whole desktop, without a dialog (`interactive` off), and writes it
//! to a PNG file whose URI it hands back. That file is read, deleted at once so nothing of it
//! is kept, and cut down to the monitor asked for ([`image::cut`]). The image covers every
//! monitor, so where it starts and how large the desktop is comes from the monitor list
//! ([`Displays`]); an image taken at another scale than the desktop's coordinates, such as
//! GNOME's with monitors at different scales, is resampled to the monitor's size.
//!
//! Whether the portal asks the user first is the desktop's choice: an unsandboxed program's
//! request is usually answered at once, and a desktop that asks, asks once and remembers.
//! A declined prompt is [`PlatformError::Denied`].
//!
//! The request runs on a short-lived thread with a runtime of its own, so it works from any
//! thread, inside an async runtime or not.

pub(crate) mod image;

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use ashpd::desktop::ResponseError;
use ashpd::desktop::screenshot::Screenshot as PortalScreenshot;
use jc_core::msg::Monitor;
use jc_core::platform::{
    DesktopWindow, Displays, NO_WINDOW_LIST, PlatformError, ScreenCapture, Screenshot, WindowShot,
};

/// How long one screenshot may take, a first prompt included.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// [`ScreenCapture`] through the Screenshot portal, with `D` for the monitor list the
/// portal's whole-desktop image is cut by. It holds nothing between captures.
#[derive(Debug)]
pub struct PortalScreen<D> {
    displays: D,
}

impl<D: Displays> PortalScreen<D> {
    /// Screenshots of the monitors `displays` lists.
    pub const fn new(displays: D) -> Self {
        Self { displays }
    }
}

impl<D: Displays> ScreenCapture for PortalScreen<D> {
    /// # Errors
    /// - [`PlatformError::Denied`] when the user declined the portal's prompt.
    /// - [`PlatformError::Unsupported`] without a Screenshot portal, or for a monitor with no
    ///   area or a side over 32,767 pixels.
    /// - [`PlatformError::Os`] when the portal or its file failed, or no monitor covers that
    ///   area any more.
    fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError> {
        image::checked_size(monitor)?;
        let monitors = self.displays.monitors()?;
        let (origin, width, height) = image::bounds(&monitors.0).ok_or(PlatformError::Os {
            op: "screenshot",
            message: String::from("this PC lists no monitors"),
        })?;
        let png = take()?;
        let desktop = image::decode_png(&png)?;
        drop(png);
        let shot = image::cut(&desktop, origin, (width, height), monitor)?;
        drop(desktop);
        Ok(Screenshot {
            width: shot.width,
            height: shot.height,
            png: image::encode_png(&shot)?,
        })
    }

    /// # Errors
    /// Always [`PlatformError::Unsupported`]: Wayland gives no program the other programs'
    /// windows (ADR-0022).
    fn windows(&mut self) -> Result<Vec<DesktopWindow>, PlatformError> {
        Err(PlatformError::Unsupported(NO_WINDOW_LIST))
    }

    /// # Errors
    /// Always [`PlatformError::Unsupported`], as for [`ScreenCapture::windows`] (ADR-0025).
    fn capture_window(&mut self, _id: u64) -> Result<WindowShot, PlatformError> {
        Err(PlatformError::Unsupported(NO_WINDOW_LIST))
    }

    /// # Errors
    /// Always [`PlatformError::Unsupported`], as for [`ScreenCapture::windows`] (ADR-0025).
    fn focus_window(&mut self, _id: u64) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(NO_WINDOW_LIST))
    }
}

/// The whole desktop as the portal's PNG bytes; its file is deleted once read.
fn take() -> Result<Vec<u8>, PlatformError> {
    let (reply, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name(String::from("jc-screenshot"))
        .spawn(move || {
            let _ = reply.send(request());
        })
        .map_err(|e| os_error(&e))?;
    let path = answer
        .recv_timeout(ANSWER_TIMEOUT)
        .map_err(|_| PlatformError::Os {
            op: "the Screenshot portal",
            message: String::from("no answer within a minute"),
        })??;
    let read = std::fs::read(&path);
    // Nothing is kept: the file was made for this request alone.
    let _ = std::fs::remove_file(&path);
    read.map_err(|e| PlatformError::Os {
        op: "reading the portal's screenshot",
        message: e.to_string(),
    })
}

/// Asks the portal for a non-interactive screenshot and returns its file's path.
fn request() -> Result<PathBuf, PlatformError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| os_error(&e))?;
    let uri = runtime.block_on(async {
        PortalScreenshot::request()
            .interactive(false)
            .modal(false)
            .send()
            .await?
            .response()
    });
    let uri = uri.map_err(portal_error)?;
    file_path(uri.uri().as_str()).ok_or_else(|| PlatformError::Os {
        op: "the Screenshot portal",
        message: String::from("it answered with something other than a local file"),
    })
}

/// The local path a `file://` URI names, percent-decoded; `None` for any other URI.
fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut raw = rest.bytes();
    while let Some(byte) = raw.next() {
        if byte == b'%' {
            let hex = [raw.next()?, raw.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

fn os_error(error: &dyn std::fmt::Display) -> PlatformError {
    PlatformError::Os {
        op: "the Screenshot portal",
        message: error.to_string(),
    }
}

fn portal_error(error: ashpd::Error) -> PlatformError {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled) => {
            PlatformError::Denied("the user declined the screenshot")
        }
        ashpd::Error::PortalNotFound(_) => {
            PlatformError::Unsupported("this desktop has no Screenshot portal")
        }
        error => os_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_uri_becomes_its_decoded_path() {
        assert_eq!(
            file_path("file:///home/u/Pictures/Screenshot%20from%202026.png"),
            Some(PathBuf::from("/home/u/Pictures/Screenshot from 2026.png"))
        );
        assert_eq!(
            file_path("file://localhost/tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
    }

    #[test]
    fn anything_but_a_local_file_is_refused() {
        assert_eq!(file_path("https://example.com/a.png"), None);
        assert_eq!(file_path("file://host/tmp/a.png"), None);
        assert_eq!(file_path("file:///tmp/a%2"), None);
        assert_eq!(file_path("file:///tmp/a%zz"), None);
    }

    #[test]
    fn a_declined_prompt_is_denied() {
        assert_eq!(
            portal_error(ashpd::Error::Response(ResponseError::Cancelled)),
            PlatformError::Denied("the user declined the screenshot")
        );
    }
}
