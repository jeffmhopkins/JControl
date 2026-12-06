//! [`X11Clipboard`]: the [`Clipboard`] on X11, through the `CLIPBOARD` selection.
//!
//! The clipboard opens its own connection to the X server and a small input-only window of
//! its own, which owns the selection while JControl's write is on it and receives what other
//! apps send. Events go to the `jc-x11-clipboard` thread; a [`Clipboard`] call sends its
//! requests on the same connection and waits for that thread to hand over the answer.
//!
//! - **Changes:** XFixes reports each new owner of `CLIPBOARD`. Each one is reported as a
//!   [`ClipboardChanged`], except when the owner is JControl's own window, so a peer's copy is
//!   never sent back to it, or when the clipboard became empty.
//! - **Reading:** asks the owner for `TARGETS`, then for the best text target it offers
//!   (`UTF8_STRING`, `text/plain;charset=utf-8`, `text/plain`, `STRING`, `TEXT`), else
//!   `image/png`, only when the bytes start with the PNG signature. An owner that doesn't
//!   answer `TARGETS` is asked for `UTF8_STRING`, then `STRING`. `STRING` is ISO Latin-1, the
//!   rest UTF-8. A value sent in `INCR` chunks is gathered; more than [`MAX_CONTENT_LEN`]
//!   bytes, or no end within [`TRANSFER_TIMEOUT`], fails. While JControl owns the clipboard,
//!   a read answers its own content without the round trip.
//! - **Writing:** takes the selection with a timestamp from the X server, and answers each
//!   paste: `TARGETS`, `TIMESTAMP`, and text under every text target above, or an image as
//!   `image/png`. An answer too large for one request goes in `INCR` chunks. Another app
//!   taking the selection ends JControl's ownership.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#x11-clipboard

pub(crate) mod files;
mod targets;
pub(crate) mod transfer;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jc_core::platform::{Clipboard, ClipboardChanged, ClipboardContent, PlatformError, Sink};
use x11rb::connection::{Connection, RequestConnection as _};
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{self, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    PropMode, Property, PropertyNotifyEvent, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
    SelectionRequestEvent, Timestamp, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::input::thread::EventThread;
use super::input::{open, os_error, require};
use targets::Target;
use transfer::{ReadError, Reading, Sending};

/// The most clipboard content read from another app, in bytes.
pub const MAX_CONTENT_LEN: usize = 32 * 1024 * 1024;

/// How long one transfer may take, either way.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the X server may take to hand back a timestamp.
const TIMESTAMP_TIMEOUT: Duration = Duration::from_secs(1);

/// The largest `INCR` chunk JControl sends, in bytes.
const MAX_CHUNK: usize = 1024 * 1024;

/// The XFixes version asked for: 1.0 has `SelectSelectionInput`.
const XFIXES_VERSION: (u32, u32) = (1, 0);

/// The name of the clipboard's event thread.
const THREAD_NAME: &str = "jc-x11-clipboard";

x11rb::atom_manager! {
    /// The atoms the clipboard uses.
    pub(crate) Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        TIMESTAMP,
        INCR,
        UTF8_STRING,
        TEXT,
        TEXT_PLAIN_UTF8: b"text/plain;charset=utf-8",
        TEXT_PLAIN: b"text/plain",
        IMAGE_PNG: b"image/png",
        URI_LIST: b"text/uri-list",
        GNOME_COPIED_FILES: b"x-special/gnome-copied-files",
        JC_SELECTION: b"_JCONTROL_SELECTION",
        JC_TIME: b"_JCONTROL_TIME",
    }
}

impl Atoms {
    fn of(&self, target: Target) -> Atom {
        match target {
            Target::Utf8String => self.UTF8_STRING,
            Target::TextPlainUtf8 => self.TEXT_PLAIN_UTF8,
            Target::TextPlain => self.TEXT_PLAIN,
            Target::String => AtomEnum::STRING.into(),
            Target::Text => self.TEXT,
            Target::Png => self.IMAGE_PNG,
        }
    }

    fn target(&self, atom: Atom) -> Option<Target> {
        targets::TEXT
            .into_iter()
            .chain([Target::Png])
            .find(|&target| self.of(target) == atom)
    }
}

/// The clipboard of an X server, text and images, implementing [`Clipboard`]
/// ([module docs](self)).
///
/// Dropping it stops its thread and closes its connection, which gives up the selection.
#[derive(Debug)]
pub struct X11Clipboard {
    shared: Arc<Shared>,
    thread: Option<EventThread>,
}

/// What the event thread and the [`Clipboard`] calls share.
#[derive(Debug)]
struct Shared {
    conn: Arc<RustConnection>,
    window: Window,
    atoms: Atoms,
    /// The largest property JControl writes at once.
    chunk: usize,
    state: Mutex<State>,
    /// Signalled when a read moves on or a timestamp arrives.
    changed: Condvar,
}

/// What JControl put on the clipboard: text or an image, or copied files (ADR-0020).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Held {
    Content(ClipboardContent),
    Files(Vec<PathBuf>),
}

/// JControl's write, while its window owns the selection.
#[derive(Debug, Clone)]
struct Owned {
    held: Held,
    time: Timestamp,
}

/// An answer going out in `INCR` chunks.
#[derive(Debug)]
struct Outgoing {
    sending: Sending,
    type_: Atom,
    started: Instant,
}

#[derive(Debug, Default)]
struct State {
    owned: Option<Owned>,
    sink: Option<Sink<ClipboardChanged>>,
    /// The read under way, and the target it asked for.
    reading: Option<(Atom, Reading)>,
    /// Answers going out in chunks, by requestor window and property.
    sending: HashMap<(Window, Atom), Outgoing>,
    /// The last timestamp the X server handed back, and how many it has.
    time: (u64, Timestamp),
}

impl X11Clipboard {
    /// Connects to the X server `display`, or to `$DISPLAY` when `None`, checks that it has
    /// XFixes, and starts the clipboard's thread.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] without XFixes, or [`PlatformError::Os`] when the X
    /// server can't be reached or the thread could not start.
    pub fn connect(display: Option<&str>) -> Result<Self, PlatformError> {
        let (conn, root) = open(display)?;
        require(&conn, xfixes::X11_EXTENSION_NAME, "XFixes")?;
        xfixes::ConnectionExt::xfixes_query_version(&conn, XFIXES_VERSION.0, XFIXES_VERSION.1)
            .map_err(os_error("XFixesQueryVersion"))?
            .reply()
            .map_err(os_error("XFixesQueryVersion"))?;
        let atoms = Atoms::new(&conn)
            .map_err(os_error("XInternAtoms"))?
            .reply()
            .map_err(os_error("XInternAtoms"))?;
        let window = conn.generate_id().map_err(os_error("XAllocID"))?;
        conn.create_window(
            0,
            window,
            root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(os_error("XCreateWindow"))?;
        xfixes::ConnectionExt::xfixes_select_selection_input(
            &conn,
            window,
            atoms.CLIPBOARD,
            SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )
        .map_err(os_error("XFixesSelectSelectionInput"))?;
        conn.flush().map_err(os_error("XFlush"))?;

        let chunk = (conn.maximum_request_bytes() / 4).clamp(4096, MAX_CHUNK);
        let conn = Arc::new(conn);
        let shared = Arc::new(Shared {
            conn: Arc::clone(&conn),
            window,
            atoms,
            chunk,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        });
        let on_thread = Arc::clone(&shared);
        let thread = EventThread::spawn(&conn, root, THREAD_NAME, move |_, event| {
            on_thread.on_event(&event);
        })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }
}

impl Drop for X11Clipboard {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            thread.stop();
        }
        // Closing the connection would do this too; this only makes it immediate.
        let _ = self.shared.conn.destroy_window(self.shared.window);
        let _ = self.shared.conn.flush();
    }
}

impl Clipboard for X11Clipboard {
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        self.shared.read()
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        self.shared.write(Held::Content(content.clone()))
    }

    fn read_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        self.shared.read_files()
    }

    fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        self.shared.write(Held::Files(paths.to_vec()))
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        self.shared.state().sink = Some(sink);
        Ok(())
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self) -> Result<Option<ClipboardContent>, PlatformError> {
        if let Some(owned) = &self.state().owned {
            return Ok(match &owned.held {
                Held::Content(content) => Some(content.clone()),
                Held::Files(_) => None,
            });
        }
        let owner = self
            .conn
            .get_selection_owner(self.atoms.CLIPBOARD)
            .map_err(os_error("XGetSelectionOwner"))?
            .reply()
            .map_err(os_error("XGetSelectionOwner"))?
            .owner;
        if owner == NONE {
            return Ok(None);
        }
        let offers = self.convert(self.atoms.TARGETS)?.map(|bytes| {
            bytes
                .chunks_exact(4)
                .filter_map(|atom| {
                    let atom = Atom::from_ne_bytes(atom.try_into().ok()?);
                    self.atoms.target(atom)
                })
                .collect::<Vec<_>>()
        });
        for target in targets::to_read(offers.as_deref()) {
            if let Some(bytes) = self.convert(self.atoms.of(target))?
                && let Some(content) = targets::decode(target, bytes)
            {
                return Ok(Some(content));
            }
        }
        Ok(None)
    }

    /// The files the clipboard holds: GNOME's copied-files list when the owner offers it,
    /// else its `text/uri-list`; `None` when it offers neither.
    fn read_files(&self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        if let Some(owned) = &self.state().owned {
            return Ok(match &owned.held {
                Held::Files(paths) => Some(paths.clone()),
                Held::Content(_) => None,
            });
        }
        let owner = self
            .conn
            .get_selection_owner(self.atoms.CLIPBOARD)
            .map_err(os_error("XGetSelectionOwner"))?
            .reply()
            .map_err(os_error("XGetSelectionOwner"))?
            .owner;
        if owner == NONE {
            return Ok(None);
        }
        let Some(offers) = self.convert(self.atoms.TARGETS)? else {
            return Ok(None);
        };
        let offers: Vec<Atom> = offers
            .chunks_exact(4)
            .filter_map(|atom| Some(Atom::from_ne_bytes(atom.try_into().ok()?)))
            .collect();
        for (atom, mime) in [
            (self.atoms.GNOME_COPIED_FILES, files::GNOME_COPIED_FILES),
            (self.atoms.URI_LIST, files::URI_LIST),
        ] {
            if offers.contains(&atom)
                && let Some(bytes) = self.convert(atom)?
                && let Some(paths) = files::parse(mime, &bytes)
            {
                return Ok(Some(paths));
            }
        }
        Ok(None)
    }

    /// Asks the selection's owner for `target` and waits for its bytes, or `None` when it
    /// refused.
    fn convert(&self, target: Atom) -> Result<Option<Vec<u8>>, PlatformError> {
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        self.state().reading = Some((target, Reading::Waiting));
        self.conn
            .convert_selection(
                self.window,
                self.atoms.CLIPBOARD,
                target,
                self.atoms.JC_SELECTION,
                CURRENT_TIME,
            )
            .map_err(os_error("XConvertSelection"))?;
        self.conn.flush().map_err(os_error("XFlush"))?;
        let mut state = self.state();
        loop {
            if let Some((_, Reading::Done(_))) = &state.reading
                && let Some((_, Reading::Done(result))) = state.reading.take()
            {
                return result.map_err(|error| match error {
                    ReadError::TooLarge => PlatformError::Os {
                        op: "reading the clipboard",
                        message: format!("the copy is over {MAX_CONTENT_LEN} bytes"),
                    },
                    ReadError::Lost => PlatformError::Os {
                        op: "reading the clipboard",
                        message: String::from("the copy's property could not be read"),
                    },
                });
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.reading = None;
                return Err(PlatformError::Os {
                    op: "reading the clipboard",
                    message: String::from("the app that copied did not answer in time"),
                });
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn write(&self, held: Held) -> Result<(), PlatformError> {
        let time = self.timestamp()?;
        self.state().owned = Some(Owned { held, time });
        let owner = self
            .conn
            .set_selection_owner(self.window, self.atoms.CLIPBOARD, time)
            .map_err(os_error("XSetSelectionOwner"))
            .and_then(|_| {
                self.conn
                    .get_selection_owner(self.atoms.CLIPBOARD)
                    .map_err(os_error("XGetSelectionOwner"))
            })
            .and_then(|cookie| cookie.reply().map_err(os_error("XGetSelectionOwner")));
        match owner {
            Ok(reply) if reply.owner == self.window => Ok(()),
            Ok(_) => {
                self.state().owned = None;
                Err(PlatformError::Os {
                    op: "XSetSelectionOwner",
                    message: String::from("another app took the clipboard first"),
                })
            }
            Err(error) => {
                self.state().owned = None;
                Err(error)
            }
        }
    }

    /// A timestamp from the X server, for taking the selection (ICCCM §2.1): appends nothing
    /// to a property of JControl's window and waits for the change to come back.
    fn timestamp(&self) -> Result<Timestamp, PlatformError> {
        let deadline = Instant::now() + TIMESTAMP_TIMEOUT;
        let seen = self.state().time.0;
        self.conn
            .change_property8(
                PropMode::APPEND,
                self.window,
                self.atoms.JC_TIME,
                AtomEnum::STRING,
                &[],
            )
            .map_err(os_error("XChangeProperty"))?;
        self.conn.flush().map_err(os_error("XFlush"))?;
        let mut state = self.state();
        loop {
            if state.time.0 != seen {
                return Ok(state.time.1);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(PlatformError::Os {
                    op: "XChangeProperty",
                    message: String::from("the X server sent no timestamp"),
                });
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Runs on the clipboard's thread for each event.
    fn on_event(&self, event: &Event) {
        match event {
            Event::XfixesSelectionNotify(notify)
                if notify.selection == self.atoms.CLIPBOARD
                    && notify.owner != self.window
                    && notify.owner != NONE =>
            {
                if let Some(sink) = &self.state().sink {
                    sink.push(ClipboardChanged);
                }
            }
            Event::SelectionClear(clear) if clear.selection == self.atoms.CLIPBOARD => {
                self.state().owned = None;
            }
            Event::SelectionRequest(request) => self.answer(request),
            Event::SelectionNotify(notify) if notify.requestor == self.window => {
                self.notified(notify);
            }
            Event::PropertyNotify(change) => self.property_changed(change),
            _ => {}
        }
    }

    /// The owner answered the read under way.
    fn notified(&self, notify: &SelectionNotifyEvent) {
        let wanted = matches!(
            &self.state().reading,
            Some((target, Reading::Waiting)) if *target == notify.target
        );
        if !wanted {
            return;
        }
        let value = if notify.property == NONE {
            Ok(None)
        } else {
            self.take_property(notify.property).map(Some)
        };
        let mut state = self.state();
        if let Some((_, reading)) = &mut state.reading {
            match value {
                Ok(value) => reading.notified(value, MAX_CONTENT_LEN),
                Err(error) => reading.failed(error),
            }
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Reads and deletes the property `property` of JControl's window: whether its type is
    /// `INCR`, and its bytes.
    fn take_property(&self, property: Atom) -> Result<(bool, Vec<u8>), ReadError> {
        let longs = u32::try_from(MAX_CONTENT_LEN / 4 + 1).unwrap_or(u32::MAX);
        let reply = self
            .conn
            .get_property(true, self.window, property, AtomEnum::ANY, 0, longs)
            .map_err(|_| ReadError::Lost)?
            .reply()
            .map_err(|_| ReadError::Lost)?;
        if reply.bytes_after > 0 {
            return Err(ReadError::TooLarge);
        }
        Ok((reply.type_ == self.atoms.INCR, reply.value))
    }

    fn property_changed(&self, change: &PropertyNotifyEvent) {
        if change.window == self.window {
            if change.atom == self.atoms.JC_TIME {
                let mut state = self.state();
                state.time = (state.time.0.wrapping_add(1), change.time);
                drop(state);
                self.changed.notify_all();
            } else if change.atom == self.atoms.JC_SELECTION
                && change.state == Property::NEW_VALUE
                && matches!(&self.state().reading, Some((_, Reading::Incr(_))))
            {
                let chunk = self.take_property(change.atom);
                let mut state = self.state();
                if let Some((_, reading)) = &mut state.reading {
                    match chunk {
                        Ok((_, bytes)) => reading.chunk(&bytes, MAX_CONTENT_LEN),
                        Err(error) => reading.failed(error),
                    }
                }
                drop(state);
                self.changed.notify_all();
            }
            return;
        }
        if change.state == Property::DELETE {
            self.send_next_chunk(change.window, change.atom);
        }
    }

    /// The app pasting deleted the property: writes the next `INCR` chunk into it.
    fn send_next_chunk(&self, requestor: Window, property: Atom) {
        let mut state = self.state();
        let Some(outgoing) = state.sending.get_mut(&(requestor, property)) else {
            return;
        };
        let type_ = outgoing.type_;
        if let Some(chunk) = outgoing.sending.next_chunk() {
            let _ =
                self.conn
                    .change_property8(PropMode::REPLACE, requestor, property, type_, chunk);
        } else {
            state.sending.remove(&(requestor, property));
            if !state.sending.keys().any(|(window, _)| *window == requestor) {
                let _ = self.conn.change_window_attributes(
                    requestor,
                    &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
                );
            }
        }
        drop(state);
        let _ = self.conn.flush();
    }

    /// Answers an app's paste: converts JControl's write to the target asked for, then tells
    /// the app, naming no property when it can't.
    fn answer(&self, request: &SelectionRequestEvent) {
        // An obsolete client names no property; ICCCM says to use the target's name.
        let property = if request.property == NONE {
            request.target
        } else {
            request.property
        };
        let converted = self.convert_for(request, property);
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: if converted { property } else { NONE },
        };
        // An app that has gone needs no answer.
        let _ = self
            .conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, notify);
        let _ = self.conn.flush();
    }

    /// Writes JControl's write, as `request` asks, into the requestor's `property`. Returns
    /// whether it did.
    fn convert_for(&self, request: &SelectionRequestEvent, property: Atom) -> bool {
        if request.selection != self.atoms.CLIPBOARD {
            return false;
        }
        let mut state = self.state();
        let Some(owned) = &state.owned else {
            return false;
        };
        // A request from before JControl took the selection is for the previous owner.
        if request.time != CURRENT_TIME && request.time < owned.time {
            return false;
        }
        let requestor = request.requestor;
        let atoms = &self.atoms;
        if request.target == atoms.TARGETS {
            let mut list = vec![atoms.TARGETS, atoms.TIMESTAMP];
            match &owned.held {
                Held::Content(content) => list.extend(
                    targets::offered(content)
                        .iter()
                        .map(|&target| atoms.of(target)),
                ),
                Held::Files(_) => list.extend([atoms.GNOME_COPIED_FILES, atoms.URI_LIST]),
            }
            return self
                .conn
                .change_property32(
                    PropMode::REPLACE,
                    requestor,
                    property,
                    AtomEnum::ATOM,
                    &list,
                )
                .is_ok();
        }
        if request.target == atoms.TIMESTAMP {
            return self
                .conn
                .change_property32(
                    PropMode::REPLACE,
                    requestor,
                    property,
                    AtomEnum::INTEGER,
                    &[owned.time],
                )
                .is_ok();
        }
        let (bytes, type_) = match &owned.held {
            Held::Content(content) => {
                let Some(target) = atoms.target(request.target) else {
                    return false;
                };
                let Some(bytes) = targets::encode(content, target) else {
                    return false;
                };
                // `TEXT` lets the owner pick the encoding.
                let type_ = if target == Target::Text {
                    atoms.UTF8_STRING
                } else {
                    request.target
                };
                (bytes, type_)
            }
            Held::Files(paths) => {
                let mime = if request.target == atoms.GNOME_COPIED_FILES {
                    files::GNOME_COPIED_FILES
                } else if request.target == atoms.URI_LIST {
                    files::URI_LIST
                } else {
                    return false;
                };
                let Some(bytes) = files::bytes_for(paths, mime) else {
                    return false;
                };
                (bytes, request.target)
            }
        };
        if bytes.len() <= self.chunk {
            return self
                .conn
                .change_property8(PropMode::REPLACE, requestor, property, type_, &bytes)
                .is_ok();
        }
        // Too large for one request: send it in INCR chunks, each once the app deletes the
        // property. Answers the apps never took are dropped once stale.
        state
            .sending
            .retain(|_, outgoing| outgoing.started.elapsed() < TRANSFER_TIMEOUT);
        let sending = Sending::new(bytes, self.chunk);
        let len = u32::try_from(sending.len()).unwrap_or(u32::MAX);
        let started = self
            .conn
            .change_window_attributes(
                requestor,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .and_then(|_| {
                self.conn.change_property32(
                    PropMode::REPLACE,
                    requestor,
                    property,
                    atoms.INCR,
                    &[len],
                )
            })
            .is_ok();
        if started {
            state.sending.insert(
                (requestor, property),
                Outgoing {
                    sending,
                    type_,
                    started: Instant::now(),
                },
            );
        }
        started
    }
}

#[cfg(test)]
pub(crate) mod tests;
