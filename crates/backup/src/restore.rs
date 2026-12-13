//! Chain replay and database restoration from backup points.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use adamantine_core::crypto::{KeySet, sync_dir};
use adamantine_core::text::error_chain;
use chrono::{DateTime, Utc};
use rusqlite::{ErrorCode, OpenFlags};

use crate::error::{BackupError, Result};
use crate::export::copy_main_to;
use crate::index::{BackupEntry, FingerprintField, open_index};
use crate::kill_point;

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
    let index = open_index(&index_path, keys)?;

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
    /// Opens the database read-only from memory. Errors when it is not a `SQLite` database.
    pub fn open(&self) -> rusqlite::Result<rusqlite::Connection> {
        open_in_memory(&self.plaintext)
    }

    /// Writes the replayed database to a file beside the live one, replaces the data directory's
    /// one safety copy with a copy of the live database, then renames the file over
    /// `data_dir/data.db`. A failure before that rename leaves the live database in place.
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

/// Every change here is flushed before the next one that relies on it, so a kill or a power cut
/// leaves the old live database, whole and with its latest changes, or the restored one.
fn write_live_database(
    data_dir: &Path,
    plaintext: &[u8],
    keys: Option<&KeySet>,
    time: DateTime<Utc>,
) -> Result<()> {
    let db_path = data_dir.join("data.db");
    let replacement = build_replacement(data_dir, plaintext, keys)?;
    kill_point::reached("replacement");
    if db_path.exists() {
        replace_safety_copy(&data_dir.join("pre_restore"), &db_path, time)?;
        fold_live_wal(&db_path, keys)?;
    }
    remove_database_sidecars(&db_path)?;
    // A WAL that outlived the rename would be replayed into the restored database.
    sync(data_dir)?;
    replacement
        .persist(&db_path)
        .map_err(|failure| BackupError::ReplaceDatabase(failure.error))?;
    kill_point::reached("database");
    sync_dir(data_dir).map_err(BackupError::FlushReplacedDatabase)
}

/// Writes `plaintext` as a database under `keys` into a new file in `data_dir`, beside the live
/// database, which is removed again unless it is moved into place. One that a killed restore
/// left there is replaced.
fn build_replacement(
    data_dir: &Path,
    plaintext: &[u8],
    keys: Option<&KeySet>,
) -> Result<tempfile::NamedTempFile> {
    let path = data_dir.join(REPLACEMENT_FILENAME);
    let write_error = |source| BackupError::WriteReplacement {
        path: path.clone(),
        source,
    };
    match std::fs::remove_file(&path) {
        Ok(()) => kill_point::reached("stale replacement removed"),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(write_error(source)),
    }
    let mut replacement = tempfile::Builder::new()
        .prefix(REPLACEMENT_FILENAME)
        .rand_bytes(0)
        .tempfile_in(data_dir)
        .map_err(write_error)?;
    match keys {
        None => replacement.write_all(plaintext).map_err(write_error)?,
        Some(keys) => open_in_memory(plaintext)
            .and_then(|source| copy_main_to(&source, &path, Some(keys.db_key())))
            .map_err(BackupError::ExportAsEncrypted)?,
    }
    replacement.as_file().sync_all().map_err(write_error)?;
    Ok(replacement)
}

const REPLACEMENT_FILENAME: &str = "data.db.restore.tmp";

/// Opens the plaintext `SQLite` file `plaintext` read-only from memory, so it is never written to
/// disk.
fn open_in_memory(plaintext: &[u8]) -> rusqlite::Result<rusqlite::Connection> {
    // Header bytes 18 and 19 say whether the file uses a WAL. SQLite opens no such file from
    // memory, and asks for both to be set to 1 (no WAL) first.
    let (Some(before), Some(after)) = (plaintext.get(..18), plaintext.get(20..)) else {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
            None,
        ));
    };
    let without_wal = before.chain([1, 1].as_slice()).chain(after);
    let mut connection = rusqlite::Connection::open_in_memory()?;
    connection.deserialize_read_exact("main", without_wal, plaintext.len(), true)?;
    Ok(connection)
}

/// Writes what the live WAL holds into the database file, so that removing the WAL loses no
/// committed change. A database that does not open with `keys` keeps its WAL's changes only in
/// the safety copy: nothing could read them in place.
fn fold_live_wal(db_path: &Path, keys: Option<&KeySet>) -> Result<()> {
    if !path_with_suffix(db_path, "-wal").exists() {
        return Ok(());
    }
    match checkpoint(db_path, keys) {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.sqlite_error_code(),
                Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
            ) =>
        {
            tracing::warn!(error = %error_chain(&error), "backup.restore.live_wal_unreadable");
        }
        Err(source) => return Err(BackupError::FoldLiveWal(source)),
    }
    kill_point::reached("live wal folded");
    Ok(())
}

fn checkpoint(db_path: &Path, keys: Option<&KeySet>) -> rusqlite::Result<()> {
    let connection =
        rusqlite::Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    if let Some(keys) = keys {
        connection.execute_batch(&keys.db_key().key_pragma())?;
    }
    let blocked: bool =
        connection.query_row("PRAGMA wal_checkpoint(FULL)", [], |row| row.get(0))?;
    if blocked {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("another connection is using the database".to_owned()),
        ));
    }
    Ok(())
}

fn sync(dir: &Path) -> Result<()> {
    sync_dir(dir).map_err(|source| BackupError::SyncDirectory {
        path: dir.to_owned(),
        source,
    })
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
            Ok(()) => kill_point::reached("live sidecar removed"),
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
    staged_db.as_file().sync_all().map_err(stage_error)?;
    kill_point::reached("safety copy staged");

    let staged_wal = stage_pre_restore_wal(db_path, &safety_path)?;
    if staged_wal.is_some() {
        kill_point::reached("safety wal staged");
    }
    let safety_wal = path_with_suffix(&safety_path, "-wal");
    match std::fs::remove_file(&safety_wal) {
        Ok(()) => kill_point::reached("orphaned safety wal removed"),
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
        kill_point::reached("safety wal");
    }
    staged_db
        .persist_noclobber(&safety_path)
        .map_err(|failure| BackupError::CommitPreRestoreBackup(failure.error))?;
    kill_point::reached("safety copy");
    sync(pre_restore_dir)?;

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
        kill_point::reached("earlier safety file removed");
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

/// Copies the WAL of `db_path`, when it has one, flushed to disk, to a staging path beside
/// `safety_path`, and returns the staging path with the `-wal` path it is to be renamed to.
fn stage_pre_restore_wal(db_path: &Path, safety_path: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    let wal_path = path_with_suffix(db_path, "-wal");
    let safety_wal_path = path_with_suffix(safety_path, "-wal");
    let tmp_path = path_with_suffix(&safety_wal_path, ".tmp");
    let copied = std::fs::copy(&wal_path, &tmp_path)
        .and_then(|_| File::options().write(true).open(&tmp_path)?.sync_all());
    match copied {
        Ok(()) => Ok(Some((tmp_path, safety_wal_path))),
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
    use crate::kill_point::recording::states_during;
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
        std::fs::write(dir.path().join("data.db-wal"), b"no WAL either").unwrap();

        restore_to_point(dir.path(), &index.entries[0].id, keys.as_ref(), None).unwrap();

        let safety = safety_copies(dir.path());
        assert_eq!(safety.len(), 1);
        assert_eq!(std::fs::read(&safety[0]).unwrap(), corrupt_bytes);
        assert_eq!(
            std::fs::read(path_with_suffix(&safety[0], "-wal")).unwrap(),
            b"no WAL either"
        );
        let restored = rusqlite::Connection::open(&db_path).unwrap();
        if let Some(key) = &key {
            restored.execute_batch(&key.key_pragma()).unwrap();
        }
        assert_eq!(row_values(&restored), ["initial"]);
    }

    /// The rows of the database in `dir`, or why it does not open with `keys`.
    fn live_rows(dir: &Path, keys: Option<&KeySet>) -> rusqlite::Result<Vec<String>> {
        rows_of(&dir.join("data.db"), keys)
    }

    fn rows_of(database: &Path, keys: Option<&KeySet>) -> rusqlite::Result<Vec<String>> {
        let conn =
            rusqlite::Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        if let Some(keys) = keys {
            conn.execute_batch(&keys.db_key().key_pragma())?;
        }
        conn.prepare("SELECT value FROM test ORDER BY id")?
            .query_map([], |row| row.get(0))?
            .collect()
    }

    /// The changes of a restore over a live database with a WAL another connection holds open, and
    /// an earlier safety copy, with the live rows a kill after each one leaves.
    const STOPS: [(&str, &[&str]); 10] = [
        ("replacement", LIVE),
        ("safety copy staged", LIVE),
        ("safety wal staged", LIVE),
        ("safety wal", LIVE),
        ("safety copy", LIVE),
        ("earlier safety file removed", LIVE),
        ("live wal folded", LIVE),
        ("live sidecar removed", LIVE),
        ("live sidecar removed", LIVE),
        ("database", RESTORED),
    ];
    const LIVE: &[&str] = &["initial", "only in the wal"];
    const RESTORED: &[&str] = &["initial"];

    #[test]
    fn a_kill_after_any_step_of_a_restore_leaves_the_live_database_or_the_restored_one() {
        for passkey in [None, Some("test-passkey")] {
            let dir = tempfile::TempDir::new().unwrap();
            let keys = passkey.map(|passkey| key_set(dir.path(), passkey));
            let keys = keys.as_ref();
            let db_path = setup_test_db(dir.path(), keys.map(KeySet::db_key));
            crate::snapshot::create_snapshot(dir.path(), keys, &crate::BackupConfig::default())
                .unwrap();
            let index = load_index(&dir.path().join("backups/index.json")).unwrap();
            let point = &index.entries[0].id;
            restore_to_point(dir.path(), point, keys, None).unwrap();
            let live = rusqlite::Connection::open(&db_path).unwrap();
            if let Some(keys) = keys {
                live.execute_batch(&keys.db_key().key_pragma()).unwrap();
            }
            live.execute_batch(
                "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
                 INSERT INTO test (value) VALUES ('only in the wal');",
            )
            .unwrap();

            let (restored, states) = states_during(dir.path(), || {
                restore_to_point(dir.path(), point, keys, None)
            });

            restored.unwrap();
            let changes: Vec<_> = states.iter().map(|state| state.change).collect();
            assert_eq!(changes, STOPS.map(|(change, _)| change));
            for (state, (change, rows)) in states.iter().zip(STOPS) {
                let dir = state.dir.path();
                assert!(
                    safety_copies(dir)
                        .iter()
                        .any(|copy| rows_of(copy, keys).is_ok()),
                    "{change}: no safety copy opens"
                );
                if keys.is_some() {
                    assert_no_plaintext_database(dir, change);
                }
                // The restore run again after the kill, which may itself be killed.
                let (restored, again) =
                    states_during(dir, || restore_to_point(dir, point, keys, None));
                restored.unwrap_or_else(|error| panic!("{change}: {error:?}"));
                assert_eq!(live_rows(dir, keys).unwrap(), RESTORED, "{change}");
                assert!(!dir.join(REPLACEMENT_FILENAME).exists(), "{change}");
                assert_eq!(safety_copies(dir).len(), 1, "{change}");
                if let Some(keys) = keys {
                    assert_not_locked_out(dir, keys, change);
                }
                for killed in again {
                    let found = live_rows(killed.dir.path(), keys);
                    let whole = if killed.change == "database" {
                        RESTORED
                    } else {
                        rows
                    };
                    assert_eq!(found.unwrap(), whole, "{change}, then {}", killed.change);
                    if let Some(keys) = keys {
                        assert_not_locked_out(killed.dir.path(), keys, killed.change);
                    }
                }
            }
        }
    }

    fn safety_copies(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir.join("pre_restore"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "db"))
            .collect()
    }

    /// Checks that the passkey of `keys` can take a backup, restore it and change the passkey.
    fn assert_not_locked_out(dir: &Path, keys: &KeySet, state: &str) {
        let back_up_and_restore = |keys: &KeySet| {
            crate::snapshot::create_snapshot(dir, Some(keys), &crate::BackupConfig::default())
                .unwrap_or_else(|error| panic!("{state}: no backup: {error:?}"));
            let index = load_index(&dir.join("backups/index.json")).unwrap();
            restore_to_point(dir, &index.entries.last().unwrap().id, Some(keys), None)
                .unwrap_or_else(|error| panic!("{state}: no restore: {error:?}"));
        };
        let next = key_set(dir, "the next passkey");
        back_up_and_restore(keys);
        crate::rekey::prepare_rekey(dir, keys, &next)
            .unwrap_or_else(|error| panic!("{state}: no passkey change: {error:?}"));
        let conn = rusqlite::Connection::open(dir.join("data.db")).unwrap();
        conn.execute_batch(&keys.db_key().key_pragma()).unwrap();
        conn.execute_batch(&next.db_key().rekey_pragma()).unwrap();
        drop(conn);
        back_up_and_restore(&next);
    }

    fn assert_no_plaintext_database(dir: &Path, state: &str) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let bytes = std::fs::read(&path).unwrap();
                assert!(
                    !bytes.starts_with(b"SQLite format 3\0"),
                    "{state}: {} is plaintext",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn a_plaintext_backup_of_a_database_with_a_wal_restores_into_an_encrypted_directory() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path(), None);
        let live = rusqlite::Connection::open(&db_path).unwrap();
        live.execute_batch("PRAGMA journal_mode = WAL;").unwrap();
        crate::snapshot::create_snapshot(dir.path(), None, &crate::BackupConfig::default())
            .unwrap();
        drop(live);
        let index = load_index(&dir.path().join("backups/index.json")).unwrap();
        std::fs::remove_file(&db_path).unwrap();
        let keys = key_set(dir.path(), "test-passkey");

        restore_to_point(dir.path(), &index.entries[0].id, Some(&keys), None).unwrap();

        assert_eq!(live_rows(dir.path(), Some(&keys)).unwrap(), ["initial"]);
    }

    #[test]
    fn an_encrypted_restore_that_fails_while_writing_leaves_the_live_database_in_place() {
        let dir = tempfile::TempDir::new().unwrap();
        let keys = key_set(dir.path(), "test-passkey");
        setup_test_db(dir.path(), Some(keys.db_key()));
        let point = ReplayedPoint {
            data_dir: dir.path().to_path_buf(),
            plaintext: b"not a database, so it cannot be written as an encrypted one".to_vec(),
        };

        let error = point.restore(Some(&keys)).unwrap_err();

        assert!(
            matches!(error, BackupError::ExportAsEncrypted(_)),
            "{error:?}"
        );
        assert_eq!(live_rows(dir.path(), Some(&keys)).unwrap(), ["initial"]);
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
