//! Selection transfers, either way, apart from the X calls: a read from another app, all at
//! once or in `INCR` chunks, and a large answer to an app's paste, sent in `INCR` chunks.
//!
//! ICCCM's `INCR` protocol: a value too large for one request goes as a series of property
//! changes. The owner first sets the property to type `INCR`; each time the requestor deletes
//! the property, the owner writes the next chunk, and a chunk of no bytes ends the transfer.

/// Why a read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// More than the read's limit.
    TooLarge,
    /// The property holding the value could not be read.
    Lost,
}

/// A read from the selection's owner, once the conversion was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// Waiting for the owner's `SelectionNotify`.
    Waiting,
    /// The owner is sending `INCR` chunks; these are the bytes so far.
    Incr(Vec<u8>),
    /// Over: the bytes, `None` when the owner refused the target, or why it failed.
    Done(Result<Option<Vec<u8>>, ReadError>),
}

impl Reading {
    /// The owner answered: `None` when it refused the target, else the property's value,
    /// and whether its type is `INCR`.
    pub fn notified(&mut self, value: Option<(bool, Vec<u8>)>, limit: usize) {
        if *self != Self::Waiting {
            return;
        }
        *self = match value {
            None => Self::Done(Ok(None)),
            Some((true, _)) => Self::Incr(Vec::new()),
            Some((false, bytes)) if bytes.len() > limit => Self::Done(Err(ReadError::TooLarge)),
            Some((false, bytes)) => Self::Done(Ok(Some(bytes))),
        };
    }

    /// The owner wrote the next `INCR` chunk.
    pub fn chunk(&mut self, chunk: &[u8], limit: usize) {
        let Self::Incr(bytes) = self else {
            return;
        };
        if chunk.is_empty() {
            *self = Self::Done(Ok(Some(std::mem::take(bytes))));
        } else if chunk.len() > limit.saturating_sub(bytes.len()) {
            *self = Self::Done(Err(ReadError::TooLarge));
        } else {
            bytes.extend_from_slice(chunk);
        }
    }

    /// The read failed for `error`.
    pub fn failed(&mut self, error: ReadError) {
        *self = Self::Done(Err(error));
    }
}

/// A large answer to one paste, sent in `INCR` chunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sending {
    bytes: Vec<u8>,
    sent: usize,
    chunk: usize,
    /// Whether the empty chunk that ends the transfer has gone.
    ended: bool,
}

impl Sending {
    /// Sends `bytes` in chunks of at most `chunk` bytes.
    pub fn new(bytes: Vec<u8>, chunk: usize) -> Self {
        Self {
            bytes,
            sent: 0,
            chunk: chunk.max(1),
            ended: false,
        }
    }

    /// The whole value's length, which the `INCR` property announces.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// The requestor deleted the property: the next chunk to write, the empty one that ends
    /// the transfer, then `None` once that has gone.
    pub fn next_chunk(&mut self) -> Option<&[u8]> {
        if self.ended {
            return None;
        }
        let start = self.sent;
        let end = self.bytes.len().min(start + self.chunk);
        if start == end {
            self.ended = true;
        }
        self.sent = end;
        self.bytes.get(start..end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_all_at_once_is_done_on_notify() {
        let mut reading = Reading::Waiting;
        reading.notified(Some((false, b"hello".to_vec())), 10);
        assert_eq!(reading, Reading::Done(Ok(Some(b"hello".to_vec()))));
        // A second notify for a read that is over changes nothing.
        reading.notified(None, 10);
        assert_eq!(reading, Reading::Done(Ok(Some(b"hello".to_vec()))));
    }

    #[test]
    fn a_refused_target_reads_nothing() {
        let mut reading = Reading::Waiting;
        reading.notified(None, 10);
        assert_eq!(reading, Reading::Done(Ok(None)));
    }

    #[test]
    fn an_incr_read_gathers_chunks_until_an_empty_one() {
        let mut reading = Reading::Waiting;
        reading.notified(Some((true, vec![0, 0, 1, 0])), 10);
        assert!(matches!(reading, Reading::Incr(_)));
        reading.chunk(b"abc", 10);
        reading.chunk(b"def", 10);
        assert!(matches!(reading, Reading::Incr(_)));
        reading.chunk(b"", 10);
        assert_eq!(reading, Reading::Done(Ok(Some(b"abcdef".to_vec()))));
    }

    #[test]
    fn a_read_over_the_limit_fails_either_way() {
        let mut reading = Reading::Waiting;
        reading.notified(Some((false, vec![0; 11])), 10);
        assert_eq!(reading, Reading::Done(Err(ReadError::TooLarge)));

        let mut reading = Reading::Waiting;
        reading.notified(Some((true, Vec::new())), 10);
        reading.chunk(&[0; 6], 10);
        reading.chunk(&[0; 5], 10);
        assert_eq!(reading, Reading::Done(Err(ReadError::TooLarge)));
    }

    #[test]
    fn chunks_outside_an_incr_read_are_ignored() {
        let mut reading = Reading::Waiting;
        reading.chunk(b"abc", 10);
        assert_eq!(reading, Reading::Waiting);
    }

    #[test]
    fn sending_goes_in_chunks_then_one_empty_chunk() {
        let mut sending = Sending::new(b"abcdefg".to_vec(), 3);
        assert_eq!(sending.len(), 7);
        assert_eq!(sending.next_chunk(), Some(&b"abc"[..]));
        assert_eq!(sending.next_chunk(), Some(&b"def"[..]));
        assert_eq!(sending.next_chunk(), Some(&b"g"[..]));
        assert_eq!(sending.next_chunk(), Some(&b""[..]));
        assert_eq!(sending.next_chunk(), None);
    }
}
