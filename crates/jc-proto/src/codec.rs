//! The `postcard` codec, and the length-prefixed frame that carries one message on a stream.
//!
//! No I/O: callers hand this module the bytes they read and write the bytes it returns.
//! A frame is a `u32` little-endian body length, then the body, which is the value's
//! `postcard` encoding and nothing else.

use core::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Bytes in the length prefix in front of every frame body.
pub const FRAME_HEADER_LEN: usize = 4;

/// The largest frame body this codec writes or accepts, so a peer can't make it allocate
/// without bound. Messages are small; file data is chunked well below this.
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

/// Why a value could not be encoded or decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CodecError {
    /// `postcard` could not encode the value.
    Encode(postcard::Error),
    /// The bytes are not a valid encoding of the expected type.
    Decode(postcard::Error),
    /// The bytes held a valid value followed by `extra` bytes that belong to nothing.
    TrailingBytes {
        /// How many bytes were left over.
        extra: usize,
    },
    /// A frame body is longer than [`MAX_FRAME_LEN`].
    FrameTooLarge {
        /// The body length that was written or announced.
        len: usize,
        /// The limit, [`MAX_FRAME_LEN`].
        max: usize,
    },
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(e) => write!(f, "could not encode the message: {e}"),
            Self::Decode(e) => write!(f, "could not decode the message: {e}"),
            Self::TrailingBytes { extra } => {
                write!(f, "the message is followed by {extra} unexpected bytes")
            }
            Self::FrameTooLarge { len, max } => {
                write!(f, "a frame of {len} bytes is over the {max}-byte limit")
            }
        }
    }
}

impl std::error::Error for CodecError {}

/// Encodes `value` as its `postcard` bytes, with no frame header.
///
/// # Errors
/// [`CodecError::Encode`] if `postcard` can't encode it.
pub fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, CodecError> {
    postcard::to_allocvec(value).map_err(CodecError::Encode)
}

/// Decodes one value from exactly `bytes`, as [`encode`] wrote it.
///
/// # Errors
/// [`CodecError::Decode`] if the bytes aren't a `T`, and [`CodecError::TrailingBytes`] if
/// bytes are left over after it.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CodecError> {
    let (value, rest) = postcard::take_from_bytes(bytes).map_err(CodecError::Decode)?;
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(CodecError::TrailingBytes { extra: rest.len() })
    }
}

/// Encodes `value` as one frame: the body's length as a little-endian `u32`, then the body.
///
/// # Errors
/// [`CodecError::Encode`] if `postcard` can't encode it, and [`CodecError::FrameTooLarge`]
/// if the body is over [`MAX_FRAME_LEN`].
pub fn encode_frame<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, CodecError> {
    let body = encode(value)?;
    let too_large = CodecError::FrameTooLarge {
        len: body.len(),
        max: MAX_FRAME_LEN,
    };
    if body.len() > MAX_FRAME_LEN {
        return Err(too_large);
    }
    let len = u32::try_from(body.len()).map_err(|_| too_large)?;
    let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + body.len());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// Decodes the first frame in `buf`, which holds bytes read from a stream so far.
///
/// Returns `Ok(None)` while `buf` doesn't yet hold a whole frame: read more and call again.
/// Otherwise returns the value and how many bytes of `buf` the frame took, which the caller
/// drops before the next call.
///
/// # Errors
/// [`CodecError::FrameTooLarge`] as soon as the header announces a body over
/// [`MAX_FRAME_LEN`], before waiting for it, and any error of [`decode`] on the body. After an
/// error the stream is out of step and should be closed.
pub fn decode_frame<T: DeserializeOwned>(buf: &[u8]) -> Result<Option<(T, usize)>, CodecError> {
    let Some(header) = buf.first_chunk::<FRAME_HEADER_LEN>() else {
        return Ok(None);
    };
    let announced = u32::from_le_bytes(*header);
    let too_large = CodecError::FrameTooLarge {
        len: usize::try_from(announced).unwrap_or(usize::MAX),
        max: MAX_FRAME_LEN,
    };
    let len = match usize::try_from(announced) {
        Ok(len) if len <= MAX_FRAME_LEN => len,
        _ => return Err(too_large),
    };
    let end = FRAME_HEADER_LEN + len;
    let Some(body) = buf.get(FRAME_HEADER_LEN..end) else {
        return Ok(None);
    };
    decode(body).map(|value| Some((value, end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_round_trips() {
        let value = (7_u32, String::from("desk"), vec![1_u8, 2, 3]);
        let bytes = encode(&value).expect("encodes");
        assert_eq!(decode::<(u32, String, Vec<u8>)>(&bytes), Ok(value));
    }

    #[test]
    fn trailing_bytes_are_refused() {
        let mut bytes = encode(&5_u32).expect("encodes");
        bytes.extend_from_slice(&[0, 0]);
        assert_eq!(
            decode::<u32>(&bytes),
            Err(CodecError::TrailingBytes { extra: 2 })
        );
    }

    #[test]
    fn garbage_is_a_decode_error() {
        assert!(matches!(
            decode::<String>(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
            Err(CodecError::Decode(_))
        ));
    }

    #[test]
    fn a_frame_round_trips_and_reports_its_length() {
        let frame = encode_frame("hello").expect("encodes");
        assert_eq!(&frame[..FRAME_HEADER_LEN], &6_u32.to_le_bytes());
        let mut stream = frame.clone();
        stream.extend_from_slice(&[9, 9]);
        let (value, used) = decode_frame::<String>(&stream)
            .expect("decodes")
            .expect("whole frame");
        assert_eq!(value, "hello");
        assert_eq!(used, frame.len());
    }

    #[test]
    fn a_partial_frame_asks_for_more() {
        let frame = encode_frame(&123_456_u32).expect("encodes");
        for cut in 0..frame.len() {
            assert_eq!(decode_frame::<u32>(&frame[..cut]), Ok(None), "cut at {cut}");
        }
    }

    #[test]
    fn two_frames_decode_one_after_the_other() {
        let mut stream = encode_frame(&1_u8).expect("encodes");
        stream.extend(encode_frame(&2_u8).expect("encodes"));
        let (first, used) = decode_frame::<u8>(&stream).expect("ok").expect("frame");
        let (second, _) = decode_frame::<u8>(&stream[used..])
            .expect("ok")
            .expect("frame");
        assert_eq!((first, second), (1, 2));
    }

    #[test]
    fn an_oversized_header_is_refused_before_the_body_arrives() {
        let announced = u32::try_from(MAX_FRAME_LEN + 1).expect("fits");
        let header = announced.to_le_bytes();
        assert_eq!(
            decode_frame::<u8>(&header),
            Err(CodecError::FrameTooLarge {
                len: MAX_FRAME_LEN + 1,
                max: MAX_FRAME_LEN
            })
        );
    }

    #[test]
    fn an_oversized_value_is_not_framed() {
        let big = vec![0_u8; MAX_FRAME_LEN];
        assert!(matches!(
            encode_frame(&big),
            Err(CodecError::FrameTooLarge { .. })
        ));
    }
}
