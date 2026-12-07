//! The shared clipboard: a copy made on this PC goes to the active peer, and a paired PC's
//! copy goes on this PC's clipboard (PRODUCT › Features, M3).
//!
//! [`ClipboardSync`] holds the rules and no I/O, so they are tested without a network; the
//! app wires it to the platform's [`Clipboard`], to [`Peers`] and to whatever decides which
//! peer is active:
//!
//! - **Send on a local copy.** [`ClipboardSync::local_changed`] runs on each
//!   [`ClipboardChanged`] and returns the copy, as [`Outgoing`] messages, for the active peer.
//!   With no active peer the copy waits; [`ClipboardSync::set_active`] sends it once a peer
//!   becomes active, so a copy made before the pointer crossed still pastes there. Each peer
//!   is sent a copy once.
//! - **Apply incoming.** [`ClipboardSync::receive`] gathers a peer's chunks and, once a copy
//!   is complete, writes it to the clipboard. Only a PC in the pairing store counts
//!   (R-NET-003); anything else is refused before a byte is kept.
//! - **Never echo.** The platform doesn't report its own writes as copies (the [`Clipboard`]
//!   contract). On top of that, a peer's copy cancels any local copy still waiting to be sent,
//!   and a reported change whose content is the copy just applied isn't sent, so a platform
//!   that does report its writes can't bounce a copy back.
//! - **Unshared writes.** [`ClipboardSync::write_unshared`] puts an agent's text or image on
//!   the clipboard (ADR-0019) with the same bookkeeping as a peer's copy, so it never goes
//!   on to another PC: not as the waiting copy, and not as a reported change.
//! - **Size.** A copy over [`MAX_CLIPBOARD_LEN`] isn't sent ([`SyncError::TooLarge`]), and an
//!   incoming start that announces more is refused.
//!
//! **Files** (ADR-0020). A copy of files ([`Clipboard::read_files`], read before text, since
//! a Linux file manager offers the paths as text too) goes as the same start and chunks,
//! holding a [`ClipboardFiles`] list of names and sizes, never the paths. Folders are left
//! out, as a drag leaves them out, and a copy of only folders isn't shared. Over
//! [`MAX_CLIPBOARD_FILES`] files or [`MAX_CLIPBOARD_FILES_LEN`] bytes together isn't sent
//! ([`SyncError::FilesTooLarge`]); the user drags it instead.
//!
//! - **Sending.** After sending the [`Outgoing`] messages, the app takes the files with
//!   [`ClipboardSync::take_files`] and sends each on a transfer stream of its own, in order,
//!   as a dropped file goes. A newer [`Outgoing`] for the same peer means the files still
//!   on their way to it are cancelled.
//! - **Landing.** The receiver keeps the list ([`ClipboardSync::expects_file`]); the app
//!   lands each matching transfer in the landing folder and reports it with
//!   [`ClipboardSync::file_landed`] or [`ClipboardSync::file_failed`]. Once every file has
//!   landed or failed, the landed ones go on the clipboard
//!   ([`Clipboard::write_files`]); until then the clipboard keeps what it held.
//! - **Cancelling.** A newer copy on either PC, from this PC or any peer, drops the list:
//!   files of it that land later stay in the landing folder but don't reach the clipboard.
//!   The files of a dropped list still on their way are handed out once with
//!   [`ClipboardSync::take_dropped_files`], so the app can cancel their transfers (#149).

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::Arc;

use jc_net::transport::TransportError;
use jc_proto::codec;
use jc_proto::msg::{
    CLIPBOARD_CHUNK_LEN, Clipboard as ClipboardMessage, ClipboardChunk, ClipboardFile,
    ClipboardFiles, ClipboardFormat, ClipboardStart, MAX_CLIPBOARD_FILES, MAX_CLIPBOARD_FILES_LEN,
    MAX_CLIPBOARD_LEN, Message,
};

use crate::pairing::PairingStore;
use crate::platform::{Clipboard, ClipboardContent, PlatformError};
use crate::session::Peers;
use crate::settings::Fingerprint;

/// The first eight bytes of every PNG file.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Why a copy wasn't sent or applied.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SyncError {
    /// The clipboard couldn't be read or written.
    #[error(transparent)]
    Platform(#[from] PlatformError),
    /// The copy is over [`MAX_CLIPBOARD_LEN`] bytes, so it isn't shared.
    #[error("the copy is {len} bytes, over the {MAX_CLIPBOARD_LEN}-byte limit")]
    TooLarge {
        /// Its size in bytes, as text or PNG.
        len: usize,
    },
    /// The copy holds over [`MAX_CLIPBOARD_FILES`] files or over [`MAX_CLIPBOARD_FILES_LEN`]
    /// bytes of them, so it isn't shared; the user drags the files instead.
    #[error("the copy holds {count} files of {len} bytes, over the clipboard's file limits")]
    FilesTooLarge {
        /// How many files it holds, folders left out.
        count: usize,
        /// Their length together, in bytes.
        len: u64,
    },
    /// The PC isn't paired, so nothing is sent to it or taken from it.
    #[error("not a paired PC")]
    NotPaired(Fingerprint),
    /// The PC broke the chunk exchange, or sent bytes that aren't the format it named. The
    /// copy it was sending is dropped.
    #[error("the other PC broke the clipboard exchange: {0}")]
    Protocol(&'static str),
    /// No session is open with the PC.
    #[error("not connected to the PC")]
    NotConnected(Fingerprint),
    /// The session failed while the copy was being sent.
    #[error(transparent)]
    Transport(#[from] TransportError),
}

/// A copy to send: its messages, in order, for one peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// The peer it goes to.
    pub to: Fingerprint,
    /// A [`ClipboardStart`], then its chunks.
    pub messages: Vec<Message>,
}

impl Outgoing {
    /// Sends the messages on the open session with [`Outgoing::to`], one frame at a time.
    /// Input sent meanwhile can go between chunks, but waits behind any chunks the stream
    /// has already buffered (up to its flow-control window), so a large copy can delay input
    /// by that much; the app's wiring paces or measures this (M3-3).
    ///
    /// # Errors
    /// [`SyncError::NotConnected`] with no open session, and [`SyncError::Transport`] if the
    /// session fails; the peer drops the part it got once the next copy starts.
    pub async fn send(&self, peers: &Peers) -> Result<(), SyncError> {
        let connection = peers
            .connection(&self.to)
            .ok_or(SyncError::NotConnected(self.to))?;
        for message in &self.messages {
            connection.send(message).await?;
        }
        Ok(())
    }
}

/// Copied files to send to a peer, each on a transfer stream of its own, after the
/// [`Outgoing`] that listed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesToSend {
    /// The peer they go to.
    pub to: Fingerprint,
    /// The [`ClipboardStart::id`] of the copy that listed them. A later copy to the same
    /// peer has another id, and these files' transfers are then cancelled.
    pub id: u32,
    /// The files, in the order of the list, as local paths.
    pub paths: Vec<PathBuf>,
}

/// What a local copy holds.
#[derive(Debug, Hash)]
enum Copied {
    /// Text or an image.
    Content(ClipboardContent),
    /// Files, as local paths.
    Files(Vec<PathBuf>),
}

/// One file of a peer's copy, and what became of it.
#[derive(Debug)]
struct Expected {
    file: ClipboardFile,
    /// `None` while it is on its way; then where it landed, or `None` inside if it failed.
    landed: Option<Option<PathBuf>>,
}

/// A copy arriving from a peer.
#[derive(Debug)]
struct Incoming {
    id: u32,
    format: ClipboardFormat,
    len: usize,
    bytes: Vec<u8>,
}

/// The shared clipboard's state on this PC. See the [module docs](self).
#[derive(Debug)]
pub struct ClipboardSync<C> {
    clipboard: C,
    store: Arc<PairingStore>,
    active: Option<Fingerprint>,
    /// How many local copies have been seen.
    copies: u64,
    /// The local copy waiting to be shared, by its count; `None` once a peer's copy replaced
    /// it on the clipboard.
    waiting: Option<u64>,
    /// The last local copy, by its count, each peer was sent.
    sent: HashMap<Fingerprint, u64>,
    /// The hash of the copy last applied from a peer, until a change reports it.
    applied: Option<u64>,
    hasher: RandomState,
    next_id: u32,
    incoming: HashMap<Fingerprint, Incoming>,
    /// Files the latest copy to each peer listed, until the app takes them.
    files_out: HashMap<Fingerprint, FilesToSend>,
    /// The files of the latest copy from a peer, while they land.
    files_in: Option<(Fingerprint, Vec<Expected>)>,
    /// Files of dropped lists that were still on their way, with their senders, until the
    /// app takes them.
    files_dropped: Vec<(Fingerprint, ClipboardFile)>,
}

impl<C: Clipboard> ClipboardSync<C> {
    /// Shares `clipboard` with the PCs paired in `store`. The caller watches the clipboard
    /// ([`Clipboard::watch`]) and calls [`ClipboardSync::local_changed`] on each change.
    #[must_use]
    pub fn new(clipboard: C, store: Arc<PairingStore>) -> Self {
        Self {
            clipboard,
            store,
            active: None,
            copies: 0,
            waiting: None,
            sent: HashMap::new(),
            applied: None,
            hasher: RandomState::new(),
            next_id: 0,
            incoming: HashMap::new(),
            files_out: HashMap::new(),
            files_in: None,
            files_dropped: Vec::new(),
        }
    }

    /// The clipboard this shares.
    pub fn clipboard(&mut self) -> &mut C {
        &mut self.clipboard
    }

    /// The peer a local copy goes to, if any.
    #[must_use]
    pub const fn active(&self) -> Option<Fingerprint> {
        self.active
    }

    /// Sets the peer local copies go to: the PC the pointer and keyboard went to, or the PC
    /// controlling this one; `None` while this PC uses its own. When a peer becomes active
    /// and hasn't had the latest local copy, returns that copy for it.
    ///
    /// # Errors
    /// As [`ClipboardSync::local_changed`]. The peer is active either way.
    pub fn set_active(&mut self, peer: Option<Fingerprint>) -> Result<Option<Outgoing>, SyncError> {
        self.active = peer;
        self.send_waiting()
    }

    /// The user copied something on this PC: reads it and returns it for the active peer.
    /// Returns `None` with no active peer (the copy waits for one), when the clipboard holds
    /// nothing JControl shares, or when the change is the copy just applied from a peer.
    ///
    /// # Errors
    /// [`SyncError::Platform`] if the clipboard can't be read, [`SyncError::TooLarge`] for a
    /// copy over the limit, and [`SyncError::NotPaired`] if the active peer was unpaired.
    pub fn local_changed(&mut self) -> Result<Option<Outgoing>, SyncError> {
        if let Some(applied) = self.applied.take()
            && let Some(copied) = self.read_local()?
            && self.hasher.hash_one(&copied) == applied
        {
            return Ok(None);
        }
        self.drop_files_in();
        self.copies += 1;
        self.waiting = Some(self.copies);
        self.send_waiting()
    }

    /// Returns the waiting local copy for the active peer, if it hasn't had it.
    fn send_waiting(&mut self) -> Result<Option<Outgoing>, SyncError> {
        let (Some(peer), Some(copy)) = (self.active, self.waiting) else {
            return Ok(None);
        };
        if self.sent.get(&peer).is_some_and(|&sent| sent >= copy) {
            return Ok(None);
        }
        if self.store.paired_pc(&peer).is_none() {
            return Err(SyncError::NotPaired(peer));
        }
        let Some(copied) = self.read_local()? else {
            return Ok(None);
        };
        // The copy counts as handled for this peer whether or not it fits.
        self.sent.insert(peer, copy);
        self.files_out.remove(&peer);
        let (format, bytes, paths) = match copied {
            Copied::Content(ClipboardContent::Text(text)) => {
                (ClipboardFormat::Text, text.into_bytes(), None)
            }
            Copied::Content(ClipboardContent::Png(png)) => (ClipboardFormat::Png, png, None),
            Copied::Files(paths) => {
                let Some((list, paths)) = file_list(paths)? else {
                    return Ok(None);
                };
                let bytes = codec::encode(&list)
                    .map_err(|_| SyncError::Protocol("a file list that can't be encoded"))?;
                (ClipboardFormat::Files, bytes, Some(paths))
            }
        };
        let len = u32::try_from(bytes.len())
            .ok()
            .filter(|&len| len <= MAX_CLIPBOARD_LEN)
            .ok_or(SyncError::TooLarge { len: bytes.len() })?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if let Some(paths) = paths {
            self.files_out.insert(
                peer,
                FilesToSend {
                    to: peer,
                    id,
                    paths,
                },
            );
        }
        let mut messages = Vec::with_capacity(1 + bytes.len().div_ceil(CLIPBOARD_CHUNK_LEN));
        messages.push(Message::Clipboard(ClipboardMessage::Start(
            ClipboardStart { id, format, len },
        )));
        messages.extend(bytes.chunks(CLIPBOARD_CHUNK_LEN).map(|chunk| {
            Message::Clipboard(ClipboardMessage::Chunk(ClipboardChunk {
                id,
                bytes: chunk.to_vec(),
            }))
        }));
        Ok(Some(Outgoing { to: peer, messages }))
    }

    /// What the clipboard holds: files first, then text or an image.
    fn read_local(&mut self) -> Result<Option<Copied>, SyncError> {
        if let Some(paths) = self.clipboard.read_files()?
            && !paths.is_empty()
        {
            return Ok(Some(Copied::Files(paths)));
        }
        Ok(self.clipboard.read()?.map(Copied::Content))
    }

    /// The files the latest [`Outgoing`] to `peer` listed, for the app to send after its
    /// messages. Each copy's files are handed out once.
    pub fn take_files(&mut self, peer: &Fingerprint) -> Option<FilesToSend> {
        self.files_out.remove(peer)
    }

    /// Whether a file named `name`, `len` bytes long, that `from` offers on a transfer
    /// stream belongs to the copy of files on its way from it, and hasn't landed yet.
    #[must_use]
    pub fn expects_file(&self, from: &Fingerprint, name: &str, len: u64) -> bool {
        self.files_in.as_ref().is_some_and(|(peer, files)| {
            peer == from && files.iter().any(|expected| expected.waits_for(name, len))
        })
    }

    /// A file of the copy on its way from `from` landed at `path`. Once every file of the
    /// copy has landed or failed, puts the landed ones on the clipboard and returns `true`.
    /// A file the copy doesn't list, or no longer waits for, changes nothing.
    ///
    /// # Errors
    /// [`SyncError::NotPaired`] if `from` isn't paired, and [`SyncError::Platform`] if the
    /// clipboard can't be written.
    pub fn file_landed(
        &mut self,
        from: Fingerprint,
        name: &str,
        len: u64,
        path: PathBuf,
    ) -> Result<bool, SyncError> {
        self.settle(from, name, len, Some(path))
    }

    /// A file of the copy on its way from `from` didn't land: refused, cancelled or failed.
    /// Returns as [`ClipboardSync::file_landed`].
    ///
    /// # Errors
    /// As [`ClipboardSync::file_landed`].
    pub fn file_failed(
        &mut self,
        from: Fingerprint,
        name: &str,
        len: u64,
    ) -> Result<bool, SyncError> {
        self.settle(from, name, len, None)
    }

    fn settle(
        &mut self,
        from: Fingerprint,
        name: &str,
        len: u64,
        landed: Option<PathBuf>,
    ) -> Result<bool, SyncError> {
        if self.store.paired_pc(&from).is_none() {
            return Err(SyncError::NotPaired(from));
        }
        let Some((peer, files)) = self.files_in.as_mut() else {
            return Ok(false);
        };
        if *peer != from {
            return Ok(false);
        }
        let Some(expected) = files
            .iter_mut()
            .find(|expected| expected.waits_for(name, len))
        else {
            return Ok(false);
        };
        expected.landed = Some(landed);
        if files.iter().any(|expected| expected.landed.is_none()) {
            return Ok(false);
        }
        let Some((_, files)) = self.files_in.take() else {
            return Ok(false);
        };
        let paths: Vec<PathBuf> = files
            .into_iter()
            .filter_map(|expected| expected.landed.flatten())
            .collect();
        if paths.is_empty() {
            return Ok(false);
        }
        self.clipboard.write_files(&paths)?;
        self.applied = Some(self.hasher.hash_one(Copied::Files(paths)));
        Ok(true)
    }

    /// Takes a clipboard message from `from`. Once a copy is complete, writes it to the
    /// clipboard and returns `true`.
    ///
    /// # Errors
    /// [`SyncError::NotPaired`] if `from` isn't paired: nothing it sent is kept.
    /// [`SyncError::Protocol`] for a chunk of no started copy, more bytes than announced, a
    /// start over the limit, or a complete copy that isn't the format it named; the copy is
    /// dropped. [`SyncError::Platform`] if the clipboard can't be written.
    pub fn receive(
        &mut self,
        from: Fingerprint,
        message: ClipboardMessage,
    ) -> Result<bool, SyncError> {
        if self.store.paired_pc(&from).is_none() {
            self.incoming.remove(&from);
            return Err(SyncError::NotPaired(from));
        }
        match message {
            ClipboardMessage::Start(start) => {
                self.incoming.remove(&from);
                // A newer copy from the PC that was sending files replaces them.
                if self
                    .files_in
                    .as_ref()
                    .is_some_and(|(peer, _)| *peer == from)
                {
                    self.drop_files_in();
                }
                if start.len > MAX_CLIPBOARD_LEN {
                    return Err(SyncError::Protocol("a copy over the size limit"));
                }
                let len = usize::try_from(start.len)
                    .map_err(|_| SyncError::Protocol("a copy over the size limit"))?;
                self.incoming.insert(
                    from,
                    Incoming {
                        id: start.id,
                        format: start.format,
                        len,
                        bytes: Vec::with_capacity(len.min(CLIPBOARD_CHUNK_LEN)),
                    },
                );
            }
            ClipboardMessage::Chunk(chunk) => {
                let Some(incoming) = self.incoming.get_mut(&from) else {
                    return Err(SyncError::Protocol("a chunk of no copy"));
                };
                if chunk.id != incoming.id {
                    self.incoming.remove(&from);
                    return Err(SyncError::Protocol("a chunk of another copy"));
                }
                if chunk.bytes.len() > CLIPBOARD_CHUNK_LEN {
                    self.incoming.remove(&from);
                    return Err(SyncError::Protocol("a chunk over the chunk limit"));
                }
                if chunk.bytes.len() > incoming.len - incoming.bytes.len() {
                    self.incoming.remove(&from);
                    return Err(SyncError::Protocol("more bytes than announced"));
                }
                incoming.bytes.extend_from_slice(&chunk.bytes);
            }
        }
        let complete = self
            .incoming
            .get(&from)
            .is_some_and(|incoming| incoming.bytes.len() == incoming.len);
        if !complete {
            return Ok(false);
        }
        let Some(incoming) = self.incoming.remove(&from) else {
            return Ok(false);
        };
        let content = match incoming.format {
            ClipboardFormat::Text => ClipboardContent::Text(
                String::from_utf8(incoming.bytes)
                    .map_err(|_| SyncError::Protocol("text that isn't UTF-8"))?,
            ),
            ClipboardFormat::Png => {
                if !incoming.bytes.starts_with(&PNG_SIGNATURE) {
                    return Err(SyncError::Protocol("an image that isn't a PNG"));
                }
                ClipboardContent::Png(incoming.bytes)
            }
            ClipboardFormat::Files => {
                let list: ClipboardFiles = codec::decode(&incoming.bytes)
                    .map_err(|_| SyncError::Protocol("a file list that doesn't decode"))?;
                check_file_list(&list)?;
                // A peer's copy replaces the local one waiting, and any other files landing.
                self.waiting = None;
                self.drop_files_in();
                self.files_in = Some((
                    from,
                    list.files
                        .into_iter()
                        .map(|file| Expected { file, landed: None })
                        .collect(),
                ));
                return Ok(false);
            }
        };
        self.clipboard.write(&content)?;
        self.applied = Some(self.hasher.hash_one(Copied::Content(content)));
        self.waiting = None;
        self.drop_files_in();
        Ok(true)
    }

    /// Writes `content` to this PC's clipboard and never shares it: an agent's
    /// `set_clipboard` (ADR-0019). As with a peer's copy, a local copy still waiting to be
    /// shared is cancelled, since the clipboard no longer holds it, so are files a peer
    /// copied that are still landing, and a platform that reports the write as a change
    /// doesn't send it on.
    ///
    /// # Errors
    /// [`SyncError::Platform`] if the clipboard can't be written.
    pub fn write_unshared(&mut self, content: &ClipboardContent) -> Result<(), SyncError> {
        self.clipboard.write(content)?;
        self.applied = Some(self.hasher.hash_one(Copied::Content(content.clone())));
        self.waiting = None;
        self.drop_files_in();
        Ok(())
    }

    /// The session with `peer` ended: drops the copy it was sending, and forgets which copy
    /// it had, so the waiting copy goes to it again when it next becomes active.
    pub fn forget(&mut self, peer: &Fingerprint) {
        self.incoming.remove(peer);
        self.sent.remove(peer);
        self.files_out.remove(peer);
        if self.files_in.as_ref().is_some_and(|(from, _)| from == peer) {
            self.drop_files_in();
        }
    }

    /// The files of each peer's copy that a newer copy dropped while they were still on
    /// their way, with the PC sending them, each handed out once. The app cancels their
    /// transfers, since they would only land in the landing folder (ADR-0020, #149).
    pub fn take_dropped_files(&mut self) -> Vec<(Fingerprint, ClipboardFile)> {
        std::mem::take(&mut self.files_dropped)
    }

    /// Drops the list of files landing, keeping those still on their way for
    /// [`ClipboardSync::take_dropped_files`].
    fn drop_files_in(&mut self) {
        if let Some((from, files)) = self.files_in.take() {
            self.files_dropped.extend(
                files
                    .into_iter()
                    .filter(|expected| expected.landed.is_none())
                    .map(|expected| (from, expected.file)),
            );
        }
    }
}

impl Expected {
    fn waits_for(&self, name: &str, len: u64) -> bool {
        self.landed.is_none() && self.file.name == name && self.file.len == len
    }
}

/// The list to send for copied `paths`, and the paths it lists, with folders and files that
/// can't be read left out. `None` when no file is left.
///
/// # Errors
/// [`SyncError::FilesTooLarge`] over the count or size limit.
fn file_list(paths: Vec<PathBuf>) -> Result<Option<(ClipboardFiles, Vec<PathBuf>)>, SyncError> {
    let mut files = Vec::new();
    let mut kept = Vec::new();
    for path in paths {
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        // The name a transfer offers for this path (jc-transfer's `send_file`).
        let name = name.to_string_lossy().into_owned();
        files.push(ClipboardFile {
            name,
            len: metadata.len(),
        });
        kept.push(path);
    }
    if files.is_empty() {
        return Ok(None);
    }
    let list = ClipboardFiles { files };
    check_file_list(&list).map_err(|_| SyncError::FilesTooLarge {
        count: list.files.len(),
        len: total_len(&list),
    })?;
    Ok(Some((list, kept)))
}

/// The files' length together, saturating.
fn total_len(list: &ClipboardFiles) -> u64 {
    list.files
        .iter()
        .fold(0_u64, |total, file| total.saturating_add(file.len))
}

/// Refuses a list that is empty, over the limits, or names a file with no name.
fn check_file_list(list: &ClipboardFiles) -> Result<(), SyncError> {
    if list.files.is_empty() {
        return Err(SyncError::Protocol("an empty file list"));
    }
    if list.files.len() > MAX_CLIPBOARD_FILES || total_len(list) > MAX_CLIPBOARD_FILES_LEN {
        return Err(SyncError::Protocol("a file list over the limits"));
    }
    if list.files.iter().any(|file| file.name.is_empty()) {
        return Err(SyncError::Protocol("a file with no name"));
    }
    Ok(())
}
