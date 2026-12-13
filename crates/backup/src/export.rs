//! Plaintext database export for backup snapshots, handling optional SQLCipher decryption.

use std::io;
use std::path::Path;
use std::time::Duration;

use adamantine_core::crypto::DerivedKey;
use rusqlite::types::{ToSqlOutput, ValueRef};
use zeroize::Zeroizing;

use crate::error::{BackupError, Result};
use crate::kill_point;

const PLAINTEXT_COPY_FILENAME: &str = "data.db.backup.tmp";

/// Exports the database of `data_dir`, encrypted under `key` or plaintext without one, to
/// plaintext bytes.
///
/// Checkpoints the WAL, then copies the database to a file beside it, reads that and removes it
/// again, whether or not the copy worked. The copy is never in the system temporary directory,
/// which other users share. Copying in memory instead would give other header bytes, and so
/// another content hash than the points taken before.
///
/// Returns an error if the key is wrong, the database is corrupt, or any I/O fails.
pub fn export_plaintext_db(data_dir: &Path, key: Option<&DerivedKey>) -> Result<Vec<u8>> {
    // Before the connection, so that the connection lets go of the copy before it is removed.
    let copy_path = data_dir.join(PLAINTEXT_COPY_FILENAME);
    let copy = create_beside_database(data_dir, PLAINTEXT_COPY_FILENAME).map_err(
        BackupError::io("failed to create temp file for export", &copy_path),
    )?;
    let statement_error = sqlite_error("failed to execute database statement during export");
    let src = rusqlite::Connection::open(data_dir.join("data.db"))
        .map_err(sqlite_error("failed to open database for export"))?;

    if let Some(derived_key) = key {
        src.execute_batch(&derived_key.key_pragma())
            .map_err(statement_error)?;
        src.query_row("SELECT count(*) FROM sqlite_master;", [], |_| Ok(()))
            .map_err(statement_error)?;
    }

    src.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(statement_error)?;

    if key.is_some() {
        // SQLCipher does not support the backup API for encrypted-to-plaintext copies.
        copy_main_to(&src, copy.path(), None).map_err(statement_error)?;
    } else {
        let mut dest = rusqlite::Connection::open(copy.path())
            .map_err(sqlite_error("failed to open database for export"))?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dest)
            .map_err(sqlite_error("failed to run backup API during export"))?;
        backup
            .run_to_completion(100, Duration::ZERO, None)
            .map_err(sqlite_error("failed to run backup API during export"))?;
    }

    let bytes = std::fs::read(&copy_path).map_err(BackupError::io(
        "failed to read exported database bytes",
        &copy_path,
    ))?;
    copy.close().map_err(BackupError::io(
        "failed to remove the temporary copy of the database",
        &copy_path,
    ))?;
    Ok(bytes)
}

fn sqlite_error(action: &'static str) -> impl Fn(rusqlite::Error) -> BackupError + Copy {
    move |source| BackupError::Sqlite { action, source }
}

/// Creates the empty file `name` in `data_dir` for a copy of the database, readable by its owner
/// only, which is removed again when dropped unless it is moved into place. One that a killed run
/// left there is replaced.
pub(crate) fn create_beside_database(
    data_dir: &Path,
    name: &str,
) -> io::Result<tempfile::NamedTempFile> {
    match std::fs::remove_file(data_dir.join(name)) {
        Ok(()) => kill_point::reached("stale copy removed"),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(source),
    }
    tempfile::Builder::new()
        .prefix(name)
        .rand_bytes(0)
        .tempfile_in(data_dir)
}

/// Copies the main database of `source` into the empty or missing file `to`, encrypted with
/// `to_key` or as plaintext `SQLite`. A failure part-way leaves a file that is not usable.
pub(crate) fn copy_main_to(
    source: &rusqlite::Connection,
    to: &Path,
    to_key: Option<&DerivedKey>,
) -> rusqlite::Result<()> {
    let path = ToSqlOutput::Borrowed(ValueRef::Text(sqlite_path(to)?));
    let key = Zeroizing::new(to_key.map_or_else(String::new, |key| format!("x'{}'", *key.hex())));
    source.execute("ATTACH DATABASE ?1 AS copy KEY ?2", (path, key.as_str()))?;
    source.execute_batch(
        "PRAGMA copy.journal_mode = OFF; SELECT sqlcipher_export('copy'); DETACH DATABASE copy;",
    )
}

/// `path` as `SQLite` takes a file name: the bytes the system has for it, UTF-8 or not.
#[cfg(unix)]
fn sqlite_path(path: &Path) -> rusqlite::Result<&[u8]> {
    use std::os::unix::ffi::OsStrExt;
    Ok(path.as_os_str().as_bytes())
}

/// `path` as `SQLite` takes a file name, which is UTF-8 here. Errors with
/// [`rusqlite::Error::InvalidPath`] for one that has no such form.
#[cfg(not(unix))]
fn sqlite_path(path: &Path) -> rusqlite::Result<&[u8]> {
    path.to_str()
        .map(str::as_bytes)
        .ok_or_else(|| rusqlite::Error::InvalidPath(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_simple_db(dir: &TempDir) {
        let db_path = dir.path().join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);")
            .unwrap();
        conn.execute_batch("INSERT INTO items (name) VALUES ('hello');")
            .unwrap();
    }

    fn create_encrypted_db(dir: &TempDir, key: &DerivedKey) -> std::path::PathBuf {
        let db_path = dir.path().join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", *key.hex()))
            .unwrap();
        conn.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);")
            .unwrap();
        conn.execute_batch("INSERT INTO items (name) VALUES ('secret');")
            .unwrap();
        db_path
    }

    #[test]
    fn export_unencrypted_db_returns_valid_sqlite() {
        let dir = TempDir::new().unwrap();
        create_simple_db(&dir);

        let bytes = export_plaintext_db(dir.path(), None).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_encrypted_db_returns_plaintext_sqlite() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        create_encrypted_db(&dir, &key);

        let bytes = export_plaintext_db(dir.path(), Some(&key)).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_encrypted_db_with_wrong_key_fails() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("correct-passkey", &salt).unwrap();
        let wrong_key = adamantine_core::crypto::derive_key("wrong-passkey", &salt).unwrap();
        create_encrypted_db(&dir, &key);

        let result = export_plaintext_db(dir.path(), Some(&wrong_key));

        assert!(result.is_err());
    }

    #[test]
    fn no_plaintext_copy_outlives_an_export_that_works_or_fails_part_way() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        let db_path = create_encrypted_db(&dir, &key);
        let files = || {
            let mut names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let before = files();
        // What a backup that was killed leaves.
        std::fs::write(dir.path().join(PLAINTEXT_COPY_FILENAME), b"killed").unwrap();

        export_plaintext_db(dir.path(), Some(&key)).unwrap();
        assert_eq!(files(), before);

        let mut damaged = std::fs::read(&db_path).unwrap();
        damaged.last_chunk_mut::<64>().unwrap().fill(0);
        std::fs::write(&db_path, damaged).unwrap();
        let error = export_plaintext_db(dir.path(), Some(&key)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "failed to execute database statement during export"
        );
        assert_eq!(files(), before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_encrypted_database_in_a_directory_whose_name_is_not_utf8_exports() {
        use std::os::unix::ffi::OsStrExt;
        let dir = TempDir::with_prefix_in(
            std::ffi::OsStr::from_bytes(b"caf\xe9"),
            std::env::temp_dir(),
        )
        .unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        create_encrypted_db(&dir, &key);

        let bytes = export_plaintext_db(dir.path(), Some(&key)).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_produces_deterministic_output_across_calls() {
        let dir = TempDir::new().unwrap();
        create_simple_db(&dir);

        let bytes1 = export_plaintext_db(dir.path(), None).unwrap();
        let bytes2 = export_plaintext_db(dir.path(), None).unwrap();

        assert_eq!(bytes1, bytes2);
    }
}
