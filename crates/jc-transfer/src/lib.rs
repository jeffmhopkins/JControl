//! Chunked file streams, progress, cancel and the landing folder.
//!
//! Docs: CRATE-JC-TRANSFER#overview
//!
//! One file travels on one stream of its own ([`send_file`] on one PC,
//! [`IncomingTransfer`] on the other), in the frames of `jc_proto::msg::TransferFrame` and
//! `TransferReply`. The crate works on any pair of async byte streams, so it needs no
//! network code of its own: the app hands it the two halves of a `jc-net` transfer stream.
//! Progress and cancel go through a [`TransferControl`], and files land in a [`Landing`]
//! folder under a safe name that never replaces another file.

mod control;
mod frames;
mod landing;
mod name;
mod receive;
mod send;

pub use control::{Progress, TransferControl};
pub use jc_proto::msg::{Failure, Refusal};
pub use landing::{FOLDER, Landing};
pub use name::safe_name;
pub use receive::IncomingTransfer;
pub use send::send_file;

use jc_proto::codec::CodecError;

/// Which side of a transfer did something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// This PC.
    Local,
    /// The other PC.
    Peer,
}

/// Why a transfer didn't finish.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransferError {
    /// The file to send couldn't be read, or changed length while being sent.
    #[error("could not read the file to send")]
    File(#[source] std::io::Error),
    /// The received file couldn't be created, written or given its final name.
    #[error("could not write the received file")]
    Landing(#[source] std::io::Error),
    /// No safe name could be made from the name the sender offered.
    #[error("the offered file name can't be used")]
    BadName,
    /// The receiver refused the file before anything was sent.
    #[error("the other PC refused the file: {0:?}")]
    Refused(Refusal),
    /// The receiver couldn't finish the file, and deleted what it wrote.
    #[error("the other PC couldn't finish the file: {0:?}")]
    PeerFailed(Failure),
    /// One side cancelled the transfer.
    #[error("the transfer was cancelled on {0:?}")]
    Cancelled(Side),
    /// Reading or writing the stream failed.
    #[error("the transfer stream failed")]
    Stream(#[source] std::io::Error),
    /// The stream ended before the transfer did.
    #[error("the other PC ended the transfer stream early")]
    Ended,
    /// A frame couldn't be encoded, or the peer's couldn't be decoded.
    #[error("bad frame on the transfer stream")]
    Codec(#[from] CodecError),
    /// The peer broke the transfer protocol.
    #[error("the other PC broke the transfer protocol: {0}")]
    Protocol(&'static str),
}
