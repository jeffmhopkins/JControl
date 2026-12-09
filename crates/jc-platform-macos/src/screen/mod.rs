//! Screenshots and `list_windows` on macOS (ADR-0017, ADR-0022, ADR-0023).
//!
//! A screenshot is one image of one monitor, taken through ScreenCaptureKit when an agent
//! asks, never a stream (`capture.rs`); the window list is Core Graphics' list of on-screen
//! windows (`windows.rs`). Both need Screen Recording: without it, both answer
//! [`PlatformError::Denied`] with [`layout::NO_SCREEN_RECORDING`], never an empty list.
//! Capturing or raising one window (ADR-0025) answers `Unsupported` on a Mac.
//!
//! The size checks, the PNG encoding (`image`) and the placing of windows and monitors in
//! pixels (`layout`) are plain functions, built and tested on every OS.

pub mod image;
pub mod layout;

#[cfg(target_os = "macos")]
mod active;
#[cfg(target_os = "macos")]
mod capture;
#[cfg(target_os = "macos")]
mod windows;

#[cfg(target_os = "macos")]
pub use self::mac::MacScreen;

#[cfg(target_os = "macos")]
mod mac {
    use jc_core::msg::Monitor;
    use jc_core::platform::{DesktopWindow, PlatformError, ScreenCapture, Screenshot, WindowShot};
    use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};

    use super::image::{checked_size, encode_png, rgbx_to_rgb};
    use super::layout::{NO_SCREEN_RECORDING, display_of};
    use super::{active, capture, windows};

    /// [`ScreenCapture`] on macOS. It holds only whether it has asked macOS for Screen
    /// Recording yet.
    #[derive(Debug, Default)]
    pub struct MacScreen {
        asked: bool,
    }

    impl MacScreen {
        /// A screen capturer for this Mac.
        #[must_use]
        pub fn new() -> Self {
            Self::default()
        }

        /// Whether JControl has Screen Recording. The first time it hasn't, macOS is asked
        /// once, which adds JControl to the list in System Settings for the user to turn on;
        /// the answer counts from the next request.
        fn allowed(&mut self) -> Result<(), PlatformError> {
            if CGPreflightScreenCaptureAccess() {
                return Ok(());
            }
            if !self.asked {
                self.asked = true;
                let _ = CGRequestScreenCaptureAccess();
            }
            Err(PlatformError::Denied(NO_SCREEN_RECORDING))
        }
    }

    impl ScreenCapture for MacScreen {
        /// The image is the monitor as the user sees it, at its size in pixels, every
        /// window on it included and the pointer left out.
        ///
        /// # Errors
        /// - [`PlatformError::Denied`] without Screen Recording.
        /// - [`PlatformError::Unsupported`] when the monitor has no area, or a side over
        ///   32,767 pixels.
        /// - [`PlatformError::Os`] when no display is that monitor any more, the capture
        ///   fails, or the PNG could not be made.
        fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError> {
            self.allowed()?;
            let (width, height, len) = checked_size(monitor.width, monitor.height)?;
            let displays = active::displays()?;
            let &id = display_of(monitor, &displays).ok_or_else(|| PlatformError::Os {
                op: "screenshot",
                message: String::from("no display covers that monitor any more"),
            })?;
            let rgbx = capture::grab(id, width, height, len)?;
            let png = encode_png(monitor.width, monitor.height, &rgbx_to_rgb(&rgbx)).ok_or_else(
                || PlatformError::Os {
                    op: "PNG encoding",
                    message: String::from("the screenshot could not be encoded"),
                },
            )?;
            Ok(Screenshot {
                width: monitor.width,
                height: monitor.height,
                png,
            })
        }

        /// # Errors
        /// - [`PlatformError::Denied`] without Screen Recording, which the titles need.
        /// - [`PlatformError::Os`] when the window or display list can't be read.
        fn windows(&mut self) -> Result<Vec<DesktopWindow>, PlatformError> {
            self.allowed()?;
            windows::list()
        }

        /// # Errors
        /// Always [`PlatformError::Unsupported`]: a Mac lists windows with their ids, but
        /// capturing or raising one waits for its own agent support (ADR-0025).
        fn capture_window(&mut self, _id: u64) -> Result<WindowShot, PlatformError> {
            Err(PlatformError::Unsupported(NO_MAC_WINDOW_TOOLS))
        }

        /// # Errors
        /// Always [`PlatformError::Unsupported`], as for `capture_window`.
        fn focus_window(&mut self, _id: u64) -> Result<(), PlatformError> {
            Err(PlatformError::Unsupported(NO_MAC_WINDOW_TOOLS))
        }
    }

    /// Why the window tools answer `Unsupported` on a Mac for now.
    const NO_MAC_WINDOW_TOOLS: &str =
        "screenshots of one window and bringing a window forward on a Mac, not yet built";
}
