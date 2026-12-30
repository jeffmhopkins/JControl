//! The Linux wiring (M5-6): GNOME Wayland's backends from `jc-platform-linux`, started the
//! way the first-start page asks, and handed to the app through [`crate::platform`].
//!
//! - **Two portals.** Input capture is the InputCapture portal ([`PortalCapture`]);
//!   injection and the clipboard share one RemoteDesktop portal session
//!   ([`RemoteDesktopPortal`], then [`WaylandClipboard`] and [`WaylandInject`]). Each shows
//!   GNOME's prompt when it starts. On a first run neither starts until the user presses the
//!   first-start page's button for it ([`ask`]); once the RemoteDesktop restore token is in
//!   the credential store, both start at once, and the page hears only how they ended
//!   ([`start`]).
//! - **Late backends.** The core wires input and the clipboard as it starts, before any
//!   prompt is answered, so the backends it gets ([`input`], [`clipboard`]) take their calls
//!   from the start and pass them on once their portal runs. Until then injection and
//!   clipboard writes answer [`PlatformError::NotRunning`], a read finds nothing, and
//!   capture reports nothing, so the pointer never leaves this PC.
//! - **The D-Bus connection.** `ashpd` keeps one session-bus connection for the whole
//!   process, driven on whichever async runtime first made it. It is made here, with no
//!   tokio runtime current, so zbus drives it on its own executor and it outlives every
//!   thread that later uses a portal: a capture asked for again after a denial still has a
//!   live connection.
//! - **Crossing edges.** The capture puts barriers only where the layout crosses to another
//!   PC ([`set_layout`]), so pushing against any other edge does nothing. Moving the barriers
//!   ends a kept capture, so while the pointer is away they wait until it comes home, and an
//!   unchanged list is never sent again (issue #61).
//! - **A drag left live.** When a capture swallowed a drag's button release, the capture
//!   asks for Escape once it ends (M5-8); the tap goes to the injector on a thread of its
//!   own, so the capture thread never waits (R-INPUT-002).
//! - **The desktop factor.** Absolute moves are scaled by GNOME's stage factor, read when
//!   injection starts and again whenever the monitors are read.
//! - **KDE Plasma** (`XDG_CURRENT_DESKTOP` names KDE, M6-4): the same portals and libei, but
//!   the monitors and the stage factor come from KWin's Wayland outputs
//!   ([`PlasmaDisplays`]), and the capture plans barriers by KWin's whole-edge rule
//!   (`jc_platform_linux::wayland::kde::barriers`). Every other desktop takes the GNOME
//!   path unchanged.
//! - **Agents** ([`agents`], M9-7) act through the same RemoteDesktop session as input
//!   sharing, take screenshots through the Screenshot portal, and see the user's own input
//!   through GNOME's idle time, since the capture reports it only while the pointer is away.
//!   On Plasma (M9-8) the screenshot is cut by KWin's monitors and the idle time comes from
//!   KWin's `ext_idle_notify_v1`.
//! - **Drags off this PC** carry nothing on GNOME (M5-4): the transfer wiring has no drag
//!   reader here, so a drag crosses as a plain pointer. Files dropped here from another PC
//!   land as usual.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use jc_core::layout::{Layout, Side as LayoutSide};
use jc_core::msg::{ButtonEvent, KeyEvent, Monitors, PointerMotion, Position, Wheel};
use jc_core::platform::{
    CapturedEvent, Clipboard, ClipboardChanged, ClipboardContent, Displays, DisplaysChanged,
    InputCapture, InputInject, PlatformError, Sink,
};
use jc_core::settings::Fingerprint;
use jc_platform_linux::wayland::capture::{Edge, PortalCapture, Side};
use jc_platform_linux::wayland::clipboard::WaylandClipboard;
use jc_platform_linux::wayland::displays::{GnomeDisplays, read_stage_map};
use jc_platform_linux::wayland::idle::GnomeIdle;
use jc_platform_linux::wayland::inject::{RemoteDesktopPortal, RestoreToken, WaylandInject};
use jc_platform_linux::wayland::kde::idle::PlasmaIdle;
use jc_platform_linux::wayland::kde::screen::PlasmaScreen;
use jc_platform_linux::wayland::kde::{self, displays::PlasmaDisplays};
use jc_platform_linux::wayland::screen::PortalScreen;

use crate::ui::pages::onboarding::{Answer, Prompt};

/// The desktop session this process runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Session {
    /// A Wayland session, where the portals are.
    Wayland,
    /// X11, or no desktop session at all (ROADMAP › M6).
    Other,
}

impl Session {
    /// This process's session, from the environment the desktop gave it.
    pub(crate) fn current() -> Self {
        Self::from_env(
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var_os("WAYLAND_DISPLAY").is_some(),
        )
    }

    /// The session `XDG_SESSION_TYPE` names; without it, Wayland when `WAYLAND_DISPLAY` is
    /// set.
    pub(crate) fn from_env(session_type: Option<&str>, wayland_display: bool) -> Self {
        match session_type.map(str::trim) {
            Some(kind) if kind.eq_ignore_ascii_case("wayland") => Self::Wayland,
            Some(kind) if !kind.is_empty() => Self::Other,
            _ if wayland_display => Self::Wayland,
            _ => Self::Other,
        }
    }
}

/// How the first-start page hears where the prompts stand: input capture, then remote
/// desktop.
pub(crate) type Report = Box<dyn Fn(Answer, Answer) + Send>;

/// The Wayland backends of this process, made once ([`Wayland::get`]).
struct Wayland {
    /// The capture, the prompts and the barriers.
    state: Mutex<State>,
    /// The clipboard, once the RemoteDesktop session has one.
    clipboard: Mutex<ClipboardSlot>,
    /// The injector, once the RemoteDesktop session runs.
    inject: Arc<Mutex<Option<WaylandInject>>>,
    /// Asks the Escape thread for a tap.
    escape: Mutex<mpsc::Sender<()>>,
}

#[derive(Default)]
struct State {
    capture: Option<PortalCapture>,
    /// What the core started the capture with, kept for a capture that starts later.
    sink: Option<Sink<CapturedEvent>>,
    /// The token path wants the capture, but the core hasn't started it yet.
    capture_wanted: bool,
    /// Whether the capture is swallowing: the pointer is away on another PC.
    swallowing: bool,
    edges: EdgePlan,
    capture_answer: Answer,
    remote_answer: Answer,
    report: Option<Report>,
    /// Reports wait while the saved token starts both portals, so a start that needs no
    /// prompt doesn't open the first-start page.
    quiet: bool,
}

#[derive(Default)]
struct ClipboardSlot {
    clipboard: Option<WaylandClipboard>,
    sink: Option<Sink<ClipboardChanged>>,
}

static WAYLAND: OnceLock<Arc<Wayland>> = OnceLock::new();

/// Takes a lock even after a panic on another thread: every value behind these locks is
/// left whole between calls.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Wayland {
    /// The backends, made on first use.
    fn get() -> Arc<Self> {
        Arc::clone(WAYLAND.get_or_init(|| {
            open_portal_bus();
            let inject = Arc::new(Mutex::new(None));
            let escape = escape_thread(Arc::clone(&inject));
            Arc::new(Self {
                state: Mutex::new(State::default()),
                clipboard: Mutex::new(ClipboardSlot::default()),
                inject,
                escape: Mutex::new(escape),
            })
        }))
    }

    /// Tells the first-start page where the prompts stand, unless reports are held.
    fn report(state: &State) {
        if let (Some(report), false) = (&state.report, state.quiet) {
            report(state.capture_answer, state.remote_answer);
        }
    }

    /// Shows the InputCapture prompt, on a thread of its own: starting waits for the
    /// user's answer. Does nothing while the capture runs or its prompt is up.
    fn ask_capture(self: &Arc<Self>) {
        let wayland = Arc::clone(self);
        spawn("jc-wayland-ask-capture", move || wayland.start_capture());
    }

    fn start_capture(self: &Arc<Self>) {
        let sink = {
            let mut state = lock(&self.state);
            if state.capture.is_some() || state.capture_answer == Answer::Waiting {
                return;
            }
            let Some(sink) = state.sink.clone() else {
                // The core starts the capture with its sink; the prompt waits for that. Until
                // it comes the page shows it as not allowed, so the button never seems dead:
                // input sharing didn't start (review of #85, N2).
                state.capture_wanted = true;
                eprintln!("jcontrol: input capture waits for input sharing, which isn't running");
                state.capture_answer = Answer::Denied;
                Self::report(&state);
                return;
            };
            state.capture_wanted = false;
            state.capture_answer = Answer::Waiting;
            Self::report(&state);
            sink
        };
        let mut capture = PortalCapture::new();
        let started = capture.start(sink);
        if started.is_ok() {
            let escape = lock(&self.escape).clone();
            let canceller = Box::new(move || {
                // Never waits: the Escape thread does the tap (R-INPUT-002).
                let _ = escape.send(());
            });
            if let Err(e) = capture.set_drag_canceller(Some(canceller)) {
                eprintln!("jcontrol: a drag carried across won't be cancelled: {e}");
            }
        }
        let mut state = lock(&self.state);
        state.capture_answer = answer(&started, "input capture");
        if started.is_ok() {
            state.capture = Some(capture);
            state.swallowing = false;
            // A new capture has barriers on every outside edge.
            state.edges.applied = None;
        }
        Self::report(&state);
        drop(state);
        self.move_barriers();
    }

    /// Shows the RemoteDesktop prompt, or starts it with the saved token, on a thread of
    /// its own. Does nothing while it runs or its prompt is up.
    fn ask_remote(self: &Arc<Self>) {
        let wayland = Arc::clone(self);
        spawn("jc-wayland-ask-remote", move || wayland.start_remote());
    }

    fn start_remote(self: &Arc<Self>) {
        {
            let mut state = lock(&self.state);
            if lock(&self.inject).is_some() || state.remote_answer == Answer::Waiting {
                return;
            }
            state.remote_answer = Answer::Waiting;
            Self::report(&state);
        }
        let started = remote_desktop();
        let mut state = lock(&self.state);
        state.remote_answer = answer(&started, "remote desktop");
        if let Ok((inject, clipboard)) = started {
            *lock(&self.inject) = Some(inject);
            let mut slot = lock(&self.clipboard);
            if let Some(mut clipboard) = clipboard {
                if let Some(sink) = slot.sink.clone()
                    && let Err(e) = clipboard.watch(sink)
                {
                    eprintln!("jcontrol: the clipboard can't be watched: {e}");
                }
                slot.clipboard = Some(clipboard);
            }
        }
        Self::report(&state);
        drop(state);
        self.refresh_factor();
    }

    /// Starts both portals from the saved token, then tells the page how they ended.
    fn start_both_quietly(self: &Arc<Self>) {
        lock(&self.state).quiet = true;
        self.start_capture();
        self.start_remote();
        let mut state = lock(&self.state);
        state.quiet = false;
        Self::report(&state);
    }

    /// Moves the capture's barriers to the crossing edges, on a thread of its own, when
    /// they changed and the pointer is home (issue #61).
    fn move_barriers(self: &Arc<Self>) {
        {
            let state = lock(&self.state);
            if state.capture.is_none() || state.edges.due(state.swallowing).is_none() {
                return;
            }
        }
        let wayland = Arc::clone(self);
        spawn("jc-wayland-barriers", move || {
            let mut state = lock(&wayland.state);
            // Asked again under the lock: the pointer may have left since.
            let Some(edges) = state.edges.due(state.swallowing) else {
                return;
            };
            let Some(capture) = state.capture.as_mut() else {
                return;
            };
            match capture.set_crossing_edges(edges.clone()) {
                Ok(()) => state.edges.applied = edges,
                Err(e) => eprintln!("jcontrol: the crossing edges couldn't be set: {e}"),
            }
        });
    }

    /// Hands the injector the stage factor for its absolute moves.
    fn set_factor(&self, factor: f64) {
        if let Some(inject) = lock(&self.inject).as_mut() {
            inject.set_desktop_factor(factor);
        }
    }

    /// Reads GNOME's stage factor for the injector's absolute moves, on a thread of its own;
    /// on Plasma, KWin's from its Wayland outputs. Run once the injector starts; after that
    /// each monitor read refreshes it ([`ScaledDisplays`]).
    fn refresh_factor(&self) {
        let inject = Arc::clone(&self.inject);
        if kde::running_plasma() {
            spawn("jc-plasma-factor", move || {
                match PlasmaDisplays::new().and_then(|displays| displays.stage_map()) {
                    Ok(map) => {
                        if let Some(inject) = lock(&inject).as_mut() {
                            inject.set_desktop_factor(map.factor());
                        }
                    }
                    Err(e) => eprintln!("jcontrol: Plasma's display scale couldn't be read: {e}"),
                }
            });
            return;
        }
        spawn("jc-wayland-factor", move || {
            let map = zruntime::block_on(async {
                let bus = zbus::Connection::session()
                    .await
                    .map_err(|e| PlatformError::Os {
                        op: "session bus",
                        message: e.to_string(),
                    })?;
                read_stage_map(&bus).await
            });
            match map {
                Ok(map) => {
                    if let Some(inject) = lock(&inject).as_mut() {
                        inject.set_desktop_factor(map.factor());
                    }
                }
                Err(e) => eprintln!("jcontrol: GNOME's display scale couldn't be read: {e}"),
            }
        });
    }
}

/// Starts the RemoteDesktop session with the token in the credential store, then its
/// clipboard (if the user allowed it) and the injector. Blocks until the user answers.
fn remote_desktop() -> Result<(WaylandInject, Option<WaylandClipboard>), PlatformError> {
    let store = crate::wire::pairing::OffRuntime(crate::linux::secrets::SecretServiceStore);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| PlatformError::Os {
            op: "the portal's runtime",
            message: e.to_string(),
        })?;
    let portal = runtime.block_on(RemoteDesktopPortal::start(RestoreToken::new(&store)))?;
    if let Some(e) = portal.token_error() {
        eprintln!("jcontrol: GNOME will ask again next time: {e}");
    }
    // The clipboard comes from the session, before the injector takes it.
    let clipboard = match WaylandClipboard::start(&portal) {
        Ok(clipboard) => Some(clipboard),
        Err(e) => {
            eprintln!("jcontrol: clipboard sharing is off: {e}");
            None
        }
    };
    let inject = WaylandInject::connect(portal)?;
    Ok((inject, clipboard))
}

/// Whether the RemoteDesktop restore token is saved: the user went through the prompts
/// before. Read off any runtime, since the Secret Service speaks zbus.
fn token_saved() -> bool {
    let store = crate::wire::pairing::OffRuntime(crate::linux::secrets::SecretServiceStore);
    RestoreToken::new(&store).load().is_some()
}

/// Makes `ashpd`'s session-bus connection with no tokio runtime current, so zbus drives it
/// on its own executor for the life of the process ([module docs](self)).
fn open_portal_bus() {
    let opened = std::thread::Builder::new()
        .name(String::from("jc-wayland-bus"))
        .spawn(|| {
            zruntime::block_on(async {
                // Only the connection matters; a desktop without the portal fails later,
                // when it is asked for.
                let _ = ashpd::desktop::remote_desktop::RemoteDesktop::new().await;
            });
        })
        .map(std::thread::JoinHandle::join);
    if !matches!(opened, Ok(Ok(()))) {
        eprintln!("jcontrol: the portals' bus connection didn't open");
    }
}

/// The thread that taps Escape for the capture's drag canceller (M5-8).
fn escape_thread(inject: Arc<Mutex<Option<WaylandInject>>>) -> mpsc::Sender<()> {
    let (taps, asked) = mpsc::channel::<()>();
    spawn("jc-wayland-escape", move || {
        while asked.recv().is_ok() {
            if let Some(inject) = lock(&inject).as_mut()
                && let Err(e) = inject.cancel_drag()
            {
                eprintln!("jcontrol: Escape after a drag didn't go through: {e}");
            }
        }
    });
    taps
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
    {
        eprintln!("jcontrol: {name} didn't start: {e}");
    }
}

/// How a portal's start shows on the first-start page; a failure is logged with `what`.
fn answer<T>(started: &Result<T, PlatformError>, what: &str) -> Answer {
    match started {
        Ok(_) => Answer::Allowed,
        Err(e) => {
            eprintln!("jcontrol: {what} is off: {e}");
            Answer::Denied
        }
    }
}

/// Starts the portal flow and reports through `report`: with the restore token saved, both
/// portals start now and the page hears how they ended; on a first run, both wait for the
/// first-start page ([`ask`]).
pub(crate) fn start(report: Report) {
    let wayland = Wayland::get();
    {
        let mut state = lock(&wayland.state);
        state.report = Some(report);
    }
    spawn("jc-wayland-portals", move || {
        if token_saved() {
            wayland.start_both_quietly();
        } else {
            Wayland::report(&lock(&wayland.state));
        }
    });
}

/// Shows `prompt` now: the user pressed the first-start page's button for it.
pub(crate) fn ask(prompt: Prompt) {
    let wayland = Wayland::get();
    match prompt {
        Prompt::Capture => wayland.ask_capture(),
        Prompt::RemoteDesktop => wayland.ask_remote(),
    }
}

/// Hands the capture the layout's crossing edges for the PC `me`. Before the Wayland
/// backends exist this does nothing.
pub(crate) fn set_layout(me: &Fingerprint, layout: &Layout) {
    let Some(wayland) = WAYLAND.get() else {
        return;
    };
    lock(&wayland.state).edges.wanted = Some(crossing_edges(me, layout));
    wayland.move_barriers();
}

/// The input backend for a Wayland session ([module docs](self)).
pub(crate) fn input() -> Result<crate::platform::Input, PlatformError> {
    let wayland = Wayland::get();
    Ok(crate::platform::Input::new(
        LateCapture(Arc::clone(&wayland)),
        LateInject(Arc::clone(&wayland.inject)),
        ScaledDisplays {
            displays: if kde::running_plasma() {
                Desktop::Plasma(PlasmaDisplays::new()?)
            } else {
                Desktop::Gnome(GnomeDisplays::new()?)
            },
            wayland,
        },
    ))
}

/// What agents act through on Wayland: the injector input sharing uses, so the one
/// RemoteDesktop session serves both, and the Screenshot portal; GNOME's idle time (M9-7),
/// or on KDE Plasma KWin's monitors and idle notifications (M9-8), to see the user's own
/// input.
///
/// # Errors
///
/// [`PlatformError::Unsupported`] without the desktop's idle time, and the monitor list's
/// own error when it can't start.
pub(crate) fn agents() -> Result<crate::platform::AgentBackend, PlatformError> {
    let wayland = Wayland::get();
    let inject = LateInject(Arc::clone(&wayland.inject));
    if kde::running_plasma() {
        let idle = PlasmaIdle::connect()?;
        return Ok(crate::platform::AgentBackend::new(
            inject,
            PlasmaScreen::new(PlasmaDisplays::new()?),
            ScaledDisplays {
                displays: Desktop::Plasma(PlasmaDisplays::new()?),
                wayland,
            },
            Some(Box::new(Idle::Plasma(idle))),
        ));
    }
    let idle = GnomeIdle::connect()?;
    Ok(crate::platform::AgentBackend::new(
        inject,
        PortalScreen::new(GnomeDisplays::new()?),
        ScaledDisplays {
            displays: Desktop::Gnome(GnomeDisplays::new()?),
            wayland,
        },
        Some(Box::new(Idle::Gnome(idle))),
    ))
}

/// The desktop's idle time, for the agent wiring.
enum Idle {
    Gnome(GnomeIdle),
    Plasma(PlasmaIdle),
}

impl crate::platform::IdleClock for Idle {
    fn idle(&mut self) -> Result<std::time::Duration, PlatformError> {
        match self {
            Self::Gnome(idle) => idle.idle(),
            Self::Plasma(idle) => idle.idle(),
        }
    }

    fn echo(&self) -> std::time::Duration {
        match self {
            Self::Gnome(_) => GnomeIdle::ECHO,
            Self::Plasma(_) => PlasmaIdle::ECHO,
        }
    }
}

/// The clipboard for a Wayland session ([module docs](self)).
pub(crate) fn clipboard() -> LateClipboard {
    LateClipboard(Wayland::get())
}

/// The capture, passed on once the InputCapture portal runs.
struct LateCapture(Arc<Wayland>);

impl InputCapture for LateCapture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        let mut state = lock(&self.0.state);
        state.sink = Some(sink.clone());
        if let Some(capture) = state.capture.as_mut() {
            return capture.start(sink);
        }
        if state.capture_wanted {
            drop(state);
            self.0.ask_capture();
        }
        Ok(())
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        let mut state = lock(&self.0.state);
        state
            .capture
            .as_mut()
            .ok_or(PlatformError::NotRunning)?
            .set_swallow(swallow)?;
        state.swallowing = swallow;
        drop(state);
        if !swallow {
            // Home again: barriers held back while away move now.
            self.0.move_barriers();
        }
        Ok(())
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        lock(&self.0.state)
            .capture
            .as_mut()
            .ok_or(PlatformError::NotRunning)?
            .set_pointer_hidden(hidden)
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        let mut state = lock(&self.0.state);
        state.sink = None;
        state.swallowing = false;
        match state.capture.take() {
            Some(mut capture) => capture.stop(),
            None => Ok(()),
        }
    }
}

/// The injector, passed on once the RemoteDesktop portal runs.
struct LateInject(Arc<Mutex<Option<WaylandInject>>>);

impl LateInject {
    fn with<T>(
        &self,
        call: impl FnOnce(&mut WaylandInject) -> Result<T, PlatformError>,
    ) -> Result<T, PlatformError> {
        lock(&self.0)
            .as_mut()
            .map_or(Err(PlatformError::NotRunning), call)
    }
}

impl InputInject for LateInject {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.with(|inject| inject.move_to(at))
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        self.with(|inject| inject.motion(by))
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.with(|inject| inject.button(event))
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.with(|inject| inject.wheel(wheel))
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        self.with(|inject| inject.key(event))
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.with(|inject| inject.set_pointer_shown(shown))
    }
}

/// GNOME's monitors, or KWin's on Plasma; each read also reads the stage factor again for
/// the injector.
struct ScaledDisplays {
    displays: Desktop,
    wayland: Arc<Wayland>,
}

/// The desktop's own monitor list.
enum Desktop {
    /// KDE Plasma's, from KWin's Wayland outputs, which also give its stage factor.
    Plasma(PlasmaDisplays),
    /// GNOME's, from Mutter.
    Gnome(GnomeDisplays),
}

impl Displays for ScaledDisplays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        match &mut self.displays {
            Desktop::Plasma(displays) => {
                let monitors = displays.monitors()?;
                // The same outputs give the factor: asked of this list's own connection,
                // not a new one per read (#91).
                match displays.stage_map() {
                    Ok(map) => self.wayland.set_factor(map.factor()),
                    Err(e) => eprintln!("jcontrol: Plasma's display scale couldn't be read: {e}"),
                }
                Ok(monitors)
            }
            Desktop::Gnome(displays) => {
                let monitors = displays.monitors()?;
                self.wayland.refresh_factor();
                Ok(monitors)
            }
        }
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        match &mut self.displays {
            Desktop::Plasma(displays) => displays.watch(sink),
            Desktop::Gnome(displays) => displays.watch(sink),
        }
    }
}

/// The clipboard, passed on once the RemoteDesktop session has one.
pub(crate) struct LateClipboard(Arc<Wayland>);

impl Clipboard for LateClipboard {
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        match lock(&self.0.clipboard).clipboard.as_mut() {
            Some(clipboard) => clipboard.read(),
            None => Ok(None),
        }
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        lock(&self.0.clipboard)
            .clipboard
            .as_mut()
            .ok_or(PlatformError::NotRunning)?
            .write(content)
    }

    fn read_files(&mut self) -> Result<Option<Vec<std::path::PathBuf>>, PlatformError> {
        match lock(&self.0.clipboard).clipboard.as_mut() {
            Some(clipboard) => clipboard.read_files(),
            None => Ok(None),
        }
    }

    fn write_files(&mut self, paths: &[std::path::PathBuf]) -> Result<(), PlatformError> {
        lock(&self.0.clipboard)
            .clipboard
            .as_mut()
            .ok_or(PlatformError::NotRunning)?
            .write_files(paths)
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        let mut slot = lock(&self.0.clipboard);
        slot.sink = Some(sink.clone());
        match slot.clipboard.as_mut() {
            Some(clipboard) => clipboard.watch(sink),
            None => Ok(()),
        }
    }
}

/// The barriers the capture has and the ones the layout wants: `None` is every outside
/// edge, as a capture starts.
#[derive(Debug, Default)]
struct EdgePlan {
    applied: Option<Vec<Edge>>,
    wanted: Option<Option<Vec<Edge>>>,
}

impl EdgePlan {
    /// The barriers to set now: only when the layout wants others than the capture has,
    /// and never while the pointer is `away` (issue #61).
    fn due(&self, away: bool) -> Option<Option<Vec<Edge>>> {
        let wanted = self.wanted.as_ref()?;
        (!away && *wanted != self.applied).then(|| wanted.clone())
    }
}

/// Where the pointer crosses from PC `me` to another in `layout`, as stretches of `me`'s
/// monitor edges in its own desktop coordinates. `None`, every outside edge, while `me`
/// isn't in the layout yet.
fn crossing_edges(me: &Fingerprint, layout: &Layout) -> Option<Vec<Edge>> {
    let offset = layout.pc(me)?.offset();
    let mut edges = Vec::new();
    for edge in layout.edges() {
        let side = if edge.from.pc == *me {
            edge.side
        } else if edge.to.pc == *me {
            opposite(edge.side)
        } else {
            continue;
        };
        let (line_at, along_at) = match side {
            LayoutSide::Left | LayoutSide::Right => (offset.x, offset.y),
            LayoutSide::Top | LayoutSide::Bottom => (offset.y, offset.x),
        };
        let desktop = |at: i64, by: i32| i32::try_from(at - i64::from(by)).ok();
        let (Some(line), Some(start), Some(end)) = (
            desktop(edge.line, line_at),
            desktop(edge.start, along_at),
            desktop(edge.end, along_at),
        ) else {
            continue;
        };
        edges.push(Edge {
            side: match side {
                LayoutSide::Left => Side::Left,
                LayoutSide::Right => Side::Right,
                LayoutSide::Top => Side::Top,
                LayoutSide::Bottom => Side::Bottom,
            },
            line,
            start,
            end,
        });
    }
    Some(edges)
}

const fn opposite(side: LayoutSide) -> LayoutSide {
    match side {
        LayoutSide::Left => LayoutSide::Right,
        LayoutSide::Right => LayoutSide::Left,
        LayoutSide::Top => LayoutSide::Bottom,
        LayoutSide::Bottom => LayoutSide::Top,
    }
}

#[cfg(test)]
mod tests {
    use jc_core::msg::{Monitor, Orientation};

    use super::*;

    fn monitor(x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: format!("{x},{y}"),
            origin: Position { x, y },
            width,
            height,
            orientation: Orientation::Landscape,
            primary: x == 0 && y == 0,
            scale_percent: 100,
        }
    }

    fn pc(n: u8) -> Fingerprint {
        Fingerprint([n; 32])
    }

    #[test]
    fn the_session_comes_from_the_desktop_environment() {
        assert_eq!(Session::from_env(Some("wayland"), false), Session::Wayland);
        assert_eq!(Session::from_env(Some("x11"), true), Session::Other);
        assert_eq!(Session::from_env(None, true), Session::Wayland);
        assert_eq!(Session::from_env(Some(""), true), Session::Wayland);
        assert_eq!(Session::from_env(None, false), Session::Other);
        assert_eq!(Session::from_env(Some("tty"), false), Session::Other);
    }

    #[test]
    fn crossing_edges_are_this_pcs_side_in_its_own_coordinates() {
        let (me, peer) = (pc(1), pc(2));
        let mut layout = Layout::new();
        // This PC: two monitors side by side, its desktop starting at (0, 0).
        layout.set_monitors(
            &me,
            Monitors(vec![
                monitor(0, 0, 1920, 1080),
                monitor(1920, 0, 1920, 1080),
            ]),
        );
        layout.set_monitors(&peer, Monitors(vec![monitor(0, 0, 1280, 1024)]));
        let edges = crossing_edges(&me, &layout).expect("this PC is in the layout");
        assert!(!edges.is_empty(), "the PCs meet somewhere: {layout:?}");
        let offset = layout.pc(&me).expect("placed").offset();
        for edge in &edges {
            // Every stretch lies on one of this PC's own monitor edges, in its coordinates.
            let on_a_monitor = layout.pc(&me).expect("placed").monitors().iter().any(|m| {
                let (left, top) = (m.origin.x, m.origin.y);
                let right = left + i32::try_from(m.width).expect("fits");
                let bottom = top + i32::try_from(m.height).expect("fits");
                match edge.side {
                    Side::Left => edge.line == left,
                    Side::Right => edge.line == right,
                    Side::Top => edge.line == top,
                    Side::Bottom => edge.line == bottom,
                }
            });
            assert!(on_a_monitor, "{edge:?} with offset {offset:?}");
            assert!(edge.start < edge.end);
        }
        // Seen from the peer, the same crossing is on the facing side.
        let theirs = crossing_edges(&peer, &layout).expect("the peer is in the layout");
        assert_eq!(theirs.len(), edges.len());
        for (mine, theirs) in edges.iter().zip(&theirs) {
            assert_eq!(
                theirs.side,
                match mine.side {
                    Side::Left => Side::Right,
                    Side::Right => Side::Left,
                    Side::Top => Side::Bottom,
                    Side::Bottom => Side::Top,
                }
            );
        }
    }

    #[test]
    fn a_pc_alone_or_not_yet_placed_gets_no_crossing_or_every_edge() {
        let me = pc(1);
        let mut layout = Layout::new();
        assert_eq!(crossing_edges(&me, &layout), None);
        layout.set_monitors(&me, Monitors(vec![monitor(0, 0, 1920, 1080)]));
        assert_eq!(crossing_edges(&me, &layout), Some(Vec::new()));
    }

    #[test]
    fn barriers_move_only_when_changed_and_never_while_away() {
        let right = Edge {
            side: Side::Right,
            line: 1920,
            start: 0,
            end: 1080,
        };
        let mut plan = EdgePlan::default();
        assert_eq!(plan.due(false), None, "nothing wanted yet");

        plan.wanted = Some(Some(vec![right]));
        assert_eq!(plan.due(true), None, "away: wait for the pointer (#61)");
        assert_eq!(plan.due(false), Some(Some(vec![right])));

        plan.applied = Some(vec![right]);
        assert_eq!(plan.due(false), None, "the same list isn't sent again");

        // A new capture has every edge again, so the wanted list goes again.
        plan.applied = None;
        assert_eq!(plan.due(false), Some(Some(vec![right])));

        // Back to every edge when the layout drops this PC.
        plan.applied = Some(vec![right]);
        plan.wanted = Some(None);
        assert_eq!(plan.due(false), Some(None));
    }

    #[test]
    fn a_portal_that_did_not_start_shows_as_denied() {
        assert_eq!(answer(&Ok(()), "x"), Answer::Allowed);
        let denied: Result<(), _> = Err(PlatformError::Denied("no"));
        assert_eq!(answer(&denied, "x"), Answer::Denied);
        let missing: Result<(), _> = Err(PlatformError::Unsupported("no portal"));
        assert_eq!(answer(&missing, "x"), Answer::Denied);
    }
}
