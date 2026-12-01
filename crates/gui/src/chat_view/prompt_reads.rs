//! Tracks the prompt reads in flight, so that work which must find no connection to the database
//! open can wait for them to end.

use std::convert::Infallible;

use tokio::sync::mpsc;

/// The reads begun since this was made. Each one holds a [`ReadGuard`] until it has closed its
/// connection.
pub(crate) struct PromptReads {
    guard: mpsc::Sender<Infallible>,
    ended: mpsc::Receiver<Infallible>,
}

/// Nothing is ever sent on it: dropping it is what says that a read has ended.
pub(super) type ReadGuard = mpsc::Sender<Infallible>;

impl PromptReads {
    pub(super) fn new() -> Self {
        let (guard, ended) = mpsc::channel(1);
        Self { guard, ended }
    }

    pub(super) fn guard(&self) -> ReadGuard {
        self.guard.clone()
    }

    /// Blocks until every guard has been dropped. Call it off the UI thread, outside an async
    /// context.
    pub(crate) fn wait(self) {
        let Self { guard, mut ended } = self;
        drop(guard);
        if let Some(never) = ended.blocking_recv() {
            match never {}
        }
    }
}
