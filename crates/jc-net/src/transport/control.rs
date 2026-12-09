//! The control stream: [`Message`] frames on one ordered QUIC stream, and the hello
//! exchange that opens it.

use jc_proto::codec::{decode_frame, encode_frame};
use jc_proto::msg::{Hello, Message, Platform};

use super::TransportError;

/// The bytes read from the stream at a time.
const READ_CHUNK: usize = 4096;

/// The control stream's sending half.
#[derive(Debug)]
pub(crate) struct ControlSend {
    pub(super) stream: quinn::SendStream,
}

impl ControlSend {
    pub(crate) const fn new(stream: quinn::SendStream) -> Self {
        Self { stream }
    }

    /// Writes one message as a frame.
    pub(crate) async fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        let frame = encode_frame(message)?;
        self.stream.write_all(&frame).await?;
        Ok(())
    }

    /// Ends the stream and waits until the peer has acknowledged everything on it, so a last
    /// message (a refused hello) reaches the peer before the connection closes.
    pub(crate) async fn finish_and_flush(&mut self) {
        // Errors mean the stream or the connection is already gone: nothing left to flush.
        if self.stream.finish().is_ok() {
            let _ = self.stream.stopped().await;
        }
    }
}

/// The control stream's receiving half, with the bytes read but not yet decoded.
#[derive(Debug)]
pub(crate) struct ControlRecv {
    stream: quinn::RecvStream,
    buf: Vec<u8>,
}

impl ControlRecv {
    pub(crate) const fn new(stream: quinn::RecvStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    /// Reads the next whole message. The buffer never holds more than one frame plus one
    /// chunk, since the codec refuses a frame header over its limit before its body arrives.
    pub(crate) async fn recv(&mut self) -> Result<Message, TransportError> {
        let mut chunk = [0; READ_CHUNK];
        loop {
            if let Some((message, used)) = decode_frame::<Message>(&self.buf)? {
                self.buf.drain(..used);
                return Ok(message);
            }
            match self.stream.read(&mut chunk).await? {
                Some(n) => self
                    .buf
                    .extend_from_slice(chunk.get(..n).unwrap_or_default()),
                None => return Err(TransportError::ControlStreamEnded),
            }
        }
    }
}

/// What the other side's hello said.
pub(crate) enum HelloOutcome {
    /// Its version is ours. The platform is the one it sent right behind its hello, once
    /// read ([`recv_platform`]); until then, a placeholder that is never kept.
    Agreed(Platform),
    /// The versions differ; the error to return, after the connection is closed.
    Refused(TransportError),
}

/// Checks the peer's first message against `ours`. On a mismatch, sends the refusal and
/// flushes it, so the caller only has to close the connection.
pub(crate) async fn check_hello(
    first: Message,
    ours: Hello,
    send: &mut ControlSend,
) -> Result<HelloOutcome, TransportError> {
    match first {
        Message::Hello(theirs) => {
            if theirs.protocol_version == ours.protocol_version {
                return Ok(HelloOutcome::Agreed(Platform::ours()));
            }
            let mismatch = jc_proto::msg::VersionMismatch {
                ours: ours.protocol_version,
                theirs: theirs.protocol_version,
            };
            send.send(&Message::HelloRefused(mismatch.refusal()))
                .await?;
            send.finish_and_flush().await;
            Ok(HelloOutcome::Refused(TransportError::VersionMismatch(
                mismatch,
            )))
        }
        Message::HelloRefused(refused) => Ok(HelloOutcome::Refused(
            TransportError::VersionMismatch(refused.mismatch()),
        )),
        _ => Err(TransportError::Protocol("the first message wasn't a hello")),
    }
}

/// Reads the platform the other side sends right behind its agreed hello.
pub(crate) async fn recv_platform(recv: &mut ControlRecv) -> Result<HelloOutcome, TransportError> {
    match recv.recv().await? {
        Message::Platform(platform) => Ok(HelloOutcome::Agreed(platform)),
        _ => Err(TransportError::Protocol(
            "the hello wasn't followed by the platform",
        )),
    }
}
