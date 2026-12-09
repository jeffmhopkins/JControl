//! The file transfer messages, which travel on a transfer's own stream, never on the control
//! stream.
//!
//! Each file gets one bidirectional stream (ARCHITECTURE › Process model). Both directions carry
//! [`codec`](crate::codec) frames:
//!
//! - **Sender to receiver:** one [`Offer`] (the file's name and size), then [`Chunk`]s of
//!   at most [`MAX_CHUNK_LEN`] bytes in order, adding up to exactly the offered size; then
//!   the sender ends its half. [`TransferFrame::Cancel`] in place of the next chunk cancels.
//! - **Receiver to sender:** [`TransferReply::Accept`] once it is ready to write the file,
//!   or [`TransferReply::Refuse`]; then [`TransferReply::Done`] once the file has landed,
//!   [`TransferReply::Cancel`] if its user cancelled, or [`TransferReply::Failed`] if it
//!   couldn't write the file.
//!
//! The offered name is the sender's file name and nothing more. The receiver makes it safe
//! before using it, and never trusts it as a path.

use core::fmt;
use core::ops::Range;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::codec::{CodecError, FRAME_HEADER_LEN};

/// The most file bytes one [`Chunk`] carries, well under the codec's frame limit.
pub const MAX_CHUNK_LEN: usize = 256 * 1024;

/// The first frame on a transfer stream: what the sender is about to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// The file's name on the sending PC, without its folder. Untrusted.
    pub name: String,
    /// The file's length in bytes. The chunks add up to exactly this.
    pub size: u64,
}

/// File bytes, the next ones after every chunk before.
///
/// Encoded as a length and the raw bytes, not one value per byte.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Chunk(pub Vec<u8>);

impl fmt::Debug for Chunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Chunk({} bytes)", self.0.len())
    }
}

impl Serialize for Chunk {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Chunk {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ChunkVisitor;

        impl Visitor<'_> for ChunkVisitor {
            type Value = Chunk;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "at most {MAX_CHUNK_LEN} bytes")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Chunk, E> {
                if bytes.len() > MAX_CHUNK_LEN {
                    return Err(E::invalid_length(bytes.len(), &self));
                }
                Ok(Chunk(bytes.to_vec()))
            }

            fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Chunk, E> {
                if bytes.len() > MAX_CHUNK_LEN {
                    return Err(E::invalid_length(bytes.len(), &self));
                }
                Ok(Chunk(bytes))
            }
        }

        deserializer.deserialize_byte_buf(ChunkVisitor)
    }
}

/// [`TransferFrame::Chunk`]'s position in [`TransferFrame`], the first byte of its encoding.
const CHUNK_VARIANT: u8 = 1;

/// The bytes that go in front of `len` bytes of file data to make the frame of a
/// [`TransferFrame::Chunk`]: the frame header, the variant and the data's length. Writing
/// these then the data gives the same bytes as framing the chunk, without copying the data.
///
/// # Errors
///
/// [`CodecError::FrameTooLarge`] if `len` is over [`MAX_CHUNK_LEN`].
pub fn chunk_frame_header(len: usize) -> Result<Vec<u8>, CodecError> {
    let too_large = CodecError::FrameTooLarge {
        len,
        max: MAX_CHUNK_LEN,
    };
    if len > MAX_CHUNK_LEN {
        return Err(too_large);
    }
    let length = postcard::to_allocvec(&(len as u64)).map_err(CodecError::Encode)?;
    let body_len = 1 + length.len() + len;
    let body_len = u32::try_from(body_len).map_err(|_| too_large)?;
    let mut header = Vec::with_capacity(FRAME_HEADER_LEN + 1 + length.len());
    header.extend_from_slice(&body_len.to_le_bytes());
    header.push(CHUNK_VARIANT);
    header.extend_from_slice(&length);
    Ok(header)
}

/// Where a chunk's file data sits in a frame `body`, so it can be written without copying
/// it out. `Ok(None)` if the body is another kind of frame: decode it with
/// [`codec::decode`](crate::codec::decode).
///
/// # Errors
///
/// [`CodecError::Decode`] if the length doesn't decode or is over [`MAX_CHUNK_LEN`], and
/// [`CodecError::TrailingBytes`] if it doesn't match the bytes that follow.
pub fn chunk_data(body: &[u8]) -> Result<Option<Range<usize>>, CodecError> {
    let Some((&CHUNK_VARIANT, after_variant)) = body.split_first() else {
        return Ok(None);
    };
    let (len, data) =
        postcard::take_from_bytes::<u64>(after_variant).map_err(CodecError::Decode)?;
    if len > MAX_CHUNK_LEN as u64 {
        return Err(CodecError::Decode(postcard::Error::DeserializeBadEncoding));
    }
    if data.len() as u64 != len {
        return Err(CodecError::TrailingBytes {
            extra: data
                .len()
                .saturating_sub(usize::try_from(len).unwrap_or(usize::MAX)),
        });
    }
    Ok(Some(body.len() - data.len()..body.len()))
}

/// A frame from the sender to the receiver on a transfer stream.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferFrame {
    /// The first frame, and only the first.
    Offer(Offer),
    /// The next file bytes.
    Chunk(Chunk),
    /// The sender cancelled: the receiver deletes what it wrote.
    Cancel,
}

/// Why a receiver refused an [`Offer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// The landing folder couldn't be created or the file couldn't be opened in it.
    CannotWrite,
    /// No safe, free name could be made from the offered one.
    BadName,
}

/// Why a receiver stopped after it accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Failure {
    /// Writing the file failed, for example because the disk is full.
    Write,
    /// The sender broke the transfer protocol: more or fewer bytes than offered, or a frame
    /// out of place.
    Protocol,
}

/// A frame from the receiver back to the sender on a transfer stream.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferReply {
    /// The receiver is ready: send the chunks.
    Accept,
    /// The receiver won't take the file; nothing was written.
    Refuse(Refusal),
    /// Every byte has been written and the file has landed under its final name.
    Done,
    /// The receiver's user cancelled; it deleted what it wrote.
    Cancel,
    /// The receiver couldn't finish; it deleted what it wrote.
    Failed(Failure),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{decode, decode_frame, encode, encode_frame};

    #[test]
    fn every_transfer_frame_round_trips() {
        let frames = [
            TransferFrame::Offer(Offer {
                name: String::from("report é.pdf"),
                size: 10 * 1024 * 1024 * 1024,
            }),
            TransferFrame::Chunk(Chunk(vec![7; MAX_CHUNK_LEN])),
            TransferFrame::Chunk(Chunk(Vec::new())),
            TransferFrame::Cancel,
        ];
        let mut stream = Vec::new();
        for frame in &frames {
            stream.extend(encode_frame(frame).expect("encodes"));
        }
        let mut rest = stream.as_slice();
        for expected in &frames {
            let (got, used) = decode_frame::<TransferFrame>(rest)
                .expect("decodes")
                .expect("whole frame");
            assert_eq!(&got, expected);
            rest = &rest[used..];
        }
        assert!(rest.is_empty());
    }

    #[test]
    fn every_reply_round_trips() {
        let replies = [
            TransferReply::Accept,
            TransferReply::Refuse(Refusal::CannotWrite),
            TransferReply::Refuse(Refusal::BadName),
            TransferReply::Done,
            TransferReply::Cancel,
            TransferReply::Failed(Failure::Write),
            TransferReply::Failed(Failure::Protocol),
        ];
        for reply in replies {
            let bytes = encode(&reply).expect("encodes");
            assert_eq!(decode::<TransferReply>(&bytes), Ok(reply));
        }
    }

    /// A chunk is its length and its raw bytes: one byte per file byte, plus the frame's.
    #[test]
    fn a_chunk_is_its_raw_bytes() {
        let bytes = encode(&TransferFrame::Chunk(Chunk(vec![0xAB, 0xCD]))).expect("encodes");
        assert_eq!(bytes, [0x01, 0x02, 0xAB, 0xCD]);
        let full = encode(&TransferFrame::Chunk(Chunk(vec![0; MAX_CHUNK_LEN]))).expect("encodes");
        assert!(full.len() <= MAX_CHUNK_LEN + 8);
    }

    #[test]
    fn a_chunk_frame_header_then_its_data_is_the_chunk_frame() {
        for len in [0, 1, 127, 128, 16_384, MAX_CHUNK_LEN] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let mut by_hand = chunk_frame_header(len).expect("header");
            by_hand.extend_from_slice(&data);
            let framed = encode_frame(&TransferFrame::Chunk(Chunk(data.clone()))).expect("frames");
            assert_eq!(by_hand, framed, "len {len}");

            let body = &framed[FRAME_HEADER_LEN..];
            let range = chunk_data(body).expect("decodes").expect("a chunk");
            assert_eq!(&body[range], data.as_slice());
        }
        assert!(chunk_frame_header(MAX_CHUNK_LEN + 1).is_err());
    }

    #[test]
    fn chunk_data_leaves_other_frames_and_bad_chunks_alone() {
        for frame in [
            TransferFrame::Cancel,
            TransferFrame::Offer(Offer {
                name: String::from("x"),
                size: 1,
            }),
        ] {
            let body = encode(&frame).expect("encodes");
            assert_eq!(chunk_data(&body), Ok(None));
        }
        assert_eq!(chunk_data(&[]), Ok(None));
        // A length that promises more than follows, or less.
        assert!(chunk_data(&[CHUNK_VARIANT, 3, 1, 2]).is_err());
        assert!(chunk_data(&[CHUNK_VARIANT, 1, 1, 2]).is_err());
        let too_long = encode(&TransferFrame::Chunk(Chunk(vec![0; MAX_CHUNK_LEN]))).expect("ok");
        let mut over = vec![CHUNK_VARIANT];
        over.extend(postcard::to_allocvec(&(MAX_CHUNK_LEN as u64 + 1)).expect("ok"));
        over.extend(vec![0; MAX_CHUNK_LEN + 1]);
        assert!(chunk_data(&over).is_err());
        assert!(chunk_data(&too_long).expect("ok").is_some());
    }

    #[test]
    fn an_oversized_chunk_is_refused() {
        let bytes =
            encode(&TransferFrame::Chunk(Chunk(vec![0; MAX_CHUNK_LEN + 1]))).expect("encodes");
        assert!(matches!(
            decode::<TransferFrame>(&bytes),
            Err(CodecError::Decode(_))
        ));
    }

    #[test]
    fn a_chunk_debugs_as_its_length() {
        assert_eq!(format!("{:?}", Chunk(vec![1, 2, 3])), "Chunk(3 bytes)");
    }
}
