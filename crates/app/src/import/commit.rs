//! Storing the rows of an Import view batch (ADR-0023, ADR-0024): a backup first when any row
//! replaces data in the database, then each row in its own transaction with its own result.

use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::snapshot::Snapshot;
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;
use adamantine_storage::ObjectKind;
use adamantine_storage::db::Database;

use super::{ImportError, ImportItem, ImportKind, find, insert, replace, theme};
use crate::backup_points::{self, IndexUnavailable};
use crate::stored::StoredObject;
use crate::theme_store::ThemeStore;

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

/// Stores `rows` in order, a theme into `themes` and every other item into `db`, the database of
/// `data_dir`, and reports each row's outcome to `stored` with the row's position. A failing row
/// does not stop the rows after it.
///
/// When any row replaces an item in the database, a backup point of `data_dir` is taken first
/// with `keys` (`None` for a plaintext directory) and the retention of `backup`, whatever
/// `backup.enabled` says. Backups do not cover themes (ADR-0025), so a replaced theme takes none.
/// A replacing row whose stored item is gone fails with [`ImportError::ReplacedItemGone`], or
/// with [`ImportError::ThemeStorage`] for a theme.
///
/// Returns that backup, or `None` when none was taken.
///
/// Errors with [`CommitError::IndexUnavailable`] when that backup cannot open the backup index
/// for a journal that matches neither passkey, and with [`CommitError::Backup`] when it fails
/// otherwise; no row is stored or reported then.
pub fn commit(
    data_dir: &Path,
    keys: Option<&KeySet>,
    backup: &BackupConfig,
    db: &mut Database,
    themes: &ThemeStore,
    rows: Vec<CommitRow>,
    mut stored: impl FnMut(usize, Result<(), ImportError>),
) -> Result<Option<Snapshot>, CommitError> {
    let replaces_in_database = rows
        .iter()
        .any(|row| row.replaces && matches!(row.item, ImportItem::Object(_)));
    let backup = replaces_in_database
        .then(|| backup_points::back_up_now(data_dir, keys, backup))
        .transpose()?;
    for (position, row) in rows.into_iter().enumerate() {
        let outcome = match (&row.item, row.replaces) {
            (ImportItem::Theme(item), replaces) => {
                let written = if replaces {
                    theme::replace(themes, item)
                } else {
                    theme::insert(themes, item)
                };
                written.map_err(|source| ImportError::ThemeStorage {
                    name: row.item.name().to_owned(),
                    source: Box::new(source),
                })
            }
            (ImportItem::Object(object), true) => replaced_object(db, object.kind(), object.name())
                .and_then(|found| replace(db, &found.id, object)),
            (ImportItem::Object(object), false) => insert(db, object).map(drop),
        };
        tracing::debug!(
            kind = %row.item.kind(),
            replaces = row.replaces,
            result = if outcome.is_ok() { "ok" } else { "error" },
            "import.commit_row"
        );
        stored(position, outcome);
    }
    Ok(backup)
}

/// The stored object an item of `kind` named `name` replaces: the one its name finds.
///
/// Errors with [`ImportError::ReplacedItemGone`] when there is none, and with
/// [`ImportError::Lookup`] when the stored objects cannot be read.
pub fn replaced_object(
    db: &Database,
    kind: ObjectKind,
    name: &str,
) -> Result<StoredObject, ImportError> {
    find(db, kind, name)?.ok_or_else(|| ImportError::ReplacedItemGone {
        kind: ImportKind::Object(kind),
        name: name.to_owned(),
    })
}
