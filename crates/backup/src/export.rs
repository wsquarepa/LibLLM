//! Plaintext database export for backup snapshots, handling optional SQLCipher decryption.

use std::path::Path;
use std::time::Duration;

use adamantine_core::crypto::DerivedKey;
use rusqlite::Connection;

use crate::error::{BackupError, Result};

/// The largest database a backup point can be taken of: `SQLite` allocates no larger block of
/// memory, to hand out the copy here as to open a point for a restore.
const MAX_DATABASE_BYTES: i64 = 2_147_483_391;

/// Exports the database at `db_path`, encrypted under `key` or plaintext without one, to
/// plaintext bytes.
///
/// Checkpoints the WAL, then copies the database into memory, so that nothing of an encrypted
/// one reaches a file in plaintext.
///
/// Returns an error if the key is wrong, the database is corrupt or does not fit in memory, and
/// [`BackupError::DatabaseTooLarge`] for one over 2 GiB.
pub fn export_plaintext_db(db_path: &Path, key: Option<&DerivedKey>) -> Result<Vec<u8>> {
    export_up_to(MAX_DATABASE_BYTES, db_path, key)
}

fn export_up_to(max_bytes: i64, db_path: &Path, key: Option<&DerivedKey>) -> Result<Vec<u8>> {
    let statement_error = sqlite_error("failed to execute database statement during export");
    let src =
        Connection::open(db_path).map_err(sqlite_error("failed to open database for export"))?;
    if let Some(derived_key) = key {
        src.execute_batch(&derived_key.key_pragma())
            .map_err(statement_error)?;
        src.query_row("SELECT count(*) FROM sqlite_master;", [], |_| Ok(()))
            .map_err(statement_error)?;
    }
    src.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(statement_error)?;

    let bytes: i64 = src
        .query_row(
            "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
            [],
            |row| row.get(0),
        )
        .map_err(statement_error)?;
    if bytes > max_bytes {
        return Err(BackupError::DatabaseTooLarge { bytes, max_bytes });
    }

    let (copy, schema) = match key {
        Some(_) => decrypted_copy(src),
        None => plaintext_copy(&src),
    }
    .map_err(sqlite_error(
        "failed to copy the database into memory during export",
    ))?;
    // SQLite writes zeroes for a page it cannot read here, which cannot happen to one in memory.
    let bytes = copy.serialize(schema).map_err(sqlite_error(
        "failed to read the copy of the database in memory",
    ))?;
    Ok(bytes.to_vec())
}

/// Returns `source`, which is encrypted, with a plaintext copy of it attached under the name
/// returned. The backup API does not copy from an encrypted database to a plaintext one.
fn decrypted_copy(source: Connection) -> rusqlite::Result<(Connection, &'static str)> {
    source.execute_batch(
        "ATTACH DATABASE ':memory:' AS copy KEY ''; SELECT sqlcipher_export('copy');",
    )?;
    Ok((source, "copy"))
}

/// Returns a database that holds the pages of `source`, which is plaintext, and its name there.
fn plaintext_copy(source: &Connection) -> rusqlite::Result<(Connection, &'static str)> {
    let mut copy = Connection::open_in_memory()?;
    rusqlite::backup::Backup::new(source, &mut copy)?.run_to_completion(
        100,
        Duration::ZERO,
        None,
    )?;
    Ok((copy, "main"))
}

fn sqlite_error(action: &'static str) -> impl Fn(rusqlite::Error) -> BackupError + Copy {
    move |source| BackupError::Sqlite { action, source }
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

        let bytes = export_plaintext_db(&dir.path().join("data.db"), None).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_encrypted_db_returns_plaintext_sqlite() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        create_encrypted_db(&dir, &key);

        let bytes = export_plaintext_db(&dir.path().join("data.db"), Some(&key)).unwrap();

        assert_eq!(&bytes[..16], b"SQLite format 3\0");
    }

    #[test]
    fn export_encrypted_db_with_wrong_key_fails() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("correct-passkey", &salt).unwrap();
        let wrong_key = adamantine_core::crypto::derive_key("wrong-passkey", &salt).unwrap();
        create_encrypted_db(&dir, &key);

        let result = export_plaintext_db(&dir.path().join("data.db"), Some(&wrong_key));

        assert!(result.is_err());
    }

    /// The system temporary directory is watched by a test of the CLI, which can set its own.
    #[cfg(unix)]
    #[test]
    fn an_export_makes_no_file_in_the_data_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        create_encrypted_db(&dir, &key);
        let set_mode = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };

        set_mode(0o500);
        let exported = export_plaintext_db(&dir.path().join("data.db"), Some(&key));
        set_mode(0o700);

        assert_eq!(&exported.unwrap()[..16], b"SQLite format 3\0");
    }

    #[test]
    fn two_exports_are_the_same_bytes_and_a_database_over_the_limit_is_refused() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        let encrypted = create_encrypted_db(&dir, &key);
        let plaintext_dir = TempDir::new().unwrap();
        create_simple_db(&plaintext_dir);
        let plaintext = plaintext_dir.path().join("data.db");

        for (path, key) in [(&encrypted, Some(&key)), (&plaintext, None)] {
            let first = export_plaintext_db(path, key).unwrap();
            assert_eq!(first, export_plaintext_db(path, key).unwrap());

            let exact = i64::try_from(std::fs::metadata(path).unwrap().len()).unwrap();
            assert_eq!(export_up_to(exact, path, key).unwrap(), first);
            let error = export_up_to(exact - 1, path, key).unwrap_err();
            assert!(
                matches!(error, BackupError::DatabaseTooLarge { .. }),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_damaged_database_is_not_exported() {
        let dir = TempDir::new().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("test-passkey", &salt).unwrap();
        let path = create_encrypted_db(&dir, &key);
        let mut damaged = std::fs::read(&path).unwrap();
        damaged.last_chunk_mut::<64>().unwrap().fill(0);
        std::fs::write(&path, damaged).unwrap();

        let error = export_plaintext_db(&path, Some(&key)).unwrap_err();

        assert_eq!(
            error.to_string(),
            "failed to copy the database into memory during export"
        );
    }
}
