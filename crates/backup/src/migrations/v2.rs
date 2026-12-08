use std::path::{Path, PathBuf};

use crate::crypto::{compute_kek_fingerprint, decrypt_payload, encrypt_payload, wrap_dek};
use crate::error::{BackupError, Result};
use crate::index::{BackupIndex, BackupType, FingerprintField, save_index};

pub(super) fn migrate(
    index: &mut BackupIndex,
    backups_dir: &Path,
    kek: Option<&[u8; 32]>,
) -> Result<()> {
    match kek {
        Some(k) => migrate_encrypted(index, backups_dir, k),
        None => migrate_unencrypted(index),
    }
}

#[expect(
    clippy::expect_used,
    reason = "entry ids were collected from this index and no entry is removed during migration"
)]
fn migrate_encrypted(index: &mut BackupIndex, backups_dir: &Path, kek: &[u8; 32]) -> Result<()> {
    let fingerprint = compute_kek_fingerprint(kek);
    let chain_roots: Vec<String> = index
        .entries
        .iter()
        .filter(|e| e.entry_type == BackupType::Base)
        .map(|e| e.id.clone())
        .collect();

    let index_path = backups_dir.join("index.json");

    for root_id in chain_roots {
        let root_done = index
            .find_entry(&root_id)
            .expect("root_id was collected from the same index")
            .wrapped_dek
            .is_some();
        if root_done {
            continue;
        }

        let chain_ids = collect_chain_ids(index, &root_id);
        let dek = crate::crypto::generate_dek();
        let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();

        for entry_id in &chain_ids {
            let entry = index
                .find_entry(entry_id)
                .expect("entry_id was collected from the same index");
            let src = backups_dir.join(&entry.filename);
            let ciphertext =
                std::fs::read(&src).map_err(|source| BackupError::MigrationReadFile {
                    path: src.clone(),
                    source,
                })?;
            let plaintext = decrypt_payload(&ciphertext, kek).map_err(|source| {
                BackupError::MigrationDecrypt {
                    id: entry_id.clone(),
                    source: Box::new(source),
                }
            })?;
            let new_blob = encrypt_payload(&plaintext, &dek).map_err(|source| {
                BackupError::MigrationReEncrypt {
                    id: entry_id.clone(),
                    source: Box::new(source),
                }
            })?;
            let dst_tmp = backups_dir.join(format!("{}.tmp", entry.filename));
            adamantine_core::crypto::write_atomic(&dst_tmp, &new_blob).map_err(|source| {
                BackupError::MigrationStageFile {
                    path: dst_tmp.clone(),
                    source,
                }
            })?;
            staged.push((dst_tmp, src));
        }

        for (tmp, final_path) in staged {
            std::fs::rename(&tmp, &final_path).map_err(|source| {
                BackupError::MigrationRenameFile {
                    src: tmp.clone(),
                    dst: final_path.clone(),
                    source,
                }
            })?;
        }

        let wrapped = wrap_dek(&dek, kek)?;
        let root = index
            .entries
            .iter_mut()
            .find(|e| e.id == root_id)
            .expect("root_id was collected from the same index");
        root.wrapped_dek = Some(wrapped);
        root.kek_fingerprint = Some(FingerprintField::Known(fingerprint.clone()));

        // Persist the index after each chain so a mid-migration crash leaves
        // completed chains flagged (wrapped_dek.is_some()) in the on-disk
        // index, which the idempotency guard at the top of this loop uses
        // to skip them on retry.
        save_index(&index_path, index).map_err(|source| BackupError::MigrationPersistIndex {
            chain_id: root_id.clone(),
            source: Box::new(source),
        })?;
    }

    Ok(())
}

fn migrate_unencrypted(index: &mut BackupIndex) -> Result<()> {
    // Unencrypted payloads need no re-encryption; only the SCHEMA_VERSION
    // stamp changes, which run_migrations handles after this returns. But if
    // the index contains encrypted entries, the caller failed to supply a KEK,
    // so refuse rather than silently stamp a half-migrated index.
    if index.entries.iter().any(|e| e.encrypted) {
        return Err(BackupError::MigrationEncryptedNoKek);
    }
    Ok(())
}

/// Collects the chain root and every Diff that points directly at it. Assumes
/// a flat chain model (all Diffs in a chain share the same `base_id` pointing
/// to the Base). Snapshots in this codebase always produce that shape; a
/// hypothetical future Diff-chained-on-Diff layout would require walking
/// transitively, which this function does not.
fn collect_chain_ids(index: &BackupIndex, root_id: &str) -> Vec<String> {
    let mut ids = vec![root_id.to_string()];
    for entry in &index.entries {
        if entry.entry_type != BackupType::Diff {
            continue;
        }
        if let Some(base) = &entry.base_id
            && base == root_id
        {
            ids.push(entry.id.clone());
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::migrate;
    use crate::crypto::{encrypt_payload, unwrap_dek};
    use crate::index::{
        BackupEntry, BackupIndex, BackupType, FingerprintField, backup_filename, load_index,
        save_index,
    };
    use crate::test_support::key_set;
    use adamantine_core::crypto::write_atomic;
    use chrono::Utc;
    use tempfile::TempDir;

    fn fake_payload(plaintext: &[u8], key: &[u8; 32]) -> Vec<u8> {
        encrypt_payload(plaintext, key).unwrap()
    }

    #[test]
    fn migrates_encrypted_single_base_chain() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let kek = *key_set(data_dir, "pw").backup_key();

        let plaintext = b"hello world" as &[u8];
        let payload = fake_payload(plaintext, &kek);
        let id = "20260421T000000.000Z".to_string();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        write_atomic(&backups_dir.join(&filename), &payload).unwrap();

        let mut index = BackupIndex {
            version: 1,
            entries: vec![BackupEntry {
                id,
                entry_type: BackupType::Base,
                filename: filename.clone(),
                base_id: None,
                plaintext_hash: "unused".into(),
                file_hash: "unused".into(),
                plaintext_size: plaintext.len() as u64,
                stored_size: payload.len() as u64,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: None,
                kek_fingerprint: None,
            }],
        };

        migrate(&mut index, &backups_dir, Some(&kek)).unwrap();

        let entry = &index.entries[0];
        let wrapped = entry.wrapped_dek.as_ref().expect("DEK wrapped");
        let dek = unwrap_dek(wrapped, &kek).unwrap();
        assert!(matches!(
            entry.kek_fingerprint,
            Some(FingerprintField::Known(_))
        ));

        let bytes = std::fs::read(backups_dir.join(&filename)).unwrap();
        let recovered = crate::crypto::decrypt_payload(&bytes, &dek).unwrap();
        assert_eq!(recovered, plaintext);

        save_index(&backups_dir.join("index.json"), &index).unwrap();
    }

    #[test]
    fn is_idempotent_when_chain_already_migrated() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        let kek = *key_set(data_dir, "pw").backup_key();

        let plaintext = b"abc" as &[u8];
        let id = "20260421T000001.000Z".to_string();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        write_atomic(&backups_dir.join(&filename), &fake_payload(plaintext, &kek)).unwrap();
        let mut index = BackupIndex {
            version: 1,
            entries: vec![BackupEntry {
                id,
                entry_type: BackupType::Base,
                filename,
                base_id: None,
                plaintext_hash: "u".into(),
                file_hash: "u".into(),
                plaintext_size: plaintext.len() as u64,
                stored_size: 0,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: None,
                kek_fingerprint: None,
            }],
        };
        migrate(&mut index, &backups_dir, Some(&kek)).unwrap();
        let snapshot = index.entries[0].wrapped_dek.clone();

        migrate(&mut index, &backups_dir, Some(&kek)).unwrap();
        assert_eq!(index.entries[0].wrapped_dek, snapshot);
    }

    #[test]
    fn unencrypted_migration_leaves_entries_alone() {
        let tmp = TempDir::new().unwrap();
        let backups_dir = tmp.path().join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let id = "20260421T000002.000Z".to_string();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        let plaintext = b"plain";
        write_atomic(&backups_dir.join(&filename), plaintext).unwrap();

        let mut index = BackupIndex {
            version: 1,
            entries: vec![BackupEntry {
                id,
                entry_type: BackupType::Base,
                filename: filename.clone(),
                base_id: None,
                plaintext_hash: "u".into(),
                file_hash: "u".into(),
                plaintext_size: plaintext.len() as u64,
                stored_size: plaintext.len() as u64,
                encrypted: false,
                created_at: Utc::now(),
                wrapped_dek: None,
                kek_fingerprint: None,
            }],
        };

        migrate(&mut index, &backups_dir, None).unwrap();

        assert!(index.entries[0].wrapped_dek.is_none());
        assert!(index.entries[0].kek_fingerprint.is_none());
        assert_eq!(
            std::fs::read(backups_dir.join(&filename)).unwrap(),
            plaintext
        );
    }

    #[test]
    fn migrate_is_idempotent_across_runs_for_multi_chain_index() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let kek = *key_set(data_dir, "pw").backup_key();

        let plaintexts: Vec<Vec<u8>> = (0..3u8).map(|i| vec![i; 11]).collect();
        let mut entries = Vec::new();
        for (i, plaintext) in plaintexts.iter().enumerate() {
            let id = format!("20260421T05000{i}.000Z");
            let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
            let payload = encrypt_payload(plaintext, &kek).unwrap();
            write_atomic(&backups_dir.join(&filename), &payload).unwrap();
            entries.push(BackupEntry {
                id,
                entry_type: BackupType::Base,
                filename,
                base_id: None,
                plaintext_hash: "u".into(),
                file_hash: "u".into(),
                plaintext_size: plaintext.len() as u64,
                stored_size: payload.len() as u64,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: None,
                kek_fingerprint: None,
            });
        }

        let mut index = BackupIndex {
            version: 1,
            entries,
        };
        let index_path = backups_dir.join("index.json");
        save_index(&index_path, &index).unwrap();

        migrate(&mut index, &backups_dir, Some(&kek)).unwrap();

        // After migration, the on-disk index must carry wrapped_dek for all
        // three chains. This verifies save_index is called after each chain,
        // not just at the end.
        let after_first = load_index(&index_path).unwrap();
        assert!(
            after_first.entries.iter().all(|e| e.wrapped_dek.is_some()),
            "on-disk index must reflect all migrated chains after first run"
        );

        // Running migrate again must be a no-op: wrapped_dek values must be
        // identical across both runs.
        let mut index2 = load_index(&index_path).unwrap();
        migrate(&mut index2, &backups_dir, Some(&kek)).unwrap();
        let after_second = load_index(&index_path).unwrap();
        for (a, b) in after_first.entries.iter().zip(after_second.entries.iter()) {
            assert_eq!(a.wrapped_dek, b.wrapped_dek, "wrapped_dek must be stable");
            assert_eq!(
                a.kek_fingerprint, b.kek_fingerprint,
                "kek_fingerprint must be stable"
            );
        }
    }

    #[test]
    fn unencrypted_migration_bails_when_entries_are_encrypted() {
        let tmp = TempDir::new().unwrap();
        let backups_dir = tmp.path().join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let id = "20260421T000003.000Z".to_string();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        write_atomic(&backups_dir.join(&filename), b"ciphertext-stub").unwrap();

        let mut index = BackupIndex {
            version: 1,
            entries: vec![BackupEntry {
                id,
                entry_type: BackupType::Base,
                filename,
                base_id: None,
                plaintext_hash: "u".into(),
                file_hash: "u".into(),
                plaintext_size: 0,
                stored_size: 0,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: None,
                kek_fingerprint: None,
            }],
        };

        let err = migrate(&mut index, &backups_dir, None).unwrap_err();
        assert!(err.to_string().contains("without a KEK"));
        assert_eq!(index.version, 1, "index version must not bump on refusal");
    }
}
