use std::collections::HashMap;
use std::path::Path;

use adamantine_core::crypto::{sync_dir, write_atomic};

use crate::crypto::{compute_kek_fingerprint, decrypt_payload, encrypt_payload, unwrap_dek};
use crate::error::{BackupError, Result};
use crate::format::{decode_base_blob, seal_base};
use crate::hash::hash_bytes;
use crate::index::{BackupEntry, BackupIndex, BackupType, FingerprintField};
use crate::kill_point;

/// v1 -> v2: gives every encrypted chain a key of its own, where all of them used the backup key
/// itself.
///
/// The write that encrypts a base with its new key also puts that key, wrapped, into the file's
/// header, and only then are the diffs on it written. So no file is ever under a key that is
/// nowhere on disk: the next run finishes one that was killed, and Rebuild index reads every
/// state in between.
pub(super) fn migrate(
    index: &mut BackupIndex,
    backups_dir: &Path,
    kek: Option<&[u8; 32]>,
) -> Result<()> {
    let Some(kek) = kek else {
        // Without encrypted points only the version stamp changes.
        return if index.entries.iter().any(|entry| entry.encrypted) {
            Err(BackupError::MigrationEncryptedNoKek)
        } else {
            Ok(())
        };
    };
    let mut chain_deks = HashMap::new();
    for base in &mut index.entries {
        if base.entry_type == BackupType::Base {
            let dek = migrate_base(base, backups_dir, kek)?;
            chain_deks.insert(base.id.clone(), dek);
        }
    }
    sync_dir(backups_dir).map_err(|source| BackupError::SyncDirectory {
        path: backups_dir.to_owned(),
        source,
    })?;
    for diff in &mut index.entries {
        if diff.entry_type == BackupType::Diff
            && let Some(dek) = diff.base_id.as_ref().and_then(|id| chain_deks.get(id))
        {
            migrate_diff(diff, backups_dir, dek, kek)?;
        }
    }
    Ok(())
}

/// Returns the key of the chain on `base`, which is new unless a killed run already made it. Such
/// a run left it in the header, or in the index when it was an older build, which wrote no header.
fn migrate_base(base: &mut BackupEntry, backups_dir: &Path, kek: &[u8; 32]) -> Result<[u8; 32]> {
    let file = read(backups_dir, base)?;
    let in_header = decode_base_blob(&file).map(|(wrapped, _)| wrapped);
    let (file, wrapped, dek) = match in_header.or_else(|| base.wrapped_dek.clone()) {
        Some(wrapped) => {
            let dek = unwrap_dek(&wrapped, kek)?;
            (file, wrapped, dek)
        }
        None => {
            let sealed = seal_base(&decrypt(&file, kek, base)?, kek)?;
            write(backups_dir, base, &sealed.file)?;
            (sealed.file, sealed.wrapped_dek, sealed.dek)
        }
    };
    base.wrapped_dek = Some(wrapped);
    base.kek_fingerprint = Some(FingerprintField::Known(compute_kek_fingerprint(kek)));
    record_file(base, &file);
    Ok(dek)
}

fn migrate_diff(
    diff: &mut BackupEntry,
    backups_dir: &Path,
    dek: &[u8; 32],
    kek: &[u8; 32],
) -> Result<()> {
    let mut file = read(backups_dir, diff)?;
    if decrypt_payload(&file, dek).is_err() {
        file = encrypt_payload(&decrypt(&file, kek, diff)?, dek)?;
        write(backups_dir, diff, &file)?;
    }
    record_file(diff, &file);
    Ok(())
}

fn read(backups_dir: &Path, entry: &BackupEntry) -> Result<Vec<u8>> {
    let path = backups_dir.join(&entry.filename);
    std::fs::read(&path).map_err(|source| BackupError::MigrationReadFile { path, source })
}

fn decrypt(file: &[u8], kek: &[u8; 32], entry: &BackupEntry) -> Result<Vec<u8>> {
    decrypt_payload(file, kek).map_err(|source| BackupError::MigrationDecrypt {
        id: entry.id.clone(),
        source: Box::new(source),
    })
}

fn write(backups_dir: &Path, entry: &BackupEntry, file: &[u8]) -> Result<()> {
    let path = backups_dir.join(&entry.filename);
    write_atomic(&path, file)
        .map_err(|source| BackupError::MigrationRewriteFile { path, source })?;
    kill_point::reached("backup file rewritten");
    Ok(())
}

fn record_file(entry: &mut BackupEntry, file: &[u8]) {
    entry.file_hash = hash_bytes(file);
    entry.stored_size = file.len() as u64;
}

#[cfg(test)]
mod tests {
    use super::migrate;
    use crate::crypto::{decrypt_payload, encrypt_payload, wrap_dek};
    use crate::diff::{compress, compute_diff};
    use crate::error::Result;
    use crate::hash::hash_bytes;
    use crate::index::{
        BackupEntry, BackupFileKind, BackupIndex, BackupType, backup_filename, load_index,
        open_index, save_index,
    };
    use crate::kill_point::recording::states_during;
    use crate::test_support::key_set;
    use crate::verify::verify_chain;
    use adamantine_core::crypto::KeySet;
    use adamantine_core::crypto::write_atomic;
    use chrono::Utc;
    use std::path::Path;
    use tempfile::TempDir;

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

    /// The content of each point of [`format_1_directory`], by id.
    const POINTS: [(&str, &[u8]); 5] = [
        ("20260421T000000.000Z", b"the first chain"),
        ("20260421T000001.000Z", b"the first chain, changed"),
        ("20260421T000002.000Z", b"the first chain, changed again"),
        ("20260421T000003.000Z", b"the second chain"),
        ("20260421T000004.000Z", b"the second chain, changed"),
    ];

    /// An encrypted directory as 2.0 left it: an index of format 1 and two chains, with every file
    /// encrypted with the backup key itself.
    fn format_1_directory() -> (TempDir, KeySet) {
        let dir = TempDir::new().unwrap();
        let keys = key_set(dir.path(), "pw");
        let backups_dir = dir.path().join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        let mut base = POINTS[0];
        let mut entries = Vec::new();
        for (n, (id, plaintext)) in POINTS.into_iter().enumerate() {
            let (kind, entry_type, base_id, payload) = if n == 0 || n == 3 {
                base = (id, plaintext);
                (
                    BackupFileKind::Base,
                    BackupType::Base,
                    None,
                    plaintext.to_vec(),
                )
            } else {
                (
                    BackupFileKind::UnnamedBaseDiff,
                    BackupType::Diff,
                    Some(base.0.to_owned()),
                    compute_diff(base.1, plaintext).unwrap(),
                )
            };
            let stored = encrypt_payload(&compress(&payload).unwrap(), keys.backup_key()).unwrap();
            let filename = backup_filename(id, &kind);
            std::fs::write(backups_dir.join(&filename), &stored).unwrap();
            entries.push(BackupEntry {
                id: id.to_owned(),
                entry_type,
                filename,
                base_id,
                plaintext_hash: hash_bytes(plaintext),
                file_hash: hash_bytes(&stored),
                plaintext_size: plaintext.len() as u64,
                stored_size: stored.len() as u64,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: None,
                kek_fingerprint: None,
            });
        }
        let index = BackupIndex {
            version: 1,
            entries,
        };
        save_index(&backups_dir.join("index.json"), &index).unwrap();
        (dir, keys)
    }

    type Recovery = fn(&Path, &KeySet) -> Result<BackupIndex>;

    /// Opens the index of `dir` for writing, which migrates it.
    fn open(dir: &Path, keys: &KeySet) -> Result<BackupIndex> {
        open_index(&dir.join("backups/index.json"), Some(keys))
    }

    /// Rebuilds the index of `dir` without opening it first, and saves it.
    fn rebuild(dir: &Path, keys: &KeySet) -> Result<BackupIndex> {
        let backups_dir = dir.join("backups");
        let (index, _warnings) = crate::snapshot::rebuild_index(&backups_dir, Some(keys))?;
        save_index(&backups_dir.join("index.json"), &index)?;
        Ok(index)
    }

    /// Checks that every point of [`format_1_directory`] is in `index` and verifies in full.
    fn assert_every_point_opens(dir: &Path, keys: &KeySet, index: &BackupIndex, state: &str) {
        let points: Vec<_> = index
            .entries
            .iter()
            .map(|entry| (entry.id.as_str(), entry.plaintext_hash.clone()))
            .collect();
        assert_eq!(
            points,
            POINTS.map(|(id, plaintext)| (id, hash_bytes(plaintext))),
            "{state}"
        );
        let verified = verify_chain(dir, Some(keys), None, true).unwrap();
        assert_eq!(verified.errors, Vec::<String>::new(), "{state}");
    }

    #[test]
    fn a_kill_after_any_step_of_the_migration_loses_no_chain() {
        for (recovery, recover) in [("open", open as Recovery), ("rebuild", rebuild)] {
            let (dir, keys) = format_1_directory();

            let (migrated, states) = states_during(dir.path(), || open(dir.path(), &keys));

            assert_every_point_opens(dir.path(), &keys, &migrated.unwrap(), "not killed");
            let changes: Vec<_> = states.iter().map(|state| state.change).collect();
            assert_eq!(changes, ["backup file rewritten"; POINTS.len()]);
            for (n, state) in states.iter().enumerate() {
                let dir = state.dir.path();
                let name = format!("{recovery} after {n} files");
                let (recovered, again) = states_during(dir, || recover(dir, &keys));
                let index = recovered.unwrap_or_else(|error| panic!("{name}: {error:?}"));
                assert_every_point_opens(dir, &keys, &index, &name);
                for killed in again {
                    let name = format!("{name}, killed again");
                    let dir = killed.dir.path();
                    let index =
                        open(dir, &keys).unwrap_or_else(|error| panic!("{name}: {error:?}"));
                    assert_every_point_opens(dir, &keys, &index, &name);
                }
            }
        }
    }

    #[test]
    fn a_chain_an_older_build_finished_before_it_was_killed_is_kept() {
        let (dir, keys) = format_1_directory();
        let backups_dir = dir.path().join("backups");
        let index_path = backups_dir.join("index.json");
        // An older build re-encrypted the files of a chain with a new key that it then saved in the
        // index, and recorded no new file hashes.
        let mut index = load_index(&index_path).unwrap();
        let dek = [7; 32];
        for entry in &index.entries[..3] {
            let path = backups_dir.join(&entry.filename);
            let payload =
                decrypt_payload(&std::fs::read(&path).unwrap(), keys.backup_key()).unwrap();
            std::fs::write(path, encrypt_payload(&payload, &dek).unwrap()).unwrap();
        }
        index.entries[0].wrapped_dek = Some(wrap_dek(&dek, keys.backup_key()).unwrap());
        save_index(&index_path, &index).unwrap();

        let index = open(dir.path(), &keys).unwrap();

        assert_every_point_opens(dir.path(), &keys, &index, "finished by the next run");
    }
}
