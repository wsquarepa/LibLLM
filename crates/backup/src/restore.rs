//! Chain replay and database restoration from backup points.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use adamantine_core::crypto::KeySet;
use chrono::{DateTime, Utc};
use zeroize::Zeroizing;

use crate::error::{BackupError, Result};
use crate::index::{BackupEntry, FingerprintField, open_index};

/// Replays a backup chain (base + diffs) and returns the resulting plaintext bytes.
///
/// `chain` must be ordered base-first (as returned by `BackupIndex::chain_to`).
/// Each file is read from `backups_dir`, optionally decrypted under the chain DEK,
/// decompressed, and diffs are applied sequentially over the base.
pub(crate) fn replay_chain(
    backups_dir: &Path,
    chain: &[&BackupEntry],
    backup_key: Option<&[u8; 32]>,
) -> Result<Vec<u8>> {
    if backup_key.is_none()
        && let Some(encrypted) = chain.iter().find(|e| e.encrypted)
    {
        return Err(BackupError::EncryptedWithoutPasskey {
            id: encrypted.id.clone(),
        });
    }

    let base_entry = chain[0];
    let base_bytes = std::fs::read(backups_dir.join(&base_entry.filename)).map_err(|source| {
        BackupError::ReplayReadBase {
            filename: base_entry.filename.clone(),
            source,
        }
    })?;

    // Resolve the chain DEK and the base payload slice. Precedence: self-describing
    // header (type 3) -> index wrapped_dek (type 2) -> legacy KEK-direct (type 1).
    //
    // When a type-3 header is present but does not unwrap under the supplied KEK
    // (an older build was killed after re-wrapping headers and before its journal, or
    // `rekey::settle_rekey` left a damaged header behind), still treat the on-disk body as
    // header|payload: fall through to the index wrap for the DEK and decrypt the
    // *payload slice only*.
    // Feeding the whole file (including the LBKD header) into decrypt_payload fails.
    let decoded_header = if base_entry.encrypted {
        crate::format::decode_base_blob(&base_bytes)
    } else {
        None
    };

    let (chain_dek, base_payload): (Option<[u8; 32]>, &[u8]) = match (backup_key, decoded_header) {
        (Some(kek), Some((wrapped, payload))) => match crate::crypto::unwrap_dek(&wrapped, kek) {
            Ok(dek) => (Some(dek), payload),
            Err(_) => {
                let dek = match base_entry.wrapped_dek.as_ref() {
                    Some(index_wrapped) => crate::crypto::unwrap_dek(index_wrapped, kek)?,
                    None => *kek,
                };
                (Some(dek), payload)
            }
        },
        (Some(kek), None) if base_entry.encrypted => {
            let dek = match base_entry.wrapped_dek.as_ref() {
                Some(wrapped) => crate::crypto::unwrap_dek(wrapped, kek)?,
                None => *kek,
            };
            (Some(dek), base_bytes.as_slice())
        }
        _ => (None, base_bytes.as_slice()),
    };

    let base_decrypted = match chain_dek.as_ref() {
        Some(key) => crate::crypto::decrypt_payload(base_payload, key)?,
        None => base_payload.to_vec(),
    };
    let mut plaintext = crate::diff::decompress(&base_decrypted)?;

    for diff_entry in &chain[1..] {
        let diff_bytes =
            std::fs::read(backups_dir.join(&diff_entry.filename)).map_err(|source| {
                BackupError::ReplayReadDiff {
                    filename: diff_entry.filename.clone(),
                    source,
                }
            })?;

        let diff_decrypted = match chain_dek.as_ref() {
            Some(key) => crate::crypto::decrypt_payload(&diff_bytes, key)?,
            None => diff_bytes,
        };
        let patch = crate::diff::decompress(&diff_decrypted)?;
        plaintext = crate::diff::apply_patch(&plaintext, &patch)?;
    }

    Ok(plaintext)
}

/// A backup point replayed into memory and verified, with the live database still untouched.
pub struct ReplayedPoint {
    data_dir: PathBuf,
    plaintext: Vec<u8>,
}

/// Loads the backup chain ending at `target_id`, replays diffs over the base and verifies the
/// result against the stored plaintext hash (see [`crate::index::expected_plaintext_hash`]).
/// Writes nothing, so the caller can inspect the database before [`ReplayedPoint::restore`]
/// puts it in place.
///
/// `keys` supplies the current backup key. Archived chains require `archived_keys`, derived using
/// their originating salt. Returns an error for unavailable keys or invalid chain content.
#[expect(
    clippy::expect_used,
    reason = "chain_to returns at least the target entry"
)]
pub fn replay_point(
    data_dir: &Path,
    target_id: &str,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
) -> Result<ReplayedPoint> {
    let backups_dir = data_dir.join("backups");
    let index_path = backups_dir.join("index.json");
    let backup_key = crate::crypto::resolve_backup_key(keys);
    let index = open_index(&index_path, backup_key)?;

    let current_fp = backup_key.map(crate::crypto::compute_kek_fingerprint);
    let target_entry =
        index
            .find_entry(target_id)
            .ok_or_else(|| BackupError::RestoreUnknownId {
                id: target_id.to_owned(),
            })?;
    let root =
        if target_entry.entry_type == crate::index::BackupType::Base {
            target_entry
        } else {
            let base_id = target_entry.base_id.as_deref().ok_or_else(|| {
                BackupError::RestoreDiffNoBaseId {
                    id: target_entry.id.clone(),
                }
            })?;
            index
                .find_entry(base_id)
                .ok_or_else(|| BackupError::RestoreChainRootMissing {
                    id: base_id.to_owned(),
                })?
        };

    let effective_kek: Option<&[u8; 32]> = match &root.kek_fingerprint {
        None => backup_key,
        Some(FingerprintField::Known(fp)) if Some(fp) == current_fp.as_ref() => backup_key,
        Some(_) if backup_key.is_none() => {
            // No passkey was given at all; let replay_chain produce the standard
            // "encrypted but no passkey" error rather than the archived-chain error.
            backup_key
        }
        Some(other) => {
            let archived = archived_keys.ok_or_else(|| archived_chain_error(target_id, other))?;
            crate::crypto::resolve_backup_key(Some(archived))
        }
    };

    let chain = index.chain_to(target_id)?;

    let plaintext = replay_chain(&backups_dir, &chain, effective_kek)?;

    let target_entry = chain.last().expect("chain is non-empty");
    let actual_hash = crate::hash::hash_bytes(&plaintext);
    if let Some(expected) = crate::index::expected_plaintext_hash(root, target_entry)
        && actual_hash != expected
    {
        return Err(BackupError::RestoreHashMismatch {
            expected: expected.to_owned(),
            actual: actual_hash,
        });
    }

    Ok(ReplayedPoint {
        data_dir: data_dir.to_path_buf(),
        plaintext,
    })
}

impl ReplayedPoint {
    /// The database as a plaintext `SQLite` file.
    pub fn plaintext(&self) -> &[u8] {
        &self.plaintext
    }

    /// Replaces the data directory's one safety copy with a copy of the live database, then writes
    /// the replayed one to `data_dir/data.db`.
    ///
    /// The live database is copied byte for byte without opening `SQLite`, so corrupt or
    /// differently encrypted databases can be restored over. Any WAL is copied beside the safety
    /// database with its `-wal` suffix so `SQLite` can replay committed pages when the safety copy
    /// is opened. Each safety file is staged to `.tmp`, then renamed to
    /// `data_dir/pre_restore/pre-restore-<timestamp>.db` (or `.db-wal`), and only then is every
    /// earlier `pre-restore-*` file removed, so a failure while copying leaves the previous safety
    /// copy in place. A name already taken within the same second gets a `-2`, `-3` and so on
    /// before the extension. The copy lives outside `data_dir/backups/` so that
    /// `parse_backup_filename` and retention logic never attempt to index or prune it.
    ///
    /// `keys` supplies the database key for the restored file; `None` writes plaintext `SQLite`.
    /// Returns an error for failed file operations or database writes.
    pub fn restore(self, keys: Option<&KeySet>) -> Result<()> {
        self.restore_at(keys, Utc::now())
    }

    fn restore_at(self, keys: Option<&KeySet>, time: DateTime<Utc>) -> Result<()> {
        write_live_database(&self.data_dir, &self.plaintext, keys, time)
    }
}

fn write_live_database(
    data_dir: &Path,
    plaintext: &[u8],
    keys: Option<&KeySet>,
    time: DateTime<Utc>,
) -> Result<()> {
    let db_path = data_dir.join("data.db");
    if db_path.exists() {
        replace_safety_copy(&data_dir.join("pre_restore"), &db_path, time)?;
    }

    match keys {
        None => {
            remove_database_sidecars(&db_path)?;
            adamantine_core::crypto::write_atomic(&db_path, plaintext)
                .map_err(BackupError::WriteRestoredDatabase)?;
        }
        Some(keys) => {
            let temp_plain =
                tempfile::NamedTempFile::new().map_err(BackupError::RestoreTempFile)?;
            let temp_plain_path = temp_plain.path().to_path_buf();
            std::fs::write(&temp_plain_path, plaintext)
                .map_err(BackupError::RestoreTempFileWrite)?;

            let db_key = keys.db_key();
            remove_database_sidecars(&db_path)?;

            // Remove the existing DB file so the destination connection creates a fresh
            // unencrypted database. We then use sqlcipher_export to write an encrypted copy.
            if db_path.exists() {
                std::fs::remove_file(&db_path).map_err(BackupError::RemoveExistingDatabase)?;
            }

            // Open the plaintext source and export it directly into an encrypted destination.
            // SQLCipher's backup API does not support plaintext->encrypted transfers, so we use
            // ATTACH + sqlcipher_export which is the canonical SQLCipher migration path.
            let src = rusqlite::Connection::open(&temp_plain_path)
                .map_err(BackupError::OpenPlaintextTempDb)?;
            let key_hex = db_key.hex();
            let attach_sql = Zeroizing::new(format!(
                "ATTACH DATABASE '{}' AS encrypted KEY \"x'{}'\";\
                 SELECT sqlcipher_export('encrypted');\
                 DETACH DATABASE encrypted;",
                db_path.display().to_string().replace('\'', "''"),
                *key_hex,
            ));
            src.execute_batch(&attach_sql)
                .map_err(BackupError::ExportAsEncrypted)?;
        }
    }

    Ok(())
}

/// [`replay_point`] followed at once by [`ReplayedPoint::restore`], so a test restores a point in
/// one call. Test support only: an application restores through `adamantine_app::backup_restore`,
/// which guards what an older backup would discard.
#[cfg(any(test, feature = "test-support"))]
pub fn restore_to_point(
    data_dir: &Path,
    target_id: &str,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
) -> Result<()> {
    replay_point(data_dir, target_id, keys, archived_keys)?.restore(keys)
}

fn remove_database_sidecars(db_path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm"] {
        let path = path_with_suffix(db_path, suffix);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(BackupError::RemoveDatabaseSidecar { path, source }),
        }
    }
    Ok(())
}

fn path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

const SAFETY_COPY_PREFIX: &str = "pre-restore-";

/// Copies the database at `db_path`, with any WAL, into `pre_restore_dir` as the one safety copy,
/// then removes every earlier safety file there, a stray `.tmp` from a failed copy included. An
/// entry named like a safety file that is not a regular file, such as a folder, is left alone.
fn replace_safety_copy(pre_restore_dir: &Path, db_path: &Path, time: DateTime<Utc>) -> Result<()> {
    std::fs::create_dir_all(pre_restore_dir).map_err(BackupError::CreatePreRestoreDir)?;
    let earlier = safety_entries(pre_restore_dir)?;
    let timestamp = time.format("%Y%m%dT%H%M%SZ");
    let (safety_path, mut staged_db) = reserve_safety_name(
        pre_restore_dir,
        &format!("{SAFETY_COPY_PREFIX}{timestamp}"),
        &earlier,
    )?;
    let staged_path = staged_db.path().to_path_buf();
    let stage_error = |source| BackupError::StagePreRestoreBackup {
        path: staged_path.clone(),
        source,
    };
    let mut original = File::open(db_path).map_err(stage_error)?;
    io::copy(&mut original, staged_db.as_file_mut()).map_err(stage_error)?;
    let permissions = original.metadata().map_err(stage_error)?.permissions();
    staged_db
        .as_file()
        .set_permissions(permissions)
        .map_err(stage_error)?;

    let staged_wal = stage_pre_restore_wal(db_path, &safety_path)?;
    let safety_wal = path_with_suffix(&safety_path, "-wal");
    match std::fs::remove_file(&safety_wal) {
        Ok(()) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(BackupError::RemoveEarlierSafetyCopy {
                path: safety_wal,
                source,
            });
        }
    }
    if let Some((staged, committed)) = staged_wal {
        std::fs::rename(&staged, &committed).map_err(|source| {
            BackupError::CommitPreRestoreWal {
                path: committed.clone(),
                source,
            }
        })?;
    }
    staged_db
        .persist_noclobber(&safety_path)
        .map_err(|failure| BackupError::CommitPreRestoreBackup(failure.error))?;

    for SafetyEntry { path, is_file } in earlier {
        if path == safety_wal {
            continue;
        }
        if !is_file {
            tracing::warn!(path = %path.display(), "backup.restore.safety_entry_not_a_file");
            continue;
        }
        std::fs::remove_file(&path)
            .map_err(|source| BackupError::RemoveEarlierSafetyCopy { path, source })?;
    }
    Ok(())
}

/// An entry of the pre-restore directory named like a safety file.
struct SafetyEntry {
    path: PathBuf,
    /// Whether it is a regular file, which a safety file always is.
    is_file: bool,
}

/// Every entry of `pre_restore_dir` whose name starts with [`SAFETY_COPY_PREFIX`].
fn safety_entries(pre_restore_dir: &Path) -> Result<Vec<SafetyEntry>> {
    let list_error = |source| BackupError::ListPreRestoreDir {
        path: pre_restore_dir.to_path_buf(),
        source,
    };
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(pre_restore_dir).map_err(list_error)? {
        let entry = entry.map_err(list_error)?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(SAFETY_COPY_PREFIX)
        {
            entries.push(SafetyEntry {
                path: entry.path(),
                is_file: entry.file_type().map_err(list_error)?.is_file(),
            });
        }
    }
    Ok(entries)
}

/// Reserves a staged database name without making an incomplete safety database visible.
fn reserve_safety_name(
    directory: &Path,
    prefix: &str,
    earlier: &[SafetyEntry],
) -> Result<(PathBuf, tempfile::NamedTempFile)> {
    let mut number = 1;
    loop {
        let stem = if number == 1 {
            prefix.to_owned()
        } else {
            format!("{prefix}-{number}")
        };
        number += 1;
        let database = directory.join(format!("{stem}.db"));
        let wal = path_with_suffix(&database, "-wal");
        let filename_prefix = format!("{stem}.");
        // An orphaned regular WAL can be cleared as part of publishing this copy.
        if earlier.iter().any(|entry| {
            !(entry.path == wal && entry.is_file)
                && entry
                    .path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&filename_prefix))
        }) {
            continue;
        }
        let staged = path_with_suffix(&database, ".tmp");
        match tempfile::Builder::new()
            .prefix(&stem)
            .suffix(".db.tmp")
            .rand_bytes(0)
            .tempfile_in(directory)
        {
            Ok(file) => return Ok((database, file)),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(BackupError::StagePreRestoreBackup {
                    path: staged,
                    source,
                });
            }
        }
    }
}

/// Copies the WAL of `db_path`, when it has one, to a staging path beside `safety_path`, and
/// returns the staging path with the `-wal` path it is to be renamed to.
fn stage_pre_restore_wal(db_path: &Path, safety_path: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    let wal_path = path_with_suffix(db_path, "-wal");
    let safety_wal_path = path_with_suffix(safety_path, "-wal");
    let tmp_path = path_with_suffix(&safety_wal_path, ".tmp");
    match std::fs::copy(&wal_path, &tmp_path) {
        Ok(_) => Ok(Some((tmp_path, safety_wal_path))),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(BackupError::StagePreRestoreWal {
            path: wal_path,
            source,
        }),
    }
}

fn archived_chain_error(target_id: &str, fingerprint: &FingerprintField) -> BackupError {
    match fingerprint {
        FingerprintField::Known(fp) => BackupError::ArchivedChainKnown {
            target_id: target_id.to_owned(),
            fingerprint: fp.clone(),
        },
        FingerprintField::Unknown => BackupError::ArchivedChainUnknown {
            target_id: target_id.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::load_index;
    use crate::test_support::key_set;

    fn setup_test_db(
        dir: &Path,
        key: Option<&adamantine_core::crypto::DerivedKey>,
    ) -> std::path::PathBuf {
        let db_path = dir.join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        if let Some(key) = key {
            conn.execute_batch(&key.key_pragma()).unwrap();
        }
        conn.execute_batch("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["initial"])
            .unwrap();
        drop(conn);
        db_path
    }

    fn add_row(db_path: &Path, value: &str) {
        let conn = rusqlite::Connection::open(db_path).unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", [value])
            .unwrap();
    }

    fn count_rows(db_path: &Path) -> i64 {
        let conn = rusqlite::Connection::open(db_path).unwrap();
        conn.query_row("SELECT count(*) FROM test", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn restore_to_base_point() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path(), None);
        let config = crate::BackupConfig::default();

        let base_row_count = count_rows(&db_path);

        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        let index_path = dir.path().join("backups").join("index.json");
        let index = load_index(&index_path).unwrap();
        let base_id = index.entries[0].id.clone();

        add_row(&db_path, "extra row");
        assert_eq!(count_rows(&db_path), base_row_count + 1);

        restore_to_point(dir.path(), &base_id, None, None).unwrap();

        assert_eq!(count_rows(&db_path), base_row_count);
    }

    fn row_values(conn: &rusqlite::Connection) -> Vec<String> {
        conn.prepare("SELECT value FROM test ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    fn restore_with_live_wal(passkey: Option<&str>) {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("data.db");
        let keys = passkey.map(|pk| key_set(dir.path(), pk));
        let key = keys.as_ref().map(KeySet::db_key);
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        if let Some(key) = &key {
            conn.execute_batch(&key.key_pragma()).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT);
             INSERT INTO test (value) VALUES ('initial');",
        )
        .unwrap();
        drop(conn);
        crate::snapshot::create_snapshot(
            dir.path(),
            keys.as_ref(),
            &crate::BackupConfig::default(),
        )
        .unwrap();
        let index = load_index(&dir.path().join("backups/index.json")).unwrap();
        let target_id = &index.entries[0].id;

        let conn = rusqlite::Connection::open(&db_path).unwrap();
        if let Some(key) = &key {
            conn.execute_batch(&key.key_pragma()).unwrap();
        }
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        let main_bytes = std::fs::read(&db_path).unwrap();
        conn.execute("INSERT INTO test (value) VALUES ('wal-only')", [])
            .unwrap();
        assert_eq!(std::fs::read(&db_path).unwrap(), main_bytes);
        let wal_path = dir.path().join("data.db-wal");
        let shm_path = dir.path().join("data.db-shm");
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        assert!(!wal_bytes.is_empty());
        assert!(shm_path.exists());

        restore_to_point(dir.path(), target_id, keys.as_ref(), None).unwrap();

        let safety_files = std::fs::read_dir(dir.path().join("pre_restore"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(safety_files.len(), 2);
        let safety_path = safety_files
            .iter()
            .find(|path| path.extension().is_some_and(|ext| ext == "db"))
            .unwrap();
        let mut safety_wal_name = safety_path.as_os_str().to_owned();
        safety_wal_name.push("-wal");
        assert_eq!(std::fs::read(safety_path).unwrap(), main_bytes);
        assert_eq!(std::fs::read(&safety_wal_name).unwrap(), wal_bytes);
        let safety = rusqlite::Connection::open(safety_path).unwrap();
        if let Some(key) = &key {
            safety.execute_batch(&key.key_pragma()).unwrap();
        }
        assert_eq!(row_values(&safety), ["initial", "wal-only"]);
        let wal_removed = !wal_path.exists();
        let shm_removed = !shm_path.exists();

        let restored = rusqlite::Connection::open(&db_path).unwrap();
        if let Some(key) = &key {
            restored.execute_batch(&key.key_pragma()).unwrap();
        }
        assert_eq!(row_values(&restored), ["initial"]);
        assert!(wal_removed, "pre-restore WAL must be removed");
        assert!(shm_removed, "pre-restore SHM must be removed");
        drop(restored);
        drop(conn);
    }

    #[test]
    fn restore_plaintext_removes_live_wal_and_preserves_safety_backup() {
        restore_with_live_wal(None);
    }

    #[test]
    fn restore_encrypted_removes_live_wal_and_preserves_safety_backup() {
        restore_with_live_wal(Some("test-passkey"));
    }

    fn restore_over_corrupt_live_database(passkey: Option<&str>) {
        let dir = tempfile::TempDir::new().unwrap();
        let keys = passkey.map(|pk| key_set(dir.path(), pk));
        let key = keys.as_ref().map(KeySet::db_key);
        let db_path = setup_test_db(dir.path(), key);
        crate::snapshot::create_snapshot(
            dir.path(),
            keys.as_ref(),
            &crate::BackupConfig::default(),
        )
        .unwrap();
        let index = load_index(&dir.path().join("backups/index.json")).unwrap();
        let mut corrupt_bytes: [u8; 4096] = rand::random();
        corrupt_bytes[0] = 0;
        std::fs::write(&db_path, corrupt_bytes).unwrap();

        restore_to_point(dir.path(), &index.entries[0].id, keys.as_ref(), None).unwrap();

        let safety_files = std::fs::read_dir(dir.path().join("pre_restore"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(safety_files.len(), 1);
        assert_eq!(std::fs::read(&safety_files[0]).unwrap(), corrupt_bytes);
        let restored = rusqlite::Connection::open(&db_path).unwrap();
        if let Some(key) = &key {
            restored.execute_batch(&key.key_pragma()).unwrap();
        }
        assert_eq!(row_values(&restored), ["initial"]);
    }

    #[test]
    fn restore_plaintext_over_corrupt_live_database() {
        restore_over_corrupt_live_database(None);
    }

    #[test]
    fn restore_encrypted_over_corrupt_live_database() {
        restore_over_corrupt_live_database(Some("test-passkey"));
    }

    #[test]
    fn restore_reports_sidecar_removal_errors_before_creating_database() {
        for passkey in [None, Some("test-passkey")] {
            for suffix in ["-wal", "-shm"] {
                let dir = tempfile::TempDir::new().unwrap();
                let keys = passkey.map(|pk| key_set(dir.path(), pk));
                let key = keys.as_ref().map(KeySet::db_key);
                let db_path = setup_test_db(dir.path(), key);
                crate::snapshot::create_snapshot(
                    dir.path(),
                    keys.as_ref(),
                    &crate::BackupConfig::default(),
                )
                .unwrap();
                let index = load_index(&dir.path().join("backups/index.json")).unwrap();
                std::fs::remove_file(&db_path).unwrap();
                let sidecar_path = dir.path().join(format!("data.db{suffix}"));
                std::fs::create_dir(&sidecar_path).unwrap();

                let error = restore_to_point(dir.path(), &index.entries[0].id, keys.as_ref(), None)
                    .unwrap_err();

                match error {
                    BackupError::RemoveDatabaseSidecar { path, source } => {
                        assert_eq!(path, sidecar_path);
                        assert_ne!(source.kind(), std::io::ErrorKind::NotFound);
                    }
                    other => panic!("expected a sidecar removal error, got {other:?}"),
                }
                assert!(!db_path.exists(), "restore must stop before replacement");
            }
        }
    }

    #[test]
    fn restore_preserves_live_database_when_safety_wal_copy_fails() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path(), None);
        crate::snapshot::create_snapshot(dir.path(), None, &crate::BackupConfig::default())
            .unwrap();
        let index = load_index(&dir.path().join("backups/index.json")).unwrap();
        let db_bytes = std::fs::read(&db_path).unwrap();
        let wal_path = dir.path().join("data.db-wal");
        let shm_path = dir.path().join("data.db-shm");
        std::fs::create_dir(&wal_path).unwrap();
        std::fs::write(&shm_path, b"preserve-shm").unwrap();

        let error = restore_to_point(dir.path(), &index.entries[0].id, None, None).unwrap_err();

        match error {
            BackupError::StagePreRestoreWal { path, source } => {
                assert_eq!(path, wal_path);
                assert_ne!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("expected a safety WAL staging error, got {other:?}"),
        }
        assert_eq!(std::fs::read(&db_path).unwrap(), db_bytes);
        assert!(wal_path.is_dir());
        assert_eq!(std::fs::read(&shm_path).unwrap(), b"preserve-shm");
    }

    #[test]
    fn restore_to_diff_point() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path(), None);
        let config = crate::BackupConfig::default();

        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        add_row(&db_path, "second row");
        let row_count_after_diff = count_rows(&db_path);

        // Wait for the second to tick over so generate_backup_id produces a distinct id.
        std::thread::sleep(std::time::Duration::from_secs(1));
        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        let index_path = dir.path().join("backups").join("index.json");
        let index = load_index(&index_path).unwrap();
        let diff_id = index
            .entries
            .iter()
            .find(|e| e.entry_type == crate::index::BackupType::Diff)
            .unwrap()
            .id
            .clone();

        add_row(&db_path, "third row beyond diff");
        assert!(count_rows(&db_path) > row_count_after_diff);

        restore_to_point(dir.path(), &diff_id, None, None).unwrap();

        assert_eq!(count_rows(&db_path), row_count_after_diff);
    }

    #[test]
    fn restore_creates_pre_restore_backup() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path(), None);
        let config = crate::BackupConfig::default();

        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        let index_path = dir.path().join("backups").join("index.json");
        let index = load_index(&index_path).unwrap();
        let target_id = index.entries[0].id.clone();

        add_row(&db_path, "extra row");

        restore_to_point(dir.path(), &target_id, None, None).unwrap();

        // The safety backup now lives in data_dir/pre_restore/, not in backups/.
        let pre_restore_dir = dir.path().join("pre_restore");
        let pre_restore_exists = std::fs::read_dir(&pre_restore_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("pre-restore-"));

        assert!(
            pre_restore_exists,
            "expected a pre-restore-* file in pre_restore dir"
        );
    }

    #[test]
    fn same_second_restores_publish_distinct_names_and_remove_earlier_files() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path(), None);
        crate::snapshot::create_snapshot(dir.path(), None, &crate::BackupConfig::default())
            .unwrap();
        let index = load_index(&dir.path().join("backups/index.json")).unwrap();
        let point = &index.entries[0].id;
        let time = "2026-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let safety_dir = dir.path().join("pre_restore");
        let first = safety_dir.join("pre-restore-20260101T000000Z.db");
        let second = safety_dir.join("pre-restore-20260101T000000Z-2.db");

        add_row(&db_path, "before first restore");
        let first_bytes = std::fs::read(&db_path).unwrap();
        std::fs::write(path_with_suffix(&db_path, "-wal"), b"first WAL").unwrap();
        replay_point(dir.path(), point, None, None)
            .unwrap()
            .restore_at(None, time)
            .unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), first_bytes);
        assert_eq!(
            std::fs::read(path_with_suffix(&first, "-wal")).unwrap(),
            b"first WAL"
        );

        add_row(&db_path, "before second restore");
        let second_bytes = std::fs::read(&db_path).unwrap();
        std::fs::write(path_with_suffix(&second, "-wal"), b"orphaned WAL").unwrap();
        replay_point(dir.path(), point, None, None)
            .unwrap()
            .restore_at(None, time)
            .unwrap();

        assert_eq!(std::fs::read(&second).unwrap(), second_bytes);
        assert_eq!(std::fs::read_dir(safety_dir).unwrap().count(), 1);
    }

    #[test]
    fn a_folder_named_like_a_safety_copy_is_left_alone_and_the_restore_succeeds() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path(), None);
        crate::snapshot::create_snapshot(dir.path(), None, &crate::BackupConfig::default())
            .unwrap();
        let index = load_index(&dir.path().join("backups").join("index.json")).unwrap();
        let folder = dir.path().join("pre_restore").join("pre-restore-folder");
        std::fs::create_dir_all(&folder).unwrap();

        let restored = restore_to_point(dir.path(), &index.entries[0].id, None, None);

        assert!(restored.is_ok(), "{restored:?}");
        assert!(folder.is_dir(), "the folder is not a safety file");
    }

    #[test]
    fn replay_reads_type2_base_via_index_wrapped_dek() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let kek = *key_set(data_dir, "pw").backup_key();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let plaintext = b"type-2 database bytes that must round-trip";
        let compressed = crate::diff::compress(plaintext).unwrap();
        let dek = crate::crypto::generate_dek();
        let payload = crate::crypto::encrypt_payload(&compressed, &dek).unwrap();
        let id = "20260601T070000.000Z".to_string();
        let filename = crate::index::backup_filename(&id, &crate::index::BackupFileKind::Base);
        adamantine_core::crypto::write_atomic(&backups_dir.join(&filename), &payload).unwrap();
        let wrapped = crate::crypto::wrap_dek(&dek, &kek).unwrap();

        let index = crate::index::BackupIndex {
            version: crate::index::SCHEMA_VERSION,
            entries: vec![crate::index::BackupEntry {
                id: id.clone(),
                entry_type: crate::index::BackupType::Base,
                filename,
                base_id: None,
                plaintext_hash: crate::hash::hash_bytes(plaintext),
                file_hash: crate::hash::hash_bytes(&payload),
                plaintext_size: plaintext.len() as u64,
                stored_size: payload.len() as u64,
                encrypted: true,
                created_at: chrono::Utc::now(),
                wrapped_dek: Some(wrapped),
                kek_fingerprint: None,
            }],
        };

        let chain = index.chain_to(&id).unwrap();
        let restored = replay_chain(&backups_dir, &chain, Some(&kek)).unwrap();
        assert_eq!(
            restored, plaintext,
            "type-2 base must restore via the index wrapped DEK"
        );
    }

    #[test]
    fn replay_reads_self_describing_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();

        let salt = adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key("pw", &salt).unwrap();
        let db_path = data_dir.join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(&key.key_pragma()).unwrap();
        conn.execute_batch("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["hello"])
            .unwrap();
        drop(conn);

        let config = crate::BackupConfig::default();
        crate::snapshot::create_snapshot(data_dir, Some(&key_set(data_dir, "pw")), &config)
            .unwrap();

        let backups_dir = data_dir.join("backups");
        let index = crate::index::load_index(&backups_dir.join("index.json")).unwrap();
        let base = index
            .entries
            .iter()
            .find(|e| e.entry_type == crate::index::BackupType::Base)
            .unwrap();

        let kek = *key_set(data_dir, "pw").backup_key();
        let chain = index.chain_to(&base.id).unwrap();
        let plaintext = replay_chain(&backups_dir, &chain, Some(&kek)).unwrap();
        assert!(
            !plaintext.is_empty(),
            "restored plaintext from a type-3 base must be non-empty"
        );
    }
}

#[cfg(test)]
mod archived_tests {
    use crate::crypto::{compute_kek_fingerprint, encrypt_payload, wrap_dek};
    use crate::index::{
        BackupEntry, BackupIndex, BackupType, FingerprintField, SCHEMA_VERSION, backup_filename,
        save_index,
    };
    use crate::test_support::key_set;
    use chrono::Utc;
    use tempfile::TempDir;

    #[test]
    fn restore_refuses_archived_chain_without_archived_passkey() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let _current_kek = *key_set(data_dir, "current").backup_key();
        let foreign_kek = *key_set(data_dir, "foreign").backup_key();
        let dek = [7u8; 32];
        let id = "20260421T030000.000Z".to_string();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        adamantine_core::crypto::write_atomic(
            &backups_dir.join(&filename),
            &encrypt_payload(b"x", &dek).unwrap(),
        )
        .unwrap();

        let index = BackupIndex {
            version: SCHEMA_VERSION,
            entries: vec![BackupEntry {
                id: id.clone(),
                entry_type: BackupType::Base,
                filename,
                base_id: None,
                plaintext_hash: "u".into(),
                file_hash: "u".into(),
                plaintext_size: 1,
                stored_size: 0,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: Some(wrap_dek(&dek, &foreign_kek).unwrap()),
                kek_fingerprint: Some(FingerprintField::Known(compute_kek_fingerprint(
                    &foreign_kek,
                ))),
            }],
        };
        save_index(&backups_dir.join("index.json"), &index).unwrap();

        let err = super::restore_to_point(data_dir, &id, Some(&key_set(data_dir, "current")), None)
            .unwrap_err();
        assert!(err.to_string().contains("archived"));
    }
}
