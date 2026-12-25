//! Tracks work on the database in flight, so that what must come after it can wait for it to end:
//! the prompt reads and turns of the chat, and the window's other reads.

use std::convert::Infallible;

use tokio::runtime::Handle;
use tokio::sync::mpsc;

/// The work begun since this was made. Each piece holds an [`InFlightGuard`] until it has closed
/// its connection.
pub(crate) struct InFlight {
    guard: mpsc::Sender<Infallible>,
    ended: mpsc::Receiver<Infallible>,
}

/// Nothing is ever sent on it: dropping it is what says that a piece of work has ended.
pub(super) type InFlightGuard = mpsc::Sender<Infallible>;

impl Default for InFlight {
    fn default() -> Self {
        let (guard, ended) = mpsc::channel(1);
        Self { guard, ended }
    }
}

impl InFlight {
    pub(crate) fn guard(&self) -> InFlightGuard {
        self.guard.clone()
    }

    /// Whether a guard is still held.
    pub(super) fn is_running(&self) -> bool {
        self.guard.strong_count() > 1
    }

    /// Ends once every guard has been dropped, on any executor.
    pub(crate) async fn over(self) {
        let Self { guard, mut ended } = self;
        drop(guard);
        if let Some(never) = ended.recv().await {
            match never {}
        }
    }

    /// Blocks until every guard has been dropped. Call it only on a thread of the tokio runtime's
    /// blocking pool, which has a runtime to wait on and no async task to stall.
    pub(crate) fn wait(self) {
        Handle::current().block_on(self.over());
    }
}
