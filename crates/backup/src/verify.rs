//! Backup chain integrity verification via file hash checks and optional full replay.
//!
//! [`verify_chain_with_index`] runs every check at once for `admc recover verify`. The steps it
//! is made of, [`check_point_file`] and [`check_point_replay`], are public so the desktop app can
//! run them one point at a time, between which it can stop.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;

use crate::crypto::require_salt;
use crate::error::{BackupError, Result};
use crate::index::{BackupEntry, BackupIndex, BackupType, FingerprintField, Point, chain_key};
use crate::restore::{ChainReplayer, archived_chain_error};

/// Summary of a backup verification run: how many entries were checked and any errors found.
pub struct VerifyResult {
    pub checked_count: usize,
    pub errors: Vec<String>,
}

/// What one check of one backup point found wrong. Its message is one line of a verification
/// report.
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    /// The point's file is not in the backups directory.
    #[error("the file {filename} of backup {id} is missing")]
    MissingFile { id: String, filename: String },

    /// The point's file could not be read to hash it.
    #[error("the file {filename} of backup {id} could not be read")]
    HashFile {
        id: String,
        filename: String,
        #[source]
        source: Box<BackupError>,
    },

    /// The point's file does not hash to the hash the index recorded for it.
    #[error("the file {filename} of backup {id} is damaged: its hash is {actual}, not {expected}")]
    FileHashMismatch {
        id: String,
        filename: String,
        expected: String,
        actual: String,
    },

    /// The chain up to the point could not be replayed.
    #[error("backup {id} cannot be restored")]
    Replay {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// The archived passkey given does not open the chain. The message names the point itself.
    #[error(transparent)]
    Passkey(Box<BackupError>),

    /// The replayed chain does not hash to the content hash recorded for the point.
    #[error(
        "backup {id} does not hold what was backed up: its content has the hash {actual}, not \
         {expected}"
    )]
    PlaintextHashMismatch {
        id: String,
        expected: String,
        actual: String,
    },
}

/// Checks that the file of `entry` exists in `backups_dir` and hashes to the hash the index
/// recorded for it. Errors with the [`VerifyError`] that says what is wrong.
pub fn check_point_file(
    backups_dir: &Path,
    entry: &BackupEntry,
) -> std::result::Result<(), VerifyError> {
    let file_path = backups_dir.join(&entry.filename);
    if !file_path.exists() {
        return Err(VerifyError::MissingFile {
            id: entry.id.clone(),
            filename: entry.filename.clone(),
        });
    }
    let actual = crate::hash::hash_file(&file_path).map_err(|source| VerifyError::HashFile {
        id: entry.id.clone(),
        filename: entry.filename.clone(),
        source: Box::new(source),
    })?;
    if actual != entry.file_hash {
        return Err(VerifyError::FileHashMismatch {
            id: entry.id.clone(),
            filename: entry.filename.clone(),
            expected: entry.file_hash.clone(),
            actual,
        });
    }
    Ok(())
}

/// What a report adds to saying that the file of `lost` is missing, damaged or unreadable: ", and
/// 5 later points that need it cannot be restored", or nothing when no point of `index` needs it.
/// Those points have no error of their own, because the file they need has one.
pub fn points_lost_with(index: &BackupIndex, lost: &BackupEntry) -> String {
    let needing = index
        .entries
        .iter()
        .filter(|entry| {
            entry.entry_type == BackupType::Diff && entry.base_id.as_ref() == Some(&lost.id)
        })
        .count();
    match needing {
        0 => String::new(),
        1 => ", and 1 later point that needs it cannot be restored".to_owned(),
        count => format!(", and {count} later points that need it cannot be restored"),
    }
}

/// Replays `point` under `kek` (`None` for an unencrypted chain) and compares the result with the
/// content hash recorded for it, as [`crate::index::expected_plaintext_hash`] asks. Errors with
/// [`VerifyError::Passkey`], [`VerifyError::Replay`] or [`VerifyError::PlaintextHashMismatch`].
/// Give the points of one check the same `replayer`, which opens each base once.
pub fn check_point_replay(
    replayer: &mut ChainReplayer<'_>,
    point: Point<'_>,
    kek: Option<&[u8; 32]>,
) -> std::result::Result<(), VerifyError> {
    let entry = point.entry();
    let plaintext = replayer.replay(point, kek).map_err(|source| match source {
        BackupError::WrongArchivedPasskey { .. } | BackupError::ArchivedPasskeyRefused { .. } => {
            VerifyError::Passkey(Box::new(source))
        }
        _ => VerifyError::Replay {
            id: entry.id.clone(),
            source: Box::new(source),
        },
    })?;
    let actual = crate::hash::hash_bytes(&plaintext);
    match crate::index::expected_plaintext_hash(point.base, entry) {
        Some(expected) if actual != expected => Err(VerifyError::PlaintextHashMismatch {
            id: entry.id.clone(),
            expected: expected.to_owned(),
            actual,
        }),
        _ => Ok(()),
    }
}

/// Whether `kek` is the key the chain whose base is `root` was made with.
///
/// A chain that records its key's fingerprint is judged by the fingerprint. One that does not is
/// judged by opening its base: only a base whose file is intact (see [`check_point_file`])
/// and whose stored key `kek` still does not open says no. A base that is missing or damaged
/// cannot judge the key, so it says yes and leaves the damage for the check to report. An
/// unencrypted chain needs no key and says yes.
pub fn key_opens_chain(backups_dir: &Path, root: &BackupEntry, kek: &[u8; 32]) -> bool {
    match &root.kek_fingerprint {
        None => true,
        Some(FingerprintField::Known(fingerprint)) => {
            crate::crypto::compute_kek_fingerprint(kek) == *fingerprint
        }
        Some(FingerprintField::Unknown) => {
            check_point_file(backups_dir, root).is_err()
                || !matches!(
                    crate::restore::replay(backups_dir, Point::of_base(root), Some(kek)),
                    Err(BackupError::ArchivedPasskeyRefused { .. })
                )
        }
    }
}

/// Opens the index for writing and verifies the backup chains it lists, so a test checks a data
/// directory in one call. Test support only: callers outside tests open the index themselves
/// and call [`verify_chain_with_index`].
///
/// The caller must hold the writer lock for `data_dir`. Index loading and maintenance
/// failures return an error. See [`verify_chain_with_index`] for the verification result.
#[cfg(any(test, feature = "test-support"))]
pub fn verify_chain(
    data_dir: &Path,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    full_replay: bool,
) -> Result<VerifyResult> {
    let backups_dir = data_dir.join("backups");
    let index_path = backups_dir.join("index.json");
    let index = crate::index::open_index(&index_path, keys)?;
    verify_chain_with_index(&backups_dir, &index, keys, archived_keys, full_replay)
}

/// Verifies the chains in an already-open index against files in `backups_dir` without writing.
///
/// Compares each file's hash with its recorded hash. When `full_replay` is true, also replays
/// each intact chain and compares its plaintext hash. Encrypted replay requires `keys` and
/// archived chains require `archived_keys`. Integrity failures are collected in the result.
/// An unsafe filename returns [`crate::error::BackupError::UnsafeFilename`].
pub fn verify_chain_with_index(
    backups_dir: &Path,
    index: &BackupIndex,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    full_replay: bool,
) -> Result<VerifyResult> {
    index.validate_filenames()?;

    let mut errors = Vec::new();
    let mut damaged: HashSet<&str> = HashSet::new();
    for entry in &index.entries {
        if let Err(problem) = check_point_file(backups_dir, entry) {
            let also_lost = points_lost_with(index, entry);
            errors.push(format!("{}{also_lost}", error_chain(&problem)));
            damaged.insert(&entry.id);
        }
    }
    let checked_count = index.entries.len();

    if full_replay && keys.is_none() && index.entries.iter().any(|entry| entry.encrypted) {
        errors.push(match require_salt(backups_dir) {
            Ok(()) => "the encrypted backups cannot be checked in full without the passkey: \
                       give it with --passkey or ADAMANTINE_PASSKEY"
                .to_owned(),
            Err(missing) => error_chain(&missing),
        });
    } else if full_replay {
        let mut replayer = ChainReplayer::new(backups_dir);
        for entry in &index.entries {
            let point = match index.point(&entry.id) {
                Ok(point) => point,
                Err(problem) => {
                    errors.push(error_chain(&problem));
                    continue;
                }
            };
            // That file's own error says why.
            if point
                .entries()
                .any(|needed| damaged.contains(needed.id.as_str()))
            {
                continue;
            }
            match chain_key(point.base, keys, archived_keys) {
                Ok(key) => {
                    if let Err(problem) = check_point_replay(&mut replayer, point, key) {
                        errors.push(error_chain(&problem));
                    }
                }
                Err(made_with) => {
                    let refusal = archived_chain_error(&point.base.id, made_with);
                    errors.push(error_chain(&refusal));
                }
            }
        }
    }

    Ok(VerifyResult {
        checked_count,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::BackupConfig;

    use super::*;

    fn setup_test_db(dir: &Path) {
        let db_path = dir.join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["hello"])
            .unwrap();
    }

    #[test]
    fn verify_intact_chain_passes() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        let config = BackupConfig::default();

        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        let result = verify_chain(dir.path(), None, None, false).unwrap();

        assert_eq!(result.checked_count, 1);
        assert!(
            result.errors.is_empty(),
            "expected no errors, got: {:?}",
            result.errors
        );
    }

    #[test]
    fn verify_detects_corrupted_file() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        let config = BackupConfig::default();

        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        let backups_dir = dir.path().join("backups");
        let index_path = backups_dir.join("index.json");
        let index = crate::index::load_index(&index_path).unwrap();
        let entry = &index.entries[0];
        let file_path = backups_dir.join(&entry.filename);

        std::fs::write(&file_path, b"garbage data that is not a valid backup").unwrap();

        let result = verify_chain(dir.path(), None, None, false).unwrap();

        assert_eq!(result.checked_count, 1);
        assert!(
            !result.errors.is_empty(),
            "expected errors for corrupted file"
        );
    }

    #[test]
    fn verify_detects_missing_file() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        let config = BackupConfig::default();

        crate::snapshot::create_snapshot(dir.path(), None, &config).unwrap();

        let backups_dir = dir.path().join("backups");
        let index_path = backups_dir.join("index.json");
        let index = crate::index::load_index(&index_path).unwrap();
        let entry = &index.entries[0];
        let file_path = backups_dir.join(&entry.filename);

        std::fs::remove_file(&file_path).unwrap();

        let result = verify_chain(dir.path(), None, None, false).unwrap();

        assert_eq!(result.checked_count, 1);
        assert!(
            !result.errors.is_empty(),
            "expected errors for missing file"
        );
    }

    #[test]
    fn a_lost_full_backup_says_how_many_points_need_it_as_one_error() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        for _ in 0..3 {
            crate::snapshot::create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        }
        let backups_dir = dir.path().join("backups");
        let mut index = crate::index::load_index(&backups_dir.join("index.json")).unwrap();
        let base = index.entries.remove(0);
        for entry in &mut index.entries {
            entry.entry_type = crate::index::BackupType::Diff;
            entry.base_id = Some(base.id.clone());
        }
        index.entries.push(base.clone());
        std::fs::remove_file(backups_dir.join(&base.filename)).unwrap();

        for full in [false, true] {
            let result = verify_chain_with_index(&backups_dir, &index, None, None, full).unwrap();

            assert_eq!(
                result.errors,
                [format!(
                    "the file {} of backup {} is missing, and 2 later points that need it cannot \
                     be restored",
                    base.filename, base.id
                )]
            );
        }
    }

    #[test]
    fn a_full_check_reports_a_base_that_does_not_open_for_every_point_that_needs_it() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        for _ in 0..2 {
            crate::snapshot::create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        }
        let backups_dir = dir.path().join("backups");
        let mut index = crate::index::load_index(&backups_dir.join("index.json")).unwrap();
        let base_file = b"not a backup, though its hash is the recorded one";
        std::fs::write(backups_dir.join(&index.entries[0].filename), base_file).unwrap();
        index.entries[0].file_hash = crate::hash::hash_bytes(base_file);

        let result = verify_chain_with_index(&backups_dir, &index, None, None, true).unwrap();

        let [base, diff] = result.errors.as_slice() else {
            panic!("one error for each point: {:?}", result.errors);
        };
        for (error, entry) in [base, diff].into_iter().zip(&index.entries) {
            let expected = format!("backup {} cannot be restored: ", entry.id);
            assert!(error.starts_with(&expected), "{error}");
        }
    }

    #[test]
    fn a_full_check_reports_a_point_whose_base_is_not_in_the_index() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        crate::snapshot::create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        let backups_dir = dir.path().join("backups");
        let mut index = crate::index::load_index(&backups_dir.join("index.json")).unwrap();
        index.entries[0].entry_type = crate::index::BackupType::Diff;
        index.entries[0].base_id = Some("gone".to_owned());
        let id = &index.entries[0].id;

        let result = verify_chain_with_index(&backups_dir, &index, None, None, true).unwrap();

        assert_eq!(
            result.errors,
            [format!(
                "the full backup gone that {id} needs is not in the backup index; rebuild the index"
            )]
        );
    }
}

#[cfg(test)]
mod hash_tests {
    use adamantine_core::config::BackupConfig;

    use super::{ChainReplayer, check_point_replay};
    use crate::index::{Point, load_index, save_index};
    use crate::snapshot::create_snapshot;

    #[test]
    fn a_point_of_a_known_chain_without_its_content_hash_fails_the_replay_check_and_restore() {
        let tmp = tempfile::TempDir::new().unwrap();
        let conn = rusqlite::Connection::open(tmp.path().join("data.db")).unwrap();
        conn.execute_batch("CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('x');")
            .unwrap();
        drop(conn);
        create_snapshot(tmp.path(), None, &BackupConfig::default()).unwrap();
        let backups_dir = tmp.path().join("backups");
        let index_path = backups_dir.join("index.json");
        let mut index = load_index(&index_path).unwrap();
        index.entries[0].plaintext_hash.clear();
        save_index(&index_path, &index).unwrap();

        let checked = check_point_replay(
            &mut ChainReplayer::new(&backups_dir),
            Point::of_base(&index.entries[0]),
            None,
        );
        let restored = crate::restore::replay_point(tmp.path(), &index.entries[0].id, None, None);

        assert!(
            matches!(
                checked,
                Err(super::VerifyError::PlaintextHashMismatch { .. })
            ),
            "{checked:?}"
        );
        assert!(
            matches!(
                restored,
                Err(crate::error::BackupError::RestoreHashMismatch { .. })
            ),
            "the end-to-end check still guards a chain whose key is known"
        );
    }
}

#[cfg(test)]
mod key_tests {
    use super::key_opens_chain;
    use crate::crypto::{compute_kek_fingerprint, encrypt_payload, wrap_dek};
    use crate::index::{BackupEntry, BackupType, FingerprintField, backup_filename};
    use crate::test_support::key_set;
    use chrono::Utc;
    use tempfile::TempDir;

    /// An encrypted base under `kek` in `backups_dir`, recording `fingerprint`.
    fn encrypted_base(
        backups_dir: &std::path::Path,
        kek: &[u8; 32],
        fingerprint: FingerprintField,
    ) -> BackupEntry {
        let dek = [7u8; 32];
        let id = "20260421T030000.000Z".to_owned();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        let path = backups_dir.join(&filename);
        std::fs::write(&path, encrypt_payload(b"x", &dek).unwrap()).unwrap();
        BackupEntry {
            id,
            entry_type: BackupType::Base,
            filename,
            base_id: None,
            plaintext_hash: "unused".into(),
            file_hash: crate::hash::hash_file(&path).unwrap(),
            plaintext_size: 1,
            stored_size: 0,
            encrypted: true,
            created_at: Utc::now(),
            wrapped_dek: Some(wrap_dek(&dek, kek).unwrap()),
            kek_fingerprint: Some(fingerprint),
        }
    }

    #[test]
    fn a_recorded_fingerprint_judges_the_key() {
        let tmp = TempDir::new().unwrap();
        let archived = *key_set(tmp.path(), "archived").backup_key();
        let other = *key_set(tmp.path(), "other").backup_key();
        let root = encrypted_base(
            tmp.path(),
            &archived,
            FingerprintField::Known(compute_kek_fingerprint(&archived)),
        );

        assert!(key_opens_chain(tmp.path(), &root, &archived));
        assert!(!key_opens_chain(tmp.path(), &root, &other));
    }

    #[test]
    fn without_a_fingerprint_an_intact_base_that_does_not_decrypt_refuses_the_key() {
        let tmp = TempDir::new().unwrap();
        let archived = *key_set(tmp.path(), "archived").backup_key();
        let other = *key_set(tmp.path(), "other").backup_key();
        let root = encrypted_base(tmp.path(), &archived, FingerprintField::Unknown);

        assert!(key_opens_chain(tmp.path(), &root, &archived));
        assert!(!key_opens_chain(tmp.path(), &root, &other));
    }

    #[test]
    fn without_a_fingerprint_a_damaged_base_cannot_refuse_the_key() {
        let tmp = TempDir::new().unwrap();
        let archived = *key_set(tmp.path(), "archived").backup_key();
        let other = *key_set(tmp.path(), "other").backup_key();
        let root = encrypted_base(tmp.path(), &archived, FingerprintField::Unknown);
        std::fs::write(tmp.path().join(&root.filename), b"damaged").unwrap();

        assert!(key_opens_chain(tmp.path(), &root, &other));
    }

    #[test]
    fn a_base_damaged_before_the_index_was_rebuilt_does_not_refuse_the_key_that_opens_its_chain() {
        let tmp = TempDir::new().unwrap();
        let archived = *key_set(tmp.path(), "archived").backup_key();
        let mut root = encrypted_base(tmp.path(), &archived, FingerprintField::Unknown);
        let path = tmp.path().join(&root.filename);
        std::fs::write(&path, [0; 64]).unwrap();
        root.file_hash = crate::hash::hash_file(&path).unwrap();

        assert!(key_opens_chain(tmp.path(), &root, &archived));
    }
}
