//! [`MacCapture`]: a Core Graphics event tap on its own thread, with its own run loop.
//!
//! The tap's callback decodes each event and routes it ([`Router`]) from state only that
//! thread touches, hands what it reports to the [`Sink`], and returns: it never waits on a
//! lock, the network or the disk (R-INPUT-002). Whether to swallow and whether the pointer
//! is hidden are atomics the other threads set; a new sink arrives through a channel the
//! callback drains.
//!
//! **Swallowing.** The pointer is moved to the centre of the main display and held there
//! (`CGAssociateMouseAndMouseCursorPosition`), so the Dock and hot corners at the edge it
//! crossed stay quiet. The tap then reads the mouse's motion from each event's deltas, and
//! returns no event, so no local app sees it. Swallowing needs an active tap, which macOS
//! allows only with Accessibility; with Input Monitoring alone the tap only listens, and a
//! request to swallow is answered with [`CapturedEvent::CaptureLost`].
//!
//! **Secure Event Input.** While a password field has focus, macOS keeps keys from every
//! tap, so they would reach that field. Swallowing ends then, with
//! [`CapturedEvent::CaptureLost`], as Windows ends it at the secure desktop.
//!
//! **Timeouts.** macOS turns a tap off when its callback is slow; the callback turns it
//! back on when told.

#![expect(
    unsafe_code,
    reason = "the event tap's C callback and the pointer to its state, the run loop handle \
              that stops the tap thread (Send), and Carbon's IsSecureEventInputEnabled"
)]

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jc_core::platform::{CapturedEvent, InputCapture, PlatformError, Sink};
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, CGPoint, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGDisplayBounds, CGDisplayHideCursor,
    CGDisplayShowCursor, CGEvent, CGEventField, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType, CGMainDisplayID,
    CGPreflightListenEventAccess, CGPreflightPostEventAccess, CGWarpMouseCursorPosition,
    kCGNullDirectDisplay,
};

use super::route::{self, EVENT_MASK, Raw, Router, tap_kind};
use crate::inject::events::Point;
use crate::inject::position::{Screen, pixel_of, scale_at};
use crate::inject::sys;

/// What [`PlatformError::Denied`] says when the user hasn't let JControl read the keyboard
/// and mouse.
const NO_INPUT_MONITORING: &str = "JControl can't read this Mac's keyboard and mouse: turn \
    it on in System Settings › Privacy & Security › Input Monitoring";

/// How long the display list read for the pointer is used before it is read again.
const SCREENS_FOR: Duration = Duration::from_secs(1);

/// How long the tap thread's run loop waits before it checks whether it should stop, in
/// case the stop came before the loop ran.
const STOP_CHECK: f64 = 0.5;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// Whether some app has turned on Secure Event Input, which hides keys from event taps.
    /// It takes nothing and returns a `Boolean`.
    safe fn IsSecureEventInputEnabled() -> u8;
}

/// Whether Secure Event Input is on.
fn secure_input() -> bool {
    IsSecureEventInputEnabled() != 0
}

/// State the callers and the tap thread share, without locks.
#[derive(Debug, Default)]
struct Shared {
    /// Whether input is swallowed.
    swallow: AtomicBool,
    /// Whether the pointer is hidden by us, so each hide is shown exactly once.
    hidden: AtomicBool,
    /// Whether the tap thread should end.
    stopping: AtomicBool,
}

impl Shared {
    /// Stops swallowing, if it was, and lets the pointer move again. Whether it was.
    fn end_swallow(&self) -> bool {
        let was = self.swallow.swap(false, Ordering::AcqRel);
        if was {
            CGAssociateMouseAndMouseCursorPosition(true);
        }
        was
    }

    /// Hides or shows the pointer, once for each change.
    fn set_hidden(&self, hidden: bool) {
        if self.hidden.swap(hidden, Ordering::AcqRel) != hidden {
            if hidden {
                CGDisplayHideCursor(kCGNullDirectDisplay);
            } else {
                CGDisplayShowCursor(kCGNullDirectDisplay);
            }
        }
    }
}

/// The tap thread's run loop, to stop it from another thread.
#[derive(Debug)]
struct RunLoop(CFRetained<CFRunLoop>);

// SAFETY: the run loop is only ever stopped from another thread (`CFRunLoopStop`), which
// Core Foundation documents as safe to call from any thread, and Core Foundation retains and
// releases atomically. Nothing else is done with it off its own thread.
unsafe impl Send for RunLoop {}

/// Everything the callback works with, owned by the tap thread.
struct Context {
    sink: Sink<CapturedEvent>,
    sinks: mpsc::Receiver<Sink<CapturedEvent>>,
    shared: Arc<Shared>,
    router: Router,
    /// The tap, to turn it back on after macOS turned it off. Set before the run loop runs.
    port: Option<CFRetained<CFMachPort>>,
    screens: Vec<Screen>,
    screens_read: Option<Instant>,
}

impl Context {
    /// The displays, read again once [`SCREENS_FOR`] has passed.
    fn screens(&mut self) -> &[Screen] {
        let now = Instant::now();
        let fresh = self
            .screens_read
            .is_some_and(|read| now.saturating_duration_since(read) < SCREENS_FOR);
        if !fresh {
            if let Ok(screens) = sys::screens() {
                self.screens = screens;
            }
            self.screens_read = Some(now);
        }
        &self.screens
    }

    /// Ends swallowing by itself and says so.
    fn lose(&mut self) {
        if self.shared.end_swallow() {
            self.router.set_swallowing(false);
            self.sink.push(CapturedEvent::CaptureLost);
        }
    }

    /// The events `event`, of type `kind`, stands for.
    fn decode(&mut self, kind: u32, event: &CGEvent) -> Vec<Raw> {
        let int = |field| CGEvent::integer_value_field(Some(event), field);
        let double = |field| CGEvent::double_value_field(Some(event), field);
        if route::is_move(kind) {
            let at = CGEvent::location(Some(event));
            let at = Point { x: at.x, y: at.y };
            let (dx, dy) = (
                int(CGEventField::MouseEventDeltaX),
                int(CGEventField::MouseEventDeltaY),
            );
            let screens = self.screens();
            let (sx, sy) = scale_at(screens, at);
            return pixel_of(screens, at)
                .map(|at| Raw::Move {
                    at,
                    by: (dx as f64 * sx, dy as f64 * sy),
                })
                .into_iter()
                .collect();
        }
        let code = || int(CGEventField::KeyboardEventKeycode);
        match kind {
            tap_kind::KEY_DOWN | tap_kind::KEY_UP => route::key(code(), kind == tap_kind::KEY_DOWN)
                .map(Raw::Key)
                .into_iter()
                .collect(),
            tap_kind::FLAGS_CHANGED => route::flags_changed(code(), CGEvent::flags(Some(event)).0)
                .into_iter()
                .map(Raw::Key)
                .collect(),
            tap_kind::SCROLL_WHEEL => route::wheel(
                int(CGEventField::ScrollWheelEventIsContinuous) != 0,
                (
                    double(CGEventField::ScrollWheelEventFixedPtDeltaAxis1),
                    double(CGEventField::ScrollWheelEventFixedPtDeltaAxis2),
                ),
                (
                    double(CGEventField::ScrollWheelEventPointDeltaAxis1),
                    double(CGEventField::ScrollWheelEventPointDeltaAxis2),
                ),
            )
            .map(Raw::Wheel)
            .into_iter()
            .collect(),
            _ => route::button(kind, int(CGEventField::MouseEventButtonNumber))
                .map(Raw::Button)
                .into_iter()
                .collect(),
        }
    }

    /// Handles one event; whether it goes on to the local apps.
    fn handle(&mut self, kind: CGEventType, event: &CGEvent) -> bool {
        if let Some(sink) = self.sinks.try_iter().last() {
            self.sink = sink;
        }
        if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput
        {
            if let Some(port) = &self.port {
                CGEvent::tap_enable(port, true);
            }
            if kind == CGEventType::TapDisabledByUserInput {
                self.lose();
            }
            return true;
        }
        let swallow = self.shared.swallow.load(Ordering::Acquire);
        self.router.set_swallowing(swallow);
        if swallow && secure_input() {
            self.lose();
        }
        let injected = CGEvent::integer_value_field(Some(event), CGEventField::EventSourceStateID)
            != i64::from(CGEventSourceStateID::HIDSystemState.0);
        let mut pass = true;
        for raw in self.decode(kind.0, event) {
            let verdict = self.router.route(raw, injected);
            pass &= verdict.pass;
            if let Some(report) = verdict.report {
                self.sink.push(report);
            }
        }
        // A pointer a peer's left behind shows again once this Mac's own mouse moves it.
        if !injected && !self.router.swallowing() && route::is_move(kind.0) {
            self.shared.set_hidden(false);
        }
        pass
    }
}

/// The tap's callback.
///
/// # Safety
/// `user_info` is the [`Context`] the tap thread made for this tap, which it keeps alive and
/// unmoved until the tap is invalidated, and only this thread's run loop calls this.
unsafe extern "C-unwind" fn callback(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: see above; no other reference to the context is alive while the run loop runs
    // this callback, since the tap thread only touches it before and after the loop.
    let context = unsafe { &mut *user_info.cast::<Context>() };
    // SAFETY: Core Graphics hands the callback a valid event for the length of the call.
    let borrowed = unsafe { event.as_ref() };
    // A panic must not unwind into Core Graphics: the event passes, as if there were no tap.
    let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        context.handle(kind, borrowed)
    }))
    .unwrap_or(true);
    if pass {
        event.as_ptr()
    } else {
        ptr::null_mut()
    }
}

/// The running tap thread.
#[derive(Debug)]
struct Running {
    shared: Arc<Shared>,
    sinks: mpsc::Sender<Sink<CapturedEvent>>,
    /// A clone of the sink, to report a request to swallow that can't be met.
    sink: Sink<CapturedEvent>,
    /// Whether the tap can swallow: an active tap, not one that only listens.
    active: bool,
    /// Where the pointer was before it was held still, to put it back.
    return_to: Option<Point>,
    run_loop: RunLoop,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    /// Starts the tap thread, and waits until its tap is made.
    fn spawn(sink: Sink<CapturedEvent>) -> Result<Self, PlatformError> {
        let listen = CGPreflightListenEventAccess();
        let control = CGPreflightPostEventAccess();
        if !listen && !control {
            return Err(PlatformError::Denied(NO_INPUT_MONITORING));
        }
        let options = if control {
            CGEventTapOptions::Default
        } else {
            CGEventTapOptions::ListenOnly
        };
        let shared = Arc::new(Shared::default());
        let (sinks, receiver) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let first = sink.clone();
        let theirs = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("jc-mac-capture".into())
            .spawn(move || {
                let context = Context {
                    sink: first,
                    sinks: receiver,
                    shared: theirs,
                    router: Router::default(),
                    port: None,
                    screens: Vec::new(),
                    screens_read: None,
                };
                run(context, options, &ready);
            })
            .map_err(|e| PlatformError::Os {
                op: "spawn",
                message: e.to_string(),
            })?;
        let run_loop = started.recv().map_err(|_| PlatformError::Os {
            op: "CGEventTapCreate",
            message: "the tap thread ended".into(),
        })?;
        let run_loop = match run_loop {
            Ok(run_loop) => run_loop,
            Err(e) => {
                let _ = thread.join();
                return Err(e);
            }
        };
        Ok(Self {
            shared,
            sinks,
            sink,
            active: control,
            return_to: None,
            run_loop,
            thread: Some(thread),
        })
    }

    fn set_swallow(&mut self, swallow: bool) {
        if !swallow {
            if self.shared.end_swallow()
                && let Some(back) = self.return_to.take()
            {
                CGWarpMouseCursorPosition(CGPoint {
                    x: back.x,
                    y: back.y,
                });
                // Associating again after a warp lets the mouse move the pointer at once,
                // without the moment macOS otherwise holds it still after a warp.
                CGAssociateMouseAndMouseCursorPosition(true);
            }
            return;
        }
        if self.shared.swallow.load(Ordering::Acquire) {
            return;
        }
        if !self.active || secure_input() {
            self.sink.push(CapturedEvent::CaptureLost);
            return;
        }
        self.return_to = sys::cursor().ok();
        let main = CGDisplayBounds(CGMainDisplayID());
        CGWarpMouseCursorPosition(CGPoint {
            x: main.origin.x + main.size.width / 2.0,
            y: main.origin.y + main.size.height / 2.0,
        });
        CGAssociateMouseAndMouseCursorPosition(false);
        self.shared.swallow.store(true, Ordering::Release);
    }

    /// Gives input back, shows the pointer and ends the tap thread.
    fn stop(&mut self) {
        self.set_swallow(false);
        self.shared.set_hidden(false);
        self.shared.stopping.store(true, Ordering::Release);
        self.run_loop.0.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The tap thread: makes the tap, reports its run loop or the error, and runs until told
/// to stop.
fn run(
    context: Context,
    options: CGEventTapOptions,
    ready: &mpsc::SyncSender<Result<RunLoop, PlatformError>>,
) {
    let shared = Arc::clone(&context.shared);
    let owned = Owned(Box::into_raw(Box::new(context)));
    let user_info = owned.0;
    // SAFETY: `callback` matches `CGEventTapCallBack`, and `user_info` points at the boxed
    // context, which `owned` frees only when this function returns, after the tap is
    // invalidated (it is declared before the port, so it is dropped after it).
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::HIDEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            options,
            EVENT_MASK,
            Some(callback),
            user_info.cast(),
        )
    };
    let Some(port) = port else {
        let _ = ready.send(Err(PlatformError::Denied(NO_INPUT_MONITORING)));
        return;
    };
    let (Some(source), Some(run_loop)) = (
        CFMachPort::new_run_loop_source(None, Some(&port), 0),
        CFRunLoop::current(),
    ) else {
        port.invalidate();
        let _ = ready.send(Err(PlatformError::Os {
            op: "CFMachPortCreateRunLoopSource",
            message: "no run loop source for the tap".into(),
        }));
        return;
    };
    // SAFETY: a Core Foundation constant, valid for the life of the process.
    let mode = unsafe { kCFRunLoopDefaultMode };
    run_loop.add_source(Some(&source), mode);
    // SAFETY: the run loop isn't running yet, so the callback can't hold the context now.
    unsafe { (*user_info).port = Some(port.clone()) };
    CGEvent::tap_enable(&port, true);
    if ready.send(Ok(RunLoop(run_loop.clone()))).is_err() {
        shared.stopping.store(true, Ordering::Release);
    }
    while !shared.stopping.load(Ordering::Acquire) {
        CFRunLoop::run_in_mode(mode, STOP_CHECK, false);
    }
    CGEvent::tap_enable(&port, false);
    run_loop.remove_source(Some(&source), mode);
    port.invalidate();
}

/// The tap's context, made with `Box::into_raw` for the tap's `user_info` and freed when
/// this is dropped, once the tap can no longer call back.
struct Owned(*mut Context);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `Box::into_raw`, nothing else frees it, and `run`
        // drops this only after the tap is invalidated or was never made.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// [`InputCapture`] on macOS: a Core Graphics event tap.
///
/// Dropping it stops capture, as [`InputCapture::stop`] does.
#[derive(Debug, Default)]
pub struct MacCapture {
    running: Option<Running>,
}

impl MacCapture {
    /// A capture that is not started yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn running(&mut self) -> Result<&mut Running, PlatformError> {
        self.running.as_mut().ok_or(PlatformError::NotRunning)
    }
}

impl InputCapture for MacCapture {
    /// # Errors
    /// [`PlatformError::Denied`] without Input Monitoring or Accessibility, or when macOS
    /// refuses the tap.
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        if let Some(running) = &mut self.running {
            running.sink = sink.clone();
            return running
                .sinks
                .send(sink)
                .map_err(|_| PlatformError::NotRunning);
        }
        self.running = Some(Running::spawn(sink)?);
        Ok(())
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        self.running()?.set_swallow(swallow);
        Ok(())
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        self.running()?.shared.set_hidden(hidden);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        if let Some(mut running) = self.running.take() {
            running.stop();
        }
        Ok(())
    }
}

impl Drop for MacCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
