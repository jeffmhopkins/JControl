//! [`MessageThread`]: an OS thread running a Win32 message loop, which low-level hooks and
//! windows need, stopped and joined on drop.

use std::sync::mpsc;
use std::thread::JoinHandle;

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP,
};

/// Posted to the thread to run its wake handler.
const WAKE: u32 = WM_APP;
/// Posted to the thread to end its loop.
const QUIT: u32 = WM_APP + 1;

/// An OS error from the last Win32 call on this thread.
pub(crate) fn os_error(op: &'static str) -> PlatformError {
    // SAFETY: GetLastError only reads this thread's last-error value.
    let code = unsafe { GetLastError() };
    PlatformError::Os {
        op,
        message: format!("Win32 error {code}"),
    }
}

/// While alive, this thread works in physical pixels, whatever the process's DPI awareness,
/// so positions and monitor sizes match the desktop's real pixels on every monitor. Dropping
/// it puts back what the thread had.
pub(crate) struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    /// Switches this thread to physical pixels.
    pub(crate) fn new() -> Self {
        // SAFETY: this changes only this thread's DPI awareness; a system without per-monitor
        // awareness refuses it with a null return, which `Drop` then skips.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is the context the system returned for this thread, and a
            // value of this type never leaves the thread that made it (it is not `Send`).
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// A thread running a message loop until stopped.
///
/// `setup` runs first on the thread, in physical pixels; what it returns lives until the
/// loop ends and is then dropped on that thread, so hooks and windows it owns are released
/// there. Each [`MessageThread::wake`] runs `on_wake` on the thread. If the thread dies
/// another way, Windows itself removes its hooks and destroys its windows.
#[derive(Debug)]
pub(crate) struct MessageThread {
    id: u32,
    handle: Option<JoinHandle<()>>,
}

impl MessageThread {
    /// Starts the thread, and returns once `setup` has run on it.
    ///
    /// # Errors
    /// What `setup` returned, or [`PlatformError::Os`] when the thread couldn't start.
    pub(crate) fn spawn<T, S, W>(
        name: &str,
        setup: S,
        mut on_wake: W,
    ) -> Result<Self, PlatformError>
    where
        T: 'static,
        S: FnOnce() -> Result<T, PlatformError> + Send + 'static,
        W: FnMut(&mut T) + Send + 'static,
    {
        let (ready, started) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _pixels = PhysicalPixels::new();
                let mut msg = MSG::default();
                // SAFETY: `msg` is a valid MSG to write into. Peeking creates this thread's
                // message queue, so a message posted once `ready` is sent is not lost.
                unsafe { PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE) };
                // SAFETY: GetCurrentThreadId has no preconditions.
                let id = unsafe { GetCurrentThreadId() };
                let mut state = match setup() {
                    Ok(state) => state,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                if ready.send(Ok(id)).is_err() {
                    return;
                }
                loop {
                    // SAFETY: `msg` is a valid MSG to write into; a null window takes every
                    // message for this thread.
                    let got = unsafe { GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) };
                    // 0 is WM_QUIT and -1 an error: either way, the loop ends.
                    if got == 0 || got == -1 {
                        break;
                    }
                    match (msg.hwnd.is_null(), msg.message) {
                        (true, WAKE) => on_wake(&mut state),
                        (true, QUIT) => break,
                        _ => {
                            // SAFETY: `msg` came from GetMessageW on this thread.
                            unsafe { DispatchMessageW(&raw const msg) };
                        }
                    }
                }
                drop(state);
            })
            .map_err(|error| PlatformError::Os {
                op: "spawn thread",
                message: error.to_string(),
            })?;
        let id = match started.recv() {
            Ok(Ok(id)) => id,
            Ok(Err(error)) => {
                let _ = handle.join();
                return Err(error);
            }
            Err(_) => {
                let _ = handle.join();
                return Err(PlatformError::Os {
                    op: "start thread",
                    message: String::from("the thread ended before it was ready"),
                });
            }
        };
        Ok(Self {
            id,
            handle: Some(handle),
        })
    }

    /// Runs the thread's wake handler soon, without waiting for it.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the thread is gone.
    pub(crate) fn wake(&self) -> Result<(), PlatformError> {
        self.post(WAKE)
    }

    fn post(&self, message: u32) -> Result<(), PlatformError> {
        // SAFETY: posting a message with no pointers in it to a thread id is always sound;
        // a thread that is gone makes the call fail.
        if unsafe { PostThreadMessageW(self.id, message, 0, 0) } == 0 {
            return Err(os_error("PostThreadMessageW"));
        }
        Ok(())
    }

    /// Ends the loop and waits for the thread to finish. Stopping twice does nothing.
    pub(crate) fn stop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // A failed post means the thread already ended, which join then sees.
            let _ = self.post(QUIT);
            let _ = handle.join();
        }
    }
}

impl Drop for MessageThread {
    fn drop(&mut self) {
        self.stop();
    }
}
