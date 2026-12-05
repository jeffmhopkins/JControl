//! [`send_dropped`]: one transfer per dropped file, each on a stream of its own.

use std::future::Future;
use std::io;
use std::path::PathBuf;

use jc_net::transport::{Connection, RecvStream, SendStream};
use jc_transfer::{TransferControl, TransferError, send_file};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task::JoinHandle;

/// Opens transfer streams to one peer: its session's connection, or a test's in-memory pipe.
pub trait OpenTransfer: Clone + Send + Sync + 'static {
    /// The sending half of a stream.
    type Write: AsyncWrite + Unpin + Send + 'static;
    /// The receiving half of a stream.
    type Read: AsyncRead + Unpin + Send + 'static;

    /// Opens a stream for one file.
    fn open_transfer(
        &self,
    ) -> impl Future<Output = Result<(Self::Write, Self::Read), TransferError>> + Send;
}

impl OpenTransfer for Connection {
    type Write = SendStream;
    type Read = RecvStream;

    async fn open_transfer(&self) -> Result<(Self::Write, Self::Read), TransferError> {
        let transfer = Self::open_transfer(self)
            .await
            .map_err(|e| TransferError::Stream(io::Error::other(e)))?;
        Ok((transfer.send, transfer.recv))
    }
}

/// One dropped file on its way to the peer.
#[derive(Debug)]
pub struct OutgoingFile {
    /// The file, as dragged.
    pub path: PathBuf,
    /// Its progress and cancel, for the Transfers page.
    pub control: TransferControl,
    /// The transfer, which ends once the file has landed on the peer or failed.
    pub task: JoinHandle<Result<(), TransferError>>,
}

/// Starts sending each of `files` to the peer behind `link`, all at once, each on a stream
/// of its own. Must be called on the tokio runtime.
///
/// A folder is not sent: its transfer fails at once with [`TransferError::File`]
/// ([`io::ErrorKind::InvalidInput`]), and the other files go on.
pub fn send_dropped<O: OpenTransfer>(link: &O, files: Vec<PathBuf>) -> Vec<OutgoingFile> {
    files
        .into_iter()
        .map(|path| {
            let control = TransferControl::new();
            let task = tokio::spawn(send_one(link.clone(), path.clone(), control.clone()));
            OutgoingFile {
                path,
                control,
                task,
            }
        })
        .collect()
}

async fn send_one<O: OpenTransfer>(
    link: O,
    path: PathBuf,
    control: TransferControl,
) -> Result<(), TransferError> {
    // A folder opens like a file on some systems; refuse it before a stream is opened.
    if std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
        return Err(TransferError::File(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a folder can't be sent",
        )));
    }
    let (write, read) = link.open_transfer().await?;
    send_file(write, read, &path, &control).await
}
