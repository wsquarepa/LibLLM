//! Restoring a backup over the live database. A backup older than a preset table holds none of
//! those presets, and the sources they were first made from are gone, so restoring one over a
//! database that has the table happens only when the caller accepts losing them.

use std::fmt;
use std::io;
use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::restore::replay_point;
use adamantine_core::crypto::{DerivedKey, KeySet};
use adamantine_storage::DbError;
use adamantine_storage::db::{
    Database, PRESET_IMPORT_VERSION, SAMPLING_PRESET_VERSION, migrations,
};
use rusqlite::{Connection, OpenFlags};
use thiserror::Error;

use crate::presets::PresetLibrary;
use crate::sampling_presets;

/// What a restore may do to the presets of the live database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetLoss {
    Refuse,
    /// Restore without looking at either database.
    Accept,
}

/// Some of the preset kinds. Sampling presets reached the database before the others, so a schema
/// holds none, sampling presets alone, or every kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetKinds {
    Sampling,
    InstructContextReasoning,
    All,
}

impl PresetKinds {
    /// `library` stands for the instruct, context and reasoning kinds. `None` when neither is
    /// wanted.
    fn of(sampling: bool, library: bool) -> Option<Self> {
        match (sampling, library) {
            (true, true) => Some(Self::All),
            (true, false) => Some(Self::Sampling),
            (false, true) => Some(Self::InstructContextReasoning),
            (false, false) => None,
        }
    }

    /// The kinds among these two that `lacks` picks, given the version that added each table.
    fn added_where(lacks: impl Fn(i64) -> bool) -> Option<Self> {
        Self::of(lacks(SAMPLING_PRESET_VERSION), lacks(PRESET_IMPORT_VERSION))
    }
}

impl fmt::Display for PresetKinds {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Sampling => "sampling",
            Self::InstructContextReasoning => "instruct, context and reasoning",
            Self::All => "sampling, instruct, context and reasoning",
        })
    }
}

#[derive(Debug, Error)]
pub enum RestoreError {
    /// `kinds` are those the live database holds and the backup has no table for.
    #[error(
        "this backup predates {kinds} presets in the database; restoring it would discard your \
         {count} preset{}",
        if *.count == 1 { "" } else { "s" }
    )]
    WouldDiscardPresets { kinds: PresetKinds, count: usize },
    /// `kinds` are those the backup has no table for.
    #[error(
        "this backup predates {kinds} presets in the database, and the live database cannot be \
         read to see which presets restoring it would discard: {source}"
    )]
    LivePresetsUnreadable {
        kinds: PresetKinds,
        #[source]
        source: DbError,
    },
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
/// With [`PresetLoss::Refuse`], errors with [`RestoreError::WouldDiscardPresets`] when the live
/// database has a preset table the backup lacks, even one holding nothing of the user's, and with
/// [`RestoreError::LivePresetsUnreadable`] when the backup lacks a preset table and the live
/// database cannot be read to tell. Nothing on disk has been replaced when it errors for either
/// reason.
pub fn restore_backup(
    data_dir: &Path,
    target_id: &str,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    preset_loss: PresetLoss,
) -> Result<(), RestoreError> {
    let point = replay_point(data_dir, target_id, keys, archived_keys)?;
    if preset_loss == PresetLoss::Refuse {
        refuse_preset_loss(
            backup_schema_version(point.plaintext())?,
            &data_dir.join("data.db"),
            keys.map(KeySet::db_key),
        )?;
    }
    Ok(point.restore(keys)?)
}

fn refuse_preset_loss(
    backup_version: i64,
    live: &Path,
    key: Option<&DerivedKey>,
) -> Result<(), RestoreError> {
    let Some(predated) = PresetKinds::added_where(|added| backup_version < added) else {
        return Ok(());
    };
    if !live.try_exists().map_err(RestoreError::FindLiveDatabase)? {
        return Ok(());
    }
    match presets_at_risk(backup_version, live, key) {
        Ok(None) => Ok(()),
        Ok(Some((kinds, count))) => Err(RestoreError::WouldDiscardPresets { kinds, count }),
        Err(source) => Err(RestoreError::LivePresetsUnreadable {
            kinds: predated,
            source,
        }),
    }
}

fn backup_schema_version(plaintext: &[u8]) -> Result<i64, RestoreError> {
    let staged = tempfile::NamedTempFile::new().map_err(RestoreError::StageBackup)?;
    std::fs::write(staged.path(), plaintext).map_err(RestoreError::StageBackup)?;
    let connection = Connection::open_with_flags(staged.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|source| RestoreError::BackupVersion(source.into()))?;
    migrations::schema_version(&connection).map_err(RestoreError::BackupVersion)
}

/// The kinds the live database has a table for and a backup at `backup_version` does not, with
/// the number of presets of those kinds that are not as a new library has them.
fn presets_at_risk(
    backup_version: i64,
    live: &Path,
    key: Option<&DerivedKey>,
) -> Result<Option<(PresetKinds, usize)>, DbError> {
    let (database, live_version) = Database::open_read_only_at_any_version(live, key)?;
    let Some(kinds) =
        PresetKinds::added_where(|added| backup_version < added && added <= live_version)
    else {
        return Ok(None);
    };
    let sampling = || sampling_presets::unbundled_count(&database);
    let library = || PresetLibrary::load(&database).map(|library| library.unbundled_count());
    let count = match kinds {
        PresetKinds::Sampling => sampling()?,
        PresetKinds::InstructContextReasoning => library()?,
        PresetKinds::All => sampling()? + library()?,
    };
    Ok(Some((kinds, count)))
}

#[cfg(test)]
mod tests {
    use adamantine_backup::index::load_index;
    use adamantine_backup::snapshot::create_snapshot;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::sampling::{
        DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME, SamplingParams,
    };
    use tempfile::TempDir;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    use super::*;
    use crate::data_dir::set_up_passkey;

    /// The last schema with no sampling presets in the database.
    const BEFORE_SAMPLING_PRESETS: i64 = 13;
    /// The last schema with sampling presets as the only presets in the database.
    const BEFORE_THE_PRESET_IMPORT: i64 = 15;

    /// Rewinds a current database to `version`, one of the two schemas above.
    fn rewind(database: &Path, key: Option<&DerivedKey>, version: i64) {
        let connection = Connection::open(database).unwrap();
        if let Some(key) = key {
            connection.execute_batch(&key.key_pragma()).unwrap();
        }
        connection
            .execute_batch(&format!(
                "DELETE FROM schema_version WHERE version > {version};
                 DROP TABLE instruct_presets;
                 DROP TABLE context_presets;
                 DROP TABLE reasoning_presets;"
            ))
            .unwrap();
        if version == BEFORE_SAMPLING_PRESETS {
            connection
                .execute_batch(
                    "ALTER TABLE personas DROP COLUMN picture_key;
                     DROP INDEX idx_sessions_sampling_preset;
                     ALTER TABLE sessions DROP COLUMN sampling_preset_id;
                     DROP TABLE sampling_presets;",
                )
                .unwrap();
        }
    }

    /// A plaintext directory with one backup at `version`, and its live database upgraded.
    fn upgraded_directory_with_a_backup_at(version: i64) -> (TempDir, String, Database) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(Database::open(&path, None).unwrap());
        rewind(&path, None, version);
        let id = only_backup(dir.path(), None);
        let live = Database::open(&path, None).unwrap();
        (dir, id, live)
    }

    fn at_risk(error: RestoreError) -> (PresetKinds, usize) {
        match error {
            RestoreError::WouldDiscardPresets { kinds, count } => (kinds, count),
            other => panic!("expected presets at risk, got {other:?}"),
        }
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
        rewind(&database, None, BEFORE_THE_PRESET_IMPORT);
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
            matches!(
                error,
                RestoreError::LivePresetsUnreadable {
                    kinds: PresetKinds::InstructContextReasoning,
                    ..
                }
            ),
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
        rewind(&path, Some(keys.db_key()), BEFORE_THE_PRESET_IMPORT);
        let id = only_backup(dir.path(), Some(&keys));
        drop(Database::open(&path, Some(keys.db_key())).unwrap());

        let error =
            restore_backup(dir.path(), &id, Some(&keys), None, PresetLoss::Refuse).unwrap_err();

        assert_eq!(at_risk(error), (PresetKinds::InstructContextReasoning, 0));
    }

    #[test]
    fn the_count_takes_sampling_presets_the_user_made_or_changed_when_the_backup_has_none() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_SAMPLING_PRESETS);
        let changed = SamplingParams {
            temperature: 0.3,
            ..SamplingParams::default()
        };
        live.save_sampling_preset(
            DEFAULT_SAMPLING_PRESET_ID,
            DEFAULT_SAMPLING_PRESET_NAME,
            &changed,
        )
        .unwrap();
        live.insert_sampling_preset(Uuid::new_v4(), "Mine", &SamplingParams::default())
            .unwrap();
        drop(live);

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(at_risk(error), (PresetKinds::All, 2));
    }

    #[test]
    fn a_renamed_default_sampling_preset_counts_as_changed() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_SAMPLING_PRESETS);
        live.rename_sampling_preset(DEFAULT_SAMPLING_PRESET_ID, "My default")
            .unwrap();
        drop(live);

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(at_risk(error), (PresetKinds::All, 1));
    }

    #[test]
    fn sampling_presets_a_backup_holds_are_not_counted_as_lost() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_THE_PRESET_IMPORT);
        live.insert_sampling_preset(Uuid::new_v4(), "Mine", &SamplingParams::default())
            .unwrap();
        drop(live);

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(at_risk(error), (PresetKinds::InstructContextReasoning, 0));
    }

    #[test]
    fn a_live_database_from_before_the_preset_import_still_has_sampling_presets_to_lose() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(Database::open(&path, None).unwrap());
        rewind(&path, None, BEFORE_SAMPLING_PRESETS);
        let id = only_backup(dir.path(), None);
        let live = Database::open(&path, None).unwrap();
        live.insert_sampling_preset(Uuid::new_v4(), "Mine", &SamplingParams::default())
            .unwrap();
        drop(live);
        rewind(&path, None, BEFORE_THE_PRESET_IMPORT);

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(at_risk(error), (PresetKinds::Sampling, 1));
    }

    #[test]
    fn the_refusal_names_the_kinds_and_counts_a_single_preset_in_the_singular() {
        let error = RestoreError::WouldDiscardPresets {
            kinds: PresetKinds::Sampling,
            count: 1,
        };

        assert_eq!(
            error.to_string(),
            "this backup predates sampling presets in the database; restoring it would discard \
             your 1 preset"
        );
    }
}
