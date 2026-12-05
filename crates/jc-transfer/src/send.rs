//! Sending one file on a transfer stream.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::pin::pin;
use std::time::Duration;

use jc_proto::msg::{MAX_CHUNK_LEN, Offer, TransferFrame, TransferReply};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::frames::{FrameReader, FrameWriter};
use crate::{Side, TransferControl, TransferError};

/// Chunks read ahead of the network, so the disk and the network work at once.
const READ_AHEAD: usize = 8;

/// How long a Cancel frame may wait for a receiver that has stopped reading.
const CANCEL_GRACE: Duration = Duration::from_secs(1);

/// How long to wait for the receiver to say why, after a write to it failed.
const REPLY_GRACE: Duration = Duration::from_secs(5);

/// Sends the file at `path` on one transfer stream: `out` is the stream's sending half and
/// `replies` its receiving half (for QUIC, a `jc_net::transport::Transfer`'s `send` and
/// `recv`). Returns once the receiver says the file has landed.
///
/// Reports progress on `control` as chunks go out, and stops when `control` is cancelled,
/// even while waiting on a receiver that stopped reading. The receiver is told, by a Cancel
/// frame or by the stream ending mid-frame, and deletes what it wrote. A cancel after the last chunk has gone
/// has no effect.
///
/// # Errors
///
/// [`TransferError::File`] if the file can't be read, or got shorter while being sent (only
/// the length it had at the start is sent, so a file that grows is sent as it began);
/// [`TransferError::Refused`] or [`TransferError::PeerFailed`] if the receiver refused or
/// couldn't finish; [`TransferError::Cancelled`] on a cancel from either side; and a stream,
/// codec or protocol error if the stream broke.
pub async fn send_file<W, R>(
    out: W,
    replies: R,
    path: &Path,
    control: &TransferControl,
) -> Result<(), TransferError>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let file = tokio::fs::File::open(path)
        .await
        .map_err(TransferError::File)?;
    let size = file.metadata().await.map_err(TransferError::File)?.len();
    let file = file.into_std().await;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| {
            TransferError::File(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the path names no file",
            ))
        })?;
    control.set_total(size);

    let mut out = FrameWriter::new(out);
    let mut replies = FrameReader::new(replies);
    out.send(&TransferFrame::Offer(Offer { name, size }))
        .await?;

    tokio::select! {
        biased;
        () = control.cancelled() => return Err(cancel(&mut out).await),
        reply = replies.next::<TransferReply>() => match reply? {
            Some(TransferReply::Accept) => {}
            Some(TransferReply::Refuse(why)) => return Err(TransferError::Refused(why)),
            Some(_) => return Err(TransferError::Protocol("a reply before Accept")),
            None => return Err(TransferError::Ended),
        },
    }

    let (chunks, mut ready) = mpsc::channel(READ_AHEAD);
    let reader = tokio::task::spawn_blocking(move || read_chunks(file, size, &chunks));
    let result = send_chunks(&mut out, replies, &mut ready, size, control).await;
    reader.abort();
    result
}

/// Sends every chunk, then waits for `Done`, watching for a reply or a cancel throughout.
async fn send_chunks<W, R>(
    out: &mut FrameWriter<W>,
    replies: FrameReader<R>,
    ready: &mut mpsc::Receiver<std::io::Result<Vec<u8>>>,
    size: u64,
    control: &TransferControl,
) -> Result<(), TransferError>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    // One read of the replies runs for the whole transfer, so a reply is never lost to a
    // half-finished read.
    let mut reply = pin!(next_reply(replies));
    let mut sent = 0_u64;
    while sent < size {
        let chunk = tokio::select! {
            biased;
            got = &mut reply => return Err(early_reply(got)),
            () = control.cancelled() => return Err(cancel(out).await),
            chunk = ready.recv() => match chunk {
                Some(Ok(chunk)) => chunk,
                Some(Err(e)) => {
                    // The receiver sees a cancel and deletes what it wrote.
                    let _ = cancel(out).await;
                    return Err(TransferError::File(e));
                }
                None => return Err(TransferError::Protocol("the file reader stopped")),
            },
        };
        let len = chunk.len() as u64;
        tokio::select! {
            biased;
            got = &mut reply => return Err(early_reply(got)),
            () = control.cancelled() => {
                // A peer that stopped reading can hold this write forever. The frame is cut
                // short, so no Cancel can follow it: ending the stream mid-frame tells the
                // receiver the transfer ended early, and it deletes what it wrote.
                let _ = tokio::time::timeout(CANCEL_GRACE, out.finish()).await;
                return Err(TransferError::Cancelled(Side::Local));
            }
            written = out.send_chunk(&chunk) => {
                if let Err(e) = written {
                    // The receiver may have stopped reading to say why: prefer its reason.
                    return Err(match tokio::time::timeout(REPLY_GRACE, &mut reply).await {
                        Ok(got @ Ok(Some(_))) => early_reply(got),
                        _ => e,
                    });
                }
            }
        }
        sent += len;
        control.set_done(sent);
    }
    out.finish().await?;
    match reply.await? {
        Some(TransferReply::Done) => Ok(()),
        got => Err(early_reply(Ok(got))),
    }
}

/// Tells the receiver the sender cancelled, and ends the stream. A receiver that has stopped
/// reading gets [`CANCEL_GRACE`] to take the Cancel frame; after that the stream ends without
/// it, mid-frame if need be, which the receiver reads as an early end.
async fn cancel<W: AsyncWrite + Unpin>(out: &mut FrameWriter<W>) -> TransferError {
    let _ = tokio::time::timeout(CANCEL_GRACE, out.send(&TransferFrame::Cancel)).await;
    let _ = tokio::time::timeout(CANCEL_GRACE, out.finish()).await;
    TransferError::Cancelled(Side::Local)
}

/// Reads one reply, for a future that lives across the whole transfer.
async fn next_reply<R: AsyncRead + Unpin>(
    mut replies: FrameReader<R>,
) -> Result<Option<TransferReply>, TransferError> {
    replies.next().await
}

/// The error for a reply that came before every byte was sent, or wasn't `Done`.
fn early_reply(got: Result<Option<TransferReply>, TransferError>) -> TransferError {
    match got {
        Ok(Some(TransferReply::Cancel)) => TransferError::Cancelled(Side::Peer),
        Ok(Some(TransferReply::Failed(why))) => TransferError::PeerFailed(why),
        Ok(Some(_)) => TransferError::Protocol("a reply out of place"),
        Ok(None) => TransferError::Ended,
        Err(e) => e,
    }
}

/// Reads `size` bytes of `file` in chunks, ahead of the network, on a blocking thread of its
/// own for the whole file. Stops quietly once the sending side has gone.
fn read_chunks(mut file: File, size: u64, chunks: &mpsc::Sender<std::io::Result<Vec<u8>>>) {
    let mut left = size;
    while left > 0 {
        let want = usize::try_from(left).map_or(MAX_CHUNK_LEN, |left| left.min(MAX_CHUNK_LEN));
        let mut chunk = vec![0; want];
        let item = file.read_exact(&mut chunk).map(|()| chunk).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                std::io::Error::new(e.kind(), "the file got shorter while it was being sent")
            } else {
                e
            }
        });
        let failed = item.is_err();
        if chunks.blocking_send(item).is_err() || failed {
            return;
        }
        left -= want as u64;
    }
}
