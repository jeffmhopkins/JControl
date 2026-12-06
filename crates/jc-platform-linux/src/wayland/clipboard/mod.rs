//! [`WaylandClipboard`]: the [`Clipboard`] on GNOME Wayland, through the Clipboard portal on
//! the RemoteDesktop session that [`RemoteDesktopPortal`] starts (ADR-0014).
//!
//! The portal must be asked for the clipboard before the session starts, so
//! [`RemoteDesktopPortal::start`] asks for it, and the user allows it in the same prompt as
//! remote control. [`WaylandClipboard::start`] then takes the session's clipboard; call it
//! before handing the portal to `WaylandInject::connect`.
//!
//! The session's D-Bus traffic runs on a thread of its own, `jc-wayland-clipboard`, with a
//! single-threaded async runtime; [`Clipboard`] calls hand it a command and wait for its
//! answer.
//!
//! - **Changes:** the portal's `SelectionOwnerChanged` names the types the new owner offers.
//!   Each one is reported, except when this session is the owner, which is JControl's own
//!   write: a peer's copy is never sent back to it.
//! - **Reading:** text first, as UTF-8 from the best text type offered, then `image/png`. The
//!   owner writes into a pipe the portal hands over (`SelectionRead`); more than
//!   [`MAX_CONTENT_LEN`] bytes, or no end within [`TRANSFER_TIMEOUT`], fails. While
//!   JControl owns the clipboard, a read answers its own content without the round trip.
//! - **Writing:** `SetSelection` offers text under every text type, or an image as
//!   `image/png`. When an app pastes, the portal's `SelectionTransfer` asks for one type, and
//!   the thread writes the bytes into the pipe from `SelectionWrite`, then reports it with
//!   `SelectionWriteDone`.
//!
//! - **Files** (ADR-0020): copied files go on the clipboard as `x-special/gnome-copied-files`
//!   and `text/uri-list`, the types Files reads, and are read from another app the same way,
//!   GNOME's list first. A clipboard that holds files reads as no text.
//!
//! The portal sends these signals only to the connection that owns the session, and JControl
//! opens one RemoteDesktop session, so every signal the thread receives is for its session.
//!
//! Docs: CRATE-JC-PLATFORM-LINUX#wayland-clipboard

mod mime;
mod pipe;
mod selection;

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ashpd::desktop::{
    Session,
    clipboard::{Clipboard as ClipboardPortal, RequestClipboardOptions, SetSelectionOptions},
    remote_desktop::RemoteDesktop,
};
use futures_util::StreamExt as _;
use jc_core::platform::{Clipboard, ClipboardChanged, ClipboardContent, PlatformError, Sink};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::inject::RemoteDesktopPortal;
use crate::x11::clipboard::files;
use selection::{Held, Read, ReadFiles, Selection};

/// The most clipboard content read from another app, in bytes.
pub const MAX_CONTENT_LEN: usize = 32 * 1024 * 1024;

/// How long one transfer through a portal pipe may take, either way.
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a [`Clipboard`] call waits for the thread: a read may try two types.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);

/// The thread's answer to one command.
type Reply<T> = mpsc::Sender<Result<T, PlatformError>>;

/// What a [`WaylandClipboard`] asks its thread to do.
enum Command {
    Read(Reply<Option<ClipboardContent>>),
    Write(ClipboardContent, Reply<()>),
    ReadFiles(Reply<Option<Vec<PathBuf>>>),
    WriteFiles(Vec<PathBuf>, Reply<()>),
    Watch(Sink<ClipboardChanged>),
}

/// The clipboard of a GNOME Wayland session, text and images, implementing [`Clipboard`]
/// ([module docs](self)).
///
/// Dropping it stops its thread. The clipboard itself lasts as long as the RemoteDesktop
/// session.
#[derive(Debug)]
pub struct WaylandClipboard {
    commands: Option<UnboundedSender<Command>>,
    thread: Option<JoinHandle<()>>,
}

impl WaylandClipboard {
    /// Takes the clipboard of `portal`'s session and starts the clipboard thread.
    ///
    /// # Errors
    /// - [`PlatformError::Unsupported`] when the session has no clipboard: the desktop has no
    ///   Clipboard portal, or the user didn't allow it.
    /// - [`PlatformError::Os`] when the thread could not start or the portal can't be reached.
    pub fn start(portal: &RemoteDesktopPortal) -> Result<Self, PlatformError> {
        let session = portal
            .clipboard_session()
            .ok_or(PlatformError::Unsupported(
                "the remote desktop session has no clipboard",
            ))?;
        let (commands, inbox) = unbounded_channel();
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name(String::from("jc-wayland-clipboard"))
            .spawn(move || serve(&session, inbox, &ready))
            .map_err(|error| PlatformError::Os {
                op: "spawning the clipboard thread",
                message: error.to_string(),
            })?;
        let mut clipboard = Self {
            commands: Some(commands),
            thread: Some(thread),
        };
        if let Err(error) = started.recv().unwrap_or_else(|_| Err(stopped())) {
            clipboard.stop();
            return Err(error);
        }
        Ok(clipboard)
    }

    /// Hands the thread the command `make` builds, and waits for its answer.
    fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> Result<T, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.send(make(reply))?;
        match answer.recv_timeout(ANSWER_TIMEOUT) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(PlatformError::Os {
                op: "the Clipboard portal",
                message: String::from("the clipboard thread did not answer in time"),
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }

    fn send(&self, command: Command) -> Result<(), PlatformError> {
        self.commands
            .as_ref()
            .ok_or_else(stopped)?
            .send(command)
            .map_err(|_| stopped())
    }

    /// Ends the thread: closing the command channel ends its loop.
    fn stop(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            // A panic on the thread has already been reported; there is nothing more to do.
            let _ = thread.join();
        }
    }
}

impl Drop for WaylandClipboard {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Clipboard for WaylandClipboard {
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        self.ask(Command::Read)
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        let content = content.clone();
        self.ask(|reply| Command::Write(content, reply))
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        self.send(Command::Watch(sink))
    }

    fn read_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        self.ask(Command::ReadFiles)
    }

    fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        let paths = paths.to_vec();
        self.ask(|reply| Command::WriteFiles(paths, reply))
    }
}

/// Asks the portal for the clipboard of `session`, which must not have started yet. Returns
/// whether the portal took the request; the session's start then says whether the user
/// allowed it. A desktop without a Clipboard portal still gets remote control.
pub(crate) async fn request(session: &Session<RemoteDesktop>) -> bool {
    match ClipboardPortal::new().await {
        Ok(portal) => portal
            .request(session, RequestClipboardOptions::default())
            .await
            .is_ok(),
        Err(_) => false,
    }
}

/// The clipboard thread: runs [`run`] on a single-threaded runtime.
fn serve(
    session: &Arc<Session<RemoteDesktop>>,
    inbox: UnboundedReceiver<Command>,
    ready: &mpsc::Sender<Result<(), PlatformError>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            // The caller may have gone; then nobody needs the answer.
            let _ = ready.send(Err(PlatformError::Os {
                op: "starting the clipboard runtime",
                message: error.to_string(),
            }));
            return;
        }
    };
    runtime.block_on(run(session, inbox, ready));
}

/// Answers commands and the portal's signals until the command channel closes.
async fn run(
    session: &Arc<Session<RemoteDesktop>>,
    mut inbox: UnboundedReceiver<Command>,
    ready: &mpsc::Sender<Result<(), PlatformError>>,
) {
    let portal = match ClipboardPortal::new().await {
        Ok(portal) => Arc::new(portal),
        Err(error) => return fail(ready, error),
    };
    // The streams borrow `portal`, which outlives them here; tasks get their own `Arc`.
    let owner_changes = match portal
        .receive_selection_owner_changed::<RemoteDesktop>()
        .await
    {
        Ok(stream) => stream,
        Err(error) => return fail(ready, error),
    };
    let transfers = match portal.receive_selection_transfer::<RemoteDesktop>().await {
        Ok(stream) => stream,
        Err(error) => return fail(ready, error),
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    let mut owner_changes = pin!(owner_changes);
    let mut transfers = pin!(transfers);
    let mut selection = Selection::default();
    let mut sink: Option<Sink<ClipboardChanged>> = None;
    loop {
        tokio::select! {
            command = inbox.recv() => match command {
                None => break,
                Some(Command::Watch(new)) => sink = Some(new),
                Some(Command::Write(content, reply)) => {
                    let mimes = mime::offered(&content);
                    let result = set_selection(&portal, session, &mut selection, Held::Content(content), mimes).await;
                    // The caller may have timed out; then nobody needs the answer.
                    let _ = reply.send(result);
                }
                Some(Command::WriteFiles(paths, reply)) => {
                    let result = set_selection(&portal, session, &mut selection, Held::Files(paths), files::OFFERED).await;
                    // The caller may have timed out; then nobody needs the answer.
                    let _ = reply.send(result);
                }
                Some(Command::ReadFiles(reply)) => match selection.read_files() {
                    ReadFiles::Ours(paths) => {
                        let _ = reply.send(Ok(paths));
                    }
                    ReadFiles::None => {
                        let _ = reply.send(Ok(None));
                    }
                    ReadFiles::Ask(mimes) => {
                        tokio::spawn(read_files_from_owner(
                            Arc::clone(&portal),
                            Arc::clone(session),
                            mimes,
                            reply,
                        ));
                    }
                },
                Some(Command::Read(reply)) => match selection.read() {
                    Read::Ours(content) => {
                        let _ = reply.send(Ok(Some(content)));
                    }
                    Read::Ask(mimes) => {
                        tokio::spawn(read_from_owner(
                            Arc::clone(&portal),
                            Arc::clone(session),
                            mimes,
                            reply,
                        ));
                    }
                },
            },
            Some((_, change)) = owner_changes.next() => {
                if selection.owner_changed(change.session_is_owner(), change.mime_types())
                    && let Some(sink) = &sink
                {
                    sink.push(ClipboardChanged);
                }
            },
            Some((_, mime, serial)) = transfers.next() => {
                tokio::spawn(answer_transfer(
                    Arc::clone(&portal),
                    Arc::clone(session),
                    serial,
                    selection.transfer(&mime),
                ));
            },
        }
    }
}

/// Puts `held` on the clipboard under `mimes`.
async fn set_selection(
    portal: &ClipboardPortal,
    session: &Session<RemoteDesktop>,
    selection: &mut Selection,
    held: Held,
    mimes: &[&str],
) -> Result<(), PlatformError> {
    // Kept first: an app may paste as soon as the selection is set.
    selection.wrote(held);
    let result = portal
        .set_selection(
            session,
            SetSelectionOptions::default().set_mime_types(mimes),
        )
        .await
        .map_err(portal_error("setting the clipboard"));
    if result.is_err() {
        selection.write_failed();
    }
    result
}

/// Reads the copied files from the clipboard's owner, trying each file list of `mimes` in
/// turn until one names files, as X11 does.
async fn read_files_from_owner(
    portal: Arc<ClipboardPortal>,
    session: Arc<Session<RemoteDesktop>>,
    mimes: Vec<String>,
    reply: Reply<Option<Vec<PathBuf>>>,
) {
    let mut answer = Ok(None);
    for mime in mimes {
        answer = read_file_list(&portal, &session, &mime).await;
        if matches!(&answer, Ok(Some(paths)) if !paths.is_empty()) {
            break;
        }
    }
    // The caller may have timed out; then nobody needs the answer.
    let _ = reply.send(answer);
}

/// Reads one file list, `mime`, from the clipboard's owner.
async fn read_file_list(
    portal: &ClipboardPortal,
    session: &Session<RemoteDesktop>,
    mime: &str,
) -> Result<Option<Vec<PathBuf>>, PlatformError> {
    let fd: OwnedFd = portal
        .selection_read(session, mime)
        .await
        .map_err(portal_error("reading the clipboard"))?
        .into();
    let bytes =
        tokio::task::spawn_blocking(move || pipe::read_all(fd, MAX_CONTENT_LEN, TRANSFER_TIMEOUT))
            .await
            .map_err(|error| PlatformError::Os {
                op: "reading the clipboard",
                message: error.to_string(),
            })?
            .map_err(|error| io_error("reading the clipboard", &error))?;
    Ok(files::parse(mime, &bytes))
}

/// Tells the caller of [`WaylandClipboard::start`] that the portal can't be reached.
fn fail(ready: &mpsc::Sender<Result<(), PlatformError>>, error: ashpd::Error) {
    // The caller may have gone; then nobody needs the answer.
    let _ = ready.send(Err(portal_error("connecting to the Clipboard portal")(
        error,
    )));
}

/// Reads the clipboard from its owner, trying each of `mimes` in turn until one decodes.
async fn read_from_owner(
    portal: Arc<ClipboardPortal>,
    session: Arc<Session<RemoteDesktop>>,
    mimes: Vec<String>,
    reply: Reply<Option<ClipboardContent>>,
) {
    let mut failed = None;
    let mut answer = Ok(None);
    for mime in mimes {
        let fd: OwnedFd = match portal.selection_read(&*session, &mime).await {
            Ok(fd) => fd.into(),
            Err(error) => {
                failed = Some(portal_error("reading the clipboard")(error));
                continue;
            }
        };
        let bytes = tokio::task::spawn_blocking(move || {
            pipe::read_all(fd, MAX_CONTENT_LEN, TRANSFER_TIMEOUT)
        })
        .await;
        match bytes {
            Ok(Ok(bytes)) => {
                failed = None;
                if let Some(content) = mime::decode(&mime, bytes) {
                    answer = Ok(Some(content));
                    break;
                }
            }
            Ok(Err(error)) => {
                answer = Err(io_error("reading the clipboard", &error));
                break;
            }
            Err(error) => {
                answer = Err(PlatformError::Os {
                    op: "reading the clipboard",
                    message: error.to_string(),
                });
                break;
            }
        }
    }
    // When no type could even be asked for, say why rather than "empty".
    if let (Ok(None), Some(error)) = (&answer, failed) {
        answer = Err(error);
    }
    // The caller may have timed out; then nobody needs the answer.
    let _ = reply.send(answer);
}

/// Answers an app that pastes what JControl put on the clipboard: writes `bytes` into the
/// portal's pipe for `serial`, or refuses when there is nothing to give for the type asked.
async fn answer_transfer(
    portal: Arc<ClipboardPortal>,
    session: Arc<Session<RemoteDesktop>>,
    serial: u32,
    bytes: Option<Vec<u8>>,
) {
    let mut written = false;
    if let Some(bytes) = bytes
        && let Ok(fd) = portal.selection_write(&*session, serial).await
    {
        let fd: OwnedFd = fd.into();
        written =
            tokio::task::spawn_blocking(move || pipe::write_all(fd, &bytes, TRANSFER_TIMEOUT))
                .await
                .is_ok_and(|result| result.is_ok());
    }
    // A failure here leaves the pasting app with nothing, which it already has.
    let _ = portal
        .selection_write_done(&*session, serial, written)
        .await;
}

fn portal_error(op: &'static str) -> impl Fn(ashpd::Error) -> PlatformError {
    move |error| match error {
        ashpd::Error::PortalNotFound(_) => {
            PlatformError::Unsupported("this desktop has no Clipboard portal")
        }
        error => PlatformError::Os {
            op,
            message: error.to_string(),
        },
    }
}

fn io_error(op: &'static str, error: &std::io::Error) -> PlatformError {
    PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

fn stopped() -> PlatformError {
    PlatformError::Os {
        op: "the Clipboard portal",
        message: String::from("the clipboard thread has stopped"),
    }
}
