//! Receiving one file from a transfer stream into the landing folder.

use std::ops::Range;
use std::path::PathBuf;

use jc_proto::codec::decode;
use jc_proto::msg::{Failure, Offer, Refusal, TransferFrame, TransferReply, chunk_data};
use std::fs::File;
use std::io::Write;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::frames::{FrameReader, FrameWriter};
use crate::landing::{Landing, PartFile};
use crate::name::safe_name;
use crate::{Side, TransferControl, TransferError};

/// A received chunk frame's body, and where its file data sits in it.
type Chunk = (Vec<u8>, Range<usize>);

/// Chunks received ahead of the disk, so the network and the disk work at once.
const WRITE_AHEAD: usize = 8;

/// A transfer the other PC started, once its offer has arrived and before anything is
/// written.
///
/// Only take one from a PC that is paired: `jc-net` refuses a transfer stream from any other
/// (R-NET-003).
#[derive(Debug)]
pub struct IncomingTransfer<R, W> {
    frames: FrameReader<R>,
    replies: FrameWriter<W>,
    offer: Offer,
}

impl<R, W> IncomingTransfer<R, W>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    /// Reads the offer that opens a transfer stream: `frames` is the stream's receiving half
    /// and `replies` its sending half (for QUIC, a `jc_net::transport::Transfer`'s `recv` and
    /// `send`).
    ///
    /// # Errors
    ///
    /// [`TransferError::Protocol`] if the first frame isn't an offer, and a stream or codec
    /// error if the stream broke.
    pub async fn read_offer(frames: R, replies: W) -> Result<Self, TransferError> {
        let mut frames = FrameReader::new(frames);
        match frames.next::<TransferFrame>().await? {
            Some(TransferFrame::Offer(offer)) => Ok(Self {
                frames,
                replies: FrameWriter::new(replies),
                offer,
            }),
            Some(_) => Err(TransferError::Protocol(
                "a transfer that doesn't start with an offer",
            )),
            None => Err(TransferError::Ended),
        }
    }

    /// The file's name, as the sender gave it (untrusted), and its length.
    #[must_use]
    pub const fn offer(&self) -> &Offer {
        &self.offer
    }

    /// Refuses the file; nothing is written.
    ///
    /// # Errors
    ///
    /// A stream error if the refusal couldn't be sent.
    pub async fn refuse(mut self, why: Refusal) -> Result<(), TransferError> {
        self.replies.send(&TransferReply::Refuse(why)).await?;
        self.replies.finish().await
    }

    /// Receives the file into `landing`, under a safe name that replaces no other file, and
    /// returns where it landed. Until every byte is on disk it is a `.jcpart` file, which is
    /// deleted if the transfer doesn't finish.
    ///
    /// Reports progress on `control`, and stops when `control` is cancelled, telling the
    /// sender.
    ///
    /// # Errors
    ///
    /// [`TransferError::BadName`] or [`TransferError::Landing`] if the file can't be created,
    /// after refusing it; [`TransferError::Landing`] if writing fails;
    /// [`TransferError::Cancelled`] on a cancel from either side; [`TransferError::Protocol`]
    /// if the sender sends more or other than it offered; and a stream or codec error if the
    /// stream broke. In every case the partial file is deleted and the sender is told, if it
    /// can still be.
    pub async fn land(
        mut self,
        landing: &Landing,
        control: &TransferControl,
    ) -> Result<PathBuf, TransferError> {
        let size = self.offer.size;
        control.set_total(size);
        let Some(name) = safe_name(&self.offer.name) else {
            self.refuse(Refusal::BadName).await?;
            return Err(TransferError::BadName);
        };
        let mut part = match landing.create_part(&name) {
            Ok(part) => part,
            Err(e) => {
                self.refuse(Refusal::CannotWrite).await?;
                return Err(TransferError::Landing(e));
            }
        };
        // If the sender has already gone, the frames it left say why (a cancel, or an early
        // end), so read them rather than stop at this error.
        let _ = self.replies.send(&TransferReply::Accept).await;

        match self.receive(&mut part, size, control).await {
            Ok(()) => {}
            Err(e) => {
                drop(part);
                let reply = match &e {
                    TransferError::Cancelled(Side::Local) => Some(TransferReply::Cancel),
                    TransferError::Landing(_) => Some(TransferReply::Failed(Failure::Write)),
                    TransferError::Protocol(_) | TransferError::Codec(_) => {
                        Some(TransferReply::Failed(Failure::Protocol))
                    }
                    _ => None,
                };
                if let Some(reply) = reply {
                    // Best effort: the error says what happened either way.
                    let _ = self.replies.send(&reply).await;
                    let _ = self.replies.finish().await;
                }
                return Err(e);
            }
        }

        match landing.finish(part, &name) {
            Ok(path) => {
                self.replies.send(&TransferReply::Done).await?;
                let _ = self.replies.finish().await;
                Ok(path)
            }
            Err(e) => {
                let _ = self
                    .replies
                    .send(&TransferReply::Failed(Failure::Write))
                    .await;
                let _ = self.replies.finish().await;
                Err(TransferError::Landing(e))
            }
        }
    }

    /// Reads every chunk and has it written to `part`, then waits for the disk.
    async fn receive(
        &mut self,
        part: &mut PartFile,
        size: u64,
        control: &TransferControl,
    ) -> Result<(), TransferError> {
        let file = part
            .take_file()
            .ok_or(TransferError::Protocol("the part file was already taken"))?;
        let (chunks, queue) = mpsc::channel(WRITE_AHEAD);
        let writer = tokio::task::spawn_blocking(move || write_chunks(file, queue));
        // Every early return drops `chunks`, which ends the writer thread's queue: that, not
        // an abort, stops it (a blocking task can't be aborted).
        let mut received = 0_u64;
        let mut writer_failed = false;
        while received < size {
            let body = tokio::select! {
                biased;
                () = control.cancelled() => Err(TransferError::Cancelled(Side::Local)),
                body = self.frames.next_body() => body,
            };
            let (body, data) = body.and_then(read_chunk)?;
            let len = data.len() as u64;
            received = received.saturating_add(len);
            if received > size {
                return Err(TransferError::Protocol("more bytes than offered"));
            }
            let queued = tokio::select! {
                biased;
                () = control.cancelled() => return Err(TransferError::Cancelled(Side::Local)),
                queued = chunks.send((body, data)) => queued,
            };
            if queued.is_err() {
                // The writer stopped on an error; its result says which.
                writer_failed = true;
                break;
            }
            control.set_done(received);
        }
        if !writer_failed {
            // After the last byte the sender ends the stream: anything else is a sender that
            // sends more, or other, than it offered.
            let end = tokio::select! {
                biased;
                () = control.cancelled() => return Err(TransferError::Cancelled(Side::Local)),
                end = self.frames.next_body() => end?,
            };
            if end.is_some() {
                return Err(TransferError::Protocol("frames after the offered size"));
            }
        }
        drop(chunks);
        match writer.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(TransferError::Landing(e)),
            Err(_) => Err(TransferError::Landing(std::io::Error::other(
                "the file writer stopped",
            ))),
        }
    }
}

/// The chunk in a frame `body`, with where its data sits in it; any other frame is the error
/// that ends the transfer.
fn read_chunk(body: Option<Vec<u8>>) -> Result<(Vec<u8>, Range<usize>), TransferError> {
    let Some(body) = body else {
        return Err(TransferError::Ended);
    };
    if let Some(data) = chunk_data(&body)? {
        return Ok((body, data));
    }
    Err(match decode::<TransferFrame>(&body)? {
        TransferFrame::Cancel => TransferError::Cancelled(Side::Peer),
        TransferFrame::Offer(_) => TransferError::Protocol("a second offer"),
        TransferFrame::Chunk(_) => TransferError::Protocol("a chunk that isn't one"),
    })
}

/// Writes each chunk to `file` in order, then makes sure it is on disk. Runs on a blocking
/// thread of its own for the whole file: one plain write per chunk, rather than a trip to
/// the blocking pool for each.
fn write_chunks(mut file: File, mut queue: mpsc::Receiver<Chunk>) -> std::io::Result<()> {
    while let Some((body, data)) = queue.blocking_recv() {
        file.write_all(body.get(data).unwrap_or_default())?;
    }
    file.sync_all()
}
