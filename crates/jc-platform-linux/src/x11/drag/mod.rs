//! [`X11DragDrop`]: the [`DragDrop`] on X11, as an XDND drop target.
//!
//! X11 has no call that names the files an XDND drag carries, except to be its drop target.
//! So when `jc-core` asks, as the pointer leaves with a button held:
//!
//! 1. With no owner of `XdndSelection`, no drag is under way, and the answer is at once.
//! 2. Otherwise an input-only, XDND-aware window of [`WINDOW_SIZE`] pixels goes up under the
//!    pointer, and the pointer is warped a pixel and back, so the drag's source looks again
//!    at what is under it. A drag under way there enters the window: if its types include
//!    `text/uri-list`, the window asks for it and reads the files; it answers each position
//!    that it would accept nothing. If no drag enters within [`LOOK_WAIT`], there is none,
//!    and the window comes down again.
//!
//! Ending the drag taps Escape through XTest, which cancels it at its source; capture leaves
//! XTest keys out, so the tap isn't sent to a peer. Until the drag leaves the window, the
//! window stays under the pointer, so if the release comes first, the drop lands on it and
//! drops nothing. It comes down once the drag leaves it or drops on it, or after
//! [`SHOW_AT_MOST`].
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#x11-drag

#[cfg(test)]
mod tests;
mod uri;

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use jc_core::platform::{DragDrop, PlatformError};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
    EventMask, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, PropMode, Property, SelectionNotifyEvent,
    StackMode, Window, WindowClass,
};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::clipboard::transfer::{ReadError, Reading};
use super::input::thread::EventThread;
use super::input::{open, os_error, require};

/// How long a drag under the pointer has to enter the drop window before there counts as
/// being none. Only spent when the pointer leaves with a button held while some app owns
/// `XdndSelection`.
pub const LOOK_WAIT: Duration = Duration::from_millis(150);

/// How long reading the files of a drag that entered may take.
pub const READ_WAIT: Duration = Duration::from_millis(500);

/// How long the drop window stays up at most, if no drag ends on it.
pub const SHOW_AT_MOST: Duration = Duration::from_secs(2);

/// The drop window's side, in pixels: big enough that a pointer pushing at the edge stays on
/// it.
pub const WINDOW_SIZE: u16 = 64;

/// The XDND version the drop window speaks.
const XDND_VERSION: u32 = 5;

/// The X key code of Escape: evdev's `KEY_ESC` (1) plus 8.
const ESCAPE_KEYCODE: u8 = 9;

/// The most `text/uri-list` read from a drag, in bytes.
const MAX_LIST_LEN: usize = 4 * 1024 * 1024;

/// The name of the drag reader's event thread.
const THREAD_NAME: &str = "jc-x11-drag";

x11rb::atom_manager! {
    /// The atoms of the XDND protocol, and the drop window's own property.
    pub(crate) Atoms: AtomsCookie {
        XdndAware,
        XdndEnter,
        XdndPosition,
        XdndStatus,
        XdndLeave,
        XdndDrop,
        XdndFinished,
        XdndSelection,
        XdndTypeList,
        INCR,
        URI_LIST: b"text/uri-list",
        JC_DRAG: b"_JCONTROL_DRAG",
    }
}

/// File drags on X11, implementing [`DragDrop`]. See the [module docs](self).
///
/// Dropping it stops its thread and closes its connection, which destroys its window.
#[derive(Debug)]
pub struct X11DragDrop {
    shared: Arc<Shared>,
    thread: Option<EventThread>,
    /// Whether the last look found a drag of files, which [`DragDrop::end_drag`] ends.
    found: bool,
}

/// What the event thread and the [`DragDrop`] calls share.
#[derive(Debug)]
struct Shared {
    conn: Arc<RustConnection>,
    root: Window,
    window: Window,
    atoms: Atoms,
    seen: Mutex<Seen>,
    /// Signalled when a drag enters or its files are read.
    changed: Condvar,
}

/// What the drop window has seen since the last look began.
#[derive(Debug, Default)]
struct Seen {
    /// Counts the looks; a look's timer hides only its own window.
    look: u64,
    /// The source window of the drag that entered.
    source: Option<Window>,
    /// Whether that drag offers `text/uri-list`.
    uri_list: bool,
    /// The read of its `text/uri-list`, once asked for.
    reading: Option<Reading>,
}

impl Seen {
    /// The files read, once the read is over: none when it failed.
    fn files(&self) -> Option<Vec<PathBuf>> {
        match &self.reading {
            Some(Reading::Done(Ok(Some(list)))) => Some(uri::files(list)),
            Some(Reading::Done(_)) => Some(Vec::new()),
            _ => None,
        }
    }
}

impl X11DragDrop {
    /// Connects to the X server `display`, or to `$DISPLAY` when `None`, checks that it has
    /// XTest, and starts the drag reader's thread with its drop window.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] without XTest, or [`PlatformError::Os`] when the X
    /// server can't be reached or the window or thread could not be made.
    pub fn connect(display: Option<&str>) -> Result<Self, PlatformError> {
        let (conn, root) = open(display)?;
        require(&conn, xtest::X11_EXTENSION_NAME, "XTest")?;
        let atoms = Atoms::new(&conn)
            .map_err(os_error("XInternAtoms"))?
            .reply()
            .map_err(os_error("XInternAtoms"))?;
        let window = conn.generate_id().map_err(os_error("XAllocID"))?;
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            WINDOW_SIZE,
            WINDOW_SIZE,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(os_error("XCreateWindow"))?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atoms.XdndAware,
            AtomEnum::ATOM,
            &[XDND_VERSION],
        )
        .map_err(os_error("XChangeProperty"))?;
        conn.flush().map_err(os_error("XFlush"))?;

        let conn = Arc::new(conn);
        let shared = Arc::new(Shared {
            conn: Arc::clone(&conn),
            root,
            window,
            atoms,
            seen: Mutex::new(Seen::default()),
            changed: Condvar::new(),
        });
        let on_thread = Arc::clone(&shared);
        let thread = EventThread::spawn(&conn, root, THREAD_NAME, move |_, event| {
            on_thread.on_event(&event);
        })?;
        Ok(Self {
            shared,
            thread: Some(thread),
            found: false,
        })
    }
}

impl Drop for X11DragDrop {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            thread.stop();
        }
        // Closing the connection would do this too; this only makes it immediate.
        let _ = self.shared.conn.destroy_window(self.shared.window);
        let _ = self.shared.conn.flush();
    }
}

impl DragDrop for X11DragDrop {
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        let files = Shared::look(&self.shared)?;
        self.found = files.is_some();
        Ok(files)
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        if !std::mem::take(&mut self.found) {
            return Ok(());
        }
        let conn = &*self.shared.conn;
        for type_ in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            conn.xtest_fake_input(type_, ESCAPE_KEYCODE, CURRENT_TIME, NONE, 0, 0, 0)
                .map_err(os_error("XTestFakeKeyEvent"))?;
        }
        conn.flush().map_err(os_error("XFlush"))
    }
}

impl Shared {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds the files of the drag under the pointer, if any. See the [module docs](self).
    fn look(this: &Arc<Self>) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        let owner = this
            .conn
            .get_selection_owner(this.atoms.XdndSelection)
            .map_err(os_error("XGetSelectionOwner"))?
            .reply()
            .map_err(os_error("XGetSelectionOwner"))?
            .owner;
        if owner == NONE {
            return Ok(None);
        }
        let pointer = this
            .conn
            .query_pointer(this.root)
            .map_err(os_error("XQueryPointer"))?
            .reply()
            .map_err(os_error("XQueryPointer"))?;
        let look = {
            let mut seen = this.seen();
            *seen = Seen {
                look: seen.look.wrapping_add(1),
                ..Seen::default()
            };
            seen.look
        };
        this.show_around(pointer.root_x, pointer.root_y)?;
        Self::hide_later(Arc::downgrade(this), look);

        let entered = Instant::now() + LOOK_WAIT;
        let mut seen = this.wait_until(this.seen(), entered, |seen| seen.source.is_some());
        if seen.source.is_none() {
            drop(seen);
            this.hide();
            return Ok(None);
        }
        let files = if seen.uri_list {
            let read = Instant::now() + READ_WAIT;
            seen = this.wait_until(seen, read, |seen| seen.files().is_some());
            seen.files().filter(|files| !files.is_empty())
        } else {
            None
        };
        drop(seen);
        // A drag of no files goes on as before, so it must not drop on the window.
        if files.is_none() {
            this.hide();
        }
        Ok(files)
    }

    /// Waits on `seen` until `done` holds or `deadline` passes.
    fn wait_until<'a>(
        &self,
        mut seen: MutexGuard<'a, Seen>,
        deadline: Instant,
        done: impl Fn(&Seen) -> bool,
    ) -> MutexGuard<'a, Seen> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if done(&seen) || left.is_zero() {
                return seen;
            }
            seen = self
                .changed
                .wait_timeout(seen, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Puts the drop window on top, centred on the pointer at `x`, `y`, then warps the
    /// pointer a pixel and back, so a drag's source looks again at what is under it.
    fn show_around(&self, x: i16, y: i16) -> Result<(), PlatformError> {
        let half = i32::from(WINDOW_SIZE / 2);
        self.conn
            .configure_window(
                self.window,
                &ConfigureWindowAux::new()
                    .x(i32::from(x) - half)
                    .y(i32::from(y) - half)
                    .stack_mode(StackMode::ABOVE),
            )
            .map_err(os_error("XConfigureWindow"))?;
        self.conn
            .map_window(self.window)
            .map_err(os_error("XMapWindow"))?;
        let nudge = if x > 0 { x - 1 } else { x + 1 };
        for to in [nudge, x] {
            self.conn
                .warp_pointer(NONE, self.root, 0, 0, 0, 0, to, y)
                .map_err(os_error("XWarpPointer"))?;
        }
        self.conn.flush().map_err(os_error("XFlush"))
    }

    fn hide(&self) {
        let _ = self.conn.unmap_window(self.window);
        let _ = self.conn.flush();
    }

    /// Hides the window of look `look` after [`SHOW_AT_MOST`], unless another look began.
    fn hide_later(shared: Weak<Self>, look: u64) {
        let timer = std::thread::Builder::new()
            .name(String::from("jc-x11-drag-timer"))
            .spawn(move || {
                std::thread::sleep(SHOW_AT_MOST);
                if let Some(shared) = shared.upgrade()
                    && shared.seen().look == look
                {
                    shared.hide();
                }
            });
        // Without the timer, the window still comes down when the drag leaves or drops.
        drop(timer);
    }

    /// Runs on the drag reader's thread for each event.
    fn on_event(&self, event: &Event) {
        match event {
            Event::ClientMessage(message) if message.window == self.window => {
                self.on_message(message);
            }
            Event::SelectionNotify(notify) if notify.requestor == self.window => {
                self.notified(notify);
            }
            Event::PropertyNotify(change)
                if change.window == self.window
                    && change.atom == self.atoms.JC_DRAG
                    && change.state == Property::NEW_VALUE =>
            {
                if matches!(self.seen().reading, Some(Reading::Incr(_))) {
                    let chunk = self.take_property();
                    if let Some(reading) = &mut self.seen().reading {
                        match chunk {
                            Ok((_, bytes)) => reading.chunk(&bytes, MAX_LIST_LEN),
                            Err(error) => reading.failed(error),
                        }
                    }
                    self.changed.notify_all();
                }
            }
            _ => {}
        }
    }

    fn on_message(&self, message: &ClientMessageEvent) {
        let atoms = &self.atoms;
        let data = message.data.as_data32();
        let source = data[0];
        if message.type_ == atoms.XdndEnter {
            let types = if data[1] & 1 == 1 {
                self.type_list(source)
            } else {
                data[2..].to_vec()
            };
            let mut seen = self.seen();
            seen.source = Some(source);
            seen.uri_list = types.contains(&atoms.URI_LIST);
            drop(seen);
            self.changed.notify_all();
        } else if message.type_ == atoms.XdndPosition {
            // Accept nothing, and ask for every position: the drop lands nowhere.
            self.send(source, atoms.XdndStatus, [self.window, 0b10, 0, 0, NONE]);
            let mut seen = self.seen();
            if seen.source == Some(source) && seen.uri_list && seen.reading.is_none() {
                seen.reading = Some(Reading::Waiting);
                drop(seen);
                let time = data[3];
                let _ = self.conn.convert_selection(
                    self.window,
                    atoms.XdndSelection,
                    atoms.URI_LIST,
                    atoms.JC_DRAG,
                    time,
                );
            }
            let _ = self.conn.flush();
        } else if message.type_ == atoms.XdndDrop {
            self.send(source, atoms.XdndFinished, [self.window, 0, NONE, 0, 0]);
            self.hide();
        } else if message.type_ == atoms.XdndLeave {
            self.hide();
        }
    }

    /// The types a source with more than three lists in its `XdndTypeList`.
    fn type_list(&self, source: Window) -> Vec<Atom> {
        self.conn
            .get_property(
                false,
                source,
                self.atoms.XdndTypeList,
                AtomEnum::ATOM,
                0,
                1024,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    /// Sends the XDND message `type_` to the drag's source.
    fn send(&self, source: Window, type_: Atom, data: [u32; 5]) {
        let message = ClientMessageEvent::new(32, source, type_, data);
        // A source that has gone needs no answer.
        let _ = self
            .conn
            .send_event(false, source, EventMask::NO_EVENT, message);
        let _ = self.conn.flush();
    }

    /// The source answered the request for its `text/uri-list`.
    fn notified(&self, notify: &SelectionNotifyEvent) {
        if notify.selection != self.atoms.XdndSelection
            || !matches!(self.seen().reading, Some(Reading::Waiting))
        {
            return;
        }
        let value = if notify.property == NONE {
            Ok(None)
        } else {
            self.take_property().map(Some)
        };
        if let Some(reading) = &mut self.seen().reading {
            match value {
                Ok(value) => reading.notified(value, MAX_LIST_LEN),
                Err(error) => reading.failed(error),
            }
        }
        self.changed.notify_all();
    }

    /// Reads and deletes the drop window's property: whether its type is `INCR`, and its
    /// bytes.
    fn take_property(&self) -> Result<(bool, Vec<u8>), ReadError> {
        let longs = u32::try_from(MAX_LIST_LEN / 4 + 1).unwrap_or(u32::MAX);
        let reply = self
            .conn
            .get_property(
                true,
                self.window,
                self.atoms.JC_DRAG,
                AtomEnum::ANY,
                0,
                longs,
            )
            .map_err(|_| ReadError::Lost)?
            .reply()
            .map_err(|_| ReadError::Lost)?;
        if reply.bytes_after > 0 {
            return Err(ReadError::TooLarge);
        }
        Ok((reply.type_ == self.atoms.INCR, reply.value))
    }
}
