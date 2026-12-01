//! A database write made off the foreground that later work waits for, so that it reads what
//! the write stores.

use tokio::runtime::Handle;
use tokio::sync::watch;

/// Waits for one write. Clones wait for the same write.
#[derive(Clone, Debug)]
pub(crate) struct PendingWrite(watch::Receiver<()>);

/// Held by the write while it runs. Dropping it, however the write ended, ends the wait.
#[derive(Debug)]
pub(crate) struct WriteDone(
    #[expect(dead_code, reason = "held only to be dropped")] watch::Sender<()>,
);

impl PendingWrite {
    /// A write that is over once its [`WriteDone`] is dropped.
    pub(crate) fn new() -> (WriteDone, Self) {
        let (sender, receiver) = watch::channel(());
        (WriteDone(sender), Self(receiver))
    }

    /// Blocks until the write is over. Call it only on a thread of the tokio runtime's blocking
    /// pool, which has a runtime to wait on and no async task to stall.
    pub(crate) fn wait(mut self) {
        // Nothing is ever sent, so `changed` ends only when `WriteDone` is dropped, with the
        // error that says so.
        let _closed = Handle::current().block_on(self.0.changed());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_wait_ends_only_once_the_write_is_done() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (done, pending) = PendingWrite::new();
        let finished = Arc::new(AtomicBool::new(false));
        let waiting = {
            let finished = Arc::clone(&finished);
            runtime.spawn_blocking(move || {
                pending.wait();
                finished.store(true, Ordering::SeqCst);
            })
        };

        std::thread::sleep(Duration::from_millis(50));
        assert!(
            !finished.load(Ordering::SeqCst),
            "the write is still running"
        );
        drop(done);
        runtime.block_on(waiting).unwrap();

        assert!(finished.load(Ordering::SeqCst));
    }
}
