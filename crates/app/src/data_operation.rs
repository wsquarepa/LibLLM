//! The one data operation the app runs at a time.
//!
//! A data operation replaces or rewrites what the data directory holds: a backup, a restore, a
//! database replace, a passkey change, Rebuild index, or an import commit (ADR-0024). Two of them
//! at once could interleave writes to the database or the backup index, so the app holds one
//! [`DataOperations`] and every operation begins through it: [`DataOperations::begin`] refuses
//! while another runs, and the returned [`DataOperationGuard`] ends the operation when it is
//! dropped, whether the work finished or failed. Work the app only schedules, such as the hourly
//! backup, asks [`DataOperations::running`] and skips instead.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use thiserror::Error;

/// Which data operation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataOperation {
    Backup,
    Restore,
    DatabaseReplace,
    PasskeyChange,
    RebuildIndex,
    ImportCommit,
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
#[derive(Clone, Debug, Default)]
pub struct DataOperations {
    slot: Arc<Mutex<Option<DataOperation>>>,
}

impl DataOperations {
    /// Marks `operation` as running until the returned guard drops. Errors with
    /// [`DataOperationBusy`] naming the running operation when one runs already.
    pub fn begin(&self, operation: DataOperation) -> Result<DataOperationGuard, DataOperationBusy> {
        let mut slot = lock(&self.slot);
        if let Some(running) = *slot {
            return Err(DataOperationBusy { running });
        }
        *slot = Some(operation);
        Ok(DataOperationGuard {
            slot: Arc::clone(&self.slot),
        })
    }

    /// The operation that runs now, if any.
    pub fn running(&self) -> Option<DataOperation> {
        *lock(&self.slot)
    }
}

/// Holds a data operation as running; dropping it ends the operation. It is `Send`, so it can
/// travel with the work to a worker thread.
#[derive(Debug)]
#[must_use = "the operation ends as soon as the guard is dropped"]
pub struct DataOperationGuard {
    slot: Arc<Mutex<Option<DataOperation>>>,
}

impl Drop for DataOperationGuard {
    fn drop(&mut self) {
        *lock(&self.slot) = None;
    }
}

/// The slot holds a plain value that no panic can leave half-written, so a poisoned lock is
/// still sound to use.
fn lock(slot: &Mutex<Option<DataOperation>>) -> MutexGuard<'_, Option<DataOperation>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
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
