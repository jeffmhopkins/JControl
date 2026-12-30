//! Playing a peer's input into this PC with `SendInput`: absolute moves across the whole
//! virtual desktop, relative moves, buttons, the wheel, and keys by scan code. While a peer
//! is in control, [`pointer`] keeps the pointer on screen even on a PC with no mouse.
//!
//! The binary must be per-monitor DPI aware (its manifest), so the virtual desktop's
//! rectangle and `jc_core::msg`'s positions are both in physical pixels. Windows drops injected
//! input aimed at a window of a more privileged process (UIPI) without saying so, and refuses
//! it on the secure desktop, which reports as [`PlatformError::Denied`]. While either holds and
//! the user turned on the secure-desktop helper, input goes through it instead
//! ([`crate::secure`], ADR-0030), Ctrl+Alt+Del included.

mod desktop;
mod pointer;
mod record;
mod sas;
mod sys;
mod translate;

use jc_core::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Press, Wheel};
use jc_core::platform::{InputInject, PlatformError};

use pointer::PointerKeeper;
pub(crate) use translate::Injection;

use crate::secure::Client;

/// Sends `injections` with one `SendInput` call, for the helper, which runs on the desktop
/// that has input.
pub(crate) fn send_raw(injections: &[Injection]) -> Result<(), PlatformError> {
    sys::send(injections)
}

/// [`InputInject`] on Windows.
///
/// Wrap it in [`jc_core::platform::HeldInput`] so keys and buttons are released when
/// control leaves (R-INPUT-001). Dropping it puts back any Mouse Keys setting it changed to
/// keep the pointer shown.
#[derive(Debug)]
pub struct WindowsInject {
    pointer: PointerKeeper<sys::Win32Pointer>,
    /// The secure-desktop helper's pipe, used only while input needs it.
    helper: Client,
    /// The Ctrl+Alt+Del chord as it is held, to hand it to the helper.
    chord: sas::Chord,
}

impl WindowsInject {
    /// An injector that isn't keeping the pointer shown yet, and never uses the
    /// secure-desktop helper: what agents act through (ADR-0030). If an earlier run died
    /// while it had Mouse Keys on, this puts the user's settings back.
    #[must_use]
    pub fn new() -> Self {
        Self::with(Client::disabled())
    }

    /// As [`WindowsInject::new`], for a paired PC's input: it goes through the
    /// secure-desktop helper while the lock screen, a UAC prompt or an elevated window has
    /// input, when the user turned the helper on (ADR-0030).
    #[must_use]
    pub fn for_peers() -> Self {
        Self::with(Client::new())
    }

    fn with(helper: Client) -> Self {
        let mut pointer = PointerKeeper::new(sys::Win32Pointer::default());
        // Nowhere to report a failure from here; the record stays, so the next start tries
        // again, and signing out undoes the change anyway.
        let _ = pointer.recover();
        Self {
            pointer,
            helper,
            chord: sas::Chord::default(),
        }
    }

    /// Sends `injections` through the helper while input needs it and the helper answers,
    /// and with `SendInput` otherwise. `true` when the helper took them.
    fn send(&mut self, injections: &[Injection]) -> Result<bool, PlatformError> {
        // No helper, or one that refused: inject as without one.
        if self.helper.needed() && self.helper.send(injections).is_ok() {
            return Ok(true);
        }
        sys::send(injections).map(|()| false)
    }

    /// Sends a pointer move, then makes sure the pointer can be seen on the normal desktop.
    fn send_pointer(&mut self, injection: Injection) -> Result<(), PlatformError> {
        if self.send(&[injection])? {
            return Ok(());
        }
        self.pointer.after_pointer_input()
    }
}

impl Default for WindowsInject {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowsInject {
    fn drop(&mut self) {
        // Nowhere to report a failure from a drop; the change was for this sign-in only, so
        // signing out undoes it anyway.
        let _ = self.pointer.restore();
    }
}

impl InputInject for WindowsInject {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        let Some((x, y)) = sys::virtual_desktop().normalize(at) else {
            return Err(PlatformError::Os {
                op: "GetSystemMetrics",
                message: "the virtual desktop is empty".into(),
            });
        };
        self.send_pointer(translate::move_to(x, y))
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        self.send_pointer(translate::motion(by))
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.send(&[translate::button(event)]).map(drop)
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        let injections: Vec<Injection> = translate::wheel(wheel).collect();
        self.send(&injections).map(drop)
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        let down = event.press == Press::Down;
        // Windows ignores an injected Ctrl+Alt+Del: the helper's service sends the real one.
        if self.chord.key(event.key, down) == sas::Step::Fire && self.helper.sas().is_ok() {
            return Ok(());
        }
        self.send(&[translate::key(event)]).map(drop)
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.pointer.set_shown(shown)
    }
}
