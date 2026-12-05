//! The shared clipboard: a copy made on one PC, sent to the peer it shares input with.
//!
//! A copy goes as a [`ClipboardStart`] naming its format and length, then the bytes in
//! [`ClipboardChunk`]s of at most [`CLIPBOARD_CHUNK_LEN`] bytes each, all carrying the start's
//! id. Chunks keep each frame small, so input sent on the same control stream can go between
//! them, but the stream is ordered: input still waits behind whatever chunks the sender has
//! already buffered, so a sender paces them (see `jc-core`'s clipboard). A chunk is at most
//! [`CLIPBOARD_CHUNK_LEN`] bytes on both sides: a receiver refuses a longer one. A copy is at most [`MAX_CLIPBOARD_LEN`] bytes; a bigger one
//! isn't sent. A new start from the same PC replaces a copy that hasn't finished arriving.

use core::fmt;

use serde::{Deserialize, Serialize};

/// The largest copy sent, in bytes of its encoded form: UTF-8 text or a PNG file.
pub const MAX_CLIPBOARD_LEN: u32 = 16 * 1024 * 1024;

/// The most bytes one [`ClipboardChunk`] carries.
pub const CLIPBOARD_CHUNK_LEN: usize = 64 * 1024;

/// What a copy holds, and so how its bytes read.
///
/// New variants go at the end, so the ones before keep their encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipboardFormat {
    /// UTF-8 text.
    Text,
    /// An image, as a PNG file.
    Png,
}

/// A copy begins: `len` bytes of `format` follow in [`ClipboardChunk`]s carrying `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ClipboardStart {
    /// Names this copy's chunks. The sender picks it; it differs from the copy before.
    pub id: u32,
    /// How the bytes read.
    pub format: ClipboardFormat,
    /// How many bytes follow, at most [`MAX_CLIPBOARD_LEN`]. Zero for empty text, which
    /// has no chunks.
    pub len: u32,
}

/// The next bytes of the copy named by `id`, in order.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ClipboardChunk {
    /// The [`ClipboardStart::id`] of the copy these bytes belong to.
    pub id: u32,
    /// At most [`CLIPBOARD_CHUNK_LEN`] bytes.
    pub bytes: Vec<u8>,
}

impl fmt::Debug for ClipboardChunk {
    /// Shows the size, never the bytes, which may be private.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ClipboardChunk {{ id: {}, {} bytes }}",
            self.id,
            self.bytes.len()
        )
    }
}

/// A clipboard message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Clipboard {
    /// A copy begins.
    Start(ClipboardStart),
    /// Its next bytes.
    Chunk(ClipboardChunk),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{MAX_FRAME_LEN, decode, encode, encode_frame};
    use crate::msg::Message;

    #[test]
    fn clipboard_messages_round_trip() {
        let messages = [
            Clipboard::Start(ClipboardStart {
                id: 7,
                format: ClipboardFormat::Text,
                len: 5,
            }),
            Clipboard::Start(ClipboardStart {
                id: u32::MAX,
                format: ClipboardFormat::Png,
                len: MAX_CLIPBOARD_LEN,
            }),
            Clipboard::Chunk(ClipboardChunk {
                id: 7,
                bytes: b"hello".to_vec(),
            }),
            Clipboard::Chunk(ClipboardChunk {
                id: 8,
                bytes: Vec::new(),
            }),
        ];
        for message in messages {
            let bytes = encode(&message).expect("encodes");
            assert_eq!(decode::<Clipboard>(&bytes).expect("decodes"), message);
        }
    }

    #[test]
    fn a_full_chunk_fits_in_one_frame() {
        let chunk = Message::Clipboard(Clipboard::Chunk(ClipboardChunk {
            id: u32::MAX,
            bytes: vec![0xff; CLIPBOARD_CHUNK_LEN],
        }));
        let frame = encode_frame(&chunk).expect("a full chunk is under the frame limit");
        assert!(frame.len() < MAX_FRAME_LEN);
    }

    #[test]
    fn a_chunk_debugs_without_its_bytes() {
        let chunk = ClipboardChunk {
            id: 3,
            bytes: b"hunter2".to_vec(),
        };
        let text = format!("{chunk:?}");
        assert_eq!(text, "ClipboardChunk { id: 3, 7 bytes }");
    }
}
