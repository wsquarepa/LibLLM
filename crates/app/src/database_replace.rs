//! Replacing the live database with a plaintext `SQLite` copy, as Export database or
//! `admc db dump` writes it (ADR-0003, ADR-0024). `admc db import` and Replace database in the
//! desktop app both go through [`replace_database`].

use std::io;
use std::path::{Path, PathBuf};

use adamantine_backup::BackupError;
use adamantine_backup::snapshot::{Snapshot, create_snapshot};
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::{DerivedKey, KeySet, chmod_0600, with_suffix};
use adamantine_core::text::error_chain;
use adamantine_storage::db::CURRENT_VERSION;
use rusqlite::{Connection, OpenFlags};
use thiserror::Error;

use crate::backup_points::IndexUnavailable;
use crate::data_dir::{DATABASE_FILE, holds_database, sidecar_paths};

const REPLACEMENT_SUFFIX: &str = ".import.tmp";

#[derive(Debug, Error)]
pub enum DatabaseReplaceError {
    #[error("failed to read the schema version of {}", .path.display())]
    ReadCopyVersion {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error(
        "the copy has schema version {found} and this version of the app uses {expected}, so it \
         cannot replace the database"
    )]
    SchemaMismatch { found: i64, expected: i64 },
    #[error("failed to look for the database {}", .path.display())]
    FindDatabase {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the mandatory backup failed")]
    Backup(#[source] BackupError),
    #[error("the mandatory backup could not run")]
    IndexUnavailable(#[source] IndexUnavailable),
    #[error("failed to remove the stale file {}", .path.display())]
    RemoveStale {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "the path {} is not valid UTF-8, which SQLCipher needs to attach it",
        .0.display()
    )]
    NonUtf8Path(PathBuf),
    #[error("failed to {action}")]
    BuildReplacement {
        action: &'static str,
        #[source]
        source: rusqlite::Error,
    },
    #[error("failed to make the new database {} private", .path.display())]
    Restrict {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to move {} into place", .from.display())]
    MoveIntoPlace {
        from: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Why a file that was read is no copy that could replace the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotACopy {
    /// `SQLite` does not take it for a database without a key: it is encrypted, as the safety
    /// copy of an encrypted directory is, or it is no database at all.
    EncryptedOrNoDatabase,
    /// It opens and has no `schema_version` table.
    NoSchemaVersion,
}

impl DatabaseReplaceError {
    /// What the chosen file was found to be, when it was read and is no copy. `None` for a file
    /// that could not be read, and for every other error.
    pub fn not_a_copy(&self) -> Option<NotACopy> {
        let Self::ReadCopyVersion { source, .. } = self else {
            return None;
        };
        if source.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) {
            return Some(NotACopy::EncryptedOrNoDatabase);
        }
        source
            .to_string()
            .contains("no such table: schema_version")
            .then_some(NotACopy::NoSchemaVersion)
    }
}

/// The copy is opened read-only, so a missing file is an error rather than a new empty database.
fn copy_schema_version(copy: &Path) -> Result<i64, DatabaseReplaceError> {
    let unreadable = |source| DatabaseReplaceError::ReadCopyVersion {
        path: copy.to_path_buf(),
        source,
    };
    let connection = Connection::open_with_flags(
        copy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(unreadable)?;
    connection
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_version",
            [],
            |row| row.get(0),
        )
        .map_err(unreadable)
}

/// Errors with [`DatabaseReplaceError::SchemaMismatch`] when the plaintext copy at `copy` was
/// not written at this build's schema version. The version is the highest row of the copy's
/// `schema_version` table, read without writing to the copy; a file that is missing, is not a
/// plaintext `SQLite` database or has no such table errors with
/// [`DatabaseReplaceError::ReadCopyVersion`].
pub fn check_copy_version(copy: &Path) -> Result<(), DatabaseReplaceError> {
    let found = copy_schema_version(copy)?;
    if found == CURRENT_VERSION {
        Ok(())
    } else {
        Err(DatabaseReplaceError::SchemaMismatch {
            found,
            expected: CURRENT_VERSION,
        })
    }
}

/// Replaces the database of `data_dir` with the plaintext copy at `copy`, stored under `keys`
/// (`None` keeps a plaintext data directory plaintext). The caller holds the writer lock and has
/// no connection to the database open.
///
/// In order: the copy's schema version is checked ([`check_copy_version`]); a backup of the live
/// database is taken with `backup_config`, whatever its `enabled` says (ADR-0003), unless the file
/// is missing or empty, which fails with [`DatabaseReplaceError::IndexUnavailable`] when a journal
/// that matches neither passkey keeps the backup index from opening; the copy is exported into a
/// new file beside the live database; the live database's WAL and SHM files are removed; and the
/// new file is renamed over the live one. An error at any step before the rename leaves the live
/// database as it was, the WAL and SHM aside, which hold nothing the backup does not.
///
/// Returns the backup, or `None` when there was no database to back up.
pub fn replace_database(
    data_dir: &Path,
    keys: Option<&KeySet>,
    copy: &Path,
    backup_config: &BackupConfig,
) -> Result<Option<Snapshot>, DatabaseReplaceError> {
    check_copy_version(copy)?;
    let live = data_dir.join(DATABASE_FILE);
    let has_database =
        holds_database(&live).map_err(|source| DatabaseReplaceError::FindDatabase {
            path: live.clone(),
            source,
        })?;
    let backup = has_database
        .then(|| create_snapshot(data_dir, keys, backup_config))
        .transpose()
        .map_err(|error| match IndexUnavailable::from_backup_error(error) {
            Ok(unavailable) => DatabaseReplaceError::IndexUnavailable(unavailable),
            Err(other) => DatabaseReplaceError::Backup(other),
        })?;
    let replacement = with_suffix(&live, REPLACEMENT_SUFFIX);
    database_files(&replacement).try_for_each(|path| remove_if_present(&path))?;
    let staged = build_replacement(&replacement, copy, keys.map(KeySet::db_key))
        .and_then(|()| remove_sidecars(&live));
    if let Err(error) = staged {
        discard_replacement(&replacement);
        return Err(error);
    }
    std::fs::rename(&replacement, &live).map_err(|source| DatabaseReplaceError::MoveIntoPlace {
        from: replacement,
        source,
    })?;
    Ok(backup)
}

/// Writes the plaintext copy at `copy` into a new database at `replacement`, encrypted with
/// `key` when there is one.
fn build_replacement(
    replacement: &Path,
    copy: &Path,
    key: Option<&DerivedKey>,
) -> Result<(), DatabaseReplaceError> {
    let step = |action| move |source| DatabaseReplaceError::BuildReplacement { action, source };
    let connection = Connection::open(replacement).map_err(step("create the new database"))?;
    // SQLite creates the file with the umask's mode, and its WAL with the mode of the file.
    chmod_0600(replacement).map_err(|source| DatabaseReplaceError::Restrict {
        path: replacement.to_path_buf(),
        source,
    })?;
    if let Some(key) = key {
        connection
            .execute_batch(&key.key_pragma())
            .map_err(step("set the key of the new database"))?;
    }
    connection
        .execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .map_err(step("set up the new database"))?;
    let copy_path = copy
        .to_str()
        .ok_or_else(|| DatabaseReplaceError::NonUtf8Path(copy.to_path_buf()))?;
    let script = format!(
        "ATTACH DATABASE '{}' AS plain KEY '';\n\
         SELECT sqlcipher_export('main', 'plain');\n\
         DETACH DATABASE plain;",
        copy_path.replace('\'', "''")
    );
    connection
        .execute_batch(&script)
        .map_err(step("copy the plaintext copy into the new database"))
}

fn remove_sidecars(live: &Path) -> Result<(), DatabaseReplaceError> {
    sidecar_paths(live)
        .iter()
        .try_for_each(|path| remove_if_present(path))
}

/// The database at `path`, then its WAL and SHM files.
fn database_files(path: &Path) -> impl Iterator<Item = PathBuf> {
    std::iter::once(path.to_path_buf()).chain(sidecar_paths(path))
}

fn remove_if_present(path: &Path) -> Result<(), DatabaseReplaceError> {
    match std::fs::remove_file(path) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => {
            Err(DatabaseReplaceError::RemoveStale {
                path: path.to_path_buf(),
                source,
            })
        }
        _ => Ok(()),
    }
}

/// Removes a replacement that was not moved into place. One left behind is removed by the next
/// replace before it builds its own, so a failure here is only logged.
fn discard_replacement(replacement: &Path) {
    for path in database_files(replacement) {
        if let Err(error) = remove_if_present(&path) {
            tracing::warn!(error = %error_chain(&error), "database_replace.discard_replacement");
        }
    }
}

#[cfg(test)]
mod tests {
    use adamantine_backup::index::load_index;
    use adamantine_core::persona::PersonaFile;
    use adamantine_storage::db::Database;

    use super::*;

    /// A plaintext copy at this build's schema version holding one persona, `name`.
    fn plaintext_copy(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join("copy.db");
        let database = Database::open(&path, None).expect("the copy is created");
        database
            .insert_persona(&PersonaFile {
                name: name.to_owned(),
                persona: "from the copy".to_owned(),
            })
            .expect("a persona is stored");
        path
    }

    #[test]
    fn a_file_that_was_read_and_is_no_copy_is_told_from_one_that_could_not_be_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let text = dir.path().join("notes.md");
        std::fs::write(&text, "not a database ".repeat(20)).expect("a text file");
        let other = dir.path().join("other.db");
        Connection::open(&other)
            .and_then(|database| database.execute_batch("CREATE TABLE t (v TEXT);"))
            .expect("another database");
        let encrypted = dir.path().join("encrypted.db");
        Connection::open(&encrypted)
            .and_then(|database| {
                database.execute_batch("PRAGMA key = 'secret'; CREATE TABLE t (v TEXT);")
            })
            .expect("an encrypted database");
        let missing = dir.path().join("missing.db");

        for (copy, expected) in [
            (text, Some(NotACopy::EncryptedOrNoDatabase)),
            (encrypted, Some(NotACopy::EncryptedOrNoDatabase)),
            (other, Some(NotACopy::NoSchemaVersion)),
            (missing, None),
        ] {
            let error = check_copy_version(&copy).expect_err("it cannot replace the database");

            assert_eq!(error.not_a_copy(), expected, "{}", error_chain(&error));
        }
    }

    fn replacement_files(data_dir: &Path) -> Vec<PathBuf> {
        let replacement = with_suffix(&data_dir.join(DATABASE_FILE), REPLACEMENT_SUFFIX);
        database_files(&replacement).collect()
    }

    #[test]
    fn files_a_stopped_replace_left_behind_do_not_get_into_the_next_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = tempfile::tempdir().expect("temp dir");
        let copy = plaintext_copy(source.path(), "from-the-copy");
        drop(Database::open(&dir.path().join(DATABASE_FILE), None).expect("a live database"));
        for stale in replacement_files(dir.path()) {
            std::fs::write(stale, b"left by a replace that stopped").expect("a stale file");
        }

        replace_database(dir.path(), None, &copy, &BackupConfig::default())
            .expect("the database is replaced");

        for stale in replacement_files(dir.path()) {
            assert!(!stale.exists(), "{}", stale.display());
        }
        let replaced = Database::open(&dir.path().join(DATABASE_FILE), None).expect("it opens");
        let personas = replaced.list_personas().expect("personas are listed");
        assert_eq!(personas.len(), 1, "{personas:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_new_database_is_private_to_the_owner() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("temp dir");
        let source = tempfile::tempdir().expect("temp dir");
        let copy = plaintext_copy(source.path(), "from-the-copy");

        replace_database(dir.path(), None, &copy, &BackupConfig::default())
            .expect("the database is replaced");

        let live = std::fs::metadata(dir.path().join(DATABASE_FILE)).expect("the live database");
        assert_eq!(live.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn an_empty_database_file_is_replaced_without_becoming_the_newest_backup() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = tempfile::tempdir().expect("temp dir");
        let copy = plaintext_copy(source.path(), "from-the-copy");
        let live = dir.path().join(DATABASE_FILE);
        drop(Database::open(&live, None).expect("a live database"));
        let config = BackupConfig::default();
        create_snapshot(dir.path(), None, &config).expect("a backup of it");
        let newest_point = || {
            let index = load_index(&dir.path().join("backups").join("index.json"))
                .expect("the index is read");
            index.entries.last().expect("a point").id.clone()
        };
        let before = newest_point();
        std::fs::write(&live, b"").expect("the database is emptied");

        replace_database(dir.path(), None, &copy, &config).expect("the database is replaced");

        assert_eq!(newest_point(), before);
        let replaced = Database::open(&live, None).expect("it opens");
        assert_eq!(replaced.list_personas().expect("personas").len(), 1);
    }

    #[test]
    fn a_wal_or_shm_that_cannot_be_removed_stops_the_replace_and_discards_the_new_file() {
        let source = tempfile::tempdir().expect("temp dir");
        let copy = plaintext_copy(source.path(), "from-the-copy");
        for sidecar in 0..2 {
            // Without a live database no backup is taken, which could not read past a
            // sidecar that is a folder.
            let dir = tempfile::tempdir().expect("temp dir");
            let live = dir.path().join(DATABASE_FILE);
            let blocked = sidecar_paths(&live)[sidecar].clone();
            std::fs::create_dir(&blocked).expect("a folder blocks the sidecar");

            let error = replace_database(dir.path(), None, &copy, &BackupConfig::default())
                .expect_err("the sidecar cannot be removed");

            assert!(
                matches!(&error, DatabaseReplaceError::RemoveStale { path, .. } if *path == blocked),
                "{error:?}"
            );
            assert!(!live.exists(), "nothing is moved into place");
            for left in replacement_files(dir.path()) {
                assert!(!left.exists(), "{}", left.display());
            }
        }
    }
}
