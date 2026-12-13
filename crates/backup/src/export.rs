//! Plaintext database export for backup snapshots, handling optional SQLCipher decryption.

use std::path::Path;
use std::time::Duration;

use adamantine_core::crypto::DerivedKey;
use zeroize::Zeroizing;

use crate::error::{BackupError, Result};

/// Export a SQLite database (possibly encrypted with SQLCipher) to plaintext bytes.
///
/// Opens the database at `db_path`, optionally decrypts it using `key`, checkpoints the WAL,
/// then copies to a temp file via the SQLite backup API and returns the raw bytes.
///
/// Returns an error if the key is wrong, the database is corrupt, or any I/O fails.
pub fn export_plaintext_db(db_path: &Path, key: Option<&DerivedKey>) -> Result<Vec<u8>> {
    let src = rusqlite::Connection::open(db_path).map_err(BackupError::ExportOpenDatabase)?;

    if let Some(derived_key) = key {
        src.execute_batch(&derived_key.key_pragma())
            .map_err(BackupError::ExportDatabaseStatement)?;
        src.query_row("SELECT count(*) FROM sqlite_master;", [], |_| Ok(()))
            .map_err(BackupError::ExportDatabaseStatement)?;
    }

    src.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(BackupError::ExportDatabaseStatement)?;

    let dest_file = tempfile::NamedTempFile::new().map_err(BackupError::ExportCreateTempFile)?;
    let dest_path = dest_file.path().to_path_buf();

    if key.is_some() {
        // SQLCipher does not support the backup API for encrypted-to-plaintext copies.
        copy_main_to(&src, &dest_path, None).map_err(BackupError::ExportDatabaseStatement)?;
    } else {
        let mut dest =
            rusqlite::Connection::open(&dest_path).map_err(BackupError::ExportOpenDatabase)?;
        let backup =
            rusqlite::backup::Backup::new(&src, &mut dest).map_err(BackupError::ExportBackupApi)?;
        backup
            .run_to_completion(100, Duration::ZERO, None)
            .map_err(BackupError::ExportBackupApi)?;
    }

    let bytes = std::fs::read(&dest_path).map_err(BackupError::ExportReadBytes)?;
    Ok(bytes)
}

/// Copies the main database of `source` into the empty or missing file `to`, encrypted with
/// `to_key` or as plaintext `SQLite`. A failure part-way leaves a file that is not usable.
/// Errors with [`rusqlite::Error::InvalidPath`] when `to` is not valid UTF-8.
pub(crate) fn copy_main_to(
    source: &rusqlite::Connection,
    to: &Path,
    to_key: Option<&DerivedKey>,
) -> rusqlite::Result<()> {
    let path = to
        .to_str()
        .ok_or_else(|| rusqlite::Error::InvalidPath(to.to_owned()))?;
    let key = Zeroizing::new(to_key.map_or_else(String::new, |key| format!("x'{}'", *key.hex())));
    source.execute("ATTACH DATABASE ?1 AS copy KEY ?2", [path, &key])?;
    source.execute_batch(
        "PRAGMA copy.journal_mode = OFF; SELECT sqlcipher_export('copy'); DETACH DATABASE copy;",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_simple_db(dir: &TempDir) -> std::path::PathBuf {
        let db_path = dir.path().join("test.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);")
            .unwrap();
        conn.execute_batch("INSERT INTO items (name) VALUES ('hello');")
            .unwrap();
        db_path
    }

    fn create_encrypted_db(dir: &TempDir, key: &DerivedKey) -> std::path::PathBuf {
        let db_path = dir.path().join("encrypted.db");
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
        let db_path = create_simple_db(&dir);

        let bytes = export_plaintext_db(&db_path, None).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_encrypted_db_returns_plaintext_sqlite() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        let db_path = create_encrypted_db(&dir, &key);

        let bytes = export_plaintext_db(&db_path, Some(&key)).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_encrypted_db_with_wrong_key_fails() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("correct-passkey", &salt).unwrap();
        let wrong_key = adamantine_core::crypto::derive_key("wrong-passkey", &salt).unwrap();
        let db_path = create_encrypted_db(&dir, &key);

        let result = export_plaintext_db(&db_path, Some(&wrong_key));

        assert!(result.is_err());
    }

    #[test]
    fn export_produces_deterministic_output_across_calls() {
        let dir = TempDir::new().unwrap();
        let db_path = create_simple_db(&dir);

        let bytes1 = export_plaintext_db(&db_path, None).unwrap();
        let bytes2 = export_plaintext_db(&db_path, None).unwrap();

        assert_eq!(bytes1, bytes2);
    }
}
