use std::path::Path;

use adamantine_core::crypto::write_atomic;

use crate::error::{BackupError, Result};
use crate::hash::hash_bytes;
use crate::index::{BackupEntry, BackupIndex, SCHEMA_VERSION};
use crate::kill_point;

mod v2;
mod v3;

/// Public entry point. Applies every pending migration in order and stamps
/// the final version on the supplied index. Callers are expected to persist
/// the index after a successful return.
pub fn run_migrations(
    index: &mut BackupIndex,
    backups_dir: &Path,
    kek: Option<&[u8; 32]>,
) -> Result<()> {
    // Every format so far has changed encrypted chains only.
    let encrypted = index.entries.iter().any(|entry| entry.encrypted);
    while index.version < SCHEMA_VERSION {
        let from = index.version;
        let to = from + 1;
        let migrate = match to {
            2 => v2::migrate,
            3 => v3::migrate,
            other => return Err(BackupError::MigrationUnknownVersion { version: other }),
        };
        if encrypted {
            kek.ok_or(BackupError::MigrationEncryptedNoKek)
                .and_then(|kek| migrate(index, backups_dir, kek))
                .map_err(|source| BackupError::Migration {
                    from,
                    to,
                    source: Box::new(source),
                })?;
        }
        index.version = to;
    }
    Ok(())
}

fn read(backups_dir: &Path, entry: &BackupEntry) -> Result<Vec<u8>> {
    let path = backups_dir.join(&entry.filename);
    std::fs::read(&path).map_err(BackupError::io(
        "a file of the backups could not be read",
        &path,
    ))
}

fn write(backups_dir: &Path, entry: &BackupEntry, file: &[u8]) -> Result<()> {
    let path = backups_dir.join(&entry.filename);
    write_atomic(&path, file).map_err(BackupError::write(
        "a backup file could not be rewritten",
        &path,
    ))?;
    kill_point::reached("backup file rewritten");
    Ok(())
}

fn record_file(entry: &mut BackupEntry, file: &[u8]) {
    entry.file_hash = hash_bytes(file);
    entry.stored_size = file.len() as u64;
}

#[cfg(test)]
mod tests {
    use super::run_migrations;
    use crate::crypto::{compute_kek_fingerprint, decrypt_payload, encrypt_payload, wrap_dek};
    use crate::diff::{compress, compute_diff};
    use crate::error::Result;
    use crate::format::{decode_base_blob, encode_base_blob};
    use crate::hash::hash_bytes;
    use crate::index::{
        BackupEntry, BackupFileKind, BackupIndex, BackupType, FingerprintField, SCHEMA_VERSION,
        backup_filename, chain_key, load_index, open_index, save_index,
    };
    use crate::kill_point::{reached, recording::states_during};
    use crate::restore::replay;
    use crate::test_support::key_set;
    use crate::verify::verify_chain;
    use adamantine_core::crypto::KeySet;
    use adamantine_core::text::error_chain;
    use chrono::Utc;
    use std::path::Path;
    use tempfile::TempDir;

    /// The content of each point of [`old_directory`], by id.
    const POINTS: [(&str, &[u8]); 5] = [
        ("20260421T000000.000Z", b"the first chain"),
        ("20260421T000001.000Z", b"the first chain, changed"),
        ("20260421T000002.000Z", b"the first chain, changed again"),
        ("20260421T000003.000Z", b"the second chain"),
        ("20260421T000004.000Z", b"the second chain, changed"),
    ];
    /// The key of both chains in format 2.
    const DEK: [u8; 32] = [7; 32];

    /// An encrypted directory with an index of format `version` and two chains. In format 1 every
    /// file is encrypted with the backup key itself, in format 2 with the chain's key, which only
    /// the index holds. The first chain of format 2 is archived: it was made under the passkey
    /// "earlier".
    fn old_directory(version: u32) -> (TempDir, KeySet) {
        let dir = TempDir::new().unwrap();
        let keys = key_set(dir.path(), "pw");
        let earlier = key_set(dir.path(), "earlier");
        let file_key = if version == 1 {
            keys.backup_key()
        } else {
            &DEK
        };
        let backups_dir = dir.path().join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        let mut base = POINTS[0];
        let mut entries = Vec::new();
        for (n, (id, plaintext)) in POINTS.into_iter().enumerate() {
            let is_base = n == 0 || n == 3;
            let (kind, payload) = if is_base {
                base = (id, plaintext);
                (BackupFileKind::Base, plaintext.to_vec())
            } else {
                let patch = compute_diff(base.1, plaintext);
                (BackupFileKind::UnnamedBaseDiff, patch)
            };
            let stored = encrypt_payload(&compress(&payload).unwrap(), file_key).unwrap();
            let filename = backup_filename(id, &kind);
            std::fs::write(backups_dir.join(&filename), &stored).unwrap();
            let kek = if n == 0 {
                *earlier.backup_key()
            } else {
                *keys.backup_key()
            };
            let has_chain_key = is_base && version == 2;
            entries.push(BackupEntry {
                id: id.to_owned(),
                entry_type: kind.backup_type(),
                filename,
                base_id: (!is_base).then(|| base.0.to_owned()),
                plaintext_hash: hash_bytes(plaintext),
                file_hash: hash_bytes(&stored),
                plaintext_size: plaintext.len() as u64,
                stored_size: stored.len() as u64,
                encrypted: true,
                created_at: Utc::now(),
                wrapped_dek: has_chain_key.then(|| wrap_dek(&DEK, &kek).unwrap()),
                kek_fingerprint: has_chain_key
                    .then(|| FingerprintField::Known(compute_kek_fingerprint(&kek))),
            });
        }
        let index = BackupIndex {
            version,
            unusable: Vec::new(),
            entries,
        };
        save_index(&backups_dir.join("index.json"), &index).unwrap();
        (dir, keys)
    }

    type Recovery = (&'static str, fn(&Path, &KeySet) -> Result<BackupIndex>);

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

    /// Checks that `index` has every point of [`old_directory`], that each restores to its content
    /// and verifies in full, and that every chain's key is in its base file.
    fn assert_every_point_opens(dir: &Path, keys: &KeySet, index: &BackupIndex, state: &str) {
        let earlier = key_set(dir, "earlier");
        let ids: Vec<_> = index
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(ids, POINTS.map(|(id, _)| id), "{state}");
        for (id, content) in POINTS {
            let point = index.point(id).unwrap();
            let key = chain_key(point.base, Some(keys), Some(&earlier)).unwrap();
            let restored = replay(&dir.join("backups"), point, key)
                .unwrap_or_else(|error| panic!("{state}: {id}: {error:?}"));
            assert_eq!(restored, content, "{state}: {id}");
        }
        let verified = verify_chain(dir, Some(keys), Some(&earlier), true).unwrap();
        assert_eq!(verified.errors, Vec::<String>::new(), "{state}");
        for entry in &index.entries {
            let file = std::fs::read(dir.join("backups").join(&entry.filename)).unwrap();
            let is_base = entry.entry_type == BackupType::Base;
            assert_eq!(decode_base_blob(&file).is_some(), is_base, "{state}");
        }
    }

    #[test]
    fn a_rebuild_leaves_a_base_alone_when_the_old_index_has_a_damaged_key_for_it() {
        let (dir, keys) = old_directory(2);
        let backups_dir = dir.path().join("backups");
        let index_path = backups_dir.join("index.json");
        let mut index = load_index(&index_path).unwrap();
        let base = &mut index.entries[3];
        base.wrapped_dek.as_mut().unwrap().blob[0] ^= 1;
        let file = backups_dir.join(&base.filename);
        let before = std::fs::read(&file).unwrap();
        save_index(&index_path, &index).unwrap();

        let rebuilt = rebuild(dir.path(), &keys).unwrap();

        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(rebuilt.find_entry(POINTS[3].0).is_none());
    }

    #[test]
    fn a_kill_after_any_step_of_a_migration_loses_no_chain() {
        let recoveries: [Recovery; 2] = [("open", open), ("rebuild", rebuild)];
        for (version, files_rewritten) in [(1, POINTS.len()), (2, 2)] {
            for (recovery, recover) in recoveries {
                let (dir, keys) = old_directory(version);

                let (migrated, states) = states_during(dir.path(), || {
                    reached("nothing");
                    open(dir.path(), &keys)
                });

                assert_every_point_opens(dir.path(), &keys, &migrated.unwrap(), "not killed");
                let changes: Vec<_> = states[1..].iter().map(|state| state.change).collect();
                assert_eq!(changes, vec!["backup file rewritten"; files_rewritten]);
                for (n, state) in states.iter().enumerate() {
                    let dir = state.dir.path();
                    let name = format!("{recovery} of format {version} after {n} changes");
                    let (recovered, again) = states_during(dir, || recover(dir, &keys));
                    let index = recovered.unwrap_or_else(|error| panic!("{name}: {error:?}"));
                    assert_every_point_opens(dir, &keys, &index, &name);
                    if n == 0 {
                        assert_eq!(again.len(), files_rewritten, "{name}: changes recorded");
                    }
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
    }

    #[test]
    fn a_chain_an_older_build_finished_before_it_was_killed_is_kept() {
        let (dir, keys) = old_directory(1);
        let backups_dir = dir.path().join("backups");
        let index_path = backups_dir.join("index.json");
        // An older build re-encrypted the files of a chain with a new key that it then saved in the
        // index, and recorded no new file hashes.
        let mut index = load_index(&index_path).unwrap();
        for entry in &index.entries[..3] {
            let path = backups_dir.join(&entry.filename);
            let payload =
                decrypt_payload(&std::fs::read(&path).unwrap(), keys.backup_key()).unwrap();
            std::fs::write(path, encrypt_payload(&payload, &DEK).unwrap()).unwrap();
        }
        index.entries[0].wrapped_dek = Some(wrap_dek(&DEK, keys.backup_key()).unwrap());
        save_index(&index_path, &index).unwrap();

        let index = open(dir.path(), &keys).unwrap();

        assert_every_point_opens(dir.path(), &keys, &index, "finished by the next run");
    }

    #[test]
    fn a_plaintext_chain_beside_encrypted_ones_is_left_as_it_is() {
        let (dir, keys) = old_directory(1);
        let index_path = dir.path().join("backups/index.json");
        let mut index = load_index(&index_path).unwrap();
        let content = compress(b"from before the passkey").unwrap();
        let mut plaintext = index.entries[0].clone();
        plaintext.id = "20260420T000000.000Z".to_owned();
        plaintext.filename = backup_filename(&plaintext.id, &BackupFileKind::Base);
        plaintext.encrypted = false;
        plaintext.plaintext_hash = hash_bytes(b"from before the passkey");
        plaintext.file_hash = hash_bytes(&content);
        plaintext.stored_size = content.len() as u64;
        let path = dir.path().join("backups").join(&plaintext.filename);
        std::fs::write(&path, &content).unwrap();
        index.entries.insert(0, plaintext);
        save_index(&index_path, &index).unwrap();

        let migrated = open(dir.path(), &keys).unwrap();

        assert_eq!(std::fs::read(path).unwrap(), content);
        assert!(migrated.entries[0].wrapped_dek.is_none());
        let verified = verify_chain(dir.path(), Some(&keys), None, true).unwrap();
        assert_eq!(verified.errors, Vec::<String>::new());
    }

    #[test]
    fn an_index_of_encrypted_points_needs_the_key_and_one_of_plaintext_points_does_not() {
        for version in [1, 2] {
            let (dir, _keys) = old_directory(version);
            let backups_dir = dir.path().join("backups");
            let mut index = load_index(&backups_dir.join("index.json")).unwrap();

            let error = run_migrations(&mut index, &backups_dir, None).unwrap_err();

            let next = version + 1;
            assert_eq!(
                error_chain(&error),
                format!(
                    "v{version} -> v{next} migration failed: the backup index is from an older version, \
                     and the passkey is needed to update it: give it with --passkey or \
                     ADAMANTINE_PASSKEY"
                )
            );
            assert_eq!(index.version, version);

            for entry in &mut index.entries {
                entry.encrypted = false;
            }
            let (migrated, changes) = states_during(dir.path(), || {
                run_migrations(&mut index, &backups_dir, None)
            });
            migrated.unwrap();
            assert_eq!(index.version, SCHEMA_VERSION);
            assert_eq!(changes.len(), 0);
        }
    }

    #[test]
    fn a_format_2_base_whose_key_is_missing_or_is_not_the_one_in_its_header_stops_the_migration() {
        let (dir, keys) = old_directory(2);
        let kek = keys.backup_key();
        let backups_dir = dir.path().join("backups");
        let mut index = load_index(&backups_dir.join("index.json")).unwrap();
        let base = backups_dir.join(&index.entries[3].filename);
        let payload = std::fs::read(&base).unwrap();
        let another = wrap_dek(&[8; 32], kek).unwrap();
        std::fs::write(&base, encode_base_blob(&another, &payload).unwrap()).unwrap();
        let recorded = index.entries[3].file_hash.clone();

        let error = run_migrations(&mut index, &backups_dir, Some(kek)).unwrap_err();
        assert!(
            error_chain(&error).contains("does not match index wrapped DEK"),
            "{error:?}"
        );
        assert_eq!(index.entries[3].file_hash, recorded);

        index.entries[3].wrapped_dek = None;
        let error = run_migrations(&mut index, &backups_dir, Some(kek)).unwrap_err();
        assert!(
            error_chain(&error).contains("has no key for the full backup"),
            "{error:?}"
        );
    }
}
