//! The clipboard wiring (M3-3): shares this PC's clipboard with the PC the pointer is with,
//! through `jc-core`'s [`ClipboardSync`] on this OS's clipboard ([`crate::platform`]).
//!
//! - **Which peer.** [`Active`] follows the crossing from the input messages, both the ones
//!   this PC sends (seen through [`Watched`], the link the input wiring sends on) and the
//!   ones it receives: an `Active` naming a peer makes that peer the one, an `Active`
//!   naming this PC makes the PC that sent the pointer here the one, and a `Leave` or a
//!   session's end with that peer makes none. So a copy made here goes to the PC this
//!   mouse drives, or to the PC that handed the pointer here; a copy made before crossing
//!   goes once the pointer crosses.
//! - **One thread.** The sync and the clipboard live on the `jc-clipboard-sync` thread: a
//!   read or write can take a while (an image converted to or from PNG), and must not hold
//!   a runtime worker the sessions need. Notes reach it in order on one channel.
//! - **Paced sending.** A copy goes to its peer one frame every [`CHUNK_GAP`], from a task
//!   per peer, so input sent on the same control stream waits behind at most the chunk in
//!   flight, not a whole image the stream has buffered (M3-1, #51). That caps a copy at
//!   about 8 MiB/s: a 16 MiB copy, the largest sent, takes about two seconds. A newer copy
//!   for the same peer replaces one still being sent; the peer drops the part it got when
//!   the new start arrives. A failed send drops the copy: its session is ending.
//! - **Pause** (M7-9). [`ClipboardWire::set_paused`] stops sharing: copies still being sent
//!   stop between frames, a copy made here goes nowhere, and a peer's copy is dropped, part
//!   by part, and never pasted. The active peer is still followed, so on resume the copy
//!   goes where the pointer is then, as a copy made before crossing does: the clipboard as
//!   it is at that moment, once that PC hasn't had it.
//! - **Agents** (ADR-0019). [`ClipboardWire::for_agents`] hands the agent wiring a writer
//!   for `set_clipboard`: its text or image goes on this PC's clipboard from the sync
//!   thread through `ClipboardSync::write_unshared`, which cancels any local copy still
//!   waiting to be shared, so it is never sent on to another PC.
//! - **Copied files** (ADR-0020). [`ClipboardWire::connect_files`] joins the clipboard to
//!   the transfer wiring. A copy of files goes as its list, paced like any copy; once the
//!   list's last frame is sent, its files go through the transfer wiring, each a row on the
//!   Transfers page, so the peer has the list before any file lands. Each file a peer sent
//!   is reported back once it has landed or failed, and once every file of the peer's list
//!   is settled the landed ones go on this PC's clipboard. A newer copy made here cancels
//!   the copied files still on their way, to every peer, and a newer copy on this PC, made
//!   here or arriving from any peer, cancels the files of a peer's copy still arriving here
//!   (#149). While paused, no files are sent
//!   (those still going are cancelled) and none reach the clipboard. An agent's
//!   `set_clipboard` isn't a copy of the user's, so it cancels nothing.
//! - **Only paired PCs.** The sync takes a copy only from a PC in the pairing store, and
//!   sends only to one (R-NET-003). Nothing here logs a copy's content.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::sync::mpsc::{self as std_mpsc, Receiver, Sender};
use std::time::Duration;

use jc_core::clipboard::{ClipboardSync, Outgoing, SyncError};
use jc_core::msg::{Activation, Clipboard as ClipboardMessage, Input, Message, Monitors, Stamp};
use jc_core::pairing::PairingStore;
use jc_core::platform::{Clipboard, ClipboardChanged, ClipboardContent, PlatformError, sink};
use jc_core::session::input::InputLink;
use jc_core::session::{Event, Peers};
use jc_core::settings::Fingerprint;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, error::TryRecvError};

use std::path::PathBuf;

use crate::wire::input::MonitorLink;
use crate::wire::transfer::{ClipboardFiles, Received, TransferWire};

/// The pause after each frame of a copy before the next. A chunk is 64 KiB, so a copy goes
/// at about 8 MiB/s, and input waits behind at most one chunk: about 5 ms on 100 Mbit/s,
/// under 1 ms on gigabit.
pub(crate) const CHUNK_GAP: Duration = Duration::from_millis(8);

/// How many clipboard changes may wait before more are dropped; one is enough to re-read.
const CHANGES: usize = 8;

/// Where a copy's messages go: the control stream of a peer's session.
pub(crate) trait ClipboardLink: Clone + Send + Sync + 'static {
    /// Sends `message` to `to`. Returns `false` when no session is open or the send failed.
    fn send_clipboard(
        &self,
        to: Fingerprint,
        message: Message,
    ) -> impl Future<Output = bool> + Send;
}

impl ClipboardLink for Peers {
    async fn send_clipboard(&self, to: Fingerprint, message: Message) -> bool {
        match self.connection(&to) {
            Some(connection) => connection.send(&message).await.is_ok(),
            None => false,
        }
    }
}

/// The peer this PC's copies go to, followed from the crossing's messages: the active PC
/// while this PC's input goes to it, or, while this PC is the active one, the PC that last
/// made it active. Only an activation later than the last one it saw counts, as in the
/// crossing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Active {
    me: Fingerprint,
    peer: Option<Fingerprint>,
    stamp: Option<Stamp>,
}

impl Active {
    /// Nobody active yet, on the PC `me`.
    pub(crate) const fn new(me: Fingerprint) -> Self {
        Self {
            me,
            peer: None,
            stamp: None,
        }
    }

    /// The peer this PC's copies go to now.
    pub(crate) const fn peer(&self) -> Option<Fingerprint> {
        self.peer
    }

    /// This PC sent `input` to `to`. Returns the new active peer when it changed.
    pub(crate) fn sent(&mut self, to: Fingerprint, input: &Input) -> Option<Option<Fingerprint>> {
        match input {
            Input::Active(activation) => self.activation(activation),
            // This PC, active, stops being so: the copies stop going to that peer.
            Input::Leave => self.ended(to),
            _ => None,
        }
    }

    /// This PC received `input` from `from`. Returns the new active peer when it changed.
    pub(crate) fn received(
        &mut self,
        from: Fingerprint,
        input: &Input,
    ) -> Option<Option<Fingerprint>> {
        match input {
            Input::Active(activation) => self.activation(activation),
            // The active PC stopped being active.
            Input::Leave => self.ended(from),
            _ => None,
        }
    }

    /// An activation sent or heard: a later one sets the peer.
    fn activation(&mut self, activation: &Activation) -> Option<Option<Fingerprint>> {
        if self.stamp.is_some_and(|seen| seen >= activation.stamp) {
            return None;
        }
        self.stamp = Some(activation.stamp);
        if activation.pc != self.me {
            self.set(Some(activation.pc))
        } else if activation.stamp.by != self.me {
            self.set(Some(activation.stamp.by))
        } else {
            // This PC took the pointer itself: the copies keep going where they went.
            None
        }
    }

    /// The crossing with `peer` ended, or its session did. Returns the new active peer when
    /// it changed.
    pub(crate) fn ended(&mut self, peer: Fingerprint) -> Option<Option<Fingerprint>> {
        if self.peer == Some(peer) {
            self.set(None)
        } else {
            None
        }
    }

    fn set(&mut self, peer: Option<Fingerprint>) -> Option<Option<Fingerprint>> {
        (self.peer != peer).then(|| {
            self.peer = peer;
            peer
        })
    }
}

/// What the sync thread is told.
#[derive(Debug)]
enum Note {
    /// The user copied something on this PC.
    Changed,
    /// This PC sent a crossing message.
    Sent { to: Fingerprint, input: Input },
    /// A peer sent a crossing message.
    Received { from: Fingerprint, input: Input },
    /// A peer sent part of a copy.
    Clipboard {
        from: Fingerprint,
        message: ClipboardMessage,
    },
    /// A peer's session ended, or its pairing was deleted.
    Ended(Fingerprint),
    /// Sharing was paused, or resumed.
    Paused(bool),
    /// An agent's `set_clipboard`: write it here, and say how that went.
    AgentWrite {
        content: ClipboardContent,
        done: Sender<Result<(), PlatformError>>,
    },
    /// The transfer wiring, for copied files.
    Files(ClipboardFiles),
    /// A file a peer sent landed or failed.
    Landed(Received),
    /// What hears whether the last copy of files was too large to share.
    Notice(Notice),
    /// The wiring is stopping.
    Stop,
}

/// Hears whether the last copy of files was too large to share (#148): `true` when one is
/// refused, `false` at the next copy.
struct Notice(Box<dyn FnMut(bool) + Send>);

impl std::fmt::Debug for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notice")
    }
}

/// The link the input wiring sends on, watched: each crossing message it sends is noted for
/// the clipboard before it goes out.
#[derive(Debug, Clone)]
pub(crate) struct Watched<L> {
    link: L,
    notes: Option<Sender<Note>>,
}

/// The peers' sessions as the input wiring's link, watched by `clipboard` when it runs.
pub(crate) fn watched(peers: &Peers, clipboard: Option<&ClipboardWire>) -> Watched<Peers> {
    Watched {
        link: peers.clone(),
        notes: clipboard.map(|wire| wire.notes.clone()),
    }
}

impl<L: InputLink> InputLink for Watched<L> {
    async fn send(&self, to: Fingerprint, input: Input) {
        if matches!(input, Input::Active(_) | Input::Leave)
            && let Some(notes) = &self.notes
        {
            // A stopped clipboard has nothing left to do with it.
            let _ = notes.send(Note::Sent { to, input });
        }
        self.link.send(to, input).await;
    }
}

impl<L: MonitorLink> MonitorLink for Watched<L> {
    async fn send_monitors(&self, to: Fingerprint, monitors: Monitors) {
        self.link.send_monitors(to, monitors).await;
    }
}

/// The running clipboard wiring. Dropping it stops the sync thread, and with it the
/// clipboard's watcher and every copy still being sent.
#[derive(Debug)]
pub(crate) struct ClipboardWire {
    notes: Sender<Note>,
}

impl ClipboardWire {
    /// Passes on a session event: crossing messages, clipboard messages, and sessions or
    /// pairings ending.
    pub(crate) fn event(&self, event: &Event) {
        let note = match event {
            Event::Received {
                from,
                message: Message::Input(input @ (Input::Active(_) | Input::Leave)),
            } => Note::Received {
                from: *from,
                input: *input,
            },
            Event::Received {
                from,
                message: Message::Clipboard(message),
            } => Note::Clipboard {
                from: *from,
                message: message.clone(),
            },
            Event::Disconnected(peer) | Event::Unpaired(peer) => Note::Ended(*peer),
            _ => return,
        };
        // A stopped thread has nothing left to do with it.
        let _ = self.notes.send(note);
    }

    /// A writer for agents' `set_clipboard` on this PC's clipboard ([module docs](self)).
    pub(crate) fn for_agents(&self) -> AgentClipboardWriter {
        AgentClipboardWriter {
            notes: self.notes.clone(),
        }
    }

    /// From now on, `notice` hears `true` when a copy of files is too large to share, and
    /// `false` at the next copy, so the tray can say so until then (#148). It hears only
    /// changes.
    pub(crate) fn on_files_too_large(&self, notice: impl FnMut(bool) + Send + 'static) {
        let _ = self.notes.send(Note::Notice(Notice(Box::new(notice))));
    }

    /// Sends copied files through `transfers`, and puts the files peers' copies land there
    /// on this PC's clipboard ([module docs](self)).
    pub(crate) fn connect_files(&self, transfers: &TransferWire) {
        let notes = self.notes.clone();
        let files = transfers.for_clipboard(move |received| {
            // A stopped thread has nothing left to do with it.
            let _ = notes.send(Note::Landed(received));
        });
        let _ = self.notes.send(Note::Files(files));
    }

    /// Pauses sharing, or resumes it ([module docs](self)).
    pub(crate) fn set_paused(&self, paused: bool) {
        // A stopped thread has nothing left to do with it.
        let _ = self.notes.send(Note::Paused(paused));
    }
}

impl Drop for ClipboardWire {
    fn drop(&mut self) {
        let _ = self.notes.send(Note::Stop);
    }
}

/// How long an agent's clipboard write may take before it counts as failed: an image is
/// converted from PNG on the sync thread.
const AGENT_WRITE_WAIT: Duration = Duration::from_secs(5);

/// Writes agents' `set_clipboard` on this PC's clipboard, through the sync thread.
#[derive(Debug)]
pub(crate) struct AgentClipboardWriter {
    notes: Sender<Note>,
}

impl AgentClipboardWriter {
    fn write(&self, content: ClipboardContent) -> Result<(), PlatformError> {
        let (done, result) = std_mpsc::channel();
        let gone = || PlatformError::Os {
            op: "write the clipboard",
            message: String::from("clipboard sharing has stopped"),
        };
        self.notes
            .send(Note::AgentWrite { content, done })
            .map_err(|_| gone())?;
        result.recv_timeout(AGENT_WRITE_WAIT).map_err(|_| gone())?
    }
}

impl jc_core::agents::AgentClipboard for AgentClipboardWriter {
    fn write_text(&mut self, text: &str) -> Result<(), PlatformError> {
        self.write(ClipboardContent::Text(text.to_owned()))
    }

    fn write_png(&mut self, png: &[u8]) -> Result<(), PlatformError> {
        self.write(ClipboardContent::Png(png.to_vec()))
    }
}

/// Starts clipboard sharing on this OS's clipboard and `peers`, or says why it is off.
/// Pairing and input sharing run either way.
pub(crate) fn start_os(peers: &Peers) -> Option<ClipboardWire> {
    let started = crate::platform::clipboard().and_then(|clipboard| {
        start(
            peers.fingerprint(),
            clipboard,
            peers.store().clone(),
            peers.clone(),
        )
    });
    match started {
        Ok(wire) => Some(wire),
        Err(e) => {
            eprintln!("jcontrol: clipboard sharing is off: {e}");
            None
        }
    }
}

/// Shares the clipboard of the PC `me`, `clipboard`, with the PCs paired in `store`,
/// sending through `link`. Must be
/// called inside a tokio runtime, which runs the paced sends.
///
/// # Errors
///
/// [`Clipboard::watch`]'s, and [`PlatformError::Os`] outside a runtime or when a thread
/// can't start.
pub(crate) fn start<C, L>(
    me: Fingerprint,
    mut clipboard: C,
    store: Arc<PairingStore>,
    link: L,
) -> Result<ClipboardWire, PlatformError>
where
    C: Clipboard + 'static,
    L: ClipboardLink,
{
    let runtime = Handle::try_current().map_err(|e| PlatformError::Os {
        op: "find the runtime for the clipboard",
        message: e.to_string(),
    })?;
    let (changes, changed) = sink(CHANGES);
    clipboard.watch(changes)?;
    let (notes, inbox) = std_mpsc::channel();
    let relay = notes.clone();
    // The watcher hands changes on a channel of their own; this thread puts them in line
    // with the other notes. It ends once the watcher or the sync thread is gone.
    std::thread::Builder::new()
        .name(String::from("jc-clipboard-relay"))
        .spawn(move || {
            while let Ok(ClipboardChanged) = changed.recv() {
                if relay.send(Note::Changed).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| PlatformError::Os {
            op: "spawn the clipboard relay thread",
            message: e.to_string(),
        })?;
    let sync = SyncThread {
        sync: ClipboardSync::new(clipboard, store),
        active: Active::new(me),
        link,
        runtime,
        senders: HashMap::new(),
        paused: false,
        files: None,
        notice: None,
        too_large: false,
    };
    std::thread::Builder::new()
        .name(String::from("jc-clipboard-sync"))
        .spawn(move || sync.run(&inbox))
        .map_err(|e| PlatformError::Os {
            op: "spawn the clipboard sync thread",
            message: e.to_string(),
        })?;
    Ok(ClipboardWire { notes })
}

/// The sync thread's state: the sync, who is active, a paced sender per peer, and whether
/// sharing is paused.
struct SyncThread<C, L> {
    sync: ClipboardSync<C>,
    active: Active,
    link: L,
    runtime: Handle,
    senders: HashMap<Fingerprint, UnboundedSender<Paced>>,
    /// While paused the sync has no active peer, whatever [`SyncThread::active`] says.
    paused: bool,
    /// The transfer wiring, once connected.
    files: Option<ClipboardFiles>,
    /// What hears whether the last copy of files was too large to share.
    notice: Option<Notice>,
    /// What it last heard.
    too_large: bool,
}

/// A copy for a paced sender: its messages, then the files they list, if any.
type Paced = (Vec<Message>, Option<(ClipboardFiles, Vec<PathBuf>)>);

impl<C: Clipboard, L: ClipboardLink> SyncThread<C, L> {
    fn run(mut self, inbox: &Receiver<Note>) {
        while let Ok(note) = inbox.recv() {
            let copied = matches!(note, Note::Changed);
            let result = match note {
                Note::Stop => break,
                Note::Changed => {
                    // A newer copy here cancels any copied files still on their way, to every
                    // peer (ADR-0020); its own files, if any, go once its list has. A change
                    // the sync then skips as the echo of a peer's copy is that peer's newer
                    // copy, which cancels them too.
                    if let Some(files) = &self.files {
                        files.cancel_all();
                    }
                    self.sync.local_changed()
                }
                Note::Sent { to, input } => {
                    let changed = self.active.sent(to, &input);
                    self.follow(changed)
                }
                Note::Received { from, input } => {
                    let changed = self.active.received(from, &input);
                    self.follow(changed)
                }
                Note::Clipboard { from, .. } if self.paused => {
                    // Dropped, with any part of a copy it sent before the pause.
                    self.sync.forget(&from);
                    Ok(None)
                }
                Note::Clipboard { from, message } => self.sync.receive(from, message).map(|_| None),
                Note::Ended(peer) => {
                    self.sync.forget(&peer);
                    // Its sender stops between frames; a later copy starts a new one.
                    self.senders.remove(&peer);
                    let changed = self.active.ended(peer);
                    self.follow(changed)
                }
                Note::Paused(paused) => self.pause(paused),
                Note::Files(files) => {
                    self.files = Some(files);
                    Ok(None)
                }
                Note::Notice(notice) => {
                    self.notice = Some(notice);
                    Ok(None)
                }
                // A file that lands while paused stays in the landing folder only.
                Note::Landed(_) if self.paused => Ok(None),
                Note::Landed(Received {
                    from,
                    name,
                    len,
                    landed,
                }) => match landed {
                    Some(path) => self.sync.file_landed(from, &name, len, path),
                    None => self.sync.file_failed(from, &name, len),
                }
                .map(|_| None),
                Note::AgentWrite { content, done } => {
                    // The agent wiring may have stopped waiting; then nobody needs it.
                    let _ = done.send(self.sync.write_unshared(&content).map_err(|e| match e {
                        SyncError::Platform(e) => e,
                        other => PlatformError::Os {
                            op: "write the clipboard",
                            message: other.to_string(),
                        },
                    }));
                    Ok(None)
                }
            };
            // Files of a peer's copy that a newer copy replaced would only land in the landing
            // folder: their transfers are cancelled (ADR-0020, #149).
            let dropped = self.sync.take_dropped_files();
            if let Some(files) = &self.files {
                files.cancel_incoming(
                    dropped
                        .into_iter()
                        .map(|(from, file)| (from, file.name, file.len))
                        .collect(),
                );
            }
            // A copy of files over the limits, refused at the copy or once a peer became
            // active, stays on the tray until the next copy (#148).
            if matches!(result, Err(SyncError::FilesTooLarge { .. })) {
                self.tell_too_large(true);
            } else if copied {
                self.tell_too_large(false);
            }
            match result {
                Ok(Some(outgoing)) => self.send(outgoing),
                Ok(None) => {}
                // The error names sizes and PCs, never the content.
                Err(e) => eprintln!("jcontrol: clipboard: {e}"),
            }
        }
    }

    /// Tells the notice whether the last copy of files was too large, if that changed.
    fn tell_too_large(&mut self, too_large: bool) {
        if self.too_large == too_large {
            return;
        }
        self.too_large = too_large;
        if let Some(notice) = self.notice.as_mut() {
            (notice.0)(too_large);
        }
    }

    /// Tells the sync the active peer changed to `changed`, if it did, unless sharing is
    /// paused.
    fn follow(
        &mut self,
        changed: Option<Option<Fingerprint>>,
    ) -> Result<Option<Outgoing>, SyncError> {
        match changed {
            Some(peer) if !self.paused => self.sync.set_active(peer),
            _ => Ok(None),
        }
    }

    /// Pauses sharing or resumes it. Pausing stops every copy being sent, between frames,
    /// and leaves the sync with no peer, so a local copy waits; resuming gives it back the
    /// active peer, which gets the waiting copy if it hasn't had it.
    fn pause(&mut self, paused: bool) -> Result<Option<Outgoing>, SyncError> {
        if self.paused == paused {
            return Ok(None);
        }
        self.paused = paused;
        if paused {
            self.senders.clear();
            if let Some(files) = &self.files {
                files.cancel_all();
            }
            self.sync.set_active(None)
        } else {
            self.sync.set_active(self.active.peer())
        }
    }

    /// Hands a copy, and the files it lists, to its peer's paced sender, starting one if
    /// needed.
    fn send(&mut self, outgoing: Outgoing) {
        let Outgoing { to, messages } = outgoing;
        // Without the transfer wiring the list still goes, and its files never land. Only tests
        // run that way: the app connects the transfer wiring before any copy can be made.
        let files = self
            .sync
            .take_files(&to)
            .and_then(|files| Some((self.files.clone()?, files.paths)));
        let messages = (messages, files);
        // A sender whose task ended hands the copy back, and a new one starts.
        let messages = match self.senders.get(&to) {
            Some(tx) => match tx.send(messages) {
                Ok(()) => return,
                Err(mpsc::error::SendError(messages)) => messages,
            },
            None => messages,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        self.runtime.spawn(pace(self.link.clone(), to, rx));
        // The receiver was just made and is alive, so this can't fail.
        let _ = tx.send(messages);
        self.senders.insert(to, tx);
    }
}

/// Sends each copy handed to it to `to`, one frame every [`CHUNK_GAP`], then hands the
/// files it lists to the transfer wiring. A newer copy replaces the one being sent, files
/// and all; a failed send drops it. Ends once its sender is dropped.
async fn pace<L: ClipboardLink>(link: L, to: Fingerprint, mut copies: UnboundedReceiver<Paced>) {
    let mut copy: VecDeque<Message> = VecDeque::new();
    let mut files = None;
    loop {
        if copy.is_empty() {
            match copies.recv().await {
                Some((next, next_files)) => (copy, files) = (next.into(), next_files),
                None => return,
            }
        }
        loop {
            match copies.try_recv() {
                Ok((next, next_files)) => (copy, files) = (next.into(), next_files),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let Some(message) = copy.pop_front() else {
            continue;
        };
        if !link.send_clipboard(to, message).await {
            copy.clear();
            files = None;
            continue;
        }
        if copy.is_empty() {
            if let Some((transfers, paths)) = files.take() {
                transfers.send(to, paths);
            }
        } else {
            tokio::time::sleep(CHUNK_GAP).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use jc_core::msg::{
        CLIPBOARD_CHUNK_LEN, ClipboardChunk, ClipboardFormat, ClipboardStart, Position,
    };
    use jc_core::platform::ClipboardContent;
    use jc_core::platform::fake::FakeClipboard;
    use jc_core::settings::{MemorySecretStore, PairedPc, Settings};
    use jc_proto::TagSecret;

    use super::*;
    use crate::wire::transfer::Recorded;

    /// Turns a hang into a failure; nothing waits this long when the code is right.
    const GUARD: Duration = Duration::from_secs(20);

    const A: Fingerprint = Fingerprint([0xA; 32]);
    const B: Fingerprint = Fingerprint([0xB; 32]);
    const C: Fingerprint = Fingerprint([0xC; 32]);
    const STRANGER: Fingerprint = Fingerprint([0xE; 32]);

    /// A's pointer crosses onto B: B is active.
    const ENTER: Input = activation(B, A, 1);
    /// B, active, stops being so.
    const LEAVE: Input = Input::Leave;

    /// `by`'s `seq`th activation, of `pc`.
    const fn activation(pc: Fingerprint, by: Fingerprint, seq: u64) -> Input {
        Input::Active(Activation {
            pc,
            at: Some(Position { x: 0, y: 500 }),
            stamp: Stamp { seq, by },
        })
    }

    /// A store with `peers` paired.
    fn store(peers: &[Fingerprint]) -> Arc<PairingStore> {
        let store = PairingStore::new(
            Settings::new("Desk"),
            Arc::new(MemorySecretStore::new()),
            None,
        );
        for &peer in peers {
            store
                .pair(
                    PairedPc {
                        fingerprint: peer,
                        name: String::from("peer"),
                        last_address: None,
                        swap_command_ctrl: true,
                    },
                    &TagSecret::from_bytes([1; 32]),
                )
                .expect("pairs");
        }
        Arc::new(store)
    }

    /// A PNG's signature and `len` bytes in all: the wiring never decodes the image.
    fn png(len: usize) -> ClipboardContent {
        let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        bytes.extend((0..len - bytes.len()).map(|i| u8::try_from(i % 251).expect("small")));
        ClipboardContent::Png(bytes)
    }

    fn text(s: &str) -> ClipboardContent {
        ClipboardContent::Text(s.to_owned())
    }

    /// One message on the in-memory network: who sent it, to whom, when it was sent.
    type Sent = (Fingerprint, Fingerprint, Instant, Message);

    /// An in-memory network: every message sent, with who sent it, to whom and when.
    #[derive(Debug, Clone)]
    struct Net {
        from: Fingerprint,
        sent: UnboundedSender<Sent>,
    }

    impl ClipboardLink for Net {
        async fn send_clipboard(&self, to: Fingerprint, message: Message) -> bool {
            self.sent
                .send((self.from, to, Instant::now(), message))
                .is_ok()
        }
    }

    impl InputLink for Net {
        async fn send(&self, to: Fingerprint, input: Input) {
            let _ = self
                .sent
                .send((self.from, to, Instant::now(), Message::Input(input)));
        }
    }

    impl MonitorLink for Net {
        async fn send_monitors(&self, to: Fingerprint, monitors: Monitors) {
            let _ = self
                .sent
                .send((self.from, to, Instant::now(), Message::Monitors(monitors)));
        }
    }

    /// One PC: its clipboard, its wiring, and the watched link its input would send on.
    struct Pc {
        me: Fingerprint,
        clipboard: FakeClipboard,
        wire: ClipboardWire,
        input: Watched<Net>,
    }

    fn pc(me: Fingerprint, peers: &[Fingerprint], net: &UnboundedSender<Sent>) -> Pc {
        let clipboard = FakeClipboard::default();
        let link = Net {
            from: me,
            sent: net.clone(),
        };
        let wire = start(me, clipboard.clone(), store(peers), link.clone()).expect("starts");
        let input = Watched {
            link,
            notes: Some(wire.notes.clone()),
        };
        Pc {
            me,
            clipboard,
            wire,
            input,
        }
    }

    /// Delivers what is sent, as each PC's sessions would, logging it, until `done` holds.
    async fn deliver_until(
        pcs: &[&Pc],
        net: &mut UnboundedReceiver<Sent>,
        log: &mut Vec<Sent>,
        mut done: impl FnMut(&[Sent]) -> bool,
    ) {
        tokio::time::timeout(GUARD, async {
            while !done(log) {
                let Ok(next) = tokio::time::timeout(Duration::from_millis(10), net.recv()).await
                else {
                    continue;
                };
                let sent = next.expect("the network stays up");
                let (from, to, _, message) = sent.clone();
                log.push(sent);
                if let Some(target) = pcs.iter().find(|p| p.me == to) {
                    target.wire.event(&Event::Received { from, message });
                }
            }
        })
        .await
        .expect("delivered in time");
    }

    /// Waits until `clipboard` holds `content`.
    async fn pasted(clipboard: &FakeClipboard, content: &ClipboardContent) {
        tokio::time::timeout(GUARD, async {
            while clipboard.content().as_ref() != Some(content) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("pasted in time");
    }

    fn is_clipboard(message: &Message) -> bool {
        matches!(message, Message::Clipboard(_))
    }

    #[test]
    fn the_active_peer_follows_the_crossing_both_ways() {
        // On A: A's pointer crosses onto B, then B hands it back.
        let mut active = Active::new(A);
        assert_eq!(active.sent(B, &ENTER), Some(Some(B)));
        assert_eq!(active.sent(C, &ENTER), None, "told to C too: no change");
        assert_eq!(
            active.sent(
                B,
                &Input::Motion(jc_core::msg::PointerMotion { dx: 1, dy: 0 })
            ),
            None
        );
        assert_eq!(active.received(B, &activation(A, B, 2)), None, "still B");
        // An older activation, heard late, changes nothing.
        assert_eq!(active.received(C, &activation(C, C, 1)), None);
        // B makes C active: copies go to C.
        assert_eq!(active.received(B, &activation(C, B, 3)), Some(Some(C)));
        // C's user takes the pointer to A with the home key... then A's own home key.
        assert_eq!(active.received(C, &activation(A, C, 4)), None);
        assert_eq!(active.sent(C, &activation(A, A, 5)), None);
        // C leaves: none.
        assert_eq!(active.received(B, &LEAVE), None);
        assert_eq!(active.received(C, &LEAVE), Some(None));
        assert_eq!(active.ended(C), None);
        // On B: A makes B active; B's copies go to A until A's session ends.
        let mut active = Active::new(B);
        assert_eq!(active.received(A, &ENTER), Some(Some(A)));
        assert_eq!(active.ended(A), Some(None));
        assert_eq!(active.peer(), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_copy_made_before_crossing_pastes_on_the_other_pc_and_back() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let a = pc(A, &[B], &sent);
        let b = pc(B, &[A], &sent);
        let mut log = Vec::new();

        // Copied on A while A's pointer is home: it waits.
        a.clipboard.user_copies(text("from A"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(net.try_recv().is_err(), "nothing goes with no active peer");

        // A's pointer crosses into B: the copy follows, and pastes on B.
        a.input.send(B, ENTER).await;
        deliver_until(&[&a, &b], &mut net, &mut log, |_| {
            b.clipboard.content() == Some(text("from A"))
        })
        .await;

        // Copied on B, which A drives: it goes to A, and pastes there.
        b.clipboard.user_copies(text("from B"));
        deliver_until(&[&a, &b], &mut net, &mut log, |_| {
            a.clipboard.content() == Some(text("from B"))
        })
        .await;

        // Applying B's copy on A isn't a copy made on A: nothing goes back to B.
        let before = log.iter().filter(|s| is_clipboard(&s.3)).count();
        tokio::time::sleep(Duration::from_millis(50)).await;
        while let Ok(more) = net.try_recv() {
            log.push(more);
        }
        assert_eq!(log.iter().filter(|s| is_clipboard(&s.3)).count(), before);

        // The pointer comes home: a copy on B stays on B.
        b.input.send(A, LEAVE).await;
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter().any(|s| s.3 == Message::Input(LEAVE))
        })
        .await;
        b.clipboard.user_copies(text("stays on B"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            net.try_recv().is_err(),
            "nothing goes once the pointer is home"
        );
        pasted(&a.clipboard, &text("from B")).await;
    }

    /// M7-9: while A is paused, with B driven from A, a copy on either PC stays where it was
    /// made; once A resumes, the copies follow the pointer again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_paused_pc_sends_no_copy_and_pastes_none() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let a = pc(A, &[B], &sent);
        let b = pc(B, &[A], &sent);
        let mut log = Vec::new();
        a.input.send(B, ENTER).await;
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter().any(|s| s.3 == Message::Input(ENTER))
        })
        .await;

        a.wire.set_paused(true);
        a.clipboard.user_copies(text("stays on A"));
        b.clipboard.user_copies(text("stays on B"));
        // B's copy reaches A's wiring, which drops it.
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter()
                .any(|s| s.1 == A && matches!(s.3, Message::Clipboard(_)))
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        while let Ok(more) = net.try_recv() {
            log.push(more);
        }
        assert!(
            !log.iter().any(|s| s.0 == A && is_clipboard(&s.3)),
            "nothing goes from a paused PC"
        );
        assert_eq!(a.clipboard.content(), Some(text("stays on A")));
        assert_eq!(b.clipboard.content(), Some(text("stays on B")));

        // Resumed with the pointer still on B: A's clipboard goes there, and B's copies come
        // back.
        a.wire.set_paused(false);
        deliver_until(&[&a, &b], &mut net, &mut log, |_| {
            b.clipboard.content() == Some(text("stays on A"))
        })
        .await;
        b.clipboard.user_copies(text("from B"));
        deliver_until(&[&a, &b], &mut net, &mut log, |_| {
            a.clipboard.content() == Some(text("from B"))
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_large_image_is_paced_and_input_goes_between_its_chunks() {
        let (sent, mut net) = mpsc::unbounded_channel();
        let a = pc(A, &[B], &sent);
        let b = pc(B, &[A], &sent);
        let mut log = Vec::new();
        a.input.send(B, ENTER).await;

        let chunks = 12;
        let image = png(chunks * CLIPBOARD_CHUNK_LEN);
        a.clipboard.user_copies(image.clone());
        // Once the copy is under way, the user moves the mouse on B.
        deliver_until(&[&a, &b], &mut net, &mut log, |log| {
            log.iter()
                .filter(|s| matches!(s.3, Message::Clipboard(ClipboardMessage::Chunk(_))))
                .count()
                >= 2
        })
        .await;
        let motion = Input::Motion(jc_core::msg::PointerMotion { dx: 3, dy: 0 });
        a.input.send(B, motion).await;
        deliver_until(&[&a, &b], &mut net, &mut log, |_| {
            b.clipboard.content().as_ref() == Some(&image)
        })
        .await;

        let frames: Vec<&Sent> = log.iter().filter(|s| is_clipboard(&s.3)).collect();
        assert_eq!(frames.len(), 1 + chunks, "a start, then every chunk");
        for pair in frames.windows(2) {
            assert!(
                pair[1].2.duration_since(pair[0].2) >= CHUNK_GAP,
                "frames go at most one per gap"
            );
        }
        let input_at = log
            .iter()
            .position(|s| s.3 == Message::Input(motion))
            .expect("the motion went");
        let last_chunk = log
            .iter()
            .rposition(|s| is_clipboard(&s.3))
            .expect("chunks went");
        assert!(input_at < last_chunk, "the input didn't wait for the copy");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_newer_copy_replaces_one_still_being_sent() {
        let (net_tx, mut net) = mpsc::unbounded_channel();
        let (tx, rx) = mpsc::unbounded_channel();
        let link = Net {
            from: A,
            sent: net_tx,
        };
        let pacer = tokio::spawn(pace(link, B, rx));
        let copy = |id: u32, chunks: usize| {
            let mut messages = vec![Message::Clipboard(ClipboardMessage::Start(
                ClipboardStart {
                    id,
                    format: ClipboardFormat::Text,
                    len: u32::try_from(chunks).expect("small"),
                },
            ))];
            messages.extend((0..chunks).map(|_| {
                Message::Clipboard(ClipboardMessage::Chunk(ClipboardChunk {
                    id,
                    bytes: vec![b'x'],
                }))
            }));
            messages
        };
        tx.send((copy(1, 50), None)).expect("sends");
        let first = tokio::time::timeout(GUARD, net.recv())
            .await
            .expect("in time");
        assert!(first.is_some());
        tx.send((copy(2, 2), None)).expect("sends");
        let mut ids = Vec::new();
        tokio::time::timeout(GUARD, async {
            while ids.iter().filter(|&&id| id == 2).count() < 3 {
                if let Some((_, _, _, Message::Clipboard(message))) = net.recv().await {
                    ids.push(match message {
                        ClipboardMessage::Start(start) => start.id,
                        ClipboardMessage::Chunk(chunk) => chunk.id,
                    });
                }
            }
        })
        .await
        .expect("the new copy went in time");
        // At most the one chunk of the old copy in flight, then the whole new one.
        assert!(ids.len() <= 4, "the old copy stopped: {ids:?}");
        assert_eq!(ids[ids.len() - 3..], [2, 2, 2]);

        // Once its sender is gone (the session ended, or the wiring stopped), it ends.
        drop(tx);
        tokio::time::timeout(GUARD, pacer)
            .await
            .expect("the pacer ends once its sender is gone")
            .expect("didn't panic");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_strangers_copy_is_never_pasted() {
        let (sent, _net) = mpsc::unbounded_channel();
        let a = pc(A, &[B], &sent);
        a.clipboard.user_copies(text("mine"));
        let id = 9;
        a.wire.event(&Event::Received {
            from: STRANGER,
            message: Message::Clipboard(ClipboardMessage::Start(ClipboardStart {
                id,
                format: ClipboardFormat::Text,
                len: 5,
            })),
        });
        a.wire.event(&Event::Received {
            from: STRANGER,
            message: Message::Clipboard(ClipboardMessage::Chunk(ClipboardChunk {
                id,
                bytes: b"taken".to_vec(),
            })),
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(a.clipboard.content(), Some(text("mine")));
    }

    /// A clipboard that also holds files: a [`FakeClipboard`] for text and images, and a
    /// list of paths, as a file manager's copy puts there.
    #[derive(Debug, Clone, Default)]
    struct FilesClipboard {
        inner: FakeClipboard,
        files: Arc<std::sync::Mutex<Option<Vec<PathBuf>>>>,
    }

    impl FilesClipboard {
        fn files(&self) -> Option<Vec<PathBuf>> {
            self.files.lock().expect("lock").clone()
        }
    }

    impl Clipboard for FilesClipboard {
        fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
            self.inner.read()
        }

        fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
            *self.files.lock().expect("lock") = None;
            self.inner.write(content)
        }

        fn read_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
            Ok(self.files())
        }

        fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), PlatformError> {
            *self.files.lock().expect("lock") = Some(paths.to_vec());
            Ok(())
        }

        fn watch(
            &mut self,
            sink: jc_core::platform::Sink<ClipboardChanged>,
        ) -> Result<(), PlatformError> {
            self.inner.watch(sink)
        }
    }

    #[tokio::test]
    async fn copied_files_go_after_their_list_and_paste_once_they_land() {
        let (net, mut wire) = mpsc::unbounded_channel();
        let src = tempfile::tempdir().expect("scratch folder");
        let paths = vec![src.path().join("a.txt"), src.path().join("b.txt")];
        std::fs::write(&paths[0], b"one").expect("writes");
        std::fs::write(&paths[1], b"three").expect("writes");

        let a_clip = FilesClipboard::default();
        let a_wire = start(
            A,
            a_clip.clone(),
            store(&[B]),
            Net {
                from: A,
                sent: net.clone(),
            },
        )
        .expect("starts");
        let (a_files, mut a_sent) = ClipboardFiles::recording();
        a_wire.notes.send(Note::Files(a_files)).expect("sends");
        let b_clip = FilesClipboard::default();
        let b_wire = start(
            B,
            b_clip.clone(),
            store(&[A]),
            Net {
                from: B,
                sent: net.clone(),
            },
        )
        .expect("starts");

        // A's user copies two files in a file manager, then the pointer crosses to B.
        *a_clip.files.lock().expect("lock") = Some(paths.clone());
        a_clip.inner.user_copies(text("a.txt b.txt"));
        a_wire
            .notes
            .send(Note::Sent {
                to: B,
                input: ENTER,
            })
            .expect("sends");

        // The list reaches B before A hands the files to the transfer wiring.
        let mut log = Vec::new();
        let start = tokio::time::timeout(GUARD, async {
            loop {
                tokio::select! {
                    next = wire.recv() => {
                        let (from, to, _, message) = next.expect("the network stays up");
                        assert_eq!((from, to), (A, B));
                        log.push(message.clone());
                        b_wire.event(&Event::Received { from, message });
                    }
                    // The copy's cancel of what came before comes first.
                    sent = a_sent.recv() => if let Recorded::Send(to, files) = sent.expect("recorded") {
                        return (to, files);
                    },
                }
            }
        })
        .await
        .expect("sent in time");
        // Every frame of the list went out before the files were handed over.
        while let Ok((from, _, _, message)) = wire.try_recv() {
            log.push(message.clone());
            b_wire.event(&Event::Received { from, message });
        }
        assert!(log.len() >= 2, "a start and its chunks");
        assert!(matches!(
            log.first(),
            Some(Message::Clipboard(ClipboardMessage::Start(
                ClipboardStart {
                    format: ClipboardFormat::Files,
                    ..
                }
            )))
        ));
        assert_eq!(start, (B, paths));

        // B pastes them once both have landed, and not before.
        let landed = |name: &str, len: u64| Received {
            from: A,
            name: name.to_owned(),
            len,
            landed: Some(PathBuf::from(format!("/landing/{name}"))),
        };
        b_wire
            .notes
            .send(Note::Landed(landed("a.txt", 3)))
            .expect("sends");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(b_clip.files(), None);
        b_wire
            .notes
            .send(Note::Landed(landed("b.txt", 5)))
            .expect("sends");
        tokio::time::timeout(GUARD, async {
            while b_clip.files().is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("pasted in time");
        assert_eq!(
            b_clip.files(),
            Some(vec![
                PathBuf::from("/landing/a.txt"),
                PathBuf::from("/landing/b.txt")
            ])
        );

        // Pausing A cancels its copied files still going.
        a_wire.set_paused(true);
        let cancelled = tokio::time::timeout(GUARD, a_sent.recv())
            .await
            .expect("in time");
        assert_eq!(cancelled, Some(Recorded::Cancel));
    }

    /// What the transfer wiring is told next.
    async fn next(
        sent: &mut UnboundedReceiver<crate::wire::transfer::Recorded>,
    ) -> crate::wire::transfer::Recorded {
        tokio::time::timeout(GUARD, sent.recv())
            .await
            .expect("in time")
            .expect("recorded")
    }

    #[tokio::test]
    async fn a_newer_copy_here_cancels_copied_files_still_going() {
        let (net, mut wire) = mpsc::unbounded_channel();
        let src = tempfile::tempdir().expect("scratch folder");
        let path = src.path().join("big.iso");
        std::fs::write(&path, b"lots").expect("writes");
        let a_clip = FilesClipboard::default();
        let a_wire =
            start(A, a_clip.clone(), store(&[B]), Net { from: A, sent: net }).expect("starts");
        let (a_files, mut a_sent) = ClipboardFiles::recording();
        a_wire.notes.send(Note::Files(a_files)).expect("sends");
        a_wire
            .notes
            .send(Note::Sent {
                to: B,
                input: ENTER,
            })
            .expect("sends");
        *a_clip.files.lock().expect("lock") = Some(vec![path.clone()]);
        a_clip.inner.user_copies(text("big.iso"));
        // Drain the network so the paced sender runs.
        tokio::spawn(async move { while wire.recv().await.is_some() {} });
        assert_eq!(
            next(&mut a_sent).await,
            Recorded::Cancel,
            "the copy first cancels what came before"
        );
        assert_eq!(next(&mut a_sent).await, Recorded::Send(B, vec![path]));

        // The user copies text: the files still going are cancelled.
        *a_clip.files.lock().expect("lock") = None;
        a_clip.inner.user_copies(text("just text"));
        assert_eq!(next(&mut a_sent).await, Recorded::Cancel);
    }

    #[tokio::test]
    async fn a_newer_copy_here_cancels_a_peers_files_still_arriving() {
        // #149: A's copy of two files reaches B; one lands, then B's user copies text, so
        // the other, still arriving, is cancelled.
        let (net, mut wire) = mpsc::unbounded_channel();
        let src = tempfile::tempdir().expect("scratch folder");
        let paths = vec![src.path().join("a.txt"), src.path().join("b.txt")];
        std::fs::write(&paths[0], b"one").expect("writes");
        std::fs::write(&paths[1], b"three").expect("writes");
        let a_clip = FilesClipboard::default();
        let a_wire = start(
            A,
            a_clip.clone(),
            store(&[B]),
            Net {
                from: A,
                sent: net.clone(),
            },
        )
        .expect("starts");
        let b_clip = FilesClipboard::default();
        let b_wire =
            start(B, b_clip.clone(), store(&[A]), Net { from: B, sent: net }).expect("starts");
        let (b_files, mut b_sent) = ClipboardFiles::recording();
        b_wire.notes.send(Note::Files(b_files)).expect("sends");
        a_wire
            .notes
            .send(Note::Sent {
                to: B,
                input: ENTER,
            })
            .expect("sends");
        *a_clip.files.lock().expect("lock") = Some(paths);
        a_clip.inner.user_copies(text("a.txt b.txt"));

        // Deliver A's frames to B until the whole list is there.
        tokio::time::timeout(GUARD, async {
            let mut left = None;
            loop {
                let (from, to, _, message) = wire.recv().await.expect("the network stays up");
                if (from, to) != (A, B) {
                    continue;
                }
                match &message {
                    Message::Clipboard(ClipboardMessage::Start(start)) => {
                        left = Some(usize::try_from(start.len).expect("small"));
                    }
                    Message::Clipboard(ClipboardMessage::Chunk(chunk)) => {
                        left = left.map(|left| left - chunk.bytes.len());
                    }
                    _ => {}
                }
                b_wire.event(&Event::Received { from, message });
                if left == Some(0) {
                    break;
                }
            }
        })
        .await
        .expect("the list arrived in time");

        b_wire
            .notes
            .send(Note::Landed(Received {
                from: A,
                name: String::from("a.txt"),
                len: 3,
                landed: Some(PathBuf::from("/landing/a.txt")),
            }))
            .expect("sends");
        b_clip.inner.user_copies(text("newer"));
        let cancelled = tokio::time::timeout(GUARD, async {
            loop {
                if let Recorded::CancelIncoming(files) = b_sent.recv().await.expect("recorded") {
                    return files;
                }
            }
        })
        .await
        .expect("cancelled in time");
        assert_eq!(cancelled, [(A, String::from("b.txt"), 5)]);
        assert_eq!(b_clip.files(), None);
    }

    /// What the notice hears next.
    async fn heard_next(hearing: &mut UnboundedReceiver<bool>) -> bool {
        tokio::time::timeout(GUARD, hearing.recv())
            .await
            .expect("in time")
            .expect("heard")
    }

    #[tokio::test]
    async fn a_copy_of_files_too_large_shows_until_the_next_copy() {
        // #148: the tray hears of a refused copy of files, and of the next copy.
        let (net, mut wire) = mpsc::unbounded_channel();
        tokio::spawn(async move { while wire.recv().await.is_some() {} });
        let src = tempfile::tempdir().expect("scratch folder");
        let big = src.path().join("disk.img");
        // Sparse: over the limit without writing it.
        std::fs::File::create(&big)
            .expect("creates")
            .set_len(jc_core::msg::MAX_CLIPBOARD_FILES_LEN + 1)
            .expect("sized");
        let clip = FilesClipboard::default();
        let a = start(A, clip.clone(), store(&[B]), Net { from: A, sent: net }).expect("starts");
        let (heard, mut hearing) = mpsc::unbounded_channel();
        a.on_files_too_large(move |too_large| {
            let _ = heard.send(too_large);
        });
        a.notes
            .send(Note::Sent {
                to: B,
                input: ENTER,
            })
            .expect("sends");
        *clip.files.lock().expect("lock") = Some(vec![big]);
        clip.inner.user_copies(text("disk.img"));
        assert!(heard_next(&mut hearing).await);

        // The next copy, shared or not, takes it away; only changes are heard.
        *clip.files.lock().expect("lock") = None;
        clip.inner.user_copies(text("small"));
        assert!(!heard_next(&mut hearing).await);
        clip.inner.user_copies(text("smaller"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(hearing.try_recv().is_err(), "no change, nothing heard");
    }

    #[tokio::test]
    async fn files_that_land_while_paused_never_reach_the_clipboard() {
        let (net, _wire) = mpsc::unbounded_channel();
        let b_clip = FilesClipboard::default();
        let b_wire =
            start(B, b_clip.clone(), store(&[A]), Net { from: B, sent: net }).expect("starts");
        b_wire.set_paused(true);
        b_wire
            .notes
            .send(Note::Landed(Received {
                from: A,
                name: String::from("x"),
                len: 1,
                landed: Some(PathBuf::from("/landing/x")),
            }))
            .expect("sends");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(b_clip.files(), None);
    }
}
