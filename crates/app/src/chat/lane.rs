//! Keeps a turn and condensing on its own from running side by side in one session: both ask the
//! server, which may answer one request at a time, and a turn that follows condensing carries its
//! Summary.

use std::sync::Arc;

use tokio::sync::{Mutex, OwnedMutexGuard, watch};

use crate::chat::StopHandle;

/// Held by what runs in a session, and free once it is dropped.
pub type LaneGuard = OwnedMutexGuard<()>;

/// The lane of one session as it is shown. Cloning shares the same lane.
///
/// A turn that waits for it can be ended meanwhile, so whoever waits for a turn it has ended waits
/// for no one else in the lane.
#[derive(Clone, Debug, Default)]
pub struct SessionLane {
    held: Arc<Mutex<()>>,
    /// Stops the condensing that holds the lane, or the last one that did, which is over.
    condensing: Arc<watch::Sender<StopHandle>>,
}

impl SessionLane {
    /// Takes the lane for condensing that `stop` stops, which a turn that waits for it can then
    /// cancel. `None` when a turn or other condensing holds it.
    pub fn hold_to_condense(&self, stop: &StopHandle) -> Option<LaneGuard> {
        let held = Arc::clone(&self.held).try_lock_owned().ok()?;
        self.condensing.send_replace(stop.clone());
        Some(held)
    }

    /// Takes the lane for a turn once it is free.
    pub(crate) async fn hold_for_turn(&self) -> LaneGuard {
        Arc::clone(&self.held).lock_owned().await
    }

    /// Cancels the condensing that holds the lane, which frees it soon after.
    pub(crate) fn cancel_condensing(&self) {
        self.condensing.borrow().stop();
    }
}
