//! How far a long data operation has come, and the user's request to stop it.
//!
//! The worker thread doing the operation reports each step through an [`OperationProgress`] and
//! asks it between steps whether to stop; the view that started the operation holds a clone,
//! shows the progress and passes on Cancel. Clones share one state.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::watch;

/// How many of an operation's steps are done, out of how many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// The progress of one long data operation and whether it was asked to stop.
///
/// Progress is a [`watch`] channel, which needs no runtime, so the GUI's foreground can await
/// a receiver from [`OperationProgress::changes`] to redraw.
#[derive(Clone, Debug)]
pub struct OperationProgress {
    progress: watch::Sender<Progress>,
    cancelled: Arc<AtomicBool>,
}

impl Default for OperationProgress {
    fn default() -> Self {
        Self {
            progress: watch::Sender::new(Progress::default()),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl OperationProgress {
    /// Asks the operation to stop at its next step.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Records that `done` of `total` steps are done.
    pub fn report(&self, done: usize, total: usize) {
        self.progress.send_replace(Progress { done, total });
    }

    pub fn progress(&self) -> Progress {
        *self.progress.borrow()
    }

    /// Whether `other` is a clone of this progress, so both belong to the same operation.
    pub fn is_same(&self, other: &OperationProgress) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }

    /// A receiver that wakes on every later [`OperationProgress::report`].
    pub fn changes(&self) -> watch::Receiver<Progress> {
        self.progress.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::{OperationProgress, Progress};

    #[test]
    fn clones_share_the_progress_and_the_cancel_request() {
        let shown = OperationProgress::default();
        let worker = shown.clone();

        worker.report(2, 5);
        shown.cancel();

        assert_eq!(shown.progress(), Progress { done: 2, total: 5 });
        assert!(worker.is_cancelled());
        assert!(shown.is_same(&worker));
        assert!(!shown.is_same(&OperationProgress::default()));
    }
}
