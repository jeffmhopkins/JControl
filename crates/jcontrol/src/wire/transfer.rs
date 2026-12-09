//! The transfer wiring (M4-4): files dragged off a crossing edge travel to the PC they drop
//! on, files a peer sends land here, and the Transfers page and the tray ring show them all.
//!
//! - **Dragging.** [`OffRuntime`] wraps this OS's [`DragDrop`] for the input forwarding, which
//!   runs `jc-core`'s [`FileDrag`](jc_core::drag::FileDrag) beside the crossing. A look at the
//!   drag can block for a while (on Windows up to `LOOK_WAIT`, 150 ms), so it runs with
//!   [`tokio::task::block_in_place`]: the forwarding waits for it, as it must, while the
//!   sessions move to the runtime's other worker.
//! - **Sending.** Files the forwarding drops on a peer go to it with
//!   [`send_dropped`], one stream each, on its session's connection.
//! - **Receiving.** While a session is open, its connection's transfer streams are accepted,
//!   and each file lands in the landing folder with no prompt (docs/design/gui-decisions.md,
//!   decision 5): the one the user chose, or else `Downloads/JControl`
//!   ([`Landing::in_downloads`]). Only a paired PC has a session, and `jc-net`
//!   refuses a stream from any other (R-NET-003).
//! - **Showing.** Every transfer, sent or received, is one row on the Transfers page, which
//!   is handed the whole list ([`Shown`]) when one starts or ends, and every
//!   [`PROGRESS_EVERY`] while any runs. Cancel stops it on both PCs; Retry sends a cancelled
//!   or failed file again; Show in folder opens its folder.
//! - **Agents** (ADR-0019). [`TransferWire::for_agents`] hands the agent wiring a way to
//!   send a file for `send_file` once the target accepted it: as a dragged file goes, one
//!   row on the page, or, when this PC is the target, copied into its own landing folder.
//!   The agent hears where it landed once it has, or why it didn't.
//! - **Copied files** (ADR-0020). [`TransferWire::for_clipboard`] hands the clipboard
//!   wiring a way to send a copy's files, each a row as a dragged file is, and hears of
//!   every file a peer sent once it has landed or failed, so the clipboard can put the
//!   landed files of a copy on this PC's clipboard. A newer copy for the same peer cancels
//!   the rows of the one before still running, and pausing the clipboard cancels them all.
//! - **Changing the folder.** Change opens the OS's own folder picker (M7-7): the common
//!   item dialog on Windows, the desktop portal's on Linux, the open panel on macOS. The folder picked is
//!   saved in the settings, and every transfer that starts after it lands there; one already
//!   running finishes where it began.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jc_core::drag::{Dropped, OpenTransfer, send_dropped};
use jc_core::platform::{DragDrop, PlatformError};
use jc_core::session::{Event, Peers};
use jc_core::settings::{Fingerprint, checked_landing};
use jc_net::transport::Connection;
use jc_transfer::{
    Failure, IncomingTransfer, Landing, Progress, Refusal, TransferControl, TransferError,
    safe_name,
};
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::{JoinHandle, JoinSet};

use crate::ui::pages::transfers::{Direction, TransferAction, TransferState, TransferView};

/// How often the page hears the progress while a transfer runs: often enough for the bar and
/// the speed to move smoothly, rarely enough that a 10 GB file costs the window nothing.
pub(crate) const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// How long a peer's new stream may take to say what file it carries.
const OFFER_WAIT: Duration = Duration::from_secs(10);

/// How many ended transfers stay on the page; older ones leave it first.
pub(crate) const MAX_ENDED: usize = 100;

/// How long stopping waits for the running transfers to tell their peers they were
/// cancelled.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// A [`DragDrop`] whose calls may block the thread, run so they don't hold up the runtime's
/// other tasks: on a multi-threaded runtime, with [`tokio::task::block_in_place`], which hands
/// this worker's other tasks to another one while the call runs on this thread. Anywhere
/// else, as a plain call. Ending a drag stays on the calling thread, so the Escape it taps on
/// Windows is queued ahead of the release the crossing injects next.
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only Windows, X11 and macOS have a drag reader; other desktops cross without files"
    )
)]
#[derive(Debug)]
pub(crate) struct OffRuntime<D>(pub D);

impl<D: DragDrop> DragDrop for OffRuntime<D> {
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        blocking(|| self.0.dragged_files())
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        blocking(|| self.0.end_drag())
    }
}

/// Runs `call`, which may block, without stalling the runtime it is called on.
#[cfg_attr(
    not(any(windows, target_os = "linux", target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only Windows, X11 and macOS have a drag reader; other desktops cross without files"
    )
)]
fn blocking<T>(call: impl FnOnce() -> T) -> T {
    match Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(call)
        }
        _ => call(),
    }
}

/// This OS's drag reader for the input forwarding, or `None` where the desktop can't see a
/// drag's files: then the pointer crosses without them. Windows, X11 and macOS (the drag
/// pasteboard, M10-11) have one; GNOME Wayland doesn't (M5-4).
pub(crate) fn drag_os() -> Option<Box<dyn DragDrop>> {
    #[cfg(windows)]
    {
        match jc_platform_windows::WindowsDragDrop::new() {
            Ok(drag) => Some(Box::new(OffRuntime(drag))),
            Err(e) => {
                eprintln!("jcontrol: file drag is off: {e}");
                None
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // GNOME Wayland can't show a drag's files (M5-4), so only X11 has a reader (M6-3).
        if crate::platform::Session::current() != crate::platform::Session::X11 {
            return None;
        }
        match crate::wire::x11::drag() {
            Ok(drag) => Some(Box::new(OffRuntime(drag))),
            Err(e) => {
                eprintln!("jcontrol: file drag is off: {e}");
                None
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        match jc_platform_macos::MacDragDrop::new() {
            Ok(drag) => Some(Box::new(OffRuntime(drag))),
            Err(e) => {
                eprintln!("jcontrol: file drag is off: {e}");
                None
            }
        }
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// A peer's transfer streams, as its session's connection gives them.
pub(crate) trait TransferPeer: OpenTransfer {
    /// Waits for the peer to open a transfer stream: its receiving half, then its sending
    /// half. Fails once the connection has ended.
    fn accept(
        &self,
    ) -> impl Future<Output = Result<(Self::Read, Self::Write), TransferError>> + Send;
}

impl TransferPeer for Connection {
    async fn accept(&self) -> Result<(Self::Read, Self::Write), TransferError> {
        let transfer = self
            .accept_transfer()
            .await
            .map_err(|e| TransferError::Stream(io::Error::other(e)))?;
        Ok((transfer.recv, transfer.send))
    }
}

/// Who the transfers go to and come from: the open sessions, and the paired PCs' names.
pub(crate) trait Sessions: Clone + Send + Sync + 'static {
    /// One peer's streams.
    type Peer: TransferPeer;

    /// The open session with `peer`, if there is one.
    fn session(&self, peer: &Fingerprint) -> Option<Self::Peer>;

    /// The name `peer` gave itself, for the page.
    fn name(&self, peer: &Fingerprint) -> String;

    /// The landing folder the user chose, if they chose one.
    fn landing_folder(&self) -> Option<PathBuf>;

    /// Keeps `folder` as the landing folder, for this run and the next.
    ///
    /// # Errors
    /// Why it couldn't be saved, for the log.
    fn save_landing_folder(&self, folder: PathBuf) -> Result<(), String>;
}

impl Sessions for Peers {
    type Peer = Connection;

    fn session(&self, peer: &Fingerprint) -> Option<Connection> {
        self.connection(peer)
    }

    fn name(&self, peer: &Fingerprint) -> String {
        self.store()
            .paired_pc(peer)
            .map_or_else(|| String::from("A paired PC"), |pc| pc.name)
    }

    fn landing_folder(&self) -> Option<PathBuf> {
        self.store().landing_folder()
    }

    fn save_landing_folder(&self, folder: PathBuf) -> Result<(), String> {
        self.store()
            .set_landing_folder(folder)
            .map_err(|e| e.to_string())
    }
}

/// Asks the user for a folder, starting in the one given, and waits for the answer: `None`
/// when they cancel. It blocks, so the wire runs it on a thread of its own ([`Task::pick_folder`]).
pub(crate) type Picker = Arc<dyn Fn(Option<PathBuf>) -> Option<PathBuf> + Send + Sync>;

/// The folder picker's title.
const PICKER_TITLE: &str = "Choose where received files land";

/// Where the picker opens: `from`, or the nearest folder above it that exists, since the
/// landing folder is only made when the first file arrives.
fn opens_in(from: Option<&Path>) -> Option<&Path> {
    from.and_then(|from| from.ancestors().find(|a| a.is_dir()))
}

/// The OS's own folder picker, with no window to stay in front of: the common item dialog on
/// Windows, the desktop portal's FileChooser on Linux (or `zenity` where there is no portal).
/// The wire falls back to it when a Change folder press comes without a [`FolderPick`].
fn pick_folder_os(from: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title(PICKER_TITLE);
    if let Some(dir) = opens_in(from.as_deref()) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder()
}

/// The picker's answer, still to come.
type Answer = Pin<Box<dyn Future<Output = Option<PathBuf>> + Send>>;

/// A folder picker the window made, parented to it (M7-11), handed to the wire to open and
/// await. Nothing shows until the wire awaits it, so one the wire drops (a second press while
/// a picker is open) never opens. Clones share the one picker; it compares equal only to
/// itself.
#[derive(Clone)]
pub(crate) struct FolderPick(Arc<Mutex<Option<Answer>>>);

impl FolderPick {
    /// A picker whose answer is `answer`.
    pub(crate) fn new(answer: impl Future<Output = Option<PathBuf>> + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Some(Box::pin(answer)))))
    }

    /// The OS's own folder picker in front of `parent`, the JControl window, so on Windows it
    /// can't open behind it; it opens in `from` as [`pick_folder_os`] does. Call it on the UI
    /// thread, which owns the window: the dialog itself runs on a thread of its own once the
    /// wire awaits it, so quitting never waits for it.
    pub(crate) fn over(parent: &eframe::Frame, from: Option<PathBuf>) -> Self {
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(PICKER_TITLE)
            .set_parent(parent);
        if let Some(dir) = opens_in(from.as_deref()) {
            dialog = dialog.set_directory(dir);
        }
        let picked = dialog.pick_folder();
        Self::new(async move { picked.await.map(|folder| folder.path().to_path_buf()) })
    }

    /// The answer, for the one caller that awaits it.
    fn take(&self) -> Option<Answer> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl std::fmt::Debug for FolderPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FolderPick")
    }
}

impl PartialEq for FolderPick {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for FolderPick {}

/// Where the page's list goes: the landing folder, as the page spells it, and every
/// transfer, newest first.
pub(crate) trait Shown: Send + 'static {
    /// Shows `transfers`, replacing the last list.
    fn show(&mut self, folder: String, transfers: Vec<TransferView>);
}

impl<F: FnMut(String, Vec<TransferView>) + Send + 'static> Shown for F {
    fn show(&mut self, folder: String, transfers: Vec<TransferView>) {
        self(folder, transfers);
    }
}

/// What the wire's task is told.
#[derive(Debug)]
enum Note {
    Connected(Fingerprint),
    Disconnected(Fingerprint),
    Dropped(Dropped),
    Action(TransferAction),
    /// An agent's file for a peer: send it, and say how it ended.
    AgentSend {
        to: Fingerprint,
        path: PathBuf,
        done: tokio::sync::oneshot::Sender<AgentSent>,
    },
    /// An agent's file for this PC: copy it into the landing folder.
    AgentLand {
        path: PathBuf,
        done: tokio::sync::oneshot::Sender<AgentSent>,
    },
    /// The clipboard wiring hears of each received file from now on.
    ClipboardHook(Hook),
    /// A copy's files for a peer: send them, cancelling the copy before still running.
    ClipboardSend {
        to: Fingerprint,
        files: Vec<PathBuf>,
    },
    /// Cancel the copied files still being sent, to every peer.
    ClipboardCancel,
    /// Cancel the files still arriving of peers' copies a newer copy replaced, each by its
    /// sender, offered name and length.
    ClipboardCancelIncoming(Vec<(Fingerprint, String, u64)>),
}

/// What hears of each received file, for the clipboard.
struct Hook(Box<dyn FnMut(Received) + Send>);

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

/// A file a peer sent, once it has landed or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Received {
    /// The PC that sent it.
    pub(crate) from: Fingerprint,
    /// The name it offered, as the sender's clipboard listed it.
    pub(crate) name: String,
    /// Its length in bytes.
    pub(crate) len: u64,
    /// Where it landed, or `None` if it didn't.
    pub(crate) landed: Option<PathBuf>,
}

/// Sends copied files for the clipboard wiring ([module docs](self)).
#[derive(Debug, Clone)]
pub(crate) struct ClipboardFiles {
    notes: UnboundedSender<Note>,
}

impl ClipboardFiles {
    /// Sends a copy's `files` to `to`, each a row on the page, after cancelling the files of
    /// the copy before to `to` still running.
    pub(crate) fn send(&self, to: Fingerprint, files: Vec<PathBuf>) {
        // A stopped wire has nothing left to send.
        let _ = self.notes.send(Note::ClipboardSend { to, files });
    }

    /// Cancels every copied file still being sent.
    pub(crate) fn cancel_all(&self) {
        let _ = self.notes.send(Note::ClipboardCancel);
    }

    /// Cancels the files still arriving of peers' copies that a newer copy replaced, each
    /// named by its sender, the name it offered and its length (#149).
    pub(crate) fn cancel_incoming(&self, files: Vec<(Fingerprint, String, u64)>) {
        if !files.is_empty() {
            let _ = self.notes.send(Note::ClipboardCancelIncoming(files));
        }
    }
}

/// How an agent's file ended: where it landed (its path when this PC took it, else `None`),
/// or why it didn't, in a few words.
pub(crate) type AgentSent = Result<Option<PathBuf>, String>;

/// Sends agents' files for `send_file` ([module docs](self)).
#[derive(Debug, Clone)]
pub(crate) struct AgentFiles {
    notes: UnboundedSender<Note>,
}

impl AgentFiles {
    /// Sends the file at `path` to `to`, or copies it into this PC's landing folder when `to`
    /// is `None`. The answer comes once it has arrived, or failed.
    pub(crate) fn send(
        &self,
        to: Option<Fingerprint>,
        path: PathBuf,
    ) -> tokio::sync::oneshot::Receiver<AgentSent> {
        let (done, answer) = tokio::sync::oneshot::channel();
        let note = match to {
            Some(to) => Note::AgentSend { to, path, done },
            None => Note::AgentLand { path, done },
        };
        // A stopped wire drops `done`, which the receiver reads as an ending.
        let _ = self.notes.send(note);
        answer
    }
}

/// What [`ClipboardFiles::recording`] records.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recorded {
    /// A copy's peer and files.
    Send(Fingerprint, Vec<PathBuf>),
    /// Cancel the copied files still being sent.
    Cancel,
    /// Cancel these files still arriving.
    CancelIncoming(Vec<(Fingerprint, String, u64)>),
}

#[cfg(test)]
impl ClipboardFiles {
    /// Copied files without the wire, for the clipboard wiring's tests: each copy's files
    /// and each cancel come out of the receiver.
    pub(crate) fn recording() -> (Self, UnboundedReceiver<Recorded>) {
        let (notes, mut inbox) = mpsc::unbounded_channel();
        let (out, recorded) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            while let Some(note) = inbox.blocking_recv() {
                let _ = out.send(match note {
                    Note::ClipboardSend { to, files } => Recorded::Send(to, files),
                    Note::ClipboardCancelIncoming(files) => Recorded::CancelIncoming(files),
                    _ => Recorded::Cancel,
                });
            }
        });
        (Self { notes }, recorded)
    }
}

#[cfg(test)]
impl AgentFiles {
    /// Agents' files without the wire, for the agent wiring's tests: a file for this PC is
    /// copied into `landing`, and one for a peer counts as arrived at once.
    pub(crate) fn landing_in(landing: Landing) -> Self {
        let (notes, mut inbox) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            while let Some(note) = inbox.blocking_recv() {
                match note {
                    Note::AgentLand { path, done } => {
                        let _ =
                            done.send(landing.copy_in(&path).map(Some).map_err(|e| e.to_string()));
                    }
                    Note::AgentSend { done, .. } => {
                        let _ = done.send(Ok(None));
                    }
                    _ => {}
                }
            }
        });
        Self { notes }
    }
}

/// The running transfer wiring. Dropping it without [`TransferWire::stop`] stops it without
/// telling the peers.
#[derive(Debug)]
pub(crate) struct TransferWire {
    notes: UnboundedSender<Note>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl TransferWire {
    /// Passes on a session event: a session opening starts taking the peer's files, and one
    /// closing or a deleted pairing stops it.
    pub(crate) fn event(&self, event: &Event) {
        let note = match event {
            Event::Connected { peer, .. } => Note::Connected(*peer),
            Event::Disconnected(peer) | Event::Unpaired(peer) => Note::Disconnected(*peer),
            _ => return,
        };
        // A stopped task has nothing left to do with it.
        let _ = self.notes.send(note);
    }

    /// A sender for agents' files ([module docs](self)).
    pub(crate) fn for_agents(&self) -> AgentFiles {
        AgentFiles {
            notes: self.notes.clone(),
        }
    }

    /// A sender for copied files, and from now on, `received` hears of each file a peer
    /// sent once it has landed or failed ([module docs](self)).
    pub(crate) fn for_clipboard(
        &self,
        received: impl FnMut(Received) + Send + 'static,
    ) -> ClipboardFiles {
        let _ = self
            .notes
            .send(Note::ClipboardHook(Hook(Box::new(received))));
        ClipboardFiles {
            notes: self.notes.clone(),
        }
    }

    /// The user pressed something on the Transfers page.
    pub(crate) fn action(&self, action: TransferAction) {
        let _ = self.notes.send(Note::Action(action));
    }

    /// Cancels every running transfer, so each peer deletes what it was writing, and waits
    /// for at most [`STOP_WAIT`] until they are told.
    pub(crate) async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if tokio::time::timeout(STOP_WAIT + Duration::from_millis(500), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
        }
    }
}

/// Starts the transfer wiring on `sessions`, landing files in the folder the user chose, or
/// else in `landing` (none: every file offered is refused until the user chooses one), and
/// showing them on `shown`, with the files dropped from `drops`. Change folder opens the OS's
/// folder picker. Must be called inside a tokio runtime.
pub(crate) fn start<S: Sessions>(
    sessions: S,
    landing: Option<Landing>,
    shown: impl Shown,
    drops: Option<UnboundedReceiver<Dropped>>,
) -> TransferWire {
    start_with(sessions, landing, shown, drops, Arc::new(pick_folder_os))
}

/// [`start`], asking for folders with `picker`.
fn start_with<S: Sessions>(
    sessions: S,
    landing: Option<Landing>,
    shown: impl Shown,
    drops: Option<UnboundedReceiver<Dropped>>,
    picker: Picker,
) -> TransferWire {
    let (notes, notes_rx) = mpsc::unbounded_channel();
    // The forwarding's drops come in as notes, in the order they were made.
    if let Some(mut drops) = drops {
        let notes = notes.clone();
        tokio::spawn(async move {
            while let Some(dropped) = drops.recv().await {
                if notes.send(Note::Dropped(dropped)).is_err() {
                    break;
                }
            }
        });
    }
    let (stop, stop_rx) = tokio::sync::oneshot::channel();
    let (offers, offers_rx) = mpsc::unbounded_channel();
    // The folder the user chose wins over the default.
    let landing = sessions.landing_folder().map(Landing::new).or(landing);
    let folder = shown_folder(landing.as_ref());
    let task = tokio::spawn(
        Task {
            sessions,
            landing,
            folder,
            picker,
            picking: None,
            shown,
            book: Book::default(),
            accepting: HashMap::new(),
            offers,
            running: JoinSet::new(),
            last_shown: None,
            agent_waiting: HashMap::new(),
            clipboard_hook: None,
            incoming: HashMap::new(),
            clipboard_rows: HashMap::new(),
        }
        .run(notes_rx, offers_rx, stop_rx),
    );
    TransferWire {
        notes,
        stop: Some(stop),
        task,
    }
}

/// How a transfer ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    Done,
    Cancelled,
    Failed(String),
}

/// The landing folder as the page spells it.
fn shown_folder(landing: Option<&Landing>) -> String {
    landing.map_or_else(
        || String::from("No Downloads folder"),
        |l| l.dir().display().to_string(),
    )
}

/// One transfer the page shows.
#[derive(Debug)]
struct Entry {
    id: u64,
    name: String,
    direction: Direction,
    peer: Fingerprint,
    peer_name: String,
    control: TransferControl,
    /// The file sent, or where a received one landed, once it has.
    path: Option<PathBuf>,
    /// `None` while it runs.
    end: Option<End>,
    /// The progress when it ended.
    last: Progress,
}

impl Entry {
    fn view(&self) -> TransferView {
        let [a, b, c, d, ..] = self.peer.0;
        let Progress { done, total } = self.last_or_now();
        let state = match &self.end {
            None => TransferState::Running { done, total },
            Some(End::Done) => TransferState::Done { total },
            Some(End::Cancelled) => TransferState::Cancelled { done, total },
            Some(End::Failed(reason)) => TransferState::Failed {
                reason: reason.clone(),
            },
        };
        TransferView {
            id: self.id,
            name: self.name.clone(),
            direction: self.direction,
            peer: [a, b, c, d],
            peer_name: self.peer_name.clone(),
            state,
        }
    }

    fn last_or_now(&self) -> Progress {
        if self.end.is_some() {
            self.last
        } else {
            self.control.progress()
        }
    }
}

/// Every transfer the page shows, newest last.
#[derive(Debug, Default)]
struct Book {
    entries: Vec<Entry>,
    next_id: u64,
}

impl Book {
    fn add(
        &mut self,
        name: String,
        direction: Direction,
        peer: Fingerprint,
        peer_name: String,
        path: Option<PathBuf>,
    ) -> (u64, TransferControl) {
        let id = self.next_id;
        self.next_id += 1;
        let control = TransferControl::new();
        self.entries.push(Entry {
            id,
            name,
            direction,
            peer,
            peer_name,
            control: control.clone(),
            path,
            end: None,
            last: Progress::default(),
        });
        self.trim();
        (id, control)
    }

    fn get_mut(&mut self, id: u64) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    /// Records how `id` ended. A landed file's `path` is where it landed.
    fn ended(&mut self, id: u64, result: Result<Option<PathBuf>, TransferError>) {
        let Some(entry) = self.get_mut(id) else {
            return;
        };
        entry.last = entry.control.progress();
        entry.end = Some(match result {
            Ok(landed) => {
                if let Some(landed) = landed {
                    if let Some(name) = landed.file_name() {
                        entry.name = name.to_string_lossy().into_owned();
                    }
                    entry.path = Some(landed);
                }
                End::Done
            }
            Err(TransferError::Cancelled(_)) => End::Cancelled,
            Err(e) => End::Failed(reason(&e, entry.direction)),
        });
        self.trim();
    }

    /// Drops the oldest ended transfers past [`MAX_ENDED`]; running ones always stay.
    fn trim(&mut self) {
        let ended = self.entries.iter().filter(|e| e.end.is_some()).count();
        let mut extra = ended.saturating_sub(MAX_ENDED);
        self.entries.retain(|e| {
            if extra > 0 && e.end.is_some() {
                extra -= 1;
                false
            } else {
                true
            }
        });
    }

    fn running(&self) -> bool {
        self.entries.iter().any(|e| e.end.is_none())
    }

    /// The page's list: newest first.
    fn views(&self) -> Vec<TransferView> {
        self.entries.iter().rev().map(Entry::view).collect()
    }
}

/// Why a transfer failed, in a few words for the page.
fn reason(error: &TransferError, direction: Direction) -> String {
    let text = match error {
        TransferError::File(e) if e.kind() == io::ErrorKind::InvalidInput => {
            "Folders can't be sent"
        }
        TransferError::File(_) => "Couldn't read the file",
        TransferError::Landing(_) => "Couldn't save it here",
        TransferError::BadName => "Its name can't be used",
        TransferError::Refused(Refusal::CannotWrite) => "The other PC couldn't save it",
        TransferError::Refused(Refusal::BadName) => "The other PC can't use its name",
        TransferError::PeerFailed(Failure::Write) => "The other PC couldn't write it",
        TransferError::PeerFailed(Failure::Protocol) => "The other PC broke off",
        TransferError::Stream(_) | TransferError::Ended => "The connection dropped",
        TransferError::Codec(_) | TransferError::Protocol(_) => match direction {
            Direction::Incoming => "The other PC sent something unexpected",
            Direction::Outgoing => "The other PC answered unexpectedly",
        },
        TransferError::Cancelled(_) => "Cancelled",
        _ => "It couldn't finish",
    };
    text.to_owned()
}

/// A peer's stream whose offer has arrived.
struct Offered<P: OpenTransfer> {
    from: Fingerprint,
    transfer: IncomingTransfer<P::Read, P::Write>,
}

/// What a finished transfer task hands back: its id, and where a received file landed.
type Finished = (u64, Result<Option<PathBuf>, TransferError>);

struct Task<S: Sessions, U> {
    sessions: S,
    landing: Option<Landing>,
    folder: String,
    picker: Picker,
    /// The folder picker's answer, while it is open.
    picking: Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>>,
    shown: U,
    book: Book,
    /// The accept loop of each open session.
    accepting: HashMap<Fingerprint, JoinHandle<()>>,
    offers: UnboundedSender<Offered<S::Peer>>,
    running: JoinSet<Finished>,
    last_shown: Option<(String, Vec<TransferView>)>,
    /// The agents waiting on a file being sent, by its row's id.
    agent_waiting: HashMap<u64, tokio::sync::oneshot::Sender<AgentSent>>,
    /// Hears of each received file once it ends, for the clipboard.
    clipboard_hook: Option<Hook>,
    /// Each running received file's sender, offered name and length, by its row's id.
    incoming: HashMap<u64, (Fingerprint, String, u64)>,
    /// The rows of the copied files last sent to each peer.
    clipboard_rows: HashMap<Fingerprint, Vec<u64>>,
}

/// Waits for the folder picker to close, then forgets it: the folder picked, or `None` if
/// the user cancelled. Never ends while no picker is open.
async fn picked(
    picking: &mut Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>>,
) -> Option<PathBuf> {
    let Some(task) = picking.as_mut() else {
        return std::future::pending().await;
    };
    let result = task.await;
    *picking = None;
    result.ok().flatten()
}

impl<S: Sessions, U: Shown> Task<S, U> {
    async fn run(
        mut self,
        mut notes: UnboundedReceiver<Note>,
        mut offers: UnboundedReceiver<Offered<S::Peer>>,
        mut stop: tokio::sync::oneshot::Receiver<()>,
    ) {
        self.show();
        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = &mut stop => break,
                note = notes.recv() => match note {
                    Some(note) => self.note(note),
                    None => break,
                },
                Some(offered) = offers.recv() => self.offered(offered),
                Some(finished) = self.running.join_next() => {
                    if let Ok((id, result)) = finished {
                        if let Some(done) = self.agent_waiting.remove(&id) {
                            let answer = match &result {
                                Ok(_) => Ok(None),
                                Err(e) => Err(reason(e, Direction::Outgoing)),
                            };
                            // The agent may have gone; then nobody waits.
                            let _ = done.send(answer);
                        }
                        if let Some((from, name, len)) = self.incoming.remove(&id)
                            && let Some(hook) = self.clipboard_hook.as_mut()
                        {
                            let landed = result.as_ref().ok().cloned().flatten();
                            (hook.0)(Received { from, name, len, landed });
                        }
                        self.book.ended(id, result);
                    }
                }
                folder = picked(&mut self.picking), if self.picking.is_some() => {
                    if let Some(folder) = folder {
                        self.change_folder(folder);
                    }
                }
                _ = tick.tick(), if self.book.running() => {}
            }
            self.show();
        }
        self.wind_down().await;
    }

    /// Hands the page the folder and the list, if either changed since they were last
    /// shown.
    fn show(&mut self) {
        let now = (self.folder.clone(), self.book.views());
        if self.last_shown.as_ref() != Some(&now) {
            self.shown.show(now.0.clone(), now.1.clone());
            self.last_shown = Some(now);
        }
    }

    /// Opens the folder picker, unless one is open already: `pick`, the one the window made
    /// in front of itself, or else this wire's own, in the landing folder. Either runs on a
    /// thread of its own rather than the runtime's blocking pool, so quitting while the
    /// dialog is open doesn't wait for the user to close it.
    fn pick_folder(&mut self, pick: Option<FolderPick>) {
        if self.picking.is_some() {
            // Dropped unawaited, the window's picker never opens.
            return;
        }
        if let Some(answer) = pick.as_ref().and_then(FolderPick::take) {
            let (sender, picking) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                // A wire that stopped doesn't need the answer.
                let _ = sender.send(answer.await);
            });
            self.picking = Some(picking);
            return;
        }
        let picker = self.picker.clone();
        let from = self.landing.as_ref().map(|l| l.dir().to_path_buf());
        let (answer, picking) = tokio::sync::oneshot::channel();
        let opened = std::thread::Builder::new()
            .name("jcontrol-folder-picker".to_owned())
            .spawn(move || {
                // A wire that stopped doesn't need the answer.
                let _ = answer.send(picker(from));
            });
        match opened {
            Ok(_) => self.picking = Some(picking),
            Err(e) => eprintln!("jcontrol: couldn't open the folder picker: {e}"),
        }
    }

    /// The user picked `folder`: files that start landing from now on land there, and it is
    /// saved for the next start. A folder that can't be saved still holds until JControl
    /// stops.
    fn change_folder(&mut self, folder: PathBuf) {
        let folder = match checked_landing(&folder) {
            Ok(folder) => folder,
            Err(e) => {
                eprintln!("jcontrol: {}: {e}", folder.display());
                return;
            }
        };
        if let Err(e) = self.sessions.save_landing_folder(folder.clone()) {
            eprintln!(
                "jcontrol: the landing folder wasn't saved, so it lasts until JControl stops: {e}"
            );
        }
        let landing = Landing::new(folder);
        self.folder = shown_folder(Some(&landing));
        self.landing = Some(landing);
    }

    fn note(&mut self, note: Note) {
        match note {
            Note::Connected(peer) => self.accept_from(peer),
            Note::Disconnected(peer) => {
                // The session's running transfers fail on their own as its streams end.
                if let Some(accepting) = self.accepting.remove(&peer) {
                    accepting.abort();
                }
            }
            Note::Dropped(Dropped { to, files }) => {
                self.send(to, files);
            }
            Note::ClipboardHook(hook) => self.clipboard_hook = Some(hook),
            Note::ClipboardSend { to, files } => {
                self.cancel_clipboard(Some(to));
                let rows = self.send(to, files);
                self.clipboard_rows.insert(to, rows);
            }
            Note::ClipboardCancel => self.cancel_clipboard(None),
            Note::ClipboardCancelIncoming(files) => self.cancel_incoming(files),
            Note::Action(action) => self.action(action),
            Note::AgentSend { to, path, done } => {
                let peer_name = self.sessions.name(&to);
                let name = file_name(&path);
                let (id, _) = self
                    .book
                    .add(name, Direction::Outgoing, to, peer_name, Some(path));
                self.start_sending(id);
                let failed = self.book.get_mut(id).and_then(|e| match &e.end {
                    Some(End::Failed(why)) => Some(why.clone()),
                    _ => None,
                });
                match failed {
                    Some(why) => {
                        let _ = done.send(Err(why));
                    }
                    None => {
                        self.agent_waiting.insert(id, done);
                    }
                }
            }
            Note::AgentLand { path, done } => {
                let Some(landing) = self.landing.clone() else {
                    let _ = done.send(Err(String::from("This PC has no landing folder")));
                    return;
                };
                // Copying blocks; the agent hears once it is done.
                tokio::task::spawn_blocking(move || {
                    let landed = landing
                        .copy_in(&path)
                        .map(Some)
                        .map_err(|e| format!("Couldn't copy it into the landing folder: {e}"));
                    let _ = done.send(landed);
                });
            }
        }
    }

    /// Takes `peer`'s transfer streams while its session is open. Each offer is read on a
    /// task of its own, so one slow stream holds up no other.
    fn accept_from(&mut self, peer: Fingerprint) {
        let Some(session) = self.sessions.session(&peer) else {
            return;
        };
        let offers = self.offers.clone();
        let accepting = tokio::spawn(async move {
            // Ends once the connection has: the next session starts a new loop.
            while let Ok((read, write)) = session.accept().await {
                let offers = offers.clone();
                tokio::spawn(async move {
                    let read = IncomingTransfer::read_offer(read, write);
                    if let Ok(Ok(transfer)) = tokio::time::timeout(OFFER_WAIT, read).await {
                        let _ = offers.send(Offered {
                            from: peer,
                            transfer,
                        });
                    }
                });
            }
        });
        if let Some(old) = self.accepting.insert(peer, accepting) {
            old.abort();
        }
    }

    /// A peer offered a file: land it, or refuse it when there is nowhere to.
    fn offered(&mut self, offered: Offered<S::Peer>) {
        let Offered { from, transfer } = offered;
        let offer = transfer.offer();
        let offered = (from, offer.name.clone(), offer.size);
        let name = safe_name(&offer.name).unwrap_or_else(|| offer.name.clone());
        let (id, control) = self.book.add(
            name,
            Direction::Incoming,
            from,
            self.sessions.name(&from),
            None,
        );
        self.incoming.insert(id, offered);
        let landing = self.landing.clone();
        self.running.spawn(async move {
            let result = match landing {
                Some(landing) => transfer.land(&landing, &control).await.map(Some),
                None => {
                    let _ = transfer.refuse(Refusal::CannotWrite).await;
                    Err(TransferError::Landing(io::Error::new(
                        io::ErrorKind::NotFound,
                        "no Downloads folder",
                    )))
                }
            };
            (id, result)
        });
    }

    /// Sends each of `files` to `to`, each its own row on the page, and returns the rows.
    fn send(&mut self, to: Fingerprint, files: Vec<PathBuf>) -> Vec<u64> {
        let peer_name = self.sessions.name(&to);
        let mut rows = Vec::with_capacity(files.len());
        for path in files {
            let name = file_name(&path);
            let (id, _) =
                self.book
                    .add(name, Direction::Outgoing, to, peer_name.clone(), Some(path));
            self.start_sending(id);
            rows.push(id);
        }
        rows
    }

    /// Cancels the copied files still being sent to `peer`, or to every peer.
    fn cancel_clipboard(&mut self, peer: Option<Fingerprint>) {
        let rows: Vec<u64> = match peer {
            Some(peer) => self.clipboard_rows.remove(&peer).unwrap_or_default(),
            None => self
                .clipboard_rows
                .drain()
                .flat_map(|(_, rows)| rows)
                .collect(),
        };
        for id in rows {
            if let Some(entry) = self.book.get_mut(id)
                && entry.end.is_none()
            {
                entry.control.cancel();
            }
        }
    }

    /// Cancels the running received files that match `files`, each by its sender, offered
    /// name and length: one row for each, the oldest first. Dragged files aren't told apart
    /// on this PC, so one with the very same sender, name and length could be the row
    /// cancelled; the clipboard drops a list only for a newer copy, so that needs a drag and
    /// a copy of the same file at once (#149).
    fn cancel_incoming(&mut self, files: Vec<(Fingerprint, String, u64)>) {
        let mut running: Vec<(u64, &(Fingerprint, String, u64))> =
            self.incoming.iter().map(|(id, file)| (*id, file)).collect();
        running.sort_unstable_by_key(|(id, _)| *id);
        let mut cancel = Vec::new();
        for file in &files {
            if let Some(at) = running.iter().position(|(_, row)| *row == file) {
                cancel.push(running.remove(at).0);
            }
        }
        for id in cancel {
            if let Some(entry) = self.book.get_mut(id)
                && entry.end.is_none()
            {
                entry.control.cancel();
            }
        }
    }

    /// Starts sending entry `id`'s file again, on a fresh control.
    fn start_sending(&mut self, id: u64) {
        let Some(entry) = self.book.get_mut(id) else {
            return;
        };
        let Some(path) = entry.path.clone() else {
            return;
        };
        entry.end = None;
        entry.last = Progress::default();
        entry.control = TransferControl::new();
        let Some(session) = self.sessions.session(&entry.peer) else {
            entry.end = Some(End::Failed(String::from("The other PC isn't connected")));
            return;
        };
        // One file per call, so its progress and cancel are this entry's.
        let Some(file) = send_dropped(&session, vec![path]).pop() else {
            return;
        };
        entry.control = file.control;
        self.running.spawn(async move {
            let result = match file.task.await {
                Ok(result) => result.map(|()| None),
                Err(e) => Err(TransferError::Stream(io::Error::other(e))),
            };
            (id, result)
        });
    }

    fn action(&mut self, action: TransferAction) {
        match action {
            TransferAction::Cancel(id) => {
                if let Some(entry) = self.book.get_mut(id) {
                    entry.control.cancel();
                }
            }
            TransferAction::Retry(id) => {
                let again = self.book.get_mut(id).is_some_and(|e| {
                    e.direction == Direction::Outgoing
                        && matches!(e.end, Some(End::Cancelled | End::Failed(_)))
                });
                if again {
                    self.start_sending(id);
                }
            }
            TransferAction::ShowInFolder(id) => {
                let path = self
                    .book
                    .get_mut(id)
                    .filter(|e| e.end == Some(End::Done))
                    .and_then(|e| e.path.clone());
                if let Some(path) = path {
                    tokio::task::spawn_blocking(move || show_in_folder(&path));
                }
            }
            TransferAction::ChangeFolder(pick) => self.pick_folder(pick),
        }
    }

    /// Cancels every running transfer and waits, for at most [`STOP_WAIT`], for each peer to
    /// be told.
    async fn wind_down(mut self) {
        for accepting in self.accepting.values() {
            accepting.abort();
        }
        for entry in &self.book.entries {
            if entry.end.is_none() {
                entry.control.cancel();
            }
        }
        let _ = tokio::time::timeout(STOP_WAIT, async {
            while self.running.join_next().await.is_some() {}
        })
        .await;
        self.running.abort_all();
    }
}

/// The name a sent file shows under.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Opens the folder that holds `path` in the file manager, with the file selected where the
/// OS allows it.
fn show_in_folder(path: &Path) {
    let result = open_folder(path);
    if let Err(e) = result {
        eprintln!("jcontrol: couldn't show the file in its folder: {e}");
    }
}

#[cfg(windows)]
fn open_folder(path: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt as _;
    // Explorer reads `/select,"<path>"` as one argument, quoted its own way.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(drop)
}

#[cfg(target_os = "linux")]
fn open_folder(path: &Path) -> io::Result<()> {
    // The desktop's default file manager, on the folder; selecting the file needs the
    // FileManager1 D-Bus call, which not every file manager answers.
    let folder = path.parent().unwrap_or(path);
    std::process::Command::new("xdg-open")
        .arg(folder)
        .spawn()
        .map(drop)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn open_folder(_path: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use std::task::{Context, Poll};

    use tokio::io::{AsyncWrite, DuplexStream, ReadHalf, WriteHalf, duplex, split};
    use tokio::time::Sleep;

    use super::*;

    /// Turns a hang into a failure; nothing waits this long when the code is right.
    const GUARD: Duration = Duration::from_secs(20);

    fn fp(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    type Half = (ReadHalf<DuplexStream>, WriteHalf<DuplexStream>);

    /// A stream's sending half that waits a while before each write, as a slow link does.
    struct Slow {
        inner: WriteHalf<DuplexStream>,
        delay: Option<Duration>,
        waiting: Option<Pin<Box<Sleep>>>,
    }

    impl AsyncWrite for Slow {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            if let Some(delay) = self.delay {
                let waiting = self
                    .waiting
                    .get_or_insert_with(|| Box::pin(tokio::time::sleep(delay)));
                if waiting.as_mut().poll(cx).is_pending() {
                    return Poll::Pending;
                }
                self.waiting = None;
            }
            Pin::new(&mut self.inner).poll_write(cx, buf)
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    /// One direction of an in-memory session: streams opened on one PC are accepted on the
    /// other. Its writes wait `delay` each, when given.
    #[derive(Clone)]
    struct Pipe {
        opened: UnboundedSender<Half>,
        accepted: Arc<tokio::sync::Mutex<UnboundedReceiver<Half>>>,
        delay: Option<Duration>,
    }

    impl OpenTransfer for Pipe {
        type Write = Slow;
        type Read = ReadHalf<DuplexStream>;

        async fn open_transfer(&self) -> Result<(Self::Write, Self::Read), TransferError> {
            let (near, far) = duplex(64 * 1024);
            self.opened
                .send(split(far))
                .map_err(|_| TransferError::Ended)?;
            let (read, write) = split(near);
            let write = Slow {
                inner: write,
                delay: self.delay,
                waiting: None,
            };
            Ok((write, read))
        }
    }

    impl TransferPeer for Pipe {
        async fn accept(&self) -> Result<(Self::Read, Self::Write), TransferError> {
            let (read, write) = self
                .accepted
                .lock()
                .await
                .recv()
                .await
                .ok_or(TransferError::Ended)?;
            let write = Slow {
                inner: write,
                delay: None,
                waiting: None,
            };
            Ok((read, write))
        }
    }

    /// Two PCs' sessions with each other, made of two pipes; the first PC's sends wait
    /// `delay` per write.
    fn session_pair(delay: Option<Duration>) -> (Pipe, Pipe) {
        let (a_opens, b_accepts) = mpsc::unbounded_channel();
        let (b_opens, a_accepts) = mpsc::unbounded_channel();
        (
            Pipe {
                opened: a_opens,
                accepted: Arc::new(tokio::sync::Mutex::new(a_accepts)),
                delay,
            },
            Pipe {
                opened: b_opens,
                accepted: Arc::new(tokio::sync::Mutex::new(b_accepts)),
                delay: None,
            },
        )
    }

    /// The sessions one PC has open (at most one peer here), and its saved landing folder.
    #[derive(Clone, Default)]
    struct Open(
        Arc<Mutex<HashMap<Fingerprint, Pipe>>>,
        Arc<Mutex<Option<PathBuf>>>,
    );

    impl Sessions for Open {
        type Peer = Pipe;

        fn session(&self, peer: &Fingerprint) -> Option<Pipe> {
            self.0.lock().expect("not poisoned").get(peer).cloned()
        }

        fn name(&self, peer: &Fingerprint) -> String {
            format!("PC {}", peer.0[0])
        }

        fn landing_folder(&self) -> Option<PathBuf> {
            self.1.lock().expect("not poisoned").clone()
        }

        fn save_landing_folder(&self, folder: PathBuf) -> Result<(), String> {
            *self.1.lock().expect("not poisoned") = Some(folder);
            Ok(())
        }
    }

    /// The lists one PC's page was handed, latest last.
    type Lists = Arc<Mutex<Vec<Vec<TransferView>>>>;

    /// The folders one PC's page was handed, latest last.
    type Folders = Arc<Mutex<Vec<String>>>;

    struct Pc {
        wire: TransferWire,
        drops: UnboundedSender<Dropped>,
        open: Open,
        lists: Lists,
        folders: Folders,
    }

    /// A folder picker that never opens.
    fn no_picker() -> Picker {
        Arc::new(|_| panic!("no folder picker in this test"))
    }

    fn pc(landing: Option<Landing>) -> Pc {
        pc_with(landing, Open::default(), no_picker())
    }

    fn pc_with(landing: Option<Landing>, open: Open, picker: Picker) -> Pc {
        let lists: Lists = Arc::default();
        let folders: Folders = Arc::default();
        let (into, folders_into) = (lists.clone(), folders.clone());
        let (drops, dropped) = mpsc::unbounded_channel();
        let wire = start_with(
            open.clone(),
            landing,
            move |folder: String, list: Vec<TransferView>| {
                into.lock().expect("not poisoned").push(list);
                folders_into.lock().expect("not poisoned").push(folder);
            },
            Some(dropped),
            picker,
        );
        Pc {
            wire,
            drops,
            open,
            lists,
            folders,
        }
    }

    impl Pc {
        fn connect(&self, peer: Fingerprint, pipe: Pipe) {
            self.open.0.lock().expect("not poisoned").insert(peer, pipe);
            self.wire.event(&Event::Connected {
                peer,
                address: std::net::SocketAddr::from(([127, 0, 0, 1], 1)),
                platform: jc_core::msg::Platform::ours(),
            });
        }

        /// The forwarding dropped files on a peer.
        fn drop_on(&self, dropped: Dropped) {
            self.drops.send(dropped).expect("the wire listens");
        }

        fn folder(&self) -> Option<String> {
            self.folders.lock().expect("not poisoned").last().cloned()
        }

        /// Waits until the page shows `folder` as the landing folder.
        async fn until_folder(&self, folder: &Path) {
            let want = folder.display().to_string();
            tokio::time::timeout(GUARD, async {
                while self.folder().as_deref() != Some(want.as_str()) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("the page still shows {:?}", self.folder()));
        }

        fn latest(&self) -> Vec<TransferView> {
            self.lists
                .lock()
                .expect("not poisoned")
                .last()
                .cloned()
                .unwrap_or_default()
        }

        /// Waits until the page's latest list satisfies `done`.
        async fn until(&self, mut done: impl FnMut(&[TransferView]) -> bool) -> Vec<TransferView> {
            tokio::time::timeout(GUARD, async {
                loop {
                    let list = self.latest();
                    if done(&list) {
                        return list;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("the page got stuck at {:?}", self.latest()))
        }
    }

    fn all_ended(list: &[TransferView], n: usize) -> bool {
        list.len() == n
            && list
                .iter()
                .all(|t| !matches!(t.state, TransferState::Running { .. }))
    }

    #[tokio::test]
    async fn a_dropped_file_lands_on_the_peer_and_both_pages_show_it() {
        let src = tempfile::tempdir().expect("scratch folder");
        let file = src.path().join("report.pdf");
        std::fs::write(&file, vec![3_u8; 200_000]).expect("writes");
        let folder = src.path().join("photos");
        std::fs::create_dir(&folder).expect("creates");
        let out = tempfile::tempdir().expect("scratch folder");

        let (on_a, on_b) = session_pair(None);
        let a = pc(None);
        let b = pc(Some(Landing::new(out.path().join("JControl"))));
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);

        a.drop_on(Dropped {
            to: fp(2),
            files: vec![file.clone(), folder],
        });
        let sent = a.until(|l| all_ended(l, 2)).await;
        // Newest first: the folder, which is refused, then the file.
        assert_eq!(
            sent[0].state,
            TransferState::Failed {
                reason: String::from("Folders can't be sent")
            }
        );
        assert_eq!(sent[1].name, "report.pdf");
        assert_eq!(sent[1].direction, Direction::Outgoing);
        assert_eq!(sent[1].peer, [2; 4]);
        assert_eq!(sent[1].peer_name, "PC 2");
        assert_eq!(sent[1].state, TransferState::Done { total: 200_000 });

        let got = b.until(|l| all_ended(l, 1)).await;
        assert_eq!(got[0].direction, Direction::Incoming);
        assert_eq!(got[0].peer_name, "PC 1");
        assert_eq!(got[0].state, TransferState::Done { total: 200_000 });
        let landed = out.path().join("JControl").join("report.pdf");
        assert_eq!(std::fs::read(&landed).expect("landed").len(), 200_000);

        a.wire.stop().await;
        b.wire.stop().await;
    }

    /// A folder picker that answers `answer`, recording the folder each time it opened in.
    fn picker(answer: Option<PathBuf>, opened_in: Arc<Mutex<Vec<Option<PathBuf>>>>) -> Picker {
        Arc::new(move |from| {
            opened_in.lock().expect("not poisoned").push(from);
            answer.clone()
        })
    }

    #[tokio::test]
    async fn change_folder_saves_the_folder_picked_and_new_files_land_there() {
        let src = tempfile::tempdir().expect("scratch folder");
        let file = src.path().join("report.pdf");
        std::fs::write(&file, vec![5_u8; 50_000]).expect("writes");
        let out = tempfile::tempdir().expect("scratch folder");
        let default = out.path().join("JControl");
        let chosen = out.path().join("Inbox");

        let (on_a, on_b) = session_pair(None);
        let a = pc(None);
        let opened_in = Arc::default();
        let open = Open::default();
        let b = pc_with(
            Some(Landing::new(&default)),
            open.clone(),
            picker(Some(chosen.clone()), Arc::clone(&opened_in)),
        );
        b.until_folder(&default).await;
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);

        b.wire.action(TransferAction::ChangeFolder(None));
        b.until_folder(&chosen).await;
        // The picker opened in the landing folder, and the folder picked was saved.
        assert_eq!(
            *opened_in.lock().expect("not poisoned"),
            vec![Some(default.clone())]
        );
        assert_eq!(open.landing_folder(), Some(chosen.clone()));

        a.drop_on(Dropped {
            to: fp(2),
            files: vec![file],
        });
        b.until(|l| all_ended(l, 1)).await;
        let landed = chosen.join("report.pdf");
        assert_eq!(std::fs::read(&landed).expect("landed").len(), 50_000);
        assert!(!default.exists(), "nothing landed in the old folder");

        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn the_saved_folder_wins_over_the_default_at_start() {
        let out = tempfile::tempdir().expect("scratch folder");
        let open = Open::default();
        let chosen = out.path().join("Inbox");
        *open.1.lock().expect("not poisoned") = Some(chosen.clone());
        let b = pc_with(
            Some(Landing::new(out.path().join("JControl"))),
            open,
            no_picker(),
        );
        b.until_folder(&chosen).await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_cancelled_or_unusable_pick_keeps_the_folder() {
        let out = tempfile::tempdir().expect("scratch folder");
        let default = out.path().join("JControl");
        let not_a_folder = out.path().join("notes.txt");
        std::fs::write(&not_a_folder, b"x").expect("writes");
        for answer in [None, Some(not_a_folder), Some(PathBuf::from("relative"))] {
            let opened_in = Arc::new(Mutex::new(Vec::new()));
            let open = Open::default();
            let b = pc_with(
                Some(Landing::new(&default)),
                open.clone(),
                picker(answer.clone(), Arc::clone(&opened_in)),
            );
            b.wire.action(TransferAction::ChangeFolder(None));
            tokio::time::timeout(GUARD, async {
                while opened_in.lock().expect("not poisoned").is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the picker opened");
            // Let the wire take the answer.
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(
                b.folder(),
                Some(default.display().to_string()),
                "{answer:?}"
            );
            assert_eq!(open.landing_folder(), None, "{answer:?}");
            b.wire.stop().await;
        }
    }

    #[tokio::test]
    async fn a_second_press_while_the_picker_is_open_opens_no_other() {
        let out = tempfile::tempdir().expect("scratch folder");
        let chosen = out.path().join("Inbox");
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let opened = Arc::new(Mutex::new(0_u32));
        let count = Arc::clone(&opened);
        let answer = chosen.clone();
        let picker: Picker = Arc::new(move |_| {
            *count.lock().expect("not poisoned") += 1;
            // Stays open until the test closes it.
            let _ = held.lock().expect("not poisoned").recv();
            Some(answer.clone())
        });
        let b = pc_with(None, Open::default(), picker);
        b.wire.action(TransferAction::ChangeFolder(None));
        b.wire.action(TransferAction::ChangeFolder(None));
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.send(()).expect("the picker waits");
        b.until_folder(&chosen).await;
        assert_eq!(*opened.lock().expect("not poisoned"), 1);
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn the_windows_picker_is_used_in_place_of_the_wires_own() {
        let out = tempfile::tempdir().expect("scratch folder");
        let chosen = out.path().join("Inbox");
        let open = Open::default();
        let b = pc_with(None, open.clone(), no_picker());
        let answer = chosen.clone();
        b.wire
            .action(TransferAction::ChangeFolder(Some(FolderPick::new(
                async move { Some(answer) },
            ))));
        b.until_folder(&chosen).await;
        assert_eq!(open.landing_folder(), Some(chosen));
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_windows_picker_sent_while_one_is_open_never_opens() {
        let out = tempfile::tempdir().expect("scratch folder");
        let chosen = out.path().join("Inbox");
        let b = pc_with(None, Open::default(), no_picker());
        let (release, held) = tokio::sync::oneshot::channel::<()>();
        let answer = chosen.clone();
        b.wire
            .action(TransferAction::ChangeFolder(Some(FolderPick::new(
                async move {
                    let _ = held.await;
                    Some(answer)
                },
            ))));
        let opened = Arc::new(Mutex::new(false));
        let flag = Arc::clone(&opened);
        b.wire
            .action(TransferAction::ChangeFolder(Some(FolderPick::new(
                async move {
                    *flag.lock().expect("not poisoned") = true;
                    None
                },
            ))));
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.send(()).expect("the first picker waits");
        b.until_folder(&chosen).await;
        assert!(
            !*opened.lock().expect("not poisoned"),
            "the second never opened"
        );
        b.wire.stop().await;
    }

    #[test]
    fn a_folder_pick_equals_only_itself() {
        let pick = FolderPick::new(async { None });
        assert_eq!(pick, pick.clone());
        assert_ne!(pick, FolderPick::new(async { None }));
    }

    #[test]
    fn stopping_while_the_picker_is_open_doesnt_wait_for_it() {
        // The picker never answers while the test runs; the runtime must still shut down.
        let (_keep_open, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let (opened_tx, opened_rx) = std::sync::mpsc::channel();
        let picker: Picker = Arc::new(move |_| {
            let _ = opened_tx.send(());
            let _ = held.lock().expect("not poisoned").recv();
            None
        });
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        runtime.block_on(async {
            let b = pc_with(None, Open::default(), picker);
            b.wire.action(TransferAction::ChangeFolder(None));
            tokio::task::spawn_blocking(move || opened_rx.recv_timeout(GUARD))
                .await
                .expect("joined")
                .expect("the picker opened");
            b.wire.stop().await;
        });
        let started = std::time::Instant::now();
        drop(runtime);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_pc_with_no_landing_folder_refuses_and_the_sender_can_retry() {
        let src = tempfile::tempdir().expect("scratch folder");
        let file = src.path().join("notes.txt");
        std::fs::write(&file, b"hello").expect("writes");

        let (on_a, on_b) = session_pair(None);
        let a = pc(None);
        let b = pc(None);
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);
        a.drop_on(Dropped {
            to: fp(2),
            files: vec![file],
        });
        let sent = a.until(|l| all_ended(l, 1)).await;
        assert_eq!(
            sent[0].state,
            TransferState::Failed {
                reason: String::from("The other PC couldn't save it")
            }
        );
        let got = b.until(|l| all_ended(l, 1)).await;
        assert!(matches!(got[0].state, TransferState::Failed { .. }));

        // Retry sends it again, on the same row; it is refused again.
        let id = sent[0].id;
        a.wire.action(TransferAction::Retry(id));
        b.until(|l| all_ended(l, 2)).await;
        let again = a.until(|l| all_ended(l, 1)).await;
        assert_eq!(again[0].id, id);
        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_file_to_a_pc_without_a_session_fails_at_once() {
        let a = pc(None);
        a.drop_on(Dropped {
            to: fp(9),
            files: vec![PathBuf::from("missing.bin")],
        });
        let list = a.until(|l| all_ended(l, 1)).await;
        assert_eq!(
            list[0].state,
            TransferState::Failed {
                reason: String::from("The other PC isn't connected")
            }
        );
        a.wire.stop().await;
    }

    #[tokio::test]
    async fn cancel_on_the_receiver_stops_both_sides_and_deletes_the_part() {
        let src = tempfile::tempdir().expect("scratch folder");
        let file = src.path().join("big.iso");
        // 32 chunks, each written slowly, so the sender is still sending when B cancels.
        std::fs::write(&file, vec![1_u8; 8 * 1024 * 1024]).expect("writes");
        let out = tempfile::tempdir().expect("scratch folder");

        let (on_a, on_b) = session_pair(Some(Duration::from_millis(20)));
        let a = pc(None);
        let b = pc(Some(Landing::new(out.path())));
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);
        a.drop_on(Dropped {
            to: fp(2),
            files: vec![file],
        });
        let running = b
            .until(|l| {
                l.iter()
                    .any(|t| matches!(t.state, TransferState::Running { done, .. } if done > 0))
            })
            .await;
        b.wire.action(TransferAction::Cancel(running[0].id));

        let got = b.until(|l| all_ended(l, 1)).await;
        assert!(matches!(got[0].state, TransferState::Cancelled { .. }));
        let sent = a.until(|l| all_ended(l, 1)).await;
        assert!(matches!(sent[0].state, TransferState::Cancelled { .. }));
        assert_eq!(
            std::fs::read_dir(out.path()).expect("lists").count(),
            0,
            "the partial file is deleted"
        );
        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn copied_files_land_and_the_clipboard_hears_of_each() {
        let src = tempfile::tempdir().expect("scratch folder");
        let file = src.path().join("notes.txt");
        std::fs::write(&file, b"hello").expect("writes");
        let missing = src.path().join("gone.txt");
        let out = tempfile::tempdir().expect("scratch folder");

        let (on_a, on_b) = session_pair(None);
        let a = pc(None);
        let b = pc(Some(Landing::new(out.path())));
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);
        let (heard, mut hearing) = mpsc::unbounded_channel();
        let _ = b.wire.for_clipboard(move |received| {
            let _ = heard.send(received);
        });
        let files = a.wire.for_clipboard(|_| {});
        files.send(fp(2), vec![file]);

        let received = tokio::time::timeout(GUARD, hearing.recv())
            .await
            .expect("in time")
            .expect("heard");
        assert_eq!(received.from, fp(1));
        assert_eq!(received.name, "notes.txt");
        assert_eq!(received.len, 5);
        let landed = received.landed.expect("landed");
        assert_eq!(std::fs::read(&landed).expect("reads"), b"hello");
        a.until(|l| all_ended(l, 1)).await;

        // A file that can't be read fails on the sender and never reaches B.
        files.send(fp(2), vec![missing]);
        a.until(|l| all_ended(l, 2)).await;
        assert!(hearing.try_recv().is_err());
        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_newer_copy_or_a_pause_cancels_the_copied_files_still_going() {
        let src = tempfile::tempdir().expect("scratch folder");
        let big = src.path().join("big.iso");
        std::fs::write(&big, vec![1_u8; 8 * 1024 * 1024]).expect("writes");
        let out = tempfile::tempdir().expect("scratch folder");

        let (on_a, on_b) = session_pair(Some(Duration::from_millis(20)));
        let a = pc(None);
        let b = pc(Some(Landing::new(out.path())));
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);
        let files = a.wire.for_clipboard(|_| {});
        files.send(fp(2), vec![big.clone()]);
        a.until(|l| {
            l.iter()
                .any(|t| matches!(t.state, TransferState::Running { done, .. } if done > 0))
        })
        .await;
        // The next copy cancels the first's file, and sends its own.
        files.send(fp(2), vec![big]);
        a.until(|l| {
            l.len() == 2
                && matches!(l[1].state, TransferState::Cancelled { .. })
                && matches!(l[0].state, TransferState::Running { .. })
        })
        .await;
        // Pausing the clipboard cancels the rest.
        files.cancel_all();
        let sent = a.until(|l| all_ended(l, 2)).await;
        assert!(
            sent.iter()
                .all(|t| matches!(t.state, TransferState::Cancelled { .. }))
        );
        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[tokio::test]
    async fn a_dropped_copy_cancels_its_files_still_arriving_and_leaves_other_rows() {
        // #149: the receiver cancels the incoming rows of a copy the clipboard dropped.
        let src = tempfile::tempdir().expect("scratch folder");
        let big = src.path().join("big.iso");
        std::fs::write(&big, vec![1_u8; 8 * 1024 * 1024]).expect("writes");
        let other = src.path().join("other.iso");
        std::fs::write(&other, vec![2_u8; 8 * 1024 * 1024]).expect("writes");
        let out = tempfile::tempdir().expect("scratch folder");

        let (on_a, on_b) = session_pair(Some(Duration::from_millis(20)));
        let a = pc(None);
        let b = pc(Some(Landing::new(out.path())));
        a.connect(fp(2), on_a);
        b.connect(fp(1), on_b);
        let b_files = b.wire.for_clipboard(|_| {});
        a.wire.for_clipboard(|_| {}).send(fp(2), vec![big]);
        // A dragged file of another name keeps going.
        a.drop_on(Dropped {
            to: fp(2),
            files: vec![other],
        });
        b.until(|l| {
            l.len() == 2
                && l.iter()
                    .all(|t| matches!(t.state, TransferState::Running { done, .. } if done > 0))
        })
        .await;
        // A name or length that doesn't match cancels nothing.
        b_files.cancel_incoming(vec![
            (fp(1), String::from("big.iso"), 1),
            (fp(3), String::from("big.iso"), 8 * 1024 * 1024),
        ]);
        b_files.cancel_incoming(vec![(fp(1), String::from("big.iso"), 8 * 1024 * 1024)]);
        let got = b
            .until(|l| {
                l.iter()
                    .any(|t| matches!(t.state, TransferState::Cancelled { .. }))
            })
            .await;
        for row in &got {
            match row.name.as_str() {
                "big.iso" => assert!(matches!(row.state, TransferState::Cancelled { .. })),
                _ => assert!(!matches!(row.state, TransferState::Cancelled { .. })),
            }
        }
        a.wire.stop().await;
        b.wire.stop().await;
    }

    #[test]
    fn ended_transfers_past_the_cap_leave_oldest_first_and_running_ones_stay() {
        let mut book = Book::default();
        let (running, _) = book.add(
            String::from("still going"),
            Direction::Outgoing,
            fp(1),
            String::new(),
            None,
        );
        for i in 0..=MAX_ENDED {
            let (id, _) = book.add(
                format!("{i}"),
                Direction::Incoming,
                fp(1),
                String::new(),
                None,
            );
            book.ended(id, Ok(None));
        }
        let views = book.views();
        assert_eq!(views.len(), MAX_ENDED + 1);
        assert!(views.iter().any(|v| v.id == running));
        assert!(views.iter().all(|v| v.name != "0"), "the oldest ended left");
    }

    #[test]
    fn a_look_off_any_runtime_is_a_plain_call() {
        assert_eq!(blocking(|| 7), 7);
    }

    // One worker: without `block_in_place` the look would hold it, and the ticker with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn a_slow_look_leaves_the_runtime_running() {
        /// A drag reader whose look takes a while, as the Windows one may.
        struct Slow;
        impl DragDrop for Slow {
            fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
                std::thread::sleep(Duration::from_millis(300));
                Ok(None)
            }
            fn end_drag(&mut self) -> Result<(), PlatformError> {
                Ok(())
            }
        }
        // A task that ticks while the look runs on a worker.
        let ticks = Arc::new(Mutex::new(0_u32));
        let counter = ticks.clone();
        let ticker = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                *counter.lock().expect("not poisoned") += 1;
            }
        });
        let look = tokio::spawn(async {
            let mut drag = OffRuntime(Slow);
            drag.dragged_files()
        });
        assert_eq!(look.await.expect("looked").expect("no error"), None);
        ticker.abort();
        assert!(
            *ticks.lock().expect("not poisoned") >= 10,
            "the other tasks ran during the look"
        );
    }
}
