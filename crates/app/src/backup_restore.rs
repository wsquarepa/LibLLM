//! Restoring a backup over the live database. A backup older than a content table holds none of
//! its rows, and the sources some of them were first made from are gone, so restoring one over a
//! database holding rows of that table a new database would not have happens only when the
//! caller accepts losing them.

use std::fmt;
use std::io;
use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::restore::replay_point;
use adamantine_core::crypto::{DerivedKey, KeySet};
use adamantine_storage::DbError;
use adamantine_storage::db::{CONTENT_TABLES, ContentTable, Database, QueryRows, migrations};
use rusqlite::{Connection, OpenFlags};
use thiserror::Error;

/// Whether a restore may discard the rows of content tables the backup predates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewerDataLoss {
    Refuse,
    /// Restore without looking at either database.
    Accept,
}

/// A content table the backup predates, and how many of its live rows a new database would not
/// have, which a restore discards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PredatedRows {
    /// The table's [`ContentTable::label`].
    pub label: &'static str,
    pub count: usize,
}

/// `label: count` for each of `predated`, comma separated.
struct Counts<'a>(&'a [PredatedRows]);

impl fmt::Display for Counts<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, rows) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str(", ")?;
            }
            write!(formatter, "{}: {}", rows.label, rows.count)?;
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum RestoreError {
    /// `predated` holds every content table the live database has and the backup predates, in
    /// [`CONTENT_TABLES`] order, and at least one of them counts a row.
    #[error(
        "this backup predates data in the database that restoring it would discard ({})",
        Counts(.predated)
    )]
    WouldDiscardNewerData { predated: Vec<PredatedRows> },
    /// `labels` are those of the content tables the backup predates.
    #[error(
        "this backup predates {} in the database, and the live database cannot be read to see \
         what restoring it would discard",
        .labels.join(", ")
    )]
    LiveDataUnreadable {
        labels: Vec<&'static str>,
        #[source]
        source: DbError,
    },
    #[error("failed to stage the backup to read its schema version")]
    StageBackup(#[source] io::Error),
    #[error("failed to read the schema version of the backup")]
    BackupVersion(#[source] DbError),
    #[error("failed to look for the live database")]
    FindLiveDatabase(#[source] io::Error),
    #[error("failed to stage a new database to compare the live database with")]
    StageFreshDatabase(#[source] io::Error),
    #[error("failed to create a new database to compare the live database with")]
    FreshDatabase(#[source] DbError),
    #[error(transparent)]
    Backup(#[from] BackupError),
}

/// Restores the database of `data_dir` to the backup point `target_id`, as
/// [`adamantine_backup::restore::ReplayedPoint::restore`] writes it, keeping one safety copy of
/// the replaced database. The caller must hold the writer lock. `keys` and `archived_keys` are
/// those of [`adamantine_backup::restore::replay_point`].
///
/// With [`NewerDataLoss::Refuse`], errors with [`RestoreError::WouldDiscardNewerData`] when a
/// content table the backup predates holds a live row a new database would not have, and with
/// [`RestoreError::LiveDataUnreadable`] when the backup predates a content table and the live
/// database cannot be read to tell. Nothing on disk has been replaced when it errors for either
/// reason. A caller that has shown the user what would be discarded restores again with
/// [`NewerDataLoss::Accept`].
pub fn restore_backup(
    data_dir: &Path,
    target_id: &str,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    newer_data_loss: NewerDataLoss,
) -> Result<(), RestoreError> {
    let point = replay_point(data_dir, target_id, keys, archived_keys)?;
    if newer_data_loss == NewerDataLoss::Refuse {
        refuse_newer_data_loss(
            backup_schema_version(point.plaintext())?,
            &data_dir.join("data.db"),
            keys.map(KeySet::db_key),
        )?;
    }
    Ok(point.restore(keys)?)
}

fn refuse_newer_data_loss(
    backup_version: i64,
    live: &Path,
    key: Option<&DerivedKey>,
) -> Result<(), RestoreError> {
    let newer: Vec<&ContentTable> = CONTENT_TABLES
        .iter()
        .filter(|table| backup_version < table.added_in)
        .collect();
    if newer.is_empty() || !live.try_exists().map_err(RestoreError::FindLiveDatabase)? {
        return Ok(());
    }
    let unreadable = |source| RestoreError::LiveDataUnreadable {
        labels: newer.iter().map(|table| table.label).collect(),
        source,
    };
    let (live, live_version) =
        Database::open_read_only_at_any_version(live, key).map_err(unreadable)?;
    let predated: Vec<&ContentTable> = newer
        .iter()
        .copied()
        .filter(|table| table.added_in <= live_version)
        .collect();
    if predated.is_empty() {
        return Ok(());
    }
    let fresh_dir = tempfile::tempdir().map_err(RestoreError::StageFreshDatabase)?;
    let fresh = Database::open(&fresh_dir.path().join("data.db"), None)
        .map_err(RestoreError::FreshDatabase)?;
    let mut counts = Vec::with_capacity(predated.len());
    for table in predated {
        let fresh_rows = all_rows(&fresh, table).map_err(RestoreError::FreshDatabase)?;
        let live_rows = all_rows(&live, table).map_err(unreadable)?;
        counts.push(PredatedRows {
            label: table.label,
            count: rows_absent_from(&live_rows, &fresh_rows),
        });
    }
    if counts.iter().any(|rows| rows.count > 0) {
        return Err(RestoreError::WouldDiscardNewerData { predated: counts });
    }
    Ok(())
}

fn backup_schema_version(plaintext: &[u8]) -> Result<i64, RestoreError> {
    let staged = tempfile::NamedTempFile::new().map_err(RestoreError::StageBackup)?;
    std::fs::write(staged.path(), plaintext).map_err(RestoreError::StageBackup)?;
    let connection = Connection::open_with_flags(staged.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|source| RestoreError::BackupVersion(source.into()))?;
    migrations::schema_version(&connection).map_err(RestoreError::BackupVersion)
}

fn all_rows(database: &Database, table: &ContentTable) -> Result<QueryRows, DbError> {
    database.execute_query(&format!("SELECT * FROM \"{}\"", table.table))
}

/// How many rows of `live` no row of `fresh` equals. Only the columns both have are compared, so
/// a live database older than `fresh` is compared on the columns it has, and a seeded built-in
/// left as seeded, which a new database holds as it is, is never counted.
fn rows_absent_from(live: &QueryRows, fresh: &QueryRows) -> usize {
    let shared: Vec<(usize, usize)> = live
        .headers
        .iter()
        .enumerate()
        .filter_map(|(live_column, name)| {
            let fresh_column = fresh.headers.iter().position(|fresh| fresh == name)?;
            Some((live_column, fresh_column))
        })
        .collect();
    let fresh_rows: Vec<Vec<_>> = fresh
        .rows
        .iter()
        .map(|row| shared.iter().map(|&(_, column)| &row[column]).collect())
        .collect();
    live.rows
        .iter()
        .filter(|row| {
            let projected: Vec<_> = shared.iter().map(|&(column, _)| &row[column]).collect();
            !fresh_rows.contains(&projected)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use adamantine_backup::index::load_index;
    use adamantine_backup::snapshot::create_snapshot;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::regex_rules::{RegexRule, Scope, Target};
    use adamantine_core::sampling::{
        DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME, SamplingParams,
    };
    use tempfile::TempDir;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    use super::*;
    use crate::data_dir::set_up_passkey;
    use crate::regex_rules;

    /// The last schema with no sampling presets in the database.
    const BEFORE_SAMPLING_PRESETS: i64 = 13;
    /// The last schema with sampling presets as the only presets in the database.
    const BEFORE_THE_PRESET_IMPORT: i64 = 15;
    /// The last schema with no regex rules in the database.
    const BEFORE_REGEX_RULES: i64 = 19;
    /// The last schema with system prompts keyed by slug and copied into each session.
    const BEFORE_SYSTEM_PROMPT_LINKS: i64 = 17;

    /// Rewinds a current database to one of the schemas above. It undoes only the changes that
    /// separate those schemas from the current one, so any other version is refused.
    fn rewind(database: &Path, key: Option<&DerivedKey>, version: i64) {
        assert!(
            [
                BEFORE_SAMPLING_PRESETS,
                BEFORE_THE_PRESET_IMPORT,
                BEFORE_SYSTEM_PROMPT_LINKS,
                BEFORE_REGEX_RULES,
            ]
            .contains(&version),
            "no rewind to schema {version} is written"
        );
        let connection = Connection::open(database).unwrap();
        if let Some(key) = key {
            connection.execute_batch(&key.key_pragma()).unwrap();
        }
        connection
            .execute_batch(&format!(
                "DELETE FROM schema_version WHERE version > {version};
                 DROP TABLE session_worldbooks;
                 DROP TABLE worldbooks;
                 CREATE TABLE worldbooks (slug TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, entries TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
                 CREATE TABLE session_worldbooks (session_id TEXT NOT NULL, worldbook_slug TEXT NOT NULL, PRIMARY KEY (session_id, worldbook_slug), FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE);
                 DROP TABLE regex_rules;"
            ))
            .unwrap();
        if version <= BEFORE_SYSTEM_PROMPT_LINKS {
            connection
                .execute_batch(
                    "DROP INDEX idx_sessions_system_prompt;
                     ALTER TABLE sessions DROP COLUMN system_prompt_id;
                     ALTER TABLE sessions ADD COLUMN system_prompt TEXT;
                     DROP TABLE system_prompts;
                     CREATE TABLE system_prompts (slug TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL,
                         content TEXT NOT NULL, builtin INTEGER NOT NULL, created_at TEXT NOT NULL,
                         updated_at TEXT NOT NULL);",
                )
                .unwrap();
        }
        if version <= BEFORE_THE_PRESET_IMPORT {
            connection
                .execute_batch(
                    "DROP TRIGGER keep_default_sampling_preset;
                     DROP TABLE instruct_presets;
                     DROP TABLE context_presets;
                     DROP TABLE reasoning_presets;",
                )
                .unwrap();
        }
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

    fn predated(error: RestoreError) -> Vec<(&'static str, usize)> {
        match error {
            RestoreError::WouldDiscardNewerData { predated } => predated
                .into_iter()
                .map(|rows| (rows.label, rows.count))
                .collect(),
            other => panic!("expected newer data to be at risk, got {other:?}"),
        }
    }

    /// Every predated table, with the count of sampling presets `sampling` and no other.
    fn only_sampling(sampling: usize) -> Vec<(&'static str, usize)> {
        vec![
            ("sampling presets", sampling),
            ("instruct presets", 0),
            ("context presets", 0),
            ("reasoning presets", 0),
            ("regex rules", 0),
        ]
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
        restore_backup(data_dir, id, None, None, NewerDataLoss::Refuse)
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
                RestoreError::LiveDataUnreadable { ref labels, .. }
                    if labels == &["instruct presets", "context presets", "reasoning presets", "regex rules"]
            ),
            "{error:?}"
        );
        assert!(!dir.path().join("pre_restore").exists());
        restore_backup(dir.path(), &id, None, None, NewerDataLoss::Accept).unwrap();
        assert!(Database::open(&database, None).is_ok());
    }

    #[test]
    fn a_backup_older_than_every_preset_table_restores_over_only_seeded_built_ins() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_SAMPLING_PRESETS);
        drop(live);

        restore_refusing(dir.path(), &id).unwrap();

        let (_, version) =
            Database::open_read_only_at_any_version(&dir.path().join("data.db"), None).unwrap();
        assert_eq!(version, BEFORE_SAMPLING_PRESETS);
    }

    #[test]
    fn an_old_encrypted_backup_restores_over_a_library_with_only_built_ins() {
        let dir = tempfile::tempdir().unwrap();
        let (database, keys) =
            set_up_passkey(dir.path(), Zeroizing::new("test-passkey".to_owned())).unwrap();
        drop(database);
        let path = dir.path().join("data.db");
        rewind(&path, Some(keys.db_key()), BEFORE_THE_PRESET_IMPORT);
        let id = only_backup(dir.path(), Some(&keys));
        drop(Database::open(&path, Some(keys.db_key())).unwrap());

        restore_backup(dir.path(), &id, Some(&keys), None, NewerDataLoss::Refuse).unwrap();

        let (_, version) =
            Database::open_read_only_at_any_version(&path, Some(keys.db_key())).unwrap();
        assert_eq!(version, BEFORE_THE_PRESET_IMPORT);
    }

    #[test]
    fn a_backup_from_before_regex_rules_requires_accepting_the_loss_of_every_rule() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_REGEX_RULES);
        let rule = RegexRule {
            name: "Redact".to_owned(),
            pattern: "private".to_owned(),
            replacement: "[redacted]".to_owned(),
            scopes: [Scope::Display].into(),
            targets: [Target::Assistant].into(),
            enabled: true,
        };
        regex_rules::create(&live, &rule).unwrap();
        regex_rules::create(
            &live,
            &RegexRule {
                enabled: false,
                ..rule
            },
        )
        .unwrap();
        drop(live);

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(
            error.to_string(),
            "this backup predates data in the database that restoring it would discard \
             (regex rules: 2)"
        );
        let untouched = Database::open_current(&dir.path().join("data.db"), None).unwrap();
        assert_eq!(regex_rules::list(&untouched).unwrap().len(), 2);
        drop(untouched);
        restore_backup(dir.path(), &id, None, None, NewerDataLoss::Accept).unwrap();

        let (_, version) =
            Database::open_read_only_at_any_version(&dir.path().join("data.db"), None).unwrap();
        assert_eq!(version, BEFORE_REGEX_RULES);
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

        assert_eq!(predated(error), only_sampling(2));
    }

    #[test]
    fn a_renamed_default_sampling_preset_counts_as_changed() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_SAMPLING_PRESETS);
        live.rename_sampling_preset(DEFAULT_SAMPLING_PRESET_ID, "My default")
            .unwrap();
        drop(live);

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(predated(error), only_sampling(1));
    }

    #[test]
    fn sampling_presets_a_backup_holds_are_not_counted_as_lost() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_THE_PRESET_IMPORT);
        live.insert_sampling_preset(Uuid::new_v4(), "Mine", &SamplingParams::default())
            .unwrap();
        drop(live);

        restore_refusing(dir.path(), &id).unwrap();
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

        assert_eq!(predated(error), vec![("sampling presets", 1)]);
    }

    #[test]
    fn a_refusal_counts_each_predated_table_and_leaves_the_directory_as_it_was() {
        let (dir, id, live) = upgraded_directory_with_a_backup_at(BEFORE_SAMPLING_PRESETS);
        live.insert_sampling_preset(Uuid::new_v4(), "Mine", &SamplingParams::default())
            .unwrap();
        live.execute_statement(&format!(
            "INSERT INTO context_presets (id, name, story_string, example_separator, chat_start)
             VALUES ('{}', 'Mine', 'story', '***', 'start')",
            Uuid::new_v4()
        ))
        .unwrap();
        live.execute_statement(
            "UPDATE reasoning_presets SET prefix = '<mine>'
             WHERE id = (SELECT id FROM reasoning_presets WHERE name = 'DeepSeek')",
        )
        .unwrap();
        drop(live);
        let database = dir.path().join("data.db");
        let before = std::fs::read(&database).unwrap();

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert_eq!(
            predated(error),
            vec![
                ("sampling presets", 1),
                ("instruct presets", 0),
                ("context presets", 1),
                ("reasoning presets", 1),
                ("regex rules", 0),
            ]
        );
        assert_eq!(std::fs::read(&database).unwrap(), before);
        assert!(!dir.path().join("pre_restore").exists());
    }

    /// The name and bytes of every file in the safety copy directory, by name.
    fn safety_copy_files(data_dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(data_dir.join("pre_restore"))
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read(&path).unwrap())
            })
            .collect();
        files.sort();
        files
    }

    /// The sampling preset names in the one safety copy, after asserting there is exactly one.
    fn sampling_presets_in_the_safety_copy(data_dir: &Path) -> Vec<String> {
        let files = safety_copy_files(data_dir);
        let names: Vec<&String> = files.iter().map(|(name, _)| name).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        Database::open(&data_dir.join("pre_restore").join(names[0]), None)
            .unwrap()
            .list_sampling_presets()
            .unwrap()
            .into_iter()
            .map(|preset| preset.name)
            .collect()
    }

    /// A plaintext directory with a current database and one backup of it.
    fn current_directory_with_a_backup() -> (TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        drop(Database::open(&dir.path().join("data.db"), None).unwrap());
        let id = only_backup(dir.path(), None);
        (dir, id)
    }

    #[test]
    fn a_restore_keeps_one_safety_copy_of_the_database_it_replaced() {
        let (dir, id) = current_directory_with_a_backup();
        restore_refusing(dir.path(), &id).unwrap();
        let pre_restore = dir.path().join("pre_restore");
        let (first, bytes) = safety_copy_files(dir.path()).remove(0);
        std::fs::rename(
            pre_restore.join(&first),
            pre_restore.join("pre-restore-20250101T000000Z.db"),
        )
        .unwrap();
        std::fs::write(pre_restore.join("pre-restore-20250102T000000Z.db"), &bytes).unwrap();
        std::fs::write(
            pre_restore.join("pre-restore-20250102T000000Z.db-wal"),
            b"wal",
        )
        .unwrap();
        let live = Database::open(&dir.path().join("data.db"), None).unwrap();
        live.insert_sampling_preset(Uuid::new_v4(), "Replaced", &SamplingParams::default())
            .unwrap();
        drop(live);

        restore_refusing(dir.path(), &id).unwrap();

        let presets = sampling_presets_in_the_safety_copy(dir.path());
        assert!(presets.contains(&"Replaced".to_owned()), "{presets:?}");
    }

    #[test]
    fn back_to_back_restores_keep_one_safety_copy_of_the_database_replaced_last() {
        let (dir, id) = current_directory_with_a_backup();
        restore_refusing(dir.path(), &id).unwrap();
        let live = Database::open(&dir.path().join("data.db"), None).unwrap();
        live.insert_sampling_preset(Uuid::new_v4(), "Second", &SamplingParams::default())
            .unwrap();
        drop(live);

        restore_refusing(dir.path(), &id).unwrap();

        let presets = sampling_presets_in_the_safety_copy(dir.path());
        assert!(presets.contains(&"Second".to_owned()), "{presets:?}");
    }

    #[test]
    fn a_failure_while_writing_the_safety_copy_leaves_the_previous_one() {
        let (dir, id) = current_directory_with_a_backup();
        restore_refusing(dir.path(), &id).unwrap();
        let previous = safety_copy_files(dir.path());
        let database = dir.path().join("data.db");
        std::fs::remove_file(&database).unwrap();
        std::fs::create_dir(&database).unwrap();

        let error = restore_refusing(dir.path(), &id).unwrap_err();

        assert!(
            matches!(
                error,
                RestoreError::Backup(BackupError::StagePreRestoreBackup { .. })
            ),
            "{error:?}"
        );
        assert_eq!(safety_copy_files(dir.path()), previous);
    }

    #[test]
    fn the_refusal_names_each_label_and_its_count() {
        let error = RestoreError::WouldDiscardNewerData {
            predated: vec![
                PredatedRows {
                    label: "sampling presets",
                    count: 1,
                },
                PredatedRows {
                    label: "instruct presets",
                    count: 0,
                },
            ],
        };

        assert_eq!(
            error.to_string(),
            "this backup predates data in the database that restoring it would discard \
             (sampling presets: 1, instruct presets: 0)"
        );
    }
}
