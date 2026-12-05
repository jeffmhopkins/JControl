//! Progress and cancel for one transfer, shared between the task that runs it and whoever
//! shows it.

use std::sync::Arc;

use tokio::sync::watch;

/// How far a transfer has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// Bytes sent, or received and handed to the file, so far.
    pub done: u64,
    /// The file's length, once known: the sender knows it at the start, the receiver once the
    /// offer has arrived.
    pub total: u64,
}

impl Progress {
    /// `done` as a fraction of `total`, from 0.0 to 1.0. An empty file counts as done.
    #[must_use]
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            1.0
        } else {
            (self.done as f64 / self.total as f64).min(1.0)
        }
    }
}

/// The handle one transfer reports its progress on and listens for a cancel on. Clones share
/// the transfer: hand one to the UI and the other to the task running the transfer.
#[derive(Debug, Clone)]
pub struct TransferControl {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    progress: watch::Sender<Progress>,
    cancel: watch::Sender<bool>,
}

impl Default for TransferControl {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferControl {
    /// A new transfer's handle: no progress, not cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                progress: watch::Sender::new(Progress::default()),
                cancel: watch::Sender::new(false),
            }),
        }
    }

    /// The progress now.
    #[must_use]
    pub fn progress(&self) -> Progress {
        *self.inner.progress.borrow()
    }

    /// A receiver that wakes on each change of progress.
    #[must_use]
    pub fn watch_progress(&self) -> watch::Receiver<Progress> {
        self.inner.progress.subscribe()
    }

    /// Cancels the transfer. The side that cancels tells the other; the receiving side deletes
    /// what it wrote. Has no effect once the last byte has been sent.
    pub fn cancel(&self) {
        self.inner.cancel.send_replace(true);
    }

    /// Whether [`TransferControl::cancel`] was called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.inner.cancel.borrow()
    }

    /// Resolves once the transfer is cancelled.
    pub(crate) async fn cancelled(&self) {
        let mut cancel = self.inner.cancel.subscribe();
        // The sender lives in `self`, so `wait_for` can't fail while this runs.
        let _ = cancel.wait_for(|cancelled| *cancelled).await;
    }

    pub(crate) fn set_total(&self, total: u64) {
        self.inner
            .progress
            .send_modify(|progress| progress.total = total);
    }

    pub(crate) fn set_done(&self, done: u64) {
        self.inner
            .progress
            .send_modify(|progress| progress.done = done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_shared_by_clones() {
        let control = TransferControl::new();
        let shown = control.clone();
        control.set_total(200);
        control.set_done(50);
        assert_eq!(
            shown.progress(),
            Progress {
                done: 50,
                total: 200
            }
        );
        assert!((shown.progress().fraction() - 0.25).abs() < f64::EPSILON);
        assert!((Progress::default().fraction() - 1.0).abs() < f64::EPSILON);
    }

    #[tokio::test]
    async fn cancel_wakes_the_waiter() {
        let control = TransferControl::new();
        let waiter = control.clone();
        let waiting = tokio::spawn(async move { waiter.cancelled().await });
        assert!(!control.is_cancelled());
        control.cancel();
        waiting.await.expect("woken");
        assert!(control.is_cancelled());
    }
}
