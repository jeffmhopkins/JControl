//! [`InputCapture`]: the local mouse and keyboard.

use jc_proto::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Wheel};

use super::{PlatformError, Sink};

/// One event from the local mouse or keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CapturedEvent {
    /// The local mouse moved the pointer here on this PC's desktop. Reported while input is
    /// local, so the crossing can see the pointer reach an edge.
    PointerAt(Position),
    /// Software moved the pointer here on this PC's desktop: JControl itself, playing a
    /// peer's motion, or another program. Reported while input is local. It never crosses an
    /// edge, so another program moving the pointer can't send it to a peer, and it never
    /// takes the pointer back from the PC it is on.
    InjectedAt(Position),
    /// The mouse moved by this much. Reported while input is swallowed, since the local
    /// pointer then stays put.
    Motion(PointerMotion),
    /// A button went down or up.
    Button(ButtonEvent),
    /// The wheel turned.
    Wheel(Wheel),
    /// A key went down or up.
    Key(KeyEvent),
    /// Input is no longer swallowed, though nobody asked for that: the system ended it by
    /// itself, as a Wayland compositor ends a capture it was keeping. The local pointer is
    /// shown and local again, so the pointer is this PC's again.
    CaptureLost,
}

/// Reports the local mouse and keyboard, and swallows them while the pointer is on another
/// PC.
///
/// An implementation runs its hook or event loop on its own thread and hands each event to
/// the [`Sink`] it was started with. That thread never blocks on the network, the disk or a
/// lock another thread can hold (R-INPUT-002): [`Sink::push`] never waits.
pub trait InputCapture: Send {
    /// Starts capturing, handing every event to `sink`, input not swallowed. Starting a
    /// running capture replaces its sink.
    ///
    /// # Errors
    /// [`PlatformError::Denied`] when the user or the system refused input capture, or
    /// [`PlatformError::Os`] when the hook or session could not be set up.
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError>;

    /// While `swallow` is true, local input reaches no local app, the local pointer stays
    /// put, and motion is reported as [`CapturedEvent::Motion`]. While false, input works
    /// locally as usual and the pointer is reported as [`CapturedEvent::PointerAt`]. A
    /// capture that stops swallowing by itself, or can't swallow when asked, reports
    /// [`CapturedEvent::CaptureLost`] and is no longer swallowing.
    ///
    /// # Errors
    /// [`PlatformError::NotRunning`] before [`InputCapture::start`], or
    /// [`PlatformError::Os`].
    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError>;

    /// Hides the local pointer while `hidden` is true, and shows it again when false: while
    /// the pointer is away on another PC, and where it stands when a peer's pointer has just
    /// left this PC, until this PC's own mouse moves it. A pointer is hidden only on a PC it
    /// is not on; the PC it is on always shows it
    /// ([`InputInject::set_pointer_shown`](super::InputInject)). A backend that can hide the
    /// pointer only while swallowing may leave a pointer left behind shown.
    ///
    /// # Errors
    /// [`PlatformError::NotRunning`] before [`InputCapture::start`], or
    /// [`PlatformError::Os`].
    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError>;

    /// Stops capturing, gives local input back to the local apps and shows the local pointer
    /// if it was hidden. Stopping a stopped capture does nothing.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the hook or session could not be torn down.
    fn stop(&mut self) -> Result<(), PlatformError>;
}
