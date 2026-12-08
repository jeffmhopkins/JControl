//! The local channel between `jcontrol mcp` and the running JControl process: one only the
//! signed-in user can open, and never a network listener (ADR-0017 › Decision).
//!
//! - **Linux:** a Unix socket at `$XDG_RUNTIME_DIR/jcontrol-mcp.sock`, mode `0600`, in a
//!   folder only the user can enter; the process also checks each caller's user id.
//! - **Windows:** the named pipe `\\.\pipe\jcontrol-mcp-<user>`, whose security descriptor
//!   lets only its owner, the signed-in user, open it, and which refuses remote clients.
//!
//! On it, each side sends frames: a `u32` little-endian body length, then the body, the
//! `postcard` encoding of one [`relay`](crate::relay) message. [`agent`] is `jcontrol mcp`'s
//! side and [`host`] the JControl process's. [`launcher`] finds the program that started the
//! `jcontrol mcp` on a connection, which each agent is bound to (ADR-0018).

pub mod agent;
pub mod host;
pub mod launcher;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io;

use jc_proto::codec::{CodecError, decode, encode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

#[cfg(unix)]
pub use unix::{Endpoint, Listener, Stream, connect};
#[cfg(windows)]
pub use windows::{Endpoint, Listener, Stream, connect};

/// The largest frame `jcontrol mcp` sends: a call, whose longest is `set_clipboard`'s image,
/// at most [`MAX_CLIPBOARD_LEN`](jc_proto::msg::MAX_CLIPBOARD_LEN), with room for the rest
/// of the call (ADR-0019).
pub const MAX_TO_MAIN: usize = jc_proto::msg::MAX_CLIPBOARD_LEN as usize + 64 * 1024;

/// The largest frame the JControl process sends: a reply, whose longest is a screenshot's
/// PNG, which on a large monitor runs to several megabytes.
pub const MAX_FROM_MAIN: usize = 64 * 1024 * 1024;

/// Why the channel failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelError {
    /// Nothing listens at the endpoint: JControl isn't running for this user.
    #[error("JControl isn't running for this user")]
    NotRunning,
    /// The environment names no place for the channel, such as no `XDG_RUNTIME_DIR`.
    #[error("no place for JControl's local channel: {0}")]
    NoEndpoint(&'static str),
    /// Reading or writing failed.
    #[error("the local channel failed")]
    Io(#[from] io::Error),
    /// A frame didn't encode or decode.
    #[error("a local channel message was malformed: {0}")]
    Codec(CodecError),
    /// A frame was longer than its direction allows.
    #[error("a local channel frame was {0} bytes, over the limit")]
    TooLong(usize),
    /// The other side closed the channel.
    #[error("the other side closed the local channel")]
    Closed,
    /// The other side sent a message out of turn.
    #[error("the other side broke the local channel's protocol: {0}")]
    Protocol(&'static str),
    /// The other side was silent for too long.
    #[error("the other side of the local channel stopped answering")]
    TimedOut,
    /// The process serving the channel doesn't run as this user, so nothing is sent to it
    /// (Windows only: another signed-in user may have taken the pipe's name first, #119).
    #[error("the local channel is served by another user's process")]
    NotThisUser,
    /// JControl runs as administrator and this program doesn't, so Windows refuses it the
    /// channel (Windows only).
    #[error(
        "JControl is running as administrator, so a program that isn't can't reach it: quit \
         JControl from its tray menu and start it again from the Start menu, not as \
         administrator"
    )]
    Elevated,
}

/// Writes one frame holding `value`, if its body is at most `max` bytes.
///
/// # Errors
///
/// [`ChannelError`] if it doesn't encode, is too long, or the write fails.
pub async fn write_frame<W, T>(writer: &mut W, value: &T, max: usize) -> Result<(), ChannelError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = encode(value).map_err(ChannelError::Codec)?;
    if body.len() > max {
        return Err(ChannelError::TooLong(body.len()));
    }
    let len = u32::try_from(body.len()).map_err(|_| ChannelError::TooLong(body.len()))?;
    writer.write_all(&len.to_le_bytes()).await?;
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads one frame and decodes it, refusing a body over `max` bytes before reading it.
///
/// # Errors
///
/// [`ChannelError::Closed`] if the other side closed before a frame began, otherwise
/// [`ChannelError`] if the frame is too long, cut short or malformed.
pub async fn read_frame<R, T>(reader: &mut R, max: usize) -> Result<T, ChannelError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut header = [0; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(ChannelError::Closed),
        Err(e) => return Err(e.into()),
    }
    let len = usize::try_from(u32::from_le_bytes(header)).unwrap_or(usize::MAX);
    if len > max {
        return Err(ChannelError::TooLong(len));
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).await?;
    decode(&body).map_err(ChannelError::Codec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::{Call, ToMain};

    #[tokio::test]
    async fn a_frame_round_trips() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        let sent = ToMain::Call(Call::ListPcs);
        write_frame(&mut a, &sent, MAX_TO_MAIN).await.expect("sent");
        let got: ToMain = read_frame(&mut b, MAX_TO_MAIN).await.expect("read");
        assert_eq!(got, sent);
    }

    #[tokio::test]
    async fn a_frame_over_the_limit_is_refused_before_its_body_is_read() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        a.write_all(&u32::MAX.to_le_bytes()).await.expect("sent");
        let got = read_frame::<_, ToMain>(&mut b, MAX_TO_MAIN).await;
        assert!(matches!(got, Err(ChannelError::TooLong(_))));
    }

    #[tokio::test]
    async fn a_frame_over_the_limit_is_never_sent() {
        let (mut a, _b) = tokio::io::duplex(1024);
        let call = ToMain::Call(Call::Act {
            pc: "Desk".into(),
            action: jc_proto::msg::AgentAction::TypeText {
                text: jc_proto::msg::AgentText("x".repeat(100)),
            },
        });
        assert!(matches!(
            write_frame(&mut a, &call, 10).await,
            Err(ChannelError::TooLong(_))
        ));
    }

    #[tokio::test]
    async fn a_close_between_frames_is_closed() {
        let (a, mut b) = tokio::io::duplex(1024);
        drop(a);
        assert!(matches!(
            read_frame::<_, ToMain>(&mut b, MAX_TO_MAIN).await,
            Err(ChannelError::Closed)
        ));
    }
}
