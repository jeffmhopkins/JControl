//! The operating system's backends for `jc-core`'s platform traits: which capture, injector
//! and monitor list this build hands the core (ARCHITECTURE › Boundaries).
//!
//! Each backend is boxed, so the wiring takes one type whichever backend runs: on Linux the
//! choice between Wayland and X11 is made when the program starts, not when it is built.
//!
//! - **Windows:** `jc-platform-windows`: low-level hooks, `SendInput`, the display settings
//!   and the clipboard.
//! - **Linux, Wayland:** `jc-platform-linux`'s GNOME backends through the portals, started
//!   as the first-start page asks ([`crate::wire::linux`], M5-6).
//! - **Linux, X11:** `jc-platform-linux`'s X11 backends: XInput2 capture, XTest injection,
//!   RandR monitors and the `CLIPBOARD` selection ([`crate::wire::x11`], M6-3).
//! - **Linux, neither:** with no desktop session, input and clipboard sharing are off and
//!   pairing still runs.
//! - **macOS:** `jc-platform-macos` (ADR-0023): a Core Graphics event tap, posted Core
//!   Graphics events, the display list and the general pasteboard.
//!
//! [`Session::current`] tells the Linux sessions apart.
//!
//! **Agents** ([`agents`], ADR-0018) get their own injector, screen capture and monitor list:
//! `SendInput` and GDI on Windows; on Wayland (GNOME and KDE Plasma) the same RemoteDesktop
//! session as input sharing, the Screenshot portal, and the desktop's idle time to see the
//! user's own input, which the portal capture reports only while the pointer is away; on X11
//! XTest, `GetImage` and RandR; on macOS posted Core Graphics events and ScreenCaptureKit.
//! Without a desktop session agents are refused on this PC, though it still hosts and relays
//! them.

use jc_core::layout::Layout;
use jc_core::msg::{ButtonEvent, KeyEvent, Monitor, Monitors, PointerMotion, Position, Wheel};
use jc_core::platform::{
    CapturedEvent, Clipboard, ClipboardChanged, ClipboardContent, DesktopWindow, Displays,
    DisplaysChanged, InputCapture, InputInject, PlatformError, ScreenCapture, Screenshot, Sink,
    WindowShot,
};
use jc_core::settings::Fingerprint;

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
    #[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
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
            // A paired PC's input may use the secure-desktop helper; agents' never does.
            WindowsInject::for_peers(),
            WindowsDisplays::new(),
        ))
    }
    #[cfg(target_os = "linux")]
    {
        linux_input(Session::current())
    }
    #[cfg(target_os = "macos")]
    {
        use jc_platform_macos::{MacCapture, MacDisplays, MacInject};
        Ok(Input::new(
            MacCapture::new(),
            MacInject::new()?,
            MacDisplays::new(),
        ))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(PlatformError::Unsupported(
            "input sharing on this desktop, which isn't wired yet",
        ))
    }
}

/// The Linux desktop session this process runs in, which picks its backends.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Session {
    /// A Wayland session: GNOME's portals ([`crate::wire::linux`]).
    Wayland,
    /// An X11 session ([`crate::wire::x11`]).
    X11,
    /// No desktop session, such as a text console or SSH without a forwarded display.
    None,
}

#[cfg(target_os = "linux")]
impl Session {
    /// This process's session, from the environment the desktop gave it.
    pub(crate) fn current() -> Self {
        Self::detect(
            crate::wire::linux::Session::current(),
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()),
        )
    }

    /// The session, given what the Wayland wiring found (`wayland`), `XDG_SESSION_TYPE`
    /// and whether `DISPLAY` is set.
    ///
    /// Wayland is decided by [`crate::wire::linux::Session`] alone, so the first-start
    /// page's portals and these backends always agree; a Wayland session's `DISPLAY` is
    /// Xwayland's, not an X11 session. Otherwise it is X11 when `XDG_SESSION_TYPE` says so,
    /// or when `DISPLAY` is set: `startx` from a console leaves `XDG_SESSION_TYPE` as `tty`.
    fn detect(
        wayland: crate::wire::linux::Session,
        session_type: Option<&str>,
        display: bool,
    ) -> Self {
        if wayland == crate::wire::linux::Session::Wayland {
            return Self::Wayland;
        }
        match session_type.map(str::trim) {
            Some(kind) if kind.eq_ignore_ascii_case("x11") => Self::X11,
            _ if display => Self::X11,
            _ => Self::None,
        }
    }
}

/// The input backend for a Linux `session`: GNOME's portals on Wayland, XInput2 and XTest
/// on X11.
#[cfg(target_os = "linux")]
fn linux_input(session: Session) -> Result<Input, PlatformError> {
    match session {
        Session::Wayland => crate::wire::linux::input(),
        Session::X11 => crate::wire::x11::input(),
        Session::None => Err(PlatformError::Unsupported(
            "input sharing without a desktop session",
        )),
    }
}

/// The clipboard for a Linux `session`, as [`linux_input`].
#[cfg(target_os = "linux")]
fn linux_clipboard(session: Session) -> Result<OsClipboard, PlatformError> {
    match session {
        Session::Wayland => Ok(OsClipboard::new(crate::wire::linux::clipboard())),
        Session::X11 => crate::wire::x11::clipboard(),
        Session::None => Err(PlatformError::Unsupported(
            "clipboard sharing without a desktop session",
        )),
    }
}

/// Tells the backend the layout the PC `me` is in, as it changes: on GNOME Wayland the
/// capture puts its barriers only where the pointer crosses to another PC. Other backends,
/// X11's included, see every edge themselves and need nothing.
pub(crate) fn layout_changed(me: &Fingerprint, layout: &Layout) {
    #[cfg(target_os = "linux")]
    crate::wire::linux::set_layout(me, layout);
    #[cfg(not(target_os = "linux"))]
    let _ = (me, layout);
}

/// How the window's event loop starts on this OS: on macOS as an accessory app, which has no
/// Dock icon and no app menu, so JControl lives in the menu bar alone. The app bundle's
/// `LSUIElement` says the same, but winit would otherwise make every app a regular one when
/// it starts. Elsewhere, the default.
pub(crate) fn event_loop_builder() -> Option<eframe::EventLoopBuilderHook> {
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        Some(Box::new(|builder| {
            builder
                .with_activation_policy(ActivationPolicy::Accessory)
                .with_activate_ignoring_other_apps(false);
        }))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// One screenshot of one monitor, by whichever backend runs.
pub(crate) struct Shots(Box<dyn ScreenCapture>);

/// How long since this PC's last input of any kind, the agent's own included: how agents
/// see the user's own input where the capture can't report it.
pub(crate) trait IdleClock: Send {
    /// The time since the last input.
    ///
    /// # Errors
    /// When the desktop doesn't answer.
    fn idle(&mut self) -> Result<std::time::Duration, PlatformError>;

    /// How long after an injected input the clock may still count it as the latest: input
    /// later than that is the user's.
    fn echo(&self) -> std::time::Duration;
}

/// What agents act through on this PC.
pub(crate) struct AgentBackend {
    /// Plays the agent's mouse and keys.
    pub inject: Inject,
    /// Takes its screenshots.
    pub screen: Shots,
    /// Lists the monitors its requests count in.
    pub displays: Screens,
    /// Where the capture can't see the user's own input while the pointer is here, the
    /// desktop's idle time, which the agent wiring watches while an agent is in control.
    pub idle: Option<Box<dyn IdleClock>>,
}

impl AgentBackend {
    /// Boxes one backend's parts.
    pub(crate) fn new(
        inject: impl InputInject + 'static,
        screen: impl ScreenCapture + 'static,
        displays: impl Displays + 'static,
        idle: Option<Box<dyn IdleClock>>,
    ) -> Self {
        Self {
            inject: Inject(Box::new(inject)),
            screen: Shots(Box::new(screen)),
            displays: Screens(Box::new(displays)),
            idle,
        }
    }
}

/// What agents act through on this OS's desktop.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] where agents can't act on this desktop yet, and the
/// backend's own error when it can't start; agents are then refused on this PC.
pub(crate) fn agents() -> Result<AgentBackend, PlatformError> {
    #[cfg(windows)]
    {
        use jc_platform_windows::{WindowsDisplays, WindowsInject, WindowsScreen};
        Ok(AgentBackend::new(
            WindowsInject::new(),
            WindowsScreen::new(),
            WindowsDisplays::new(),
            None,
        ))
    }
    #[cfg(target_os = "linux")]
    {
        match Session::current() {
            Session::Wayland => crate::wire::linux::agents(),
            Session::X11 => crate::wire::x11::agents(),
            Session::None => Err(PlatformError::Unsupported(
                "agent control without a desktop session",
            )),
        }
    }
    #[cfg(target_os = "macos")]
    {
        use jc_platform_macos::{MacDisplays, MacInject, MacScreen};
        Ok(AgentBackend::new(
            MacInject::new()?,
            MacScreen::new(),
            MacDisplays::new(),
            None,
        ))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(PlatformError::Unsupported(
            "agent control of this desktop, which isn't wired yet",
        ))
    }
}

impl ScreenCapture for Shots {
    fn capture(&mut self, monitor: &Monitor) -> Result<Screenshot, PlatformError> {
        self.0.capture(monitor)
    }

    fn windows(&mut self) -> Result<Vec<DesktopWindow>, PlatformError> {
        self.0.windows()
    }

    fn capture_window(&mut self, id: u64) -> Result<WindowShot, PlatformError> {
        self.0.capture_window(id)
    }

    fn focus_window(&mut self, id: u64) -> Result<(), PlatformError> {
        self.0.focus_window(id)
    }
}

/// This PC's clipboard, from whichever backend runs (M3-3).
pub(crate) struct OsClipboard(Box<dyn Clipboard>);

impl OsClipboard {
    /// Boxes one backend's clipboard.
    #[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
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
    #[cfg(target_os = "linux")]
    {
        linux_clipboard(Session::current())
    }
    #[cfg(target_os = "macos")]
    {
        Ok(OsClipboard::new(jc_platform_macos::MacClipboard::new()))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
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

    fn read_files(&mut self) -> Result<Option<Vec<std::path::PathBuf>>, PlatformError> {
        self.0.read_files()
    }

    fn write_files(&mut self, paths: &[std::path::PathBuf]) -> Result<(), PlatformError> {
        self.0.write_files(paths)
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
            scale_percent: 100,
        }]);
        displays.set_monitors(monitors.clone());
        assert_eq!(changed.try_recv(), Ok(DisplaysChanged));
        assert_eq!(input.displays.monitors().expect("lists"), monitors);
    }

    /// The agent backend's boxed screen passes the window list through to the platform's
    /// own, rather than answering `Unsupported` itself, as JControl 0.1.3 did on Windows
    /// and X11.
    #[test]
    fn the_boxed_screen_passes_every_call_through() {
        use jc_core::platform::fake::FakeScreen;

        let screen = FakeScreen::default();
        let window = DesktopWindow {
            title: String::from("Notes"),
            program: String::from("notepad.exe"),
            focused: true,
            origin: Position { x: 10, y: 20 },
            width: 640,
            height: 480,
            id: 0x0003_04a2,
        };
        screen.set_windows(Ok(vec![window.clone()]));
        let mut agents = AgentBackend::new(
            FakeInject::default(),
            screen.clone(),
            FakeDisplays::default(),
            None,
        );
        assert_eq!(agents.screen.windows(), Ok(vec![window]));

        let monitor = Monitor {
            name: String::from("main"),
            origin: Position { x: 0, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: true,
            scale_percent: 100,
        };
        let shot = agents.screen.capture(&monitor).expect("captures");
        assert_eq!((shot.width, shot.height), (1, 1));
        assert_eq!(screen.asked(), vec![monitor]);

        // The window tools too (ADR-0025).
        let captured = WindowShot {
            shot: Screenshot {
                width: 2,
                height: 2,
                png: vec![1],
            },
            origin: Position { x: -4, y: 6 },
        };
        screen.answer_window(Ok(captured.clone()));
        assert_eq!(agents.screen.capture_window(9), Ok(captured));
        assert_eq!(agents.screen.focus_window(9), Ok(()));
        assert_eq!(screen.focused(), vec![9]);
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

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_is_whatever_the_portal_wiring_says() {
        use crate::wire::linux::Session as Portals;
        assert_eq!(
            Session::detect(Portals::Wayland, Some("wayland"), true),
            Session::Wayland
        );
        // A Wayland session the portal wiring found by `WAYLAND_DISPLAY` alone, with
        // Xwayland's `DISPLAY` beside it.
        assert_eq!(
            Session::detect(Portals::Wayland, None, true),
            Session::Wayland
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_is_told_by_the_session_type_or_by_display() {
        use crate::wire::linux::Session as Portals;
        assert_eq!(
            Session::detect(Portals::Other, Some("x11"), true),
            Session::X11
        );
        assert_eq!(
            Session::detect(Portals::Other, Some(" X11 "), false),
            Session::X11
        );
        // `startx` from a console.
        assert_eq!(
            Session::detect(Portals::Other, Some("tty"), true),
            Session::X11
        );
        assert_eq!(Session::detect(Portals::Other, None, true), Session::X11);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_display_is_no_session() {
        use crate::wire::linux::Session as Portals;
        assert_eq!(
            Session::detect(Portals::Other, Some("tty"), false),
            Session::None
        );
        assert_eq!(Session::detect(Portals::Other, None, false), Session::None);
        assert!(matches!(
            linux_input(Session::None),
            Err(PlatformError::Unsupported(_))
        ));
        assert!(matches!(
            linux_clipboard(Session::None),
            Err(PlatformError::Unsupported(_))
        ));
    }

    #[test]
    fn a_layout_before_any_backend_starts_changes_nothing() {
        // No Wayland backend exists in tests, so this must neither start one nor fail.
        layout_changed(&Fingerprint([1; 32]), &Layout::new());
    }
}
