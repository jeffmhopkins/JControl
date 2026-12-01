//! [`Sink`]: the bounded channel a platform hands events on through, without ever waiting.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};

/// The sending end of a bounded channel that never waits (R-INPUT-002).
///
/// [`Sink::push`] hands an event on, or drops it and counts it when the channel is full, so
/// a capture thread or an OS hook always returns at once. Make one with [`sink`]; the
/// receiving end is a plain [`Receiver`].
#[derive(Debug, Clone)]
pub struct Sink<T> {
    sender: SyncSender<T>,
    dropped: Arc<AtomicU64>,
}

/// Makes a [`Sink`] that holds at most `capacity` events not yet received, and its receiver.
#[must_use]
pub fn sink<T>(capacity: usize) -> (Sink<T>, Receiver<T>) {
    let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
    (
        Sink {
            sender,
            dropped: Arc::new(AtomicU64::new(0)),
        },
        receiver,
    )
}

impl<T> Sink<T> {
    /// Hands `event` on without waiting. Returns `false` when it was dropped: the channel was
    /// full, which [`Sink::dropped`] counts, or its receiver is gone.
    pub fn push(&self, event: T) -> bool {
        match self.sender.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// How many events were dropped because the channel was full, across every clone.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_sink_drops_and_counts_instead_of_waiting() {
        let (sink, receiver) = sink(2);
        assert!(sink.push(1));
        assert!(sink.clone().push(2));
        assert!(!sink.push(3));
        assert_eq!(sink.dropped(), 1);
        assert_eq!(receiver.try_iter().collect::<Vec<_>>(), [1, 2]);
        assert!(sink.push(4));
        assert_eq!(receiver.try_recv(), Ok(4));
    }

    #[test]
    fn a_sink_without_a_receiver_refuses_without_counting() {
        let (sink, receiver) = sink(1);
        drop(receiver);
        assert!(!sink.push(()));
        assert_eq!(sink.dropped(), 0);
    }
}
