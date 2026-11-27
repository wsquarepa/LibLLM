//! Restoring a backup over the live database. A backup from before presets were in the database
//! holds none of them, and the preset files they came from are gone, so restoring one over a
//! database that holds presets happens only when the caller accepts losing them.

use std::io;
use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::restore::replay_point;
use adamantine_core::crypto::{DerivedKey, KeySet};
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, PRESET_IMPORT_VERSION, migrations};
use rusqlite::{Connection, OpenFlags};
use thiserror::Error;

use crate::presets::PresetLibrary;

/// What a restore may do to the presets of the live database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetLoss {
    Refuse,
    /// Restore without looking at either database.
    Accept,
}

#[derive(Debug, Error)]
pub enum RestoreError {
    #[error(
        "this backup predates presets in the database; restoring it would discard your {count} \
         preset{}",
        if *.count == 1 { "" } else { "s" }
    )]
    WouldDiscardPresets { count: usize },
    #[error(
        "this backup predates presets in the database, and the live database cannot be read to \
         see which presets restoring it would discard: {0}"
    )]
    LivePresetsUnreadable(#[source] DbError),
    #[error("failed to stage the backup to read its schema version: {0}")]
    StageBackup(#[source] io::Error),
    #[error("failed to read the schema version of the backup: {0}")]
    BackupVersion(#[source] DbError),
    #[error("failed to look for the live database: {0}")]
    FindLiveDatabase(#[source] io::Error),
    #[error(transparent)]
    Backup(#[from] BackupError),
}

/// Restores the database of `data_dir` to the backup point `target_id`, as
/// [`adamantine_backup::restore::ReplayedPoint::restore`] writes it. The caller must hold the
/// writer lock. `keys` and `archived_keys` are those of
/// [`adamantine_backup::restore::replay_point`].
///
/// With [`PresetLoss::Refuse`], errors with [`RestoreError::WouldDiscardPresets`] when the backup
/// predates the preset import and the live database does not, and with
/// [`RestoreError::LivePresetsUnreadable`] when the backup predates it and the live database
/// cannot be read to tell. Nothing on disk has been replaced when it errors for either reason.
pub fn restore_backup(
    data_dir: &Path,
    target_id: &str,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    preset_loss: PresetLoss,
) -> Result<(), RestoreError> {
    let point = replay_point(data_dir, target_id, keys, archived_keys)?;
    if preset_loss == PresetLoss::Refuse
        && backup_schema_version(point.plaintext())? < PRESET_IMPORT_VERSION
        && let Some(count) = presets_at_risk(&data_dir.join("data.db"), keys.map(KeySet::db_key))?
    {
        return Err(RestoreError::WouldDiscardPresets { count });
    }
    Ok(point.restore(keys)?)
}

fn backup_schema_version(plaintext: &[u8]) -> Result<i64, RestoreError> {
    let staged = tempfile::NamedTempFile::new().map_err(RestoreError::StageBackup)?;
    std::fs::write(staged.path(), plaintext).map_err(RestoreError::StageBackup)?;
    let connection = Connection::open_with_flags(staged.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|source| RestoreError::BackupVersion(source.into()))?;
    migrations::schema_version(&connection).map_err(RestoreError::BackupVersion)
}

/// The number of the user's own presets in the live database, counting each built-in they
/// replaced, or `None` when there is no live database that holds a preset library.
fn presets_at_risk(
    database: &Path,
    key: Option<&DerivedKey>,
) -> Result<Option<usize>, RestoreError> {
    if !database
        .try_exists()
        .map_err(RestoreError::FindLiveDatabase)?
    {
        return Ok(None);
    }
    match Database::open_read_only(database, key) {
        Ok(db) => PresetLibrary::load(&db)
            .map(|library| Some(library.unbundled_count()))
            .map_err(RestoreError::LivePresetsUnreadable),
        Err(DbError::SchemaOutdated { found, .. }) if found < PRESET_IMPORT_VERSION => Ok(None),
        Err(error) => Err(RestoreError::LivePresetsUnreadable(error)),
    }
}

#[cfg(test)]
mod tests {
    use adamantine_backup::index::load_index;
    use adamantine_backup::snapshot::create_snapshot;
    use adamantine_core::config::BackupConfig;
    use tempfile::TempDir;
    use zeroize::Zeroizing;

    use super::*;
    use crate::data_dir::set_up_passkey;

    fn rewind_to_before_the_preset_import(database: &Path, key: Option<&DerivedKey>) {
        let connection = Connection::open(database).unwrap();
        if let Some(key) = key {
            connection.execute_batch(&key.key_pragma()).unwrap();
        }
        connection
            .execute_batch(
                "DELETE FROM schema_version WHERE version >= 16;
                 DROP TABLE instruct_presets;
                 DROP TABLE context_presets;
                 DROP TABLE reasoning_presets;",
            )
            .unwrap();
    }

    fn only_backup(data_dir: &Path, keys: Option<&KeySet>) -> String {
        create_snapshot(data_dir, keys, &BackupConfig::default()).unwrap();
        let index = data_dir.join("backups").join("index.json");
        match keys {
            None => load_index(&index).unwrap().entries[0].id.clone(),
            Some(keys) => adamantine_backup::index::open_index(&index, Some(keys.backup_key()))
                .unwrap()
                .entries[0]
                .id
                .clone(),
        }
    }

    /// A plaintext directory whose one backup predates the preset import, with the live database
    /// left at the backup's schema.
    fn directory_with_an_old_backup() -> (TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("data.db");
        drop(Database::open(&database, None).unwrap());
        rewind_to_before_the_preset_import(&database, None);
        let id = only_backup(dir.path(), None);
        (dir, id)
    }

    fn restore_refusing(data_dir: &Path, id: &str) -> Result<(), RestoreError> {
        restore_backup(data_dir, id, None, None, PresetLoss::Refuse)
    }

    #[test]
    fn an_old_backup_restores_over_a_database_as_old_as_it() {
        let (dir, id) = directory_with_an_old_backup();

        restore_refusing(dir.path(), &id).unwrap();
    }

    #[test]
    fn an_old_backup_restores_where_there_is_no_live_database() {
        let (dir, id) = directory_with_an_old_backup();
        std::fs::remove_file(dir.path().join("data.db")).unwrap();

        restore_refusing(dir.path(), &id).unwrap();

        assert!(dir.path().join("data.db").is_file());
    }

    #[test]
    fn an_old_backup_needs_the_loss_accepted_over_a_live_database_that_cannot_be_read() {
        let (dir, id) = directory_with_an_old_backup();
        let database = dir.path().join("data.db");
        std::fs::write(&database, b"not a database at all, whatever its name says").unwrap();

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert!(
            matches!(error, RestoreError::LivePresetsUnreadable(_)),
            "{error:?}"
        );
        assert!(!dir.path().join("pre_restore").exists());
        restore_backup(dir.path(), &id, None, None, PresetLoss::Accept).unwrap();
        assert!(Database::open(&database, None).is_ok());
    }

    #[test]
    fn an_old_encrypted_backup_is_refused_over_a_library_with_only_built_ins() {
        let dir = tempfile::tempdir().unwrap();
        let (database, keys) =
            set_up_passkey(dir.path(), Zeroizing::new("test-passkey".to_owned())).unwrap();
        drop(database);
        let path = dir.path().join("data.db");
        rewind_to_before_the_preset_import(&path, Some(keys.db_key()));
        let id = only_backup(dir.path(), Some(&keys));
        drop(Database::open(&path, Some(keys.db_key())).unwrap());

        let error =
            restore_backup(dir.path(), &id, Some(&keys), None, PresetLoss::Refuse).unwrap_err();

        assert!(
            matches!(error, RestoreError::WouldDiscardPresets { count: 0 }),
            "{error:?}"
        );
    }

    #[test]
    fn a_single_preset_is_counted_in_the_singular() {
        let error = RestoreError::WouldDiscardPresets { count: 1 };

        assert!(
            error.to_string().ends_with("discard your 1 preset"),
            "{error}"
        );
    }
}
