//! The one data operation the app runs at a time.
//!
//! A data operation replaces or rewrites what the data directory holds: a backup, a restore, a
//! database replace, a passkey change, Rebuild index, or an import commit (ADR-0024). Reading the
//! backup index for the desktop app's list counts too, because that open can resolve a journal,
//! migrate the index and save it, and so does Verify, which opens it the same way and reads
//! every backup file a backup or its retention could be writing or deleting. Two of them at once could interleave writes to the database or
//! the backup index, so the app holds one [`DataOperations`] and every operation begins through
//! it: [`DataOperations::begin`] refuses while another runs, [`DataOperations::begin_when_free`]
//! waits its turn, and the returned [`DataOperationGuard`] ends the operation when it is dropped,
//! whether the work finished or failed. Work the app only schedules, such as the hourly backup,
//! asks [`DataOperations::running`] and skips instead.

use std::fmt;

use thiserror::Error;
use tokio::sync::watch;

/// Which data operation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataOperation {
    Backup,
    Restore,
    DatabaseReplace,
    PasskeyChange,
    RebuildIndex,
    ImportCommit,
    /// Opening the backup index to list its points.
    BackupIndexRead,
    /// Verify, or "Check with its passkey…" on one archived chain.
    Verify,
}

impl fmt::Display for DataOperation {
    /// Names the operation within a sentence, as "the backup".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Backup => "the backup",
            Self::Restore => "the restore",
            Self::DatabaseReplace => "the database replace",
            Self::PasskeyChange => "the passkey change",
            Self::RebuildIndex => "the index rebuild",
            Self::ImportCommit => "the import",
            Self::BackupIndexRead => "the backup index read",
            Self::Verify => "the backup check",
        })
    }
}

/// Why [`DataOperations::begin`] refused: another operation runs.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("Wait for {running} to finish before starting another data operation.")]
pub struct DataOperationBusy {
    pub running: DataOperation,
}

/// The app's single slot for a running data operation. Clones share the slot.
///
/// The slot is a [`watch`] channel, which needs no runtime, so a waiter can await it on any
/// executor, the GUI's foreground included.
#[derive(Clone, Debug)]
pub struct DataOperations {
    slot: watch::Sender<Option<DataOperation>>,
}

impl Default for DataOperations {
    fn default() -> Self {
        Self {
            slot: watch::Sender::new(None),
        }
    }
}

impl DataOperations {
    /// Marks `operation` as running until the returned guard drops. Errors with
    /// [`DataOperationBusy`] naming the running operation when one runs already.
    pub fn begin(&self, operation: DataOperation) -> Result<DataOperationGuard, DataOperationBusy> {
        let mut refused = None;
        self.slot.send_if_modified(|slot| match *slot {
            Some(running) => {
                refused = Some(running);
                false
            }
            None => {
                *slot = Some(operation);
                true
            }
        });
        match refused {
            Some(running) => Err(DataOperationBusy { running }),
            None => Ok(DataOperationGuard {
                slot: self.slot.clone(),
            }),
        }
    }

    /// Waits until no operation runs, then marks `operation` as running until the returned
    /// guard drops. Waiters that wake together race for the slot; the others wait again.
    pub async fn begin_when_free(&self, operation: DataOperation) -> DataOperationGuard {
        // Subscribed before the first attempt, so a release between a refusal and the wait
        // still wakes it.
        let mut released = self.slot.subscribe();
        loop {
            if let Ok(guard) = self.begin(operation) {
                return guard;
            }
            // `self` holds the sender, so the channel cannot close while this waits.
            let _open = released.changed().await;
        }
    }

    /// The operation that runs now, if any.
    pub fn running(&self) -> Option<DataOperation> {
        *self.slot.borrow()
    }
}

/// Holds a data operation as running; dropping it ends the operation. It is `Send`, so it can
/// travel with the work to a worker thread.
#[derive(Debug)]
#[must_use = "the operation ends as soon as the guard is dropped"]
pub struct DataOperationGuard {
    slot: watch::Sender<Option<DataOperation>>,
}

impl Drop for DataOperationGuard {
    fn drop(&mut self) {
        self.slot.send_replace(None);
    }
}

#[cfg(test)]
mod tests {
    use super::{DataOperation, DataOperationBusy, DataOperations};

    #[test]
    fn nothing_runs_until_an_operation_begins_and_it_ends_when_its_guard_drops() {
        let operations = DataOperations::default();
        assert_eq!(operations.running(), None);

        let guard = operations
            .begin(DataOperation::Backup)
            .expect("nothing else runs");
        assert_eq!(operations.running(), Some(DataOperation::Backup));

        drop(guard);
        assert_eq!(operations.running(), None);
    }

    #[test]
    fn a_second_operation_is_refused_with_the_one_that_runs() {
        let operations = DataOperations::default();
        let _backup = operations
            .begin(DataOperation::PasskeyChange)
            .expect("nothing else runs");

        let refused = operations.clone().begin(DataOperation::Backup);

        assert_eq!(
            refused.err(),
            Some(DataOperationBusy {
                running: DataOperation::PasskeyChange
            })
        );
        assert_eq!(operations.running(), Some(DataOperation::PasskeyChange));
    }

    #[test]
    fn a_guard_dropped_on_another_thread_ends_the_operation() {
        let operations = DataOperations::default();
        let guard = operations
            .begin(DataOperation::RebuildIndex)
            .expect("nothing else runs");

        std::thread::spawn(move || drop(guard))
            .join()
            .expect("the worker finishes");

        assert_eq!(operations.running(), None);
        assert!(operations.begin(DataOperation::Restore).is_ok());
    }

    #[tokio::test]
    async fn begin_when_free_waits_for_the_running_operation_and_then_holds_the_slot() {
        let operations = DataOperations::default();
        let read = operations
            .begin(DataOperation::BackupIndexRead)
            .expect("nothing else runs");
        let waiting = tokio::spawn({
            let operations = operations.clone();
            async move {
                let guard = operations.begin_when_free(DataOperation::Backup).await;
                let running = operations.running();
                drop(guard);
                running
            }
        });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "it waits while the read runs");
        assert_eq!(operations.running(), Some(DataOperation::BackupIndexRead));

        drop(read);

        assert_eq!(
            waiting.await.expect("the waiter finishes"),
            Some(DataOperation::Backup)
        );
        assert_eq!(operations.running(), None);
    }

    #[test]
    fn a_refusal_names_what_to_wait_for() {
        let busy = DataOperationBusy {
            running: DataOperation::ImportCommit,
        };

        assert_eq!(
            busy.to_string(),
            "Wait for the import to finish before starting another data operation."
        );
    }
}
