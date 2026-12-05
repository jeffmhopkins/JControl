//! Reading and writing `jc-proto` frames on one half of a transfer stream.

use jc_proto::codec::{FRAME_HEADER_LEN, MAX_FRAME_LEN, decode, encode_frame};
use jc_proto::msg::chunk_frame_header;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::TransferError;

/// The receiving half, reading one frame at a time.
#[derive(Debug)]
pub(crate) struct FrameReader<R> {
    inner: R,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub(crate) const fn new(inner: R) -> Self {
        Self { inner }
    }

    /// Reads the next frame. `Ok(None)` when the stream ended cleanly between two frames.
    pub(crate) async fn next<T: DeserializeOwned>(&mut self) -> Result<Option<T>, TransferError> {
        match self.next_body().await? {
            Some(body) => Ok(Some(decode(&body)?)),
            None => Ok(None),
        }
    }

    /// Reads the next frame's body, undecoded, into a buffer of its own. `Ok(None)` when the
    /// stream ended cleanly between two frames.
    pub(crate) async fn next_body(&mut self) -> Result<Option<Vec<u8>>, TransferError> {
        let mut header = [0_u8; FRAME_HEADER_LEN];
        let mut filled = 0;
        while filled < FRAME_HEADER_LEN {
            let rest = header.get_mut(filled..).unwrap_or_default();
            match self.inner.read(rest).await.map_err(TransferError::Stream)? {
                0 if filled == 0 => return Ok(None),
                0 => return Err(TransferError::Ended),
                n => filled += n,
            }
        }
        let len = usize::try_from(u32::from_le_bytes(header)).unwrap_or(usize::MAX);
        if len > MAX_FRAME_LEN {
            return Err(TransferError::Protocol("a frame over the size limit"));
        }
        let mut body = vec![0; len];
        self.inner
            .read_exact(&mut body)
            .await
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::UnexpectedEof => TransferError::Ended,
                _ => TransferError::Stream(e),
            })?;
        Ok(Some(body))
    }
}

/// The sending half, writing one frame at a time.
#[derive(Debug)]
pub(crate) struct FrameWriter<W> {
    inner: W,
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub(crate) const fn new(inner: W) -> Self {
        Self { inner }
    }

    /// Writes `value` as one frame, and flushes it.
    pub(crate) async fn send<T: Serialize>(&mut self, value: &T) -> Result<(), TransferError> {
        let frame = encode_frame(value)?;
        self.inner
            .write_all(&frame)
            .await
            .map_err(TransferError::Stream)?;
        self.inner.flush().await.map_err(TransferError::Stream)
    }

    /// Writes `data` as one chunk frame, without copying it into the frame.
    pub(crate) async fn send_chunk(&mut self, data: &[u8]) -> Result<(), TransferError> {
        let header = chunk_frame_header(data.len())?;
        self.inner
            .write_all(&header)
            .await
            .map_err(TransferError::Stream)?;
        self.inner
            .write_all(data)
            .await
            .map_err(TransferError::Stream)
    }

    /// Ends this half of the stream: the peer reads the end after every frame before it.
    pub(crate) async fn finish(&mut self) -> Result<(), TransferError> {
        self.inner.shutdown().await.map_err(TransferError::Stream)
    }
}
