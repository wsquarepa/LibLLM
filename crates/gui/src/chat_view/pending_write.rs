//! A write made off the foreground that later work waits for, so that it finds what the write
//! stores.

use tokio::runtime::Handle;
use tokio::sync::watch;

/// Waits for one write, or for one step of it. Clones wait for the same one.
#[derive(Clone, Debug)]
pub(crate) struct PendingWrite(watch::Receiver<()>);

/// Held while what is waited for runs. Dropping it, however that ended, ends the wait.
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

    /// Ends once the write is over, on any executor.
    pub(crate) async fn over(mut self) {
        // Nothing is ever sent, so `changed` ends only when `WriteDone` is dropped, with the
        // error that says so.
        let _closed = self.0.changed().await;
    }

    /// Blocks until the write is over. Call it only on a thread of the tokio runtime's blocking
    /// pool, which has a runtime to wait on and no async task to stall.
    pub(crate) fn wait(self) {
        Handle::current().block_on(self.over());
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

    #[test]
    fn a_wait_ends_when_the_write_panics() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (done, pending) = PendingWrite::new();

        let writing = runtime.spawn_blocking(move || {
            let _done = done;
            panic!("torn");
        });
        let waiting = runtime.spawn_blocking(move || pending.wait());

        assert!(runtime.block_on(writing).unwrap_err().is_panic());
        runtime.block_on(waiting).unwrap();
    }
}
