//! [`ScreenCapture`]: one still image of one monitor, taken when an agent asks (ADR-0015).

use core::fmt;

use jc_proto::msg::Monitor;

use super::PlatformError;

/// One still image of one monitor, as a PNG file.
///
/// Its `Debug` form shows the size, never the pixels, which may be private.
#[derive(Clone, PartialEq, Eq)]
pub struct Screenshot {
    /// The image's width in physical pixels: the monitor's width as turned.
    pub width: u32,
    /// The image's height in physical pixels: the monitor's height as turned.
    pub height: u32,
    /// The PNG file's bytes.
    pub png: Vec<u8>,
}

impl fmt::Debug for Screenshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Screenshot {{ {}x{}, {} bytes }}",
            self.width,
            self.height,
            self.png.len()
        )
    }
}

/// Takes a screenshot of one monitor, on request.
///
/// A platform takes one image each time it is called and keeps nothing: never a stream,
/// never a frame taken ahead of a request. `jc-core` calls it only for an agent whose
/// screenshot request this PC's own switches allow.
pub trait ScreenCapture: Send {
    /// One still image of `monitor`: the area its origin, width and height cover on this
    /// PC's virtual desktop, as [`Displays::monitors`](super::Displays::monitors) last
    /// listed it, in physical pixels and encoded as PNG.
    ///
    /// # Errors
    /// - [`PlatformError::Denied`] when the user or the system refused, such as a declined
    ///   portal prompt.
    /// - [`PlatformError::Unsupported`] when this desktop has no way to capture the screen.
    /// - [`PlatformError::Os`] when the capture or the encoding failed, or no monitor covers
    ///   that area any more.
    fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError>;
}

/// A fake [`ScreenCapture`] for tests: it answers every capture with the next result it
/// was given, or a 1×1 image when none is left, and records the monitors it was asked for.
#[cfg(any(test, feature = "fakes"))]
#[derive(Debug, Clone, Default)]
pub struct FakeScreen(std::sync::Arc<std::sync::Mutex<FakeScreenState>>);

#[cfg(any(test, feature = "fakes"))]
#[derive(Debug, Default)]
struct FakeScreenState {
    results: std::collections::VecDeque<Result<Screenshot, PlatformError>>,
    asked: Vec<Monitor>,
}

#[cfg(any(test, feature = "fakes"))]
impl FakeScreen {
    fn state(&self) -> std::sync::MutexGuard<'_, FakeScreenState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Answers the next capture with `result`, after any results given before it.
    pub fn answer(&self, result: Result<Screenshot, PlatformError>) {
        self.state().results.push_back(result);
    }

    /// The monitors captured so far, oldest first.
    #[must_use]
    pub fn asked(&self) -> Vec<Monitor> {
        self.state().asked.clone()
    }
}

#[cfg(any(test, feature = "fakes"))]
impl ScreenCapture for FakeScreen {
    fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError> {
        let mut state = self.state();
        state.asked.push(monitor.clone());
        state.results.pop_front().unwrap_or_else(|| {
            Ok(Screenshot {
                width: 1,
                height: 1,
                png: Vec::new(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use jc_proto::msg::{Orientation, Position};

    use super::*;

    fn monitor() -> Monitor {
        Monitor {
            name: String::from("main"),
            origin: Position { x: 0, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: true,
        }
    }

    #[test]
    fn a_screenshot_never_debugs_its_pixels() {
        let shot = Screenshot {
            width: 2,
            height: 3,
            png: vec![0xff; 5],
        };
        assert_eq!(format!("{shot:?}"), "Screenshot { 2x3, 5 bytes }");
    }

    #[test]
    fn the_fake_answers_in_order_and_records_the_monitor() {
        let fake = FakeScreen::default();
        let mut screen: Box<dyn ScreenCapture> = Box::new(fake.clone());
        fake.answer(Err(PlatformError::Denied("portal declined")));
        assert_eq!(
            screen.capture(&monitor()),
            Err(PlatformError::Denied("portal declined"))
        );
        let shot = screen.capture(&monitor()).expect("default image");
        assert_eq!((shot.width, shot.height), (1, 1));
        assert_eq!(fake.asked(), vec![monitor(), monitor()]);
    }
}
