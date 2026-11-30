//! Backup chain integrity verification via file hash checks and optional full replay.

use std::path::Path;

use adamantine_core::crypto::KeySet;

use crate::error::Result;
use crate::index::{BackupIndex, FingerprintField, open_index};

/// Summary of a backup verification run: how many entries were checked and any errors found.
pub struct VerifyResult {
    pub checked_count: usize,
    pub errors: Vec<String>,
}

/// Opens the index for writing and verifies the backup chains it lists.
///
/// The caller must hold the writer lock for `data_dir`. Index loading and maintenance
/// failures return an error. See [`verify_chain_with_index`] for the verification result.
pub fn verify_chain(
    data_dir: &Path,
    keys: Option<&KeySet>,
    archived_keys: Option<&KeySet>,
    full_replay: bool,
) -> Result<VerifyResult> {
    let backups_dir = data_dir.join("backups");
    let index_path = backups_dir.join("index.json");
    let index = open_index(&index_path, crate::crypto::resolve_backup_key(keys))?;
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
    let backup_key = crate::crypto::resolve_backup_key(keys);

    let mut result = VerifyResult {
        checked_count: 0,
        errors: Vec::new(),
    };

    let mut missing_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    for entry in &index.entries {
        let file_path = backups_dir.join(&entry.filename);

        if !file_path.exists() {
            result.errors.push(format!(
                "missing backup file: {} (id: {})",
                entry.filename, entry.id
            ));
            missing_ids.insert(entry.id.clone());
            result.checked_count += 1;
            continue;
        }

        match crate::hash::hash_file(&file_path) {
            Err(e) => {
                result.errors.push(format!(
                    "failed to hash file {} (id: {}): {e}",
                    entry.filename, entry.id
                ));
                missing_ids.insert(entry.id.clone());
            }
            Ok(actual_hash) => {
                if actual_hash != entry.file_hash {
                    result.errors.push(format!(
                        "hash mismatch for {} (id: {}): expected {}, got {actual_hash}",
                        entry.filename, entry.id, entry.file_hash
                    ));
                    missing_ids.insert(entry.id.clone());
                }
            }
        }

        result.checked_count += 1;
    }

    if !full_replay {
        return Ok(result);
    }

    if backup_key.is_none() && index.entries.iter().any(|e| e.encrypted) {
        result.errors.push(
            "cannot replay encrypted backup chain without a passkey: \
             re-run the verify command with --passkey (or set ADAMANTINE_PASSKEY)"
                .to_string(),
        );
        return Ok(result);
    }

    let current_fp = backup_key.map(crate::crypto::compute_kek_fingerprint);
    let archived_key = crate::crypto::resolve_backup_key(archived_keys);

    for entry in &index.entries {
        let Ok(chain) = index.chain_to(&entry.id) else {
            continue;
        };

        let chain_has_missing = chain.iter().any(|e| missing_ids.contains(&e.id));
        if chain_has_missing {
            continue;
        }

        let chain_root = chain[0];
        let effective_kek: Option<&[u8; 32]> = match &chain_root.kek_fingerprint {
            None => backup_key,
            Some(FingerprintField::Known(fp)) if Some(fp) == current_fp.as_ref() => backup_key,
            Some(_) if backup_key.is_none() => backup_key,
            Some(other) => {
                if archived_keys.is_none() {
                    let msg = match other {
                        FingerprintField::Known(fp) => format!(
                            "chain {} is archived under passkey fingerprint {fp}; \
                             provide --archived-passkey to verify",
                            chain_root.id
                        ),
                        FingerprintField::Unknown => format!(
                            "chain {} has no recorded passkey fingerprint; \
                             provide --archived-passkey to verify",
                            chain_root.id
                        ),
                    };
                    result.errors.push(msg);
                    continue;
                }
                archived_key
            }
        };

        let replay_result = crate::restore::replay_chain(backups_dir, &chain, effective_kek);
        match replay_result {
            Err(e) => {
                result
                    .errors
                    .push(format!("chain replay failed for id {}: {e}", entry.id));
            }
            Ok(plaintext) => {
                let actual_hash = crate::hash::hash_bytes(&plaintext);
                if actual_hash != entry.plaintext_hash {
                    result.errors.push(format!(
                        "plaintext hash mismatch after chain replay for id {}: expected {}, got {actual_hash}",
                        entry.id, entry.plaintext_hash
                    ));
                }
            }
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackupConfig;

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
}
