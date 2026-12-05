//! Playing a peer's input into this PC with `SendInput`: absolute moves across the whole
//! virtual desktop, relative moves, buttons, the wheel, and keys by scan code. While a peer
//! is in control, [`pointer`] keeps the pointer on screen even on a PC with no mouse.
//!
//! The binary must be per-monitor DPI aware (its manifest), so the virtual desktop's
//! rectangle and `jc_core::msg`'s positions are both in physical pixels. Windows drops injected
//! input aimed at a window of a more privileged process (UIPI) without saying so, and refuses
//! it on the secure desktop, which reports as [`PlatformError::Denied`].

mod desktop;
mod pointer;
mod record;
mod sys;
mod translate;

use jc_core::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Wheel};
use jc_core::platform::{InputInject, PlatformError};

use pointer::PointerKeeper;
use translate::Injection;

/// [`InputInject`] on Windows.
///
/// Wrap it in [`jc_core::platform::HeldInput`] so keys and buttons are released when
/// control leaves (R-INPUT-001). Dropping it puts back any Mouse Keys setting it changed to
/// keep the pointer shown.
#[derive(Debug)]
pub struct WindowsInject {
    pointer: PointerKeeper<sys::Win32Pointer>,
}

impl WindowsInject {
    /// An injector that isn't keeping the pointer shown yet. If an earlier run died while
    /// it had Mouse Keys on, this puts the user's settings back.
    #[must_use]
    pub fn new() -> Self {
        let mut pointer = PointerKeeper::new(sys::Win32Pointer);
        // Nowhere to report a failure from here; the record stays, so the next start tries
        // again, and signing out undoes the change anyway.
        let _ = pointer.recover();
        Self { pointer }
    }

    /// Sends a pointer move, then makes sure the pointer can be seen.
    fn send_pointer(&mut self, injection: Injection) -> Result<(), PlatformError> {
        sys::send(&[injection])?;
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
        sys::send(&[translate::button(event)])
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        let injections: Vec<Injection> = translate::wheel(wheel).collect();
        sys::send(&injections)
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        sys::send(&[translate::key(event)])
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.pointer.set_shown(shown)
    }
}
