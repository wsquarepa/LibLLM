//! How far a long data operation has come, and the user's request to stop it.
//!
//! The worker thread doing the operation reports each step through an [`OperationProgress`] and
//! asks it between steps whether to stop, or, when its work is one step it cannot leave, hands
//! it a hook that stops that step; the view that started the operation holds a clone, shows the
//! progress and passes on Cancel. Clones share one state.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;

/// How many of an operation's steps are done, out of how many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Whether the operation was asked to stop, and what a request to stop also runs.
#[derive(Default)]
struct CancelRequest {
    requested: bool,
    hook: Option<Box<dyn FnOnce() + Send>>,
}

impl fmt::Debug for CancelRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancelRequest")
            .field("requested", &self.requested)
            .field("hooked", &self.hook.is_some())
            .finish()
    }
}

/// The progress of one long data operation and whether it was asked to stop.
///
/// Progress is a [`watch`] channel, which needs no runtime, so the GUI's foreground can await
/// a receiver from [`OperationProgress::changes`] to redraw.
#[derive(Clone, Debug)]
pub struct OperationProgress {
    progress: watch::Sender<Progress>,
    cancel: Arc<Mutex<CancelRequest>>,
}

impl Default for OperationProgress {
    fn default() -> Self {
        Self {
            progress: watch::Sender::new(Progress::default()),
            cancel: Arc::default(),
        }
    }
}

impl OperationProgress {
    /// Asks the operation to stop at its next step, and runs the hook of
    /// [`OperationProgress::on_cancel`] the first time.
    pub fn cancel(&self) {
        let hook = {
            let mut request = self.lock_cancel();
            request.requested = true;
            request.hook.take()
        };
        if let Some(hook) = hook {
            hook();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.lock_cancel().requested
    }

    /// Has a request to stop run `hook` too, for work that cannot ask between steps, such as one
    /// long SQL statement: at once when the operation was already asked to stop, else on the
    /// first [`OperationProgress::cancel`]. A later call replaces a hook that has not run.
    pub fn on_cancel(&self, hook: impl FnOnce() + Send + 'static) {
        let mut request = self.lock_cancel();
        if request.requested {
            drop(request);
            hook();
        } else {
            request.hook = Some(Box::new(hook));
        }
    }

    fn lock_cancel(&self) -> MutexGuard<'_, CancelRequest> {
        // The request is only ever set or taken whole, so a panic elsewhere cannot leave it torn.
        self.cancel.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records that `done` of `total` steps are done.
    pub fn report(&self, done: usize, total: usize) {
        self.progress.send_replace(Progress { done, total });
    }

    pub fn progress(&self) -> Progress {
        *self.progress.borrow()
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
    }

    #[test]
    fn a_cancel_runs_the_hook_registered_before_it_once_and_a_later_hook_at_once() {
        let shown = OperationProgress::default();
        let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = runs.clone();
        shown.on_cancel(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 0);

        shown.cancel();
        shown.cancel();
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);

        let counted = runs.clone();
        shown.on_cancel(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
