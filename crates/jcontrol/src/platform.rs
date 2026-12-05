//! The operating system's backends for `jc-core`'s platform traits: which capture, injector
//! and monitor list this build hands the core (ARCHITECTURE › Boundaries).
//!
//! Each backend is boxed, so the wiring takes one type whichever backend runs: on Linux the
//! choice between Wayland and X11 is made when the program starts, not when it is built.
//!
//! - **Windows:** `jc-platform-windows`: low-level hooks, `SendInput`, the display settings
//!   and the clipboard.
//! - **Linux:** not wired yet (ROADMAP › M5, M6); input and clipboard sharing are off and
//!   pairing still runs.

use jc_core::msg::{ButtonEvent, KeyEvent, Monitors, PointerMotion, Position, Wheel};
use jc_core::platform::{
    CapturedEvent, Clipboard, ClipboardChanged, ClipboardContent, Displays, DisplaysChanged,
    InputCapture, InputInject, PlatformError, Sink,
};

/// The local mouse and keyboard, from whichever backend runs.
pub(crate) struct Capture(Box<dyn InputCapture>);

/// Input played into this PC, by whichever backend runs.
pub(crate) struct Inject(Box<dyn InputInject>);

/// This PC's monitors, from whichever backend runs.
pub(crate) struct Screens(Box<dyn Displays>);

/// The input backend: the three halves input sharing needs.
pub(crate) struct Input {
    /// Reports and swallows the local mouse and keyboard.
    pub capture: Capture,
    /// Plays a peer's input into this PC.
    pub inject: Inject,
    /// Lists this PC's monitors, and reports changes.
    pub displays: Screens,
}

impl Input {
    /// Boxes one backend's three halves.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "no Linux backend is wired yet (M5-6, M6-3)")
    )]
    pub(crate) fn new(
        capture: impl InputCapture + 'static,
        inject: impl InputInject + 'static,
        displays: impl Displays + 'static,
    ) -> Self {
        Self {
            capture: Capture(Box::new(capture)),
            inject: Inject(Box::new(inject)),
            displays: Screens(Box::new(displays)),
        }
    }
}

/// This OS's input backend.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] where no backend is wired for this desktop yet.
pub(crate) fn input() -> Result<Input, PlatformError> {
    #[cfg(windows)]
    {
        use jc_platform_windows::{WindowsCapture, WindowsDisplays, WindowsInject};
        Ok(Input::new(
            WindowsCapture::new(),
            WindowsInject::new(),
            WindowsDisplays::new(),
        ))
    }
    #[cfg(not(windows))]
    {
        Err(PlatformError::Unsupported(
            "input sharing on this desktop, which isn't wired yet",
        ))
    }
}

/// This PC's clipboard, from whichever backend runs (M3-3).
pub(crate) struct OsClipboard(Box<dyn Clipboard>);

impl OsClipboard {
    /// Boxes one backend's clipboard.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "no Linux backend is wired yet (M5-6, M6-3)")
    )]
    pub(crate) fn new(clipboard: impl Clipboard + 'static) -> Self {
        Self(Box::new(clipboard))
    }
}

/// This OS's clipboard.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] where no backend is wired for this desktop yet, and the
/// backend's own error when it can't start.
pub(crate) fn clipboard() -> Result<OsClipboard, PlatformError> {
    #[cfg(windows)]
    {
        Ok(OsClipboard::new(
            jc_platform_windows::WindowsClipboard::new()?,
        ))
    }
    #[cfg(not(windows))]
    {
        Err(PlatformError::Unsupported(
            "clipboard sharing on this desktop, which isn't wired yet",
        ))
    }
}

impl Clipboard for OsClipboard {
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        self.0.read()
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        self.0.write(content)
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        self.0.watch(sink)
    }
}

impl InputCapture for Capture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        self.0.start(sink)
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        self.0.set_swallow(swallow)
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        self.0.set_pointer_hidden(hidden)
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        self.0.stop()
    }
}

impl InputInject for Inject {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.0.move_to(at)
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        self.0.motion(by)
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.0.button(event)
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.0.wheel(wheel)
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        self.0.key(event)
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.0.set_pointer_shown(shown)
    }
}

impl Displays for Screens {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        self.0.monitors()
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        self.0.watch(sink)
    }
}

#[cfg(test)]
mod tests {
    use jc_core::msg::{Monitor, Orientation, Press, ScanCode};
    use jc_core::platform::fake::{FakeCapture, FakeDisplays, FakeInject, Injected};
    use jc_core::platform::sink;

    use super::*;

    #[test]
    fn the_boxed_backend_passes_every_call_through() {
        let (capture, inject, displays) = (
            FakeCapture::default(),
            FakeInject::default(),
            FakeDisplays::default(),
        );
        let mut input = Input::new(capture.clone(), inject.clone(), displays.clone());

        let (events, received) = sink(4);
        input.capture.start(events).expect("starts");
        input.capture.set_swallow(true).expect("swallows");
        input.capture.set_pointer_hidden(true).expect("hides");
        assert!(capture.is_swallowing() && capture.is_pointer_hidden());
        let key = KeyEvent {
            key: ScanCode(0x001E),
            press: Press::Down,
        };
        assert!(capture.emit(CapturedEvent::Key(key)));
        assert_eq!(received.try_recv(), Ok(CapturedEvent::Key(key)));
        input.capture.stop().expect("stops");
        assert!(!capture.is_running());

        input.inject.key(key).expect("key");
        input.inject.set_pointer_shown(true).expect("shown");
        let calls = inject.take();
        assert!(calls.contains(&Injected::Key(key)));
        assert!(calls.contains(&Injected::PointerShown(true)));

        let (changes, changed) = sink(4);
        input.displays.watch(changes).expect("watches");
        let monitors = Monitors(vec![Monitor {
            name: String::from("main"),
            origin: Position { x: 0, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: true,
        }]);
        displays.set_monitors(monitors.clone());
        assert_eq!(changed.try_recv(), Ok(DisplaysChanged));
        assert_eq!(input.displays.monitors().expect("lists"), monitors);
    }

    #[test]
    fn the_boxed_clipboard_passes_every_call_through() {
        use jc_core::platform::fake::FakeClipboard;

        let fake = FakeClipboard::default();
        let mut clipboard = OsClipboard::new(fake.clone());
        let (changes, changed) = sink(4);
        clipboard.watch(changes).expect("watches");
        fake.user_copies(ClipboardContent::Text(String::from("copied")));
        assert_eq!(changed.try_recv(), Ok(ClipboardChanged));
        assert_eq!(
            clipboard.read().expect("reads"),
            Some(ClipboardContent::Text(String::from("copied")))
        );
        let png = ClipboardContent::Png(vec![0x89, b'P', b'N', b'G']);
        clipboard.write(&png).expect("writes");
        assert_eq!(fake.content(), Some(png));
    }

    #[cfg(not(windows))]
    #[test]
    fn no_backend_is_wired_off_windows_yet() {
        assert!(matches!(input(), Err(PlatformError::Unsupported(_))));
        assert!(matches!(clipboard(), Err(PlatformError::Unsupported(_))));
    }
}
