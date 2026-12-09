//! [`WindowsCapture`]: the local mouse and keyboard, through low-level hooks.
//!
//! The hooks run on their own thread with its message loop ([`thread::MessageThread`]). A
//! hook decides where each event goes ([`route::Router`]) from state only that thread
//! touches, hands what it reports to the [`Sink`], and returns: it never waits on a lock, the
//! network or the disk (R-INPUT-002). Other threads change that state by sending a
//! [`Command`] and waking the thread.
//!
//! **Hiding the pointer.** While swallowing, the pointer is parked at the centre of the
//! primary monitor. To hide it, a 1-by-1 pixel, nearly transparent, topmost window owned by
//! the hook thread sits under it and sets no cursor: on the park while swallowing, and
//! otherwise where the pointer stands, for a pointer a peer's left behind. A parked pointer
//! is always hidden, and never drawn on the park. Windows draws a moved pointer with the
//! cursor it had until the window under it answers `WM_SETCURSOR`, so parking first hides
//! the pointer where it stands, with a second such window, and waits, for a few
//! milliseconds at most, until Windows reports it hidden (`GetCursorInfo`); only then does
//! it move onto the park's window, hidden all the way. That wait takes only the windows'
//! own messages, and the hooks still run during it. Coming back, the pointer leaves the
//! park before its window hides. Nothing system-wide is changed, so the pointer can never
//! be left hidden:
//! - it shows again as soon as it is anywhere but on that pixel, so anything that moves it
//!   (the pointer coming back, a hook Windows timed out, a touch screen) shows it;
//! - the window is hidden on return, and destroyed on [`InputCapture::stop`], on drop, and
//!   by Windows itself when the thread or the process ends, a crash included.

mod hooks;
mod route;
pub(crate) mod thread;

use std::sync::mpsc;

use jc_core::platform::{CapturedEvent, InputCapture, PlatformError, Sink};

use self::thread::MessageThread;

/// A change for the hook thread.
#[derive(Debug)]
enum Command {
    /// Hand events to this sink from now on.
    Sink(Sink<CapturedEvent>),
    /// Swallow input, or stop swallowing.
    Swallow(bool),
    /// Hide the pointer, or show it.
    Hide(bool),
}

/// The running hook thread, and how to reach it.
#[derive(Debug)]
struct Running {
    commands: mpsc::Sender<Command>,
    thread: MessageThread,
}

impl Running {
    fn send(&self, command: Command) -> Result<(), PlatformError> {
        self.commands
            .send(command)
            .map_err(|_| PlatformError::NotRunning)?;
        self.thread.wake()
    }
}

/// [`InputCapture`] on Windows: low-level mouse and keyboard hooks.
///
/// Dropping it stops capture, as [`InputCapture::stop`] does.
#[derive(Debug, Default)]
pub struct WindowsCapture {
    running: Option<Running>,
}

impl WindowsCapture {
    /// A capture that is not started yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn running(&self) -> Result<&Running, PlatformError> {
        self.running.as_ref().ok_or(PlatformError::NotRunning)
    }
}

impl InputCapture for WindowsCapture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        if let Some(running) = &self.running {
            return running.send(Command::Sink(sink));
        }
        let (commands, receiver) = mpsc::channel();
        let thread = MessageThread::spawn(
            "jc-capture",
            move || hooks::Installed::new(sink),
            move |installed: &mut hooks::Installed| {
                for command in receiver.try_iter() {
                    installed.apply(command);
                }
            },
        )?;
        self.running = Some(Running { commands, thread });
        Ok(())
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        self.running()?.send(Command::Swallow(swallow))
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        self.running()?.send(Command::Hide(hidden))
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        // Dropping the thread ends its loop and joins it; the loop's state, dropped on that
        // thread, shows the pointer, puts it back and removes the hooks.
        if let Some(mut running) = self.running.take() {
            running.thread.stop();
        }
        Ok(())
    }
}

impl Drop for WindowsCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
