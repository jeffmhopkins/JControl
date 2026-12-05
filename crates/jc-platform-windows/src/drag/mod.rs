//! [`WindowsDragDrop`]: the [`DragDrop`] on Windows.
//!
//! Windows gives no way to ask which files an OLE drag carries, except to be its drop target.
//! So when `jc-core` asks, as the pointer leaves with a button held, the `jc-drag` thread
//! shows a small, nearly transparent, topmost window under the pointer, with a drop target
//! registered on it. A drag under way there enters it: the target reads the drag's files
//! (`CF_HDROP`) and answers that it would accept nothing. If no drag enters within
//! [`LOOK_WAIT`], there is none, and the window hides again.
//!
//! Ending the drag taps Escape, which cancels it. Until the drag leaves the window, the window
//! stays under the pointer, so if the release comes first, the drop lands on it and drops
//! nothing. It hides once the drag leaves it or drops on it, or after [`SHOW_AT_MOST`].

mod target;
#[cfg(test)]
mod tests;
mod win32;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use jc_core::platform::{DragDrop, PlatformError};

use crate::capture::thread::MessageThread;
use target::{Registered, Seen};
use win32::{DropWindow, Ole};

/// How long a drag under the pointer has to enter the drop window before there counts as
/// being none. Only spent when the pointer leaves with a button held.
pub const LOOK_WAIT: Duration = Duration::from_millis(150);

/// How long the drop window stays up at most, if no drag ends on it.
pub const SHOW_AT_MOST: Duration = Duration::from_secs(2);

/// The drop window's side, in pixels: big enough that a pointer pushing at the edge stays on
/// it.
const WINDOW_SIZE: i32 = 64;

/// The thread's answer to a look.
type Files = Result<Option<Vec<PathBuf>>, PlatformError>;

/// What a [`WindowsDragDrop`] asks its thread to do.
enum Request {
    /// Find the files of the drag under the pointer, if any.
    Look(Sender<Files>),
}

/// The thread's own state, which lives and dies on it. Fields drop in order: the target is
/// revoked before its window is destroyed, and OLE ends last.
struct State {
    _target: Registered,
    window: DropWindow,
    seen: Rc<RefCell<Seen>>,
    requests: Receiver<Request>,
    _ole: Ole,
}

impl State {
    fn new(requests: Receiver<Request>) -> Result<Self, PlatformError> {
        let ole = Ole::new()?;
        let window = DropWindow::new()?;
        let seen = Rc::new(RefCell::new(Seen::default()));
        let target = Registered::new(window.handle(), Rc::clone(&seen))?;
        Ok(Self {
            _target: target,
            window,
            seen,
            requests,
            _ole: ole,
        })
    }

    fn serve(&mut self) {
        while let Ok(request) = self.requests.try_recv() {
            match request {
                Request::Look(reply) => {
                    let _ = reply.send(self.look());
                }
            }
        }
    }

    /// Puts the drop window under the pointer and waits for a drag to enter it.
    fn look(&self) -> Files {
        self.seen.borrow_mut().reset();
        let at = win32::cursor()?;
        let show_ms = u32::try_from(SHOW_AT_MOST.as_millis()).unwrap_or(u32::MAX);
        self.window.show_around(at, WINDOW_SIZE, show_ms);
        let seen = Rc::clone(&self.seen);
        win32::pump_until(Instant::now() + LOOK_WAIT, || {
            seen.try_borrow().is_ok_and(|s| s.entered > 0)
        });
        let seen = self.seen.borrow();
        if seen.entered == 0 {
            // No drag here. One that did enter keeps the window until it leaves it.
            self.window.hide();
        }
        Ok(seen.files.clone())
    }
}

/// File drags on Windows, implementing [`DragDrop`]. See the [module docs](self).
///
/// Dropping it stops its thread, which revokes the drop target and destroys its window.
pub struct WindowsDragDrop {
    requests: Sender<Request>,
    thread: MessageThread,
    /// Whether the last look found a drag of files, which [`DragDrop::end_drag`] ends.
    found: bool,
}

impl core::fmt::Debug for WindowsDragDrop {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WindowsDragDrop")
            .field("found", &self.found)
            .finish_non_exhaustive()
    }
}

impl WindowsDragDrop {
    /// Starts the `jc-drag` thread, with OLE, its drop window and its drop target.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the thread, OLE, the window or the drop target could not be
    /// set up.
    pub fn new() -> Result<Self, PlatformError> {
        let (requests, inbox) = mpsc::channel();
        let thread = MessageThread::spawn("jc-drag", move || State::new(inbox), State::serve)?;
        Ok(Self {
            requests,
            thread,
            found: false,
        })
    }
}

impl DragDrop for WindowsDragDrop {
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.requests
            .send(Request::Look(reply))
            .map_err(|_| stopped())?;
        self.thread.wake()?;
        // The look takes LOOK_WAIT; a thread that never answers is treated as stopped.
        let files = answer
            .recv_timeout(LOOK_WAIT + Duration::from_secs(1))
            .unwrap_or_else(|_| Err(stopped()))?;
        self.found = files.is_some();
        Ok(files)
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        if !std::mem::take(&mut self.found) {
            return Ok(());
        }
        // Tapped on the caller's thread, before it returns, so the Escape is queued ahead of
        // the release the crossing sends next.
        win32::tap_escape()
    }
}

/// The error for a drag thread that has ended.
fn stopped() -> PlatformError {
    PlatformError::Os {
        op: "the drag thread",
        message: String::from("it has stopped"),
    }
}
