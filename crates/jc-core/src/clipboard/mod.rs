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

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use jc_net::transport::TransportError;
use jc_proto::msg::{
    CLIPBOARD_CHUNK_LEN, Clipboard as ClipboardMessage, ClipboardChunk, ClipboardFormat,
    ClipboardStart, MAX_CLIPBOARD_LEN, Message,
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
            && let Some(content) = self.clipboard.read()?
            && self.hasher.hash_one(&content) == applied
        {
            return Ok(None);
        }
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
        let Some(content) = self.clipboard.read()? else {
            return Ok(None);
        };
        let (format, bytes) = match content {
            ClipboardContent::Text(text) => (ClipboardFormat::Text, text.into_bytes()),
            ClipboardContent::Png(png) => (ClipboardFormat::Png, png),
        };
        // The copy counts as handled for this peer whether or not it fits.
        self.sent.insert(peer, copy);
        let len = u32::try_from(bytes.len())
            .ok()
            .filter(|&len| len <= MAX_CLIPBOARD_LEN)
            .ok_or(SyncError::TooLarge { len: bytes.len() })?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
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
        };
        self.clipboard.write(&content)?;
        self.applied = Some(self.hasher.hash_one(&content));
        self.waiting = None;
        Ok(true)
    }

    /// Writes `content` to this PC's clipboard and never shares it: an agent's
    /// `set_clipboard` (ADR-0019). As with a peer's copy, a local copy still waiting to be
    /// shared is cancelled, since the clipboard no longer holds it, and a platform that
    /// reports the write as a change doesn't send it on.
    ///
    /// # Errors
    /// [`SyncError::Platform`] if the clipboard can't be written.
    pub fn write_unshared(&mut self, content: &ClipboardContent) -> Result<(), SyncError> {
        self.clipboard.write(content)?;
        self.applied = Some(self.hasher.hash_one(content));
        self.waiting = None;
        Ok(())
    }

    /// The session with `peer` ended: drops the copy it was sending, and forgets which copy
    /// it had, so the waiting copy goes to it again when it next becomes active.
    pub fn forget(&mut self, peer: &Fingerprint) {
        self.incoming.remove(peer);
        self.sent.remove(peer);
    }
}
