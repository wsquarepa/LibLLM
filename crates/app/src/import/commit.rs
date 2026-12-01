//! Storing the rows of an Import view batch (ADR-0023, ADR-0024): a backup first when any row
//! replaces stored data, then each row in its own transaction with its own result.

use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;
use adamantine_storage::db::Database;

use super::{ImportError, ImportItem, find_by_name, insert, replace};
use crate::backup_points::{self, IndexUnavailable};

/// One row of a commit: an item, already under the name it is stored as.
#[derive(Debug)]
pub struct CommitRow {
    pub item: ImportItem,
    /// Put the item in place of the stored item its name finds, instead of storing it as new.
    pub replaces: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    #[error("The backup taken before replacing failed, so nothing was imported")]
    Backup(#[source] BackupError),
    #[error("The backup taken before replacing could not run, so nothing was imported")]
    IndexUnavailable(#[source] IndexUnavailable),
}

impl From<BackupError> for CommitError {
    fn from(error: BackupError) -> Self {
        match IndexUnavailable::from_backup_error(error) {
            Ok(unavailable) => Self::IndexUnavailable(unavailable),
            Err(other) => Self::Backup(other),
        }
    }
}

/// Stores `rows` in order into `db`, the database of `data_dir`, and reports each row's outcome
/// to `stored` with the row's position. A failing row does not stop the rows after it.
///
/// When any row replaces stored data, a backup point of `data_dir` is taken first with `keys`
/// (`None` for a plaintext directory) and the retention of `backup`, whatever `backup.enabled`
/// says. A replacing row whose stored item is gone fails with
/// [`ImportError::ReplacedItemGone`].
///
/// Errors with [`CommitError::IndexUnavailable`] when that backup cannot open the backup index
/// for a journal that matches neither passkey, and with [`CommitError::Backup`] when it fails
/// otherwise; no row is stored or reported then.
pub fn commit(
    data_dir: &Path,
    keys: Option<&KeySet>,
    backup: &BackupConfig,
    db: &mut Database,
    rows: Vec<CommitRow>,
    mut stored: impl FnMut(usize, Result<(), ImportError>),
) -> Result<(), CommitError> {
    if rows.iter().any(|row| row.replaces) {
        backup_points::back_up_now(data_dir, keys, backup)?;
    }
    for (position, row) in rows.into_iter().enumerate() {
        let outcome = if row.replaces {
            replace_by_name(db, &row.item)
        } else {
            insert(db, &row.item).map(drop)
        };
        tracing::debug!(
            kind = %row.item.kind(),
            replaces = row.replaces,
            result = if outcome.is_ok() { "ok" } else { "error" },
            "import.commit_row"
        );
        stored(position, outcome);
    }
    Ok(())
}

/// Puts `item` in place of the stored item of its kind that its name finds.
fn replace_by_name(db: &mut Database, item: &ImportItem) -> Result<(), ImportError> {
    let found = find_by_name(db, item.kind(), item.name())?.ok_or_else(|| {
        ImportError::ReplacedItemGone {
            kind: item.kind(),
            name: item.name().to_owned(),
        }
    })?;
    replace(db, &found, item)
}
