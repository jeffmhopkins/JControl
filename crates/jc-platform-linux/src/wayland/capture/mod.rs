//! [`InputCapture`] on GNOME Wayland: the InputCapture portal (`ashpd`) puts pointer barriers
//! on the desktop's outside edges and libei (`reis`) carries the captured events
//! ([ADR-0014](../../../../../docs/adr/0014-architecture.md)).
//!
//! The portal session and the libei connection run on a thread of their own, with a
//! single-threaded async runtime. The trait's calls hand that thread a command and return at
//! once, apart from [`InputCapture::start`], which waits for the session, and so for the
//! user's answer to the portal's prompt the first time. Events reach the runtime through the
//! [`Sink`], which never waits (R-INPUT-002).
//!
//! How capture, swallowing and the pointer's visibility work together on GNOME is in
//! [`state`]: the pointer is hidden only while a capture is kept for a pointer on another PC,
//! and the compositor shows it again by itself if JControl exits or crashes.

pub mod barriers;
pub mod keys;
mod portal;
pub mod state;
pub mod translate;

use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use jc_core::platform::{CapturedEvent, InputCapture, PlatformError, Sink};

pub use barriers::{Edge, Side};

/// How long [`PortalCapture::stop`] and [`PortalCapture::set_crossing_edges`] wait for the
/// capture thread.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// A command for the capture thread.
enum Command {
    /// One of the trait's calls, for the state machine.
    Input(state::Input),
    /// A new sink for the events.
    Sink(Sink<CapturedEvent>),
    /// Barriers only on these edges, or on every outside edge for `None`.
    Edges(Option<Vec<Edge>>, mpsc::Sender<Result<(), PlatformError>>),
    /// Release any capture, close the session and end the thread.
    Stop(mpsc::Sender<()>),
}

/// [`InputCapture`] through the InputCapture portal and libei ([module docs](self)).
#[derive(Debug, Default)]
pub struct PortalCapture {
    running: Option<Running>,
}

#[derive(Debug)]
struct Running {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    thread: JoinHandle<()>,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input(input) => write!(f, "Input({input:?})"),
            Self::Sink(_) => f.write_str("Sink"),
            Self::Edges(edges, _) => write!(f, "Edges({edges:?})"),
            Self::Stop(_) => f.write_str("Stop"),
        }
    }
}

impl PortalCapture {
    /// A capture not yet started.
    #[must_use]
    pub const fn new() -> Self {
        Self { running: None }
    }

    fn send(&self, command: Command) -> Result<(), PlatformError> {
        let running = self.running.as_ref().ok_or(PlatformError::NotRunning)?;
        running
            .commands
            .send(command)
            .map_err(|_| PlatformError::NotRunning)
    }

    /// Puts barriers only on these stretches of the desktop's outside edges, in desktop
    /// coordinates: where the pointer crosses to another PC. `None` puts them back on every
    /// outside edge, as at start. Pushing against an edge without a barrier does nothing, so
    /// only a crossing edge ever takes input away.
    ///
    /// # Errors
    /// [`PlatformError::NotRunning`] before [`InputCapture::start`], or
    /// [`PlatformError::Os`] when the portal refused the barriers.
    pub fn set_crossing_edges(&mut self, edges: Option<Vec<Edge>>) -> Result<(), PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.send(Command::Edges(edges, reply))?;
        answer
            .recv_timeout(ANSWER_TIMEOUT)
            .map_err(|_| PlatformError::NotRunning)?
    }
}

impl InputCapture for PortalCapture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        if let Some(running) = &self.running {
            if !running.thread.is_finished() {
                return self.send(Command::Sink(sink));
            }
            self.running = None;
        }
        let (commands, receiver) = tokio::sync::mpsc::unbounded_channel();
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name(String::from("jc-wayland-capture"))
            .spawn(move || portal::serve(sink, receiver, &ready))
            .map_err(|e| PlatformError::Os {
                op: "spawn capture thread",
                message: e.to_string(),
            })?;
        // No timeout: the first start waits for the user to answer the portal's prompt.
        let result = started.recv().unwrap_or_else(|_| {
            Err(PlatformError::Os {
                op: "InputCapture",
                message: String::from("the capture thread ended while starting"),
            })
        });
        if result.is_ok() {
            self.running = Some(Running { commands, thread });
        }
        result
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        self.send(Command::Input(state::Input::Swallow(swallow)))
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        self.send(Command::Input(state::Input::Hide(hidden)))
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        let Some(running) = self.running.take() else {
            return Ok(());
        };
        let (reply, answer) = mpsc::channel();
        if running.commands.send(Command::Stop(reply)).is_ok() {
            // The thread has gone already if this fails; the session closed with it.
            let _ = answer.recv_timeout(ANSWER_TIMEOUT);
        }
        Ok(())
    }
}

impl Drop for PortalCapture {
    fn drop(&mut self) {
        // Stopping never fails; it shows the pointer and gives input back.
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_before_start_say_it_is_not_running() {
        let mut capture = PortalCapture::new();
        assert_eq!(capture.set_swallow(true), Err(PlatformError::NotRunning));
        assert_eq!(
            capture.set_pointer_hidden(true),
            Err(PlatformError::NotRunning)
        );
        assert_eq!(
            capture.set_crossing_edges(None),
            Err(PlatformError::NotRunning)
        );
        assert_eq!(capture.stop(), Ok(()));
    }
}
