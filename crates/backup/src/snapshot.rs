//! Snapshot creation pipeline with automatic base/diff decision logic.

use std::collections::HashSet;
use std::convert::Infallible;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use chrono::{DateTime, Utc};

use crate::BackupConfig;
use crate::error::{BackupError, Result};
use crate::index::{
    BackupEntry, BackupFileKind, BackupIndex, BackupType, FingerprintField, backup_filename,
    backup_id_time, generate_backup_id, is_safe_backup_filename, load_index, open_index,
    parse_backup_filename,
};

/// Creates a new backup snapshot (base or diff) of the database at `data_dir/data.db`.
///
/// Automatically decides between a base and diff snapshot based on the rebase threshold
/// and hard ceiling in `config`. Runs retention thinning after writing the snapshot.
pub fn create_snapshot(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<()> {
    snapshot(data_dir, keys, config, false).map(drop)
}

/// What [`create_snapshot_if_changed`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snapshot {
    Taken,
    /// The database's plaintext hash matches the newest entry's, so nothing was written.
    Unchanged,
}

/// [`create_snapshot`], unless the database's plaintext hash matches the newest index entry's.
/// The comparison reuses the hash the snapshot computes, so it costs no extra read.
pub fn create_snapshot_if_changed(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<Snapshot> {
    snapshot(data_dir, keys, config, true)
}

#[expect(
    clippy::expect_used,
    reason = "an encrypted diff is built against a base whose key was unwrapped above"
)]
fn snapshot(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
    only_when_changed: bool,
) -> Result<Snapshot> {
    let db_path = data_dir.join("data.db");
    let backups_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backups_dir).map_err(BackupError::CreateBackupsDir)?;

    let index_path = backups_dir.join("index.json");
    let backup_key = crate::crypto::resolve_backup_key(keys);
    let mut index = open_index(&index_path, keys)?;
    let db_key = keys.map(KeySet::db_key);

    // A newest chain under another passkey cannot be continued, so a new one starts.
    let chain = index
        .latest_base()
        .and_then(|base| Some((base, open_chain(base, backup_key)?)));

    let plaintext = crate::export::export_plaintext_db(&db_path, db_key)?;
    let plaintext_hash = crate::hash::hash_bytes(&plaintext);
    let newest = index.entries.iter().max_by_key(|entry| entry.created_at);
    if only_when_changed
        && chain.is_some()
        && newest.is_some_and(|entry| entry.plaintext_hash == plaintext_hash)
    {
        return Ok(Snapshot::Unchanged);
    }

    let (kind, compressed) = build_payload(&plaintext, &index, &backups_dir, chain, config)?;
    let chain_dek = chain.and_then(|(_, dek)| dek);

    let entry_type = kind.backup_type();
    let (stored, wrapped_dek, kek_fingerprint) = match (backup_key, entry_type) {
        (Some(kek), BackupType::Base) => {
            let dek = crate::crypto::generate_dek();
            let wrapped = crate::crypto::wrap_dek(&dek, kek)?;
            let payload = crate::crypto::encrypt_payload(&compressed, &dek)?;
            let stored = crate::format::encode_base_blob(&wrapped, &payload)?;
            let fp = crate::crypto::compute_kek_fingerprint(kek);
            (stored, Some(wrapped), Some(FingerprintField::Known(fp)))
        }
        (Some(_), BackupType::Diff) => {
            let dek = chain_dek.expect("encrypted diff requires a base key");
            (
                crate::crypto::encrypt_payload(&compressed, &dek)?,
                None,
                None,
            )
        }
        (None, _) => (compressed, None, None),
    };

    let (id, filename, file_path) = unique_backup_id(&backups_dir, &kind)?;

    adamantine_core::crypto::write_atomic(&file_path, &stored).map_err(|source| {
        BackupError::WriteBackupFile {
            path: file_path.clone(),
            source,
        }
    })?;
    crate::kill_point::reached("backup point file");

    let file_hash = crate::hash::hash_bytes(&stored);

    let base_id = match kind {
        BackupFileKind::Diff { base_id } => Some(base_id),
        BackupFileKind::Base | BackupFileKind::UnnamedBaseDiff => None,
    };

    let entry = BackupEntry {
        id,
        entry_type,
        filename,
        base_id,
        plaintext_hash,
        file_hash,
        plaintext_size: plaintext.len() as u64,
        stored_size: stored.len() as u64,
        encrypted: backup_key.is_some(),
        created_at: Utc::now(),
        wrapped_dek,
        kek_fingerprint,
    };

    index.entries.push(entry);
    crate::retention::run_retention(index, config, &index_path)?;
    crate::kill_point::reached("backup point index");

    Ok(Snapshot::Taken)
}

/// Returns a (id, filename, file_path) triple whose id no backup file in `backups_dir` uses
/// yet, whatever its kind.
///
/// The id is the millisecond the point is taken. When a point already has it (two points in
/// the same millisecond), a 4-hex counter is appended and raised until the id is free, so
/// points taken in the same millisecond still sort by id in the order they were taken, which
/// is the order a rebuilt index files them in.
fn unique_backup_id(
    backups_dir: &Path,
    kind: &BackupFileKind,
) -> Result<(String, String, PathBuf)> {
    let taken = backup_file_ids(backups_dir)?;
    let time_id = generate_backup_id();
    let mut id = time_id.clone();
    let mut counter: u16 = 0;
    while taken.contains(&id) {
        counter += 1;
        id = format!("{time_id}-{counter:04x}");
    }
    let filename = backup_filename(&id, kind);
    let path = backups_dir.join(&filename);
    Ok((id, filename, path))
}

/// The id of every file in `backups_dir` named as a backup file.
fn backup_file_ids(backups_dir: &Path) -> Result<HashSet<String>> {
    let mut ids = HashSet::new();
    for dir_entry in
        std::fs::read_dir(backups_dir).map_err(|source| BackupError::ReadBackupsDir {
            path: backups_dir.to_owned(),
            source,
        })?
    {
        let dir_entry = dir_entry.map_err(|source| BackupError::ReadDirEntry {
            path: backups_dir.to_owned(),
            source,
        })?;
        if let Some((id, _)) = parse_backup_filename(&dir_entry.file_name().to_string_lossy()) {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// Returns the kind of file to write, a diff naming the latest base, and its payload, already
/// zstd-compressed.
///
/// `chain` is the latest base with the DEK of its chain, or with `None` when it is not encrypted.
/// Without one to continue, the file is a new base.
fn build_payload(
    plaintext: &[u8],
    index: &BackupIndex,
    backups_dir: &Path,
    chain: Option<(&BackupEntry, Option<[u8; 32]>)>,
    config: &BackupConfig,
) -> Result<(BackupFileKind, Vec<u8>)> {
    let compress_as_base = || crate::diff::compress(plaintext);

    let Some((latest_base, chain_dek)) = chain else {
        return Ok((BackupFileKind::Base, compress_as_base()?));
    };

    if index.diffs_since_last_base() >= config.rebase_hard_ceiling as usize {
        return Ok((BackupFileKind::Base, compress_as_base()?));
    }

    let base_file_path = backups_dir.join(&latest_base.filename);
    let base_file_bytes =
        std::fs::read(&base_file_path).map_err(|source| BackupError::ReadBackupFile {
            filename: latest_base.filename.clone(),
            source,
        })?;

    let decrypted = match chain_dek {
        Some(dek) => {
            let payload = match crate::format::decode_base_blob(&base_file_bytes) {
                Some((_, payload)) => payload,
                None => &base_file_bytes,
            };
            crate::crypto::decrypt_payload(payload, &dek).map_err(|source| {
                BackupError::NewestBaseUnreadable {
                    id: latest_base.id.clone(),
                    source: Box::new(source),
                }
            })?
        }
        None => base_file_bytes,
    };
    let base_plaintext = crate::diff::decompress(&decrypted)?;

    let patch = crate::diff::compute_diff(&base_plaintext, plaintext)?;
    let compressed_patch = crate::diff::compress(&patch)?;

    let threshold = (latest_base.plaintext_size * config.rebase_threshold_percent as u64) / 100;
    if compressed_patch.len() as u64 > threshold {
        return Ok((BackupFileKind::Base, compress_as_base()?));
    }

    Ok((
        BackupFileKind::Diff {
            base_id: latest_base.id.clone(),
        },
        compressed_patch,
    ))
}

/// Reconstructs `backups/index.json` from the on-disk backup files, as
/// [`rebuild_index_stepwise`] does, in one go.
pub fn rebuild_index(
    backups_dir: &Path,
    keys: Option<&KeySet>,
) -> Result<(BackupIndex, Vec<String>)> {
    let ControlFlow::Continue(rebuilt) = rebuild_index_stepwise(backups_dir, keys, |_, _| {
        ControlFlow::<Infallible>::Continue(())
    })?;
    Ok(rebuilt)
}

/// Reconstructs `backups/index.json` from the on-disk backup files, without saving it.
///
/// Returns the rebuilt index and a (possibly empty) list of human-readable
/// warning strings for files that were skipped due to read/decompression/patch
/// failures. Callers should surface these warnings to the user; they are also
/// emitted via `tracing::warn!` for debug-log subscribers.
///
/// Files are taken oldest first by the time their backup id records (see
/// [`backup_id_time`]), which is also each point's `created_at`. A diff joins the base its file
/// name names (see [`BackupFileKind`]), and is skipped with a warning when that base is missing
/// or was skipped; a diff whose name names no base joins the newest base taken before it, and
/// is skipped with a warning when that base was skipped. A file whose id records no time is
/// skipped with a warning. `step` is called with how many of the files are done, out of how many,
/// before each file and once all are done; when it breaks, the rebuild stops there and
/// returns its break value. A file being worked on is always finished first, so stopping
/// leaves every file whole, though a legacy file it upgraded stays upgraded.
///
/// For both unencrypted and encrypted data dirs, the rebuilt index carries accurate
/// `plaintext_hash` and `plaintext_size` values when the payload can be recovered.
/// For encrypted data dirs, the behavior depends on the file format:
///
/// - **Type-3 (header present):** unwraps the DEK from the header with the KEK,
///   decrypts the payload, and records the real plaintext hash and size. Following
///   diffs already under that DEK are left untouched and hashed via chain replay.
/// - **No header, KEK-direct decrypt succeeds (type-1 legacy):** generates **one**
///   fresh chain DEK, decompresses to record the real plaintext hash and size,
///   re-encrypts the base as type-3 and re-encrypts every following type-1
///   (KEK-direct) diff under that same DEK (hashing each diff via chain replay).
/// - **Header present, but neither its DEK nor the one the old index has for the base unwraps
///   under the KEK:** the chain was made under an earlier passkey. The base and the diffs after
///   it are kept as an archived chain whose key is unknown (`FingerprintField::Unknown`), with
///   the base's wrapped DEK from the header and no recorded plaintext hash or size, since nothing
///   of them can be read.
/// - **No header, KEK decrypt fails (type-2 orphaned, index lost):** skips with an
///   honest warning; the DEK is gone with the lost index and cannot be recovered.
///
/// When `keys` is `None`, all encrypted entries are skipped with a warning.
///
/// A pending passkey change is settled first (see [`crate::rekey::settle_rekey`]), and its errors
/// stop the rebuild, except those of reading the index, which is about to be replaced.
#[expect(
    clippy::expect_used,
    reason = "backup_key is Some on that path: the None case continued above"
)]
pub fn rebuild_index_stepwise<B>(
    backups_dir: &Path,
    keys: Option<&KeySet>,
    mut step: impl FnMut(usize, usize) -> ControlFlow<B>,
) -> Result<ControlFlow<B, (BackupIndex, Vec<String>)>> {
    let data_dir = backups_dir
        .parent()
        .ok_or_else(|| BackupError::BackupsDirNoParent {
            path: backups_dir.to_owned(),
        })?;

    let backup_key = crate::crypto::resolve_backup_key(keys);
    // While a passkey change is pending, the index may hold the only copy of a chain key that the
    // current passkey opens, so the change is settled before that index is replaced. An index
    // that cannot be read has no such copy, and is what a rebuild is for.
    let old_index = match crate::rekey::settle_rekey(data_dir, keys)
        .and_then(|()| load_index(&backups_dir.join("index.json")))
    {
        Ok(old_index) => old_index,
        Err(
            error @ (BackupError::IndexRead { .. }
            | BackupError::IndexParse { .. }
            | BackupError::UnsafeFilename { .. }),
        ) => {
            tracing::warn!(error = %error_chain(&error), "backup.rebuild_index.old_index_unreadable");
            BackupIndex::new()
        }
        Err(error) => return Err(error),
    };
    let dir_is_encrypted = data_dir.join(".salt").exists();

    let mut file_entries: Vec<(DateTime<Utc>, String, String, BackupFileKind)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for dir_entry in
        std::fs::read_dir(backups_dir).map_err(|source| BackupError::ReadBackupsDir {
            path: backups_dir.to_owned(),
            source,
        })?
    {
        let dir_entry = dir_entry.map_err(|source| BackupError::ReadDirEntry {
            path: backups_dir.to_owned(),
            source,
        })?;

        let filename = dir_entry.file_name().to_string_lossy().into_owned();

        if !is_safe_backup_filename(&filename) {
            continue;
        }

        let Some((id, kind)) = parse_backup_filename(&filename) else {
            continue;
        };

        // Not the file's mtime: a passkey change rewrites every current base, which would then
        // sort after its own diffs.
        let Some(taken_at) = backup_id_time(&id) else {
            tracing::warn!(result = "error", filename = %filename, "backup.rebuild_index.no_time");
            warnings.push(format!(
                "skipping {filename}: its name does not say when it was taken"
            ));
            continue;
        };

        file_entries.push((taken_at, filename, id, kind));
    }

    // A base before a diff of the same id: second-resolution ids could give a base and its
    // first diff the same one.
    file_entries.sort_by(|(a_time, _, a_id, a_kind), (b_time, _, b_id, b_kind)| {
        (a_time, a_id, a_kind.backup_type() == BackupType::Diff).cmp(&(
            b_time,
            b_id,
            b_kind.backup_type() == BackupType::Diff,
        ))
    });
    let base_files: HashSet<String> = file_entries
        .iter()
        .filter(|(_, _, _, kind)| *kind == BackupFileKind::Base)
        .map(|(_, _, id, _)| id.clone())
        .collect();

    let mut index = BackupIndex::new();
    let total = file_entries.len();
    // The newest base file met so far, whether or not it could be used. A diff after a base
    // that was skipped belongs to that base, so it cannot be placed in an older chain.
    let mut newest_base: Option<String> = None;

    for (done, (created_at, filename, id, kind)) in file_entries.into_iter().enumerate() {
        if let ControlFlow::Break(stopped) = step(done, total) {
            return Ok(ControlFlow::Break(stopped));
        }
        if kind == BackupFileKind::Base {
            newest_base = Some(id.clone());
        }
        let file_path = backups_dir.join(&filename);
        let file_bytes = match std::fs::read(&file_path) {
            Ok(b) => b,
            Err(e) => {
                let msg = format!(
                    "skipping {filename}: failed to read file: {}",
                    error_chain(&e)
                );
                tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.read_failed");
                warnings.push(msg);
                continue;
            }
        };

        let mut file_hash = crate::hash::hash_bytes(&file_bytes);
        let mut stored_size = file_bytes.len() as u64;

        match kind {
            BackupFileKind::Base => {
                let (plaintext_hash, plaintext_size, kek_fingerprint, wrapped_dek) =
                    if dir_is_encrypted {
                        if backup_key.is_none() {
                            let msg = format!(
                                "skipping {filename}: encrypted backup requires a passkey to rebuild DEK"
                            );
                            tracing::warn!(
                                result = "error",
                                filename = %filename,
                                "backup.rebuild_index.encrypted_no_kek"
                            );
                            warnings.push(msg);
                            continue;
                        }
                        let kek =
                            backup_key.expect("backup_key is Some: None case continued above");

                        if let Some((header, payload)) =
                            crate::format::decode_base_blob(&file_bytes)
                        {
                            let in_old_index = old_index
                                .find_entry(&id)
                                .and_then(|entry| entry.wrapped_dek.as_ref());
                            let Some((wrapped, dek)) = std::iter::once(&header)
                                .chain(in_old_index)
                                .find_map(|wrapped| {
                                    let dek = crate::crypto::unwrap_dek(wrapped, kek).ok()?;
                                    Some((wrapped, dek))
                                })
                            else {
                                tracing::info!(
                                    result = "archived_unknown",
                                    filename = %filename,
                                    "backup.rebuild_index.foreign_key"
                                );
                                index.entries.push(BackupEntry {
                                    id,
                                    entry_type: BackupType::Base,
                                    filename,
                                    base_id: None,
                                    plaintext_hash: String::new(),
                                    file_hash,
                                    plaintext_size: 0,
                                    stored_size,
                                    encrypted: true,
                                    created_at,
                                    wrapped_dek: Some(header),
                                    kek_fingerprint: Some(FingerprintField::Unknown),
                                });
                                continue;
                            };
                            let compressed = match crate::crypto::decrypt_payload(payload, &dek) {
                                Ok(c) => c,
                                Err(e) => {
                                    let msg = format!(
                                        "skipping {filename}: decryption failed: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.decrypt_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                            };
                            let plaintext = match crate::diff::decompress(&compressed) {
                                Ok(p) => p,
                                Err(e) => {
                                    let msg = format!(
                                        "skipping {filename}: decompression failed: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.decompress_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                            };
                            let fp = crate::crypto::compute_kek_fingerprint(kek);
                            (
                                crate::hash::hash_bytes(&plaintext),
                                plaintext.len() as u64,
                                Some(FingerprintField::Known(fp)),
                                Some(wrapped.clone()),
                            )
                        } else {
                            // No header: try the legacy KEK-direct (type-1) layout. A failure
                            // means the file is type-2 whose DEK lived only in the lost index.
                            let plaintext_compressed = match crate::crypto::decrypt_payload(
                                &file_bytes,
                                kek,
                            ) {
                                Ok(p) => p,
                                Err(_) => {
                                    let msg = format!(
                                        "skipping {filename}: DEK unavailable (no header; index lost); cannot rebuild"
                                    );
                                    tracing::warn!(
                                        result = "error",
                                        filename = %filename,
                                        "backup.rebuild_index.dek_unavailable"
                                    );
                                    warnings.push(msg);
                                    continue;
                                }
                            };

                            // Hash the real plaintext before re-encrypting so restore/verify
                            // can match against the stored hash after the type-1 → type-3 upgrade.
                            let plaintext = match crate::diff::decompress(&plaintext_compressed) {
                                Ok(p) => p,
                                Err(e) => {
                                    let msg = format!(
                                        "skipping {filename}: decompression failed: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.decompress_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                            };
                            let plaintext_hash = crate::hash::hash_bytes(&plaintext);
                            let plaintext_size = plaintext.len() as u64;

                            let dek = crate::crypto::generate_dek();
                            let payload = match crate::crypto::encrypt_payload(
                                &plaintext_compressed,
                                &dek,
                            ) {
                                Ok(b) => b,
                                Err(e) => {
                                    let msg = format!(
                                        "skipping {filename}: re-encryption failed: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.reencrypt_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                            };

                            // Wrap before overwriting: a wrap failure after the file is rewritten
                            // would strand the fresh DEK in this frame and lose the backup.
                            let wrapped = match crate::crypto::wrap_dek(&dek, kek) {
                                Ok(w) => w,
                                Err(e) => {
                                    let msg = format!(
                                        "skipping {filename}: DEK wrap failed: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.wrap_dek_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                            };

                            let new_blob = match crate::format::encode_base_blob(&wrapped, &payload)
                            {
                                Ok(blob) => blob,
                                Err(e) => {
                                    let msg = format!(
                                        "skipping {filename}: failed to encode base header: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.encode_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                            };
                            if let Err(e) =
                                adamantine_core::crypto::write_atomic(&file_path, &new_blob)
                            {
                                let msg = format!(
                                    "skipping {filename}: failed to persist re-encrypted file: {}",
                                    error_chain(&e)
                                );
                                tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.write_failed");
                                warnings.push(msg);
                                continue;
                            }

                            file_hash = crate::hash::hash_bytes(&new_blob);
                            stored_size = new_blob.len() as u64;

                            let fp = crate::crypto::compute_kek_fingerprint(kek);
                            (
                                plaintext_hash,
                                plaintext_size,
                                Some(FingerprintField::Known(fp)),
                                Some(wrapped),
                            )
                        }
                    } else {
                        let plaintext = match crate::diff::decompress(&file_bytes) {
                            Ok(p) => p,
                            Err(e) => {
                                let msg = format!(
                                    "skipping {filename}: decompression failed: {}",
                                    error_chain(&e)
                                );
                                tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.decompress_failed");
                                warnings.push(msg);
                                continue;
                            }
                        };
                        (
                            crate::hash::hash_bytes(&plaintext),
                            plaintext.len() as u64,
                            None,
                            None,
                        )
                    };

                index.entries.push(BackupEntry {
                    id,
                    entry_type: BackupType::Base,
                    filename,
                    base_id: None,
                    plaintext_hash,
                    file_hash,
                    plaintext_size,
                    stored_size,
                    encrypted: dir_is_encrypted,
                    created_at,
                    wrapped_dek,
                    kek_fingerprint,
                });
            }

            BackupFileKind::Diff { .. } | BackupFileKind::UnnamedBaseDiff => {
                let named_base = match &kind {
                    BackupFileKind::Diff { base_id } => Some(base_id.as_str()),
                    BackupFileKind::Base | BackupFileKind::UnnamedBaseDiff => None,
                };
                let base_entry = match rebuilt_diff_base(
                    &index,
                    &filename,
                    named_base,
                    newest_base.as_deref(),
                    &base_files,
                ) {
                    Ok(base) => base.clone(),
                    Err(msg) => {
                        warnings.push(msg);
                        continue;
                    }
                };

                let base_id = base_entry.id.clone();

                if base_entry.kek_fingerprint == Some(FingerprintField::Unknown) {
                    // The chain's key is unknown, so the diff cannot be read; it stays sealed
                    // with its base until that chain's passkey is given.
                    index.entries.push(BackupEntry {
                        id,
                        entry_type: BackupType::Diff,
                        filename,
                        base_id: Some(base_id),
                        plaintext_hash: String::new(),
                        file_hash,
                        plaintext_size: 0,
                        stored_size,
                        encrypted: true,
                        created_at,
                        wrapped_dek: None,
                        kek_fingerprint: None,
                    });
                    continue;
                }

                let (plaintext_hash, plaintext_size) = {
                    // Encrypted diffs must share the chain DEK on the base. Type-3
                    // chains already do; type-1 (KEK-direct) diffs must be rekeyed
                    // under that DEK so restore can decrypt the whole chain uniformly.
                    // After alignment, both branches decompress the patch and apply it
                    // over the base so the index records the real plaintext hash/size.
                    let compressed_patch: Vec<u8> = if dir_is_encrypted {
                        let Some(kek) = backup_key else {
                            let msg = format!(
                                "skipping {filename}: encrypted backup requires a passkey to rebuild DEK"
                            );
                            tracing::warn!(
                                result = "error",
                                filename = %filename,
                                "backup.rebuild_index.encrypted_no_kek"
                            );
                            warnings.push(msg);
                            continue;
                        };

                        let chain_dek = match unwrap_chain_dek(&base_entry, kek) {
                            Ok(d) => d,
                            Err(e) => {
                                let msg = format!(
                                    "skipping {filename}: chain DEK unavailable for rekey: {}",
                                    error_chain(&e)
                                );
                                tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.chain_dek_unavailable");
                                warnings.push(msg);
                                continue;
                            }
                        };

                        match crate::crypto::decrypt_payload(&file_bytes, &chain_dek) {
                            Ok(c) => c,
                            Err(_) => {
                                // Not under the chain DEK; try legacy KEK-direct (type-1).
                                let compressed = match crate::crypto::decrypt_payload(
                                    &file_bytes,
                                    kek,
                                ) {
                                    Ok(c) => c,
                                    Err(e) => {
                                        let msg = format!(
                                            "skipping {filename}: decryption failed: {}",
                                            error_chain(&e)
                                        );
                                        tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.decrypt_failed");
                                        warnings.push(msg);
                                        continue;
                                    }
                                };
                                let new_blob = match crate::crypto::encrypt_payload(
                                    &compressed,
                                    &chain_dek,
                                ) {
                                    Ok(b) => b,
                                    Err(e) => {
                                        let msg = format!(
                                            "skipping {filename}: re-encryption failed: {}",
                                            error_chain(&e)
                                        );
                                        tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.reencrypt_failed");
                                        warnings.push(msg);
                                        continue;
                                    }
                                };
                                if let Err(e) =
                                    adamantine_core::crypto::write_atomic(&file_path, &new_blob)
                                {
                                    let msg = format!(
                                        "skipping {filename}: failed to persist re-encrypted file: {}",
                                        error_chain(&e)
                                    );
                                    tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.write_failed");
                                    warnings.push(msg);
                                    continue;
                                }
                                file_hash = crate::hash::hash_bytes(&new_blob);
                                stored_size = new_blob.len() as u64;
                                compressed
                            }
                        }
                    } else {
                        file_bytes
                    };

                    let chain = match index.chain_to(&base_id) {
                        Ok(c) => c.into_iter().cloned().collect::<Vec<_>>(),
                        Err(e) => {
                            let msg = format!(
                                "skipping {filename}: failed to build chain: {}",
                                error_chain(&e)
                            );
                            tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.chain_build_failed");
                            warnings.push(msg);
                            continue;
                        }
                    };

                    let chain_refs: Vec<&BackupEntry> = chain.iter().collect();
                    let base_plaintext = match crate::restore::replay_chain(
                        backups_dir,
                        &chain_refs,
                        backup_key,
                    ) {
                        Ok(p) => p,
                        Err(e) => {
                            let msg = format!(
                                "skipping {filename}: chain replay failed: {}",
                                error_chain(&e)
                            );
                            tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.chain_replay_failed");
                            warnings.push(msg);
                            continue;
                        }
                    };

                    let patch = match crate::diff::decompress(&compressed_patch) {
                        Ok(p) => p,
                        Err(e) => {
                            let msg = format!(
                                "skipping {filename}: diff decompression failed: {}",
                                error_chain(&e)
                            );
                            tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.diff_decompress_failed");
                            warnings.push(msg);
                            continue;
                        }
                    };

                    let plaintext = match crate::diff::apply_patch(&base_plaintext, &patch) {
                        Ok(p) => p,
                        Err(e) => {
                            let msg = format!(
                                "skipping {filename}: patch apply failed: {}",
                                error_chain(&e)
                            );
                            tracing::warn!(result = "error", filename = %filename, error = %error_chain(&e), "backup.rebuild_index.patch_apply_failed");
                            warnings.push(msg);
                            continue;
                        }
                    };

                    (crate::hash::hash_bytes(&plaintext), plaintext.len() as u64)
                };

                index.entries.push(BackupEntry {
                    id,
                    entry_type: BackupType::Diff,
                    filename,
                    base_id: Some(base_id),
                    plaintext_hash,
                    file_hash,
                    plaintext_size,
                    stored_size,
                    encrypted: dir_is_encrypted,
                    created_at,
                    wrapped_dek: None,
                    kek_fingerprint: None,
                });
            }
        }
    }

    if let ControlFlow::Break(stopped) = step(total, total) {
        return Ok(ControlFlow::Break(stopped));
    }
    let warnings = warnings
        .into_iter()
        .map(|w| sanitize_rebuild_warning(&w))
        .collect();
    Ok(ControlFlow::Continue((index, warnings)))
}

/// Strips terminal control sequences from rebuild-index warning text so untrusted
/// filenames or OS error strings cannot inject ANSI/OSC escapes into caller output.
fn sanitize_rebuild_warning(text: &str) -> String {
    adamantine_core::text::strip_terminal_controls(text)
}

/// The base in the rebuilt `index` that the diff file `filename` joins: the base its name names
/// (`named_base`), or, for a name that names none, the newest base file met so far
/// (`newest_base`) once that base is in `index`. `base_files` holds the id of every base file
/// the rebuild reads. `Err` holds the warning that skips the diff, already logged.
fn rebuilt_diff_base<'a>(
    index: &'a BackupIndex,
    filename: &str,
    named_base: Option<&str>,
    newest_base: Option<&str>,
    base_files: &HashSet<String>,
) -> std::result::Result<&'a BackupEntry, String> {
    let wanted = named_base.or(newest_base);
    let found = wanted.and_then(|id| {
        index
            .find_entry(id)
            .filter(|entry| entry.entry_type == BackupType::Base)
    });
    match (found, wanted) {
        (Some(base), _) => Ok(base),
        (None, Some(base_id)) if named_base.is_none() || base_files.contains(base_id) => {
            tracing::warn!(result = "error", filename = %filename, base_id = %base_id, "backup.rebuild_index.base_unusable");
            Err(format!(
                "skipping {filename}: its base {base_id} could not be used"
            ))
        }
        (None, Some(base_id)) => {
            tracing::warn!(result = "error", filename = %filename, base_id = %base_id, "backup.rebuild_index.base_absent");
            Err(format!(
                "skipping {filename}: its base {base_id} is missing"
            ))
        }
        (None, None) => {
            tracing::warn!(result = "error", filename = %filename, "backup.rebuild_index.missing_base");
            Err(format!(
                "skipping {filename}: no base entry in rebuilt index yet"
            ))
        }
    }
}

/// The DEK of the chain based on `base`, or `None` inside when the chain is not encrypted.
/// `None` when `kek`, the backup key of the directory, is not the one the chain is under.
fn open_chain(base: &BackupEntry, kek: Option<&[u8; 32]>) -> Option<Option<[u8; 32]>> {
    match kek {
        Some(kek) => unwrap_chain_dek(base, kek)
            .inspect_err(|error| {
                tracing::warn!(id = %base.id, error = %error_chain(error), "backup.snapshot.newest_chain_closed");
            })
            .ok()
            .map(Some),
        None => (!base.encrypted).then_some(None),
    }
}

/// Unwraps the data-encryption key of the chain whose base is `base` with `kek`.
fn unwrap_chain_dek(base: &BackupEntry, kek: &[u8; 32]) -> Result<[u8; 32]> {
    let wrapped =
        base.wrapped_dek
            .as_ref()
            .ok_or_else(|| BackupError::BaseEntryMissingWrappedDek {
                id: base.id.clone(),
            })?;
    crate::crypto::unwrap_dek(wrapped, kek)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{self, BackupType};
    use crate::test_support::key_set;

    fn setup_test_db(dir: &std::path::Path) -> std::path::PathBuf {
        let db_path = dir.join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["hello"])
            .unwrap();
        drop(conn);
        db_path
    }

    fn setup_encrypted_test_db(dir: &std::path::Path, passkey: &str) -> std::path::PathBuf {
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.join(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key(passkey, &salt).unwrap();
        let db_path = dir.join("data.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(&key.key_pragma()).unwrap();
        conn.execute_batch("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["hello"])
            .unwrap();
        drop(conn);
        db_path
    }

    fn modify_test_db(db_path: &std::path::Path) {
        let conn = rusqlite::Connection::open(db_path).unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["world"])
            .unwrap();
    }

    fn load_test_index(dir: &std::path::Path) -> BackupIndex {
        let index_path = dir.join("backups").join("index.json");
        index::load_index(&index_path).unwrap()
    }

    #[test]
    fn first_backup_creates_base() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        let config = BackupConfig::default();

        create_snapshot(dir.path(), None, &config).unwrap();

        let idx = load_test_index(dir.path());
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.entries[0].entry_type, BackupType::Base);
        assert!(idx.entries[0].base_id.is_none());
    }

    #[test]
    fn diff_is_smaller_than_base_for_small_change() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig::default();

        create_snapshot(dir.path(), None, &config).unwrap();
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap();

        let idx = load_test_index(dir.path());
        let base = &idx.entries[0];
        let diff = &idx.entries[1];

        assert_eq!(diff.entry_type, BackupType::Diff);
        assert!(diff.stored_size < base.stored_size);
    }

    #[test]
    fn hard_ceiling_forces_rebase() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        // rebase_hard_ceiling: 2 means after 2 diffs exist, the next snapshot is a base
        let config = BackupConfig {
            rebase_hard_ceiling: 2,
            ..BackupConfig::default()
        };

        create_snapshot(dir.path(), None, &config).unwrap(); // base
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap(); // diff (1 diff)
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap(); // diff (2 diffs)
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap(); // forced base (2 >= 2)

        let idx = load_test_index(dir.path());
        assert_eq!(idx.entries.len(), 4);
        assert_eq!(idx.entries[3].entry_type, BackupType::Base);
    }

    #[test]
    fn unmodified_db_still_creates_backup() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        let config = BackupConfig::default();

        create_snapshot(dir.path(), None, &config).unwrap();
        create_snapshot(dir.path(), None, &config).unwrap();

        let idx = load_test_index(dir.path());
        assert_eq!(idx.entries.len(), 2);
    }

    #[test]
    fn retention_runs_after_snapshot() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        // Every snapshot is a base, and every entry older than "now" falls into the
        // monthly tier, so the second base wins its month and the first is pruned.
        let config = BackupConfig {
            keep_all_days: 0,
            keep_daily_days: 0,
            keep_weekly_days: 0,
            rebase_hard_ceiling: 0,
            ..BackupConfig::default()
        };

        create_snapshot(dir.path(), None, &config).unwrap();
        let first = load_test_index(dir.path()).entries[0].clone();
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap();

        let idx = load_test_index(dir.path());
        assert_eq!(idx.entries.len(), 1, "older base must be pruned");
        assert_ne!(idx.entries[0].id, first.id);
        assert!(
            !dir.path().join("backups").join(&first.filename).exists(),
            "pruned base file must be deleted"
        );
    }

    #[test]
    fn rebuild_index_populates_diff_hash_and_size() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig::default();

        create_snapshot(dir.path(), None, &config).unwrap();
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap();

        let original_idx = load_test_index(dir.path());
        assert_eq!(original_idx.entries.len(), 2);

        let diff_original = original_idx
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Diff)
            .unwrap();
        let expected_hash = diff_original.plaintext_hash.clone();
        let expected_size = diff_original.plaintext_size;

        let backups_dir = dir.path().join("backups");
        let (rebuilt, _warnings) = rebuild_index(&backups_dir, None).unwrap();

        let diff_rebuilt = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Diff)
            .unwrap();

        assert_eq!(
            diff_rebuilt.plaintext_hash, expected_hash,
            "rebuilt diff plaintext_hash must match original"
        );
        assert_eq!(
            diff_rebuilt.plaintext_size, expected_size,
            "rebuilt diff plaintext_size must match original"
        );
        assert!(
            !diff_rebuilt.plaintext_hash.is_empty(),
            "diff hash must not be empty"
        );
        assert!(
            diff_rebuilt.plaintext_size > 0,
            "diff size must not be zero"
        );
    }

    #[test]
    fn rebuild_index_encrypted_base_without_valid_ciphertext_produces_warning() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        // Preserve the encrypted-directory marker before scanning foreign backup bytes.
        let _ = key_set(data_dir, "pw");

        // Drop an encrypted-looking base file with no corresponding index.
        // The 128 bytes of zeros are not valid XChaCha20-Poly1305 ciphertext.
        let id = "20260421T040000.000Z".to_string();
        let filename = crate::index::backup_filename(&id, &crate::index::BackupFileKind::Base);
        adamantine_core::crypto::write_atomic(&backups_dir.join(&filename), &[0u8; 128]).unwrap();

        let (idx, warnings) = rebuild_index(&backups_dir, Some(&key_set(data_dir, "pw"))).unwrap();

        assert_eq!(idx.version, crate::index::SCHEMA_VERSION);
        assert!(
            idx.entries.is_empty(),
            "undecodable encrypted file must be skipped, not added as Unknown"
        );
        assert!(
            !warnings.is_empty(),
            "a warning must be emitted for the undecodable file"
        );
    }

    #[test]
    fn rebuild_index_encrypted_chain_gets_wrapped_dek() {
        use crate::index::backup_filename;

        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        // Files created with create_snapshot are DEK-encrypted and cannot be decrypted with the
        // KEK alone. rebuild_index is designed for the pre-v2 (v1) format where files were
        // encrypted directly with the KEK; the same scenario v2 migration handles. We
        // simulate that here by encrypting files directly with the KEK.
        let kek = *key_set(data_dir, "pw").backup_key();

        let base_id = "20260530T000000.000Z".to_string();
        let diff_id = "20260530T000001.000Z".to_string();
        let base_filename = backup_filename(&base_id, &crate::index::BackupFileKind::Base);
        let diff_filename =
            backup_filename(&diff_id, &crate::index::BackupFileKind::UnnamedBaseDiff);

        // Real backups store zstd-compressed payloads under encryption; diffs are
        // bsdiff patches against the base, not independent compressed blobs.
        let base_plain = b"db-snapshot-base-content";
        let after_diff_plain = b"db-snapshot-base-content-with-diff";
        let base_compressed = crate::diff::compress(base_plain).unwrap();
        let patch = crate::diff::compute_diff(base_plain, after_diff_plain).unwrap();
        let patch_compressed = crate::diff::compress(&patch).unwrap();
        let base_blob = crate::crypto::encrypt_payload(&base_compressed, &kek).unwrap();
        let diff_blob = crate::crypto::encrypt_payload(&patch_compressed, &kek).unwrap();
        let base_path = backups_dir.join(&base_filename);
        let diff_path = backups_dir.join(&diff_filename);
        adamantine_core::crypto::write_atomic(&base_path, &base_blob).unwrap();
        adamantine_core::crypto::write_atomic(&diff_path, &diff_blob).unwrap();

        let (rebuilt, warnings) =
            rebuild_index(&backups_dir, Some(&key_set(data_dir, "pw"))).unwrap();

        assert!(
            warnings.is_empty(),
            "expected no warnings, got: {warnings:?}"
        );
        assert_eq!(
            rebuilt.entries.len(),
            2,
            "both entries must be in the rebuilt index"
        );

        let base = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Base)
            .expect("base entry must be present");
        assert!(
            base.wrapped_dek.is_some(),
            "rebuilt encrypted base must have a wrapped_dek"
        );
        assert!(
            matches!(
                base.kek_fingerprint,
                Some(crate::index::FingerprintField::Known(_))
            ),
            "rebuilt encrypted base must have a Known kek_fingerprint, got {:?}",
            base.kek_fingerprint
        );

        // Diff must be rekeyed under the same chain DEK as the upgraded base.
        let chain_dek =
            crate::crypto::unwrap_dek(base.wrapped_dek.as_ref().unwrap(), &kek).unwrap();
        let base_on_disk = std::fs::read(&base_path).unwrap();
        let (_, base_payload) =
            crate::format::decode_base_blob(&base_on_disk).expect("base upgraded to type-3");
        assert_eq!(
            crate::diff::decompress(
                &crate::crypto::decrypt_payload(base_payload, &chain_dek).unwrap()
            )
            .unwrap(),
            base_plain,
            "base ciphertext must decrypt under the chain DEK"
        );
        let diff_on_disk = std::fs::read(&diff_path).unwrap();
        assert_eq!(
            crate::diff::decompress(
                &crate::crypto::decrypt_payload(&diff_on_disk, &chain_dek).unwrap()
            )
            .unwrap(),
            patch,
            "diff must decrypt under the same chain DEK as the base"
        );
        assert!(
            crate::crypto::decrypt_payload(&diff_on_disk, &kek).is_err(),
            "diff must no longer be KEK-direct after rebuild"
        );
        assert_eq!(
            base.plaintext_hash,
            crate::hash::hash_bytes(base_plain),
            "rebuilt base must record the real plaintext hash"
        );
        let diff = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Diff)
            .expect("diff entry must be present");
        assert_eq!(
            diff.plaintext_hash,
            crate::hash::hash_bytes(after_diff_plain),
            "rebuilt diff must record the real plaintext hash"
        );
    }

    #[test]
    fn rebuild_index_encrypted_base_and_diff_restore() {
        use crate::index::backup_filename;

        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let kek = *key_set(data_dir, "pw").backup_key();

        // Valid SQLite payloads so restore_to_point can sqlcipher_export after hash check.
        let base_db = tempfile::NamedTempFile::new().unwrap();
        {
            let conn = rusqlite::Connection::open(base_db.path()).unwrap();
            conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT);")
                .unwrap();
            conn.execute("INSERT INTO t (v) VALUES (?1)", ["base"])
                .unwrap();
        }
        let base_plain = std::fs::read(base_db.path()).unwrap();

        let after_db = tempfile::NamedTempFile::new().unwrap();
        {
            let conn = rusqlite::Connection::open(after_db.path()).unwrap();
            conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT);")
                .unwrap();
            conn.execute("INSERT INTO t (v) VALUES (?1)", ["base"])
                .unwrap();
            conn.execute("INSERT INTO t (v) VALUES (?1)", ["diff"])
                .unwrap();
        }
        let after_diff_plain = std::fs::read(after_db.path()).unwrap();

        let base_compressed = crate::diff::compress(&base_plain).unwrap();
        let patch = crate::diff::compute_diff(&base_plain, &after_diff_plain).unwrap();
        let patch_compressed = crate::diff::compress(&patch).unwrap();

        let base_id = "20260615T000000.000Z".to_string();
        let diff_id = "20260615T000001.000Z".to_string();
        let base_filename = backup_filename(&base_id, &crate::index::BackupFileKind::Base);
        let diff_filename =
            backup_filename(&diff_id, &crate::index::BackupFileKind::UnnamedBaseDiff);
        let base_path = backups_dir.join(&base_filename);
        let diff_path = backups_dir.join(&diff_filename);

        // Legacy type-1: KEK-direct ciphertext, no type-3 header, no index.
        let base_blob = crate::crypto::encrypt_payload(&base_compressed, &kek).unwrap();
        let diff_blob = crate::crypto::encrypt_payload(&patch_compressed, &kek).unwrap();
        adamantine_core::crypto::write_atomic(&base_path, &base_blob).unwrap();
        adamantine_core::crypto::write_atomic(&diff_path, &diff_blob).unwrap();

        let (rebuilt, warnings) =
            rebuild_index(&backups_dir, Some(&key_set(data_dir, "pw"))).unwrap();
        assert!(
            warnings.is_empty(),
            "expected no warnings, got: {warnings:?}"
        );
        assert_eq!(rebuilt.entries.len(), 2);

        let base = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Base)
            .expect("base entry");
        let diff = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Diff)
            .expect("diff entry");
        assert_eq!(
            base.plaintext_hash,
            crate::hash::hash_bytes(&base_plain),
            "type-1 base upgrade must record the real plaintext hash"
        );
        assert_eq!(base.plaintext_size, base_plain.len() as u64);
        assert_eq!(
            diff.plaintext_hash,
            crate::hash::hash_bytes(&after_diff_plain),
            "rekeyed encrypted diff must record the real plaintext hash"
        );
        assert_eq!(diff.plaintext_size, after_diff_plain.len() as u64);

        // Persist the rebuilt index and exercise the full restore path (hash check included).
        crate::index::save_index(&backups_dir.join("index.json"), &rebuilt).unwrap();
        crate::restore::restore_to_point(data_dir, &diff_id, Some(&key_set(data_dir, "pw")), None)
            .expect("restore_to_point must succeed when rebuilt hashes match plaintext");

        let salt = adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).unwrap();
        let db_key = adamantine_core::crypto::derive_key("pw", &salt).unwrap();
        let conn = rusqlite::Connection::open(data_dir.join("data.db")).unwrap();
        conn.execute_batch(&db_key.key_pragma()).unwrap();
        let values: Vec<String> = {
            let mut stmt = conn.prepare("SELECT v FROM t ORDER BY id").unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(
            values,
            vec!["base".to_string(), "diff".to_string()],
            "restore_to_point after encrypted rebuild must yield the post-diff rows"
        );
    }

    #[test]
    fn rebuild_index_encrypted_without_passkey_adds_warning() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        setup_encrypted_test_db(data_dir, "pw");
        let config = BackupConfig::default();

        create_snapshot(data_dir, Some(&key_set(data_dir, "pw")), &config).unwrap();

        let backups_dir = data_dir.join("backups");
        std::fs::remove_file(backups_dir.join("index.json")).unwrap();

        let (rebuilt, warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert!(
            !warnings.is_empty(),
            "expected a warning for encrypted entry without passkey"
        );
        assert!(
            rebuilt.entries.is_empty(),
            "encrypted entries without KEK must not appear in rebuilt index"
        );
    }

    #[test]
    fn rebuild_index_takes_created_at_from_the_backup_id_not_the_file_mtime() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig::default();

        create_snapshot(dir.path(), None, &config).unwrap();
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap();

        let backups_dir = dir.path().join("backups");
        let idx = load_test_index(dir.path());

        // Backdate every backup file's mtime by an hour: a passkey change rewrites base files,
        // so a file's mtime is not when its point was taken.
        let past = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(3600))
            .unwrap();
        for entry in &idx.entries {
            let path = backups_dir.join(&entry.filename);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(past)
                .unwrap();
        }

        let (rebuilt, _warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert_eq!(rebuilt.entries.len(), idx.entries.len());
        for (entry, original) in rebuilt.entries.iter().zip(&idx.entries) {
            let delta = (entry.created_at - original.created_at).abs();
            assert!(
                delta < chrono::Duration::seconds(1),
                "entry {} created_at should be the time in its id, near {}, got {}",
                entry.id,
                original.created_at,
                entry.created_at,
            );
        }
    }

    #[test]
    fn points_taken_in_the_same_millisecond_get_ids_that_sort_in_the_order_taken() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut taken: Vec<String> = Vec::new();
        for n in 0..40 {
            let kind = match n % 3 {
                0 => BackupFileKind::Base,
                1 => BackupFileKind::Diff {
                    base_id: taken.last().cloned().unwrap_or_default(),
                },
                _ => BackupFileKind::UnnamedBaseDiff,
            };
            let (id, _, path) = unique_backup_id(dir.path(), &kind).unwrap();
            std::fs::write(path, b"").unwrap();
            taken.push(id);
        }

        let mut sorted = taken.clone();
        sorted.sort_by_key(|id| (crate::index::backup_id_time(id), id.clone()));
        sorted.dedup();
        assert_eq!(sorted, taken);
    }

    #[test]
    fn rapid_snapshots_produce_unique_ids() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig::default();

        for _ in 0..5 {
            modify_test_db(&db_path);
            create_snapshot(dir.path(), None, &config).unwrap();
        }

        let idx = load_test_index(dir.path());
        let ids: Vec<&str> = idx.entries.iter().map(|e| e.id.as_str()).collect();
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(
            unique.len(),
            ids.len(),
            "all snapshot ids must be unique, got duplicates: {ids:?}"
        );

        let filenames: Vec<&str> = idx.entries.iter().map(|e| e.filename.as_str()).collect();
        let unique_filenames: std::collections::HashSet<&str> = filenames.iter().copied().collect();
        assert_eq!(
            unique_filenames.len(),
            filenames.len(),
            "all snapshot filenames must be unique"
        );
    }

    #[test]
    fn create_snapshot_encrypted_base_is_self_describing() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        setup_encrypted_test_db(data_dir, "pw");
        let config = BackupConfig::default();

        create_snapshot(data_dir, Some(&key_set(data_dir, "pw")), &config).unwrap();

        let backups_dir = data_dir.join("backups");
        let index = crate::index::load_index(&backups_dir.join("index.json")).unwrap();
        let base = index
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Base)
            .expect("a base entry exists");

        let bytes = std::fs::read(backups_dir.join(&base.filename)).unwrap();
        assert!(
            crate::format::decode_base_blob(&bytes).is_some(),
            "encrypted base file must carry a self-describing header"
        );
    }

    #[test]
    fn create_snapshot_unencrypted_base_has_no_header() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let data_dir = db_path.parent().unwrap();
        let config = BackupConfig::default();

        create_snapshot(data_dir, None, &config).unwrap();

        let backups_dir = data_dir.join("backups");
        let index = crate::index::load_index(&backups_dir.join("index.json")).unwrap();
        let base = index
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Base)
            .expect("a base entry exists");
        let bytes = std::fs::read(backups_dir.join(&base.filename)).unwrap();
        assert!(
            crate::format::decode_base_blob(&bytes).is_none(),
            "unencrypted base file must not carry a header"
        );
    }

    #[test]
    fn rebuild_index_recovers_self_describing_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        setup_encrypted_test_db(data_dir, "pw");
        let config = BackupConfig::default();
        create_snapshot(data_dir, Some(&key_set(data_dir, "pw")), &config).unwrap();

        let backups_dir = data_dir.join("backups");
        std::fs::remove_file(backups_dir.join("index.json")).unwrap();

        let (rebuilt, warnings) =
            rebuild_index(&backups_dir, Some(&key_set(data_dir, "pw"))).unwrap();

        let base = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Base)
            .expect("type-3 base must be recovered from its header");
        assert!(
            base.wrapped_dek.is_some(),
            "recovered base keeps its wrapped DEK"
        );
        assert_ne!(
            base.plaintext_hash, "unknown",
            "type-3 recovery computes the real plaintext hash"
        );
        assert!(
            !warnings.iter().any(|w| w.contains("DEK unavailable")),
            "a self-describing base must not be reported unrecoverable: {warnings:?}"
        );
    }

    #[test]
    fn rebuild_index_type2_without_index_reports_dek_unavailable() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let _ = key_set(data_dir, "pw");
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        // type-2: payload encrypted under a random DEK, no header, no index entry.
        let dek = [42u8; 32];
        let payload = crate::crypto::encrypt_payload(b"orphaned-db-bytes", &dek).unwrap();
        let id = "20260601T000000.000Z".to_string();
        let filename = crate::index::backup_filename(&id, &crate::index::BackupFileKind::Base);
        adamantine_core::crypto::write_atomic(&backups_dir.join(&filename), &payload).unwrap();

        let (rebuilt, warnings) =
            rebuild_index(&backups_dir, Some(&key_set(data_dir, "pw"))).unwrap();

        assert!(
            rebuilt.entries.is_empty(),
            "an orphaned type-2 base cannot be rebuilt"
        );
        assert!(
            warnings.iter().any(|w| w.contains("DEK unavailable")),
            "orphaned type-2 base must produce an honest 'DEK unavailable' warning, got: {warnings:?}"
        );
    }

    #[test]
    fn rebuild_then_restore_upgrades_legacy_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let kek = *key_set(data_dir, "pw").backup_key();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        let plaintext = b"legacy KEK-direct database bytes";
        let compressed = crate::diff::compress(plaintext).unwrap();
        let blob = crate::crypto::encrypt_payload(&compressed, &kek).unwrap();
        let id = "20260601T080000.000Z".to_string();
        let filename = crate::index::backup_filename(&id, &crate::index::BackupFileKind::Base);
        adamantine_core::crypto::write_atomic(&backups_dir.join(&filename), &blob).unwrap();

        let (rebuilt, warnings) =
            rebuild_index(&backups_dir, Some(&key_set(data_dir, "pw"))).unwrap();
        assert!(
            !warnings.iter().any(|w| w.contains("DEK unavailable")),
            "legacy base must be upgraded, not reported unrecoverable: {warnings:?}"
        );
        let base = rebuilt
            .entries
            .iter()
            .find(|e| e.entry_type == BackupType::Base)
            .expect("legacy base recovered");
        let chain = rebuilt.chain_to(&base.id).unwrap();
        let restored = crate::restore::replay_chain(&backups_dir, &chain, Some(&kek)).unwrap();
        assert_eq!(
            restored, plaintext,
            "upgraded legacy base must restore to the original bytes"
        );
    }

    #[test]
    fn rebuild_index_reports_warnings_for_corrupt_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let backups_dir = dir.path().join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();

        // Write a valid base snapshot.
        let data_dir = dir.path();
        setup_test_db(data_dir);
        let config = BackupConfig::default();
        create_snapshot(data_dir, None, &config).unwrap();

        // Write a truncated (undecompressable) base file that will fail decompression.
        let corrupt_id = "19700101T000000.001Z".to_string();
        let corrupt_filename =
            crate::index::backup_filename(&corrupt_id, &crate::index::BackupFileKind::Base);
        std::fs::write(backups_dir.join(&corrupt_filename), b"not-valid-zstd").unwrap();

        let (rebuilt, warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert!(
            !warnings.is_empty(),
            "expected at least one warning for the corrupt file, got none"
        );
        assert!(
            warnings.iter().any(|w| w.contains(&corrupt_filename)),
            "warning must mention the corrupt filename; warnings: {warnings:?}"
        );
        assert_eq!(
            rebuilt.entries.len(),
            1,
            "only the valid entry should be in the rebuilt index"
        );
    }

    fn modify_encrypted_test_db(db_path: &std::path::Path, passkey: &str) {
        let salt =
            adamantine_core::crypto::load_or_create_salt(&db_path.with_file_name(".salt")).unwrap();
        let key = adamantine_core::crypto::derive_key(passkey, &salt).unwrap();
        let conn = rusqlite::Connection::open(db_path).unwrap();
        conn.execute_batch(&key.key_pragma()).unwrap();
        conn.execute("INSERT INTO test (value) VALUES (?1)", ["world"])
            .unwrap();
    }

    #[test]
    fn rebuild_index_marks_a_chain_under_another_key_archived_with_an_unknown_key() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let db_path = setup_encrypted_test_db(data_dir, "before");
        let before = key_set(data_dir, "before");
        let config = BackupConfig::default();
        create_snapshot(data_dir, Some(&before), &config).unwrap();
        modify_encrypted_test_db(&db_path, "before");
        create_snapshot(data_dir, Some(&before), &config).unwrap();
        let backups_dir = data_dir.join("backups");
        std::fs::remove_file(backups_dir.join("index.json")).unwrap();
        let after = key_set(data_dir, "after");

        let (rebuilt, warnings) = rebuild_index(&backups_dir, Some(&after)).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let [base, diff] = rebuilt.entries.as_slice() else {
            panic!("both points are kept: {:?}", rebuilt.entries);
        };
        assert_eq!(base.entry_type, BackupType::Base);
        assert_eq!(base.kek_fingerprint, Some(FingerprintField::Unknown));
        assert!(
            base.wrapped_dek.is_some(),
            "the archived passkey still unwraps it"
        );
        assert_eq!(diff.base_id.as_deref(), Some(base.id.as_str()));
        assert!(base.plaintext_hash.is_empty() && diff.plaintext_hash.is_empty());
        assert_eq!(crate::index::expected_plaintext_hash(base, diff), None);
        assert!(
            crate::verify::check_point_file(&backups_dir, base).is_ok()
                && crate::verify::check_point_file(&backups_dir, diff).is_ok()
        );
        let replay_check = crate::verify::check_point_replay(
            &backups_dir,
            &[base, diff],
            Some(before.backup_key()),
        );
        assert!(replay_check.is_ok(), "{replay_check:?}");

        crate::index::save_index(&backups_dir.join("index.json"), &rebuilt).unwrap();
        let replayed =
            crate::restore::replay_point(data_dir, &diff.id, Some(&after), Some(&before));
        assert!(replayed.is_ok(), "the archived passkey restores it");
    }

    /// Rekeys the backups and the database of `data_dir` from `old` to `new`, as a passkey
    /// change does.
    fn change_passkey(data_dir: &std::path::Path, old: &str, new: &str) {
        let (old_keys, new_keys) = (key_set(data_dir, old), key_set(data_dir, new));
        crate::rekey::prepare_rekey(data_dir, &old_keys, &new_keys).unwrap();
        let conn = rusqlite::Connection::open(data_dir.join("data.db")).unwrap();
        conn.execute_batch(&old_keys.db_key().key_pragma()).unwrap();
        conn.execute_batch(&new_keys.db_key().rekey_pragma())
            .unwrap();
        drop(conn);
        crate::rekey::settle_rekey(data_dir, Some(&new_keys)).unwrap();
    }

    #[test]
    fn rebuild_index_after_two_passkey_changes_files_each_diff_under_its_own_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let db_path = setup_encrypted_test_db(data_dir, "one");
        let config = BackupConfig::default();
        // A chain from before "one", archived, made first so its ids are the oldest.
        let earlier = tempfile::TempDir::new().unwrap();
        std::fs::copy(data_dir.join(".salt"), earlier.path().join(".salt")).unwrap();
        let earlier_db = setup_encrypted_test_db(earlier.path(), "zero");
        let zero = key_set(earlier.path(), "zero");
        create_snapshot(earlier.path(), Some(&zero), &config).unwrap();
        modify_encrypted_test_db(&earlier_db, "zero");
        create_snapshot(earlier.path(), Some(&zero), &config).unwrap();
        let archived = load_test_index(earlier.path());
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        for entry in &archived.entries {
            std::fs::copy(
                earlier.path().join("backups").join(&entry.filename),
                backups_dir.join(&entry.filename),
            )
            .unwrap();
        }

        create_snapshot(data_dir, Some(&key_set(data_dir, "one")), &config).unwrap();
        modify_encrypted_test_db(&db_path, "one");
        create_snapshot(data_dir, Some(&key_set(data_dir, "one")), &config).unwrap();
        change_passkey(data_dir, "one", "two");
        modify_encrypted_test_db(&db_path, "two");
        create_snapshot(data_dir, Some(&key_set(data_dir, "two")), &config).unwrap();
        change_passkey(data_dir, "two", "three");
        let current = load_test_index(data_dir);
        assert_eq!(current.entries.len(), 3, "a base and two diffs");
        std::fs::remove_file(backups_dir.join("index.json")).unwrap();
        let three = key_set(data_dir, "three");

        let (rebuilt, warnings) = rebuild_index(&backups_dir, Some(&three)).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let ids: Vec<&str> = rebuilt.entries.iter().map(|e| e.id.as_str()).collect();
        let expected: Vec<&str> = archived
            .entries
            .iter()
            .chain(&current.entries)
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, expected, "oldest first, by the time in each id");
        let [x_base, x_diff, base, diff_one, diff_two] = rebuilt.entries.as_slice() else {
            panic!("five points: {ids:?}");
        };
        assert_eq!(x_base.kek_fingerprint, Some(FingerprintField::Unknown));
        assert_eq!(x_diff.base_id.as_deref(), Some(x_base.id.as_str()));
        assert_eq!(
            base.kek_fingerprint,
            Some(FingerprintField::Known(
                crate::crypto::compute_kek_fingerprint(three.backup_key())
            ))
        );
        for (rebuilt, original) in [base, diff_one, diff_two].into_iter().zip(&current.entries) {
            assert_eq!(rebuilt.base_id, original.base_id, "{}", rebuilt.id);
            assert_eq!(
                rebuilt.plaintext_hash, original.plaintext_hash,
                "{}",
                rebuilt.id
            );
        }
    }

    #[test]
    fn diffs_after_a_damaged_base_are_warned_about_not_filed_under_an_older_archived_chain() {
        let dir = tempfile::TempDir::new().unwrap();
        let data_dir = dir.path();
        let db_path = setup_encrypted_test_db(data_dir, "one");
        let config = BackupConfig::default();
        let earlier = tempfile::TempDir::new().unwrap();
        std::fs::copy(data_dir.join(".salt"), earlier.path().join(".salt")).unwrap();
        let earlier_db = setup_encrypted_test_db(earlier.path(), "zero");
        let zero = key_set(earlier.path(), "zero");
        create_snapshot(earlier.path(), Some(&zero), &config).unwrap();
        modify_encrypted_test_db(&earlier_db, "zero");
        create_snapshot(earlier.path(), Some(&zero), &config).unwrap();
        let archived = load_test_index(earlier.path());
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        for entry in &archived.entries {
            std::fs::copy(
                earlier.path().join("backups").join(&entry.filename),
                backups_dir.join(&entry.filename),
            )
            .unwrap();
        }
        let one = key_set(data_dir, "one");
        create_snapshot(data_dir, Some(&one), &config).unwrap();
        for _ in 0..2 {
            modify_encrypted_test_db(&db_path, "one");
            create_snapshot(data_dir, Some(&one), &config).unwrap();
        }
        let current = load_test_index(data_dir);
        std::fs::write(backups_dir.join(&current.entries[0].filename), [0u8; 128]).unwrap();
        std::fs::remove_file(backups_dir.join("index.json")).unwrap();

        let (rebuilt, warnings) = rebuild_index(&backups_dir, Some(&one)).unwrap();

        let ids: Vec<&str> = rebuilt.entries.iter().map(|e| e.id.as_str()).collect();
        let archived_ids: Vec<&str> = archived.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, archived_ids, "only the archived chain is kept");
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        for (warning, entry) in warnings.iter().zip(&current.entries) {
            assert!(warning.contains(&entry.filename), "{warnings:?}");
        }
    }

    #[test]
    fn diffs_after_a_damaged_base_are_not_applied_to_the_base_before_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig {
            rebase_hard_ceiling: 1,
            ..BackupConfig::default()
        };
        create_snapshot(dir.path(), None, &config).unwrap();
        for _ in 0..3 {
            modify_test_db(&db_path);
            create_snapshot(dir.path(), None, &config).unwrap();
        }
        let original = load_test_index(dir.path());
        let kinds: Vec<BackupType> = original.entries.iter().map(|e| e.entry_type).collect();
        assert_eq!(
            kinds,
            [
                BackupType::Base,
                BackupType::Diff,
                BackupType::Base,
                BackupType::Diff
            ]
        );
        let backups_dir = dir.path().join("backups");
        std::fs::write(backups_dir.join(&original.entries[2].filename), b"damaged").unwrap();

        let (rebuilt, warnings) = rebuild_index(&backups_dir, None).unwrap();

        let ids: Vec<&str> = rebuilt.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                original.entries[0].id.as_str(),
                original.entries[1].id.as_str()
            ],
            "{warnings:?}"
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[1].contains(&original.entries[3].filename),
            "{warnings:?}"
        );
    }

    /// Takes base, diff, base, diff in `data_dir`, encrypted under `passkey` when given, and
    /// returns the index they make.
    fn two_chains(data_dir: &std::path::Path, passkey: Option<&str>) -> BackupIndex {
        let keys = passkey.map(|passkey| {
            setup_encrypted_test_db(data_dir, passkey);
            key_set(data_dir, passkey)
        });
        if keys.is_none() {
            setup_test_db(data_dir);
        }
        let config = BackupConfig {
            rebase_hard_ceiling: 1,
            ..BackupConfig::default()
        };
        for value in ["a", "b", "c", "d"] {
            let conn = rusqlite::Connection::open(data_dir.join("data.db")).unwrap();
            if let Some(keys) = &keys {
                conn.execute_batch(&keys.db_key().key_pragma()).unwrap();
            }
            conn.execute("INSERT INTO test (value) VALUES (?1)", [value])
                .unwrap();
            drop(conn);
            create_snapshot(data_dir, keys.as_ref(), &config).unwrap();
        }
        let index = load_test_index(data_dir);
        let kinds: Vec<BackupType> = index.entries.iter().map(|e| e.entry_type).collect();
        assert_eq!(
            kinds,
            [
                BackupType::Base,
                BackupType::Diff,
                BackupType::Base,
                BackupType::Diff
            ]
        );
        index
    }

    /// Rebuilds the index of `two_chains` after deleting the second base's file, and checks
    /// that the diff naming that base is skipped with a warning rather than joining the first
    /// chain.
    fn a_diff_whose_named_base_is_deleted_is_skipped(passkey: Option<&str>) {
        let dir = tempfile::TempDir::new().unwrap();
        let original = two_chains(dir.path(), passkey);
        let backups_dir = dir.path().join("backups");
        let deleted_base = &original.entries[2];
        let orphan = &original.entries[3];
        assert_eq!(
            orphan.filename,
            backup_filename(
                &orphan.id,
                &BackupFileKind::Diff {
                    base_id: deleted_base.id.clone()
                }
            ),
            "a diff file names its base"
        );
        std::fs::remove_file(backups_dir.join(&deleted_base.filename)).unwrap();
        let keys = passkey.map(|passkey| key_set(dir.path(), passkey));

        let (rebuilt, warnings) = rebuild_index(&backups_dir, keys.as_ref()).unwrap();

        let ids: Vec<&str> = rebuilt.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                original.entries[0].id.as_str(),
                original.entries[1].id.as_str()
            ],
            "{warnings:?}"
        );
        assert_eq!(
            warnings,
            [format!(
                "skipping {}: its base {} is missing",
                orphan.filename, deleted_base.id
            )]
        );
    }

    #[test]
    fn a_plaintext_diff_whose_named_base_is_deleted_is_skipped_with_a_warning() {
        a_diff_whose_named_base_is_deleted_is_skipped(None);
    }

    #[test]
    fn an_encrypted_diff_whose_named_base_is_deleted_is_skipped_with_a_warning() {
        a_diff_whose_named_base_is_deleted_is_skipped(Some("pw"));
    }

    #[test]
    fn diffs_whose_names_name_no_base_join_the_newest_earlier_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let original = two_chains(dir.path(), None);
        let backups_dir = dir.path().join("backups");
        for diff in original
            .entries
            .iter()
            .filter(|e| e.entry_type == BackupType::Diff)
        {
            std::fs::rename(
                backups_dir.join(&diff.filename),
                backups_dir.join(backup_filename(&diff.id, &BackupFileKind::UnnamedBaseDiff)),
            )
            .unwrap();
        }

        let (rebuilt, warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let points = |index: &BackupIndex| -> Vec<(String, Option<String>, String)> {
            index
                .entries
                .iter()
                .map(|e| (e.id.clone(), e.base_id.clone(), e.plaintext_hash.clone()))
                .collect()
        };
        assert_eq!(points(&rebuilt), points(&original));
    }

    #[test]
    fn a_base_sorts_before_a_diff_with_the_same_id() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig::default();
        create_snapshot(dir.path(), None, &config).unwrap();
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap();
        let original = load_test_index(dir.path());
        let backups_dir = dir.path().join("backups");
        // Legacy second-resolution ids could give a base and its diff the same id.
        let id = "20260101T000000Z";
        std::fs::rename(
            backups_dir.join(&original.entries[1].filename),
            backups_dir.join(crate::index::backup_filename(
                id,
                &crate::index::BackupFileKind::UnnamedBaseDiff,
            )),
        )
        .unwrap();
        std::fs::rename(
            backups_dir.join(&original.entries[0].filename),
            backups_dir.join(crate::index::backup_filename(
                id,
                &crate::index::BackupFileKind::Base,
            )),
        )
        .unwrap();

        let (rebuilt, warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let kinds: Vec<BackupType> = rebuilt.entries.iter().map(|e| e.entry_type).collect();
        assert_eq!(kinds, [BackupType::Base, BackupType::Diff]);
    }

    #[test]
    fn rebuild_index_warns_about_a_file_whose_name_carries_no_time() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        let backups_dir = dir.path().join("backups");
        let index = load_test_index(dir.path());
        std::fs::copy(
            backups_dir.join(&index.entries[0].filename),
            backups_dir.join("stray-base.bak"),
        )
        .unwrap();

        let (rebuilt, warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert_eq!(rebuilt.entries.len(), 1);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stray-base.bak"), "{warnings:?}");
    }

    #[test]
    fn rebuild_index_stepwise_reports_each_file_and_stops_when_asked() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = setup_test_db(dir.path());
        let config = BackupConfig::default();
        create_snapshot(dir.path(), None, &config).unwrap();
        modify_test_db(&db_path);
        create_snapshot(dir.path(), None, &config).unwrap();
        let backups_dir = dir.path().join("backups");

        let mut steps = Vec::new();
        let finished = rebuild_index_stepwise(&backups_dir, None, |done, total| {
            steps.push((done, total));
            std::ops::ControlFlow::<()>::Continue(())
        })
        .unwrap();
        assert!(
            matches!(&finished, std::ops::ControlFlow::Continue((index, _)) if index.entries.len() == 2)
        );
        assert_eq!(steps, [(0, 2), (1, 2), (2, 2)]);

        let mut steps = Vec::new();
        let stopped = rebuild_index_stepwise(&backups_dir, None, |done, total| {
            steps.push((done, total));
            if done == 1 {
                std::ops::ControlFlow::Break("stopped")
            } else {
                std::ops::ControlFlow::Continue(())
            }
        })
        .unwrap();
        assert!(matches!(stopped, std::ops::ControlFlow::Break("stopped")));
        assert_eq!(steps, [(0, 2), (1, 2)]);
    }

    #[test]
    fn sanitize_rebuild_warning_strips_esc_sequences() {
        let raw = "skipping before\x1b[31mRED\x1b[0m-base.bak: failed to read file";
        let clean = sanitize_rebuild_warning(raw);
        assert!(
            !clean.contains('\x1b'),
            "ESC must be stripped from rebuild warnings: {clean:?}"
        );
        assert_eq!(clean, "skipping beforeRED-base.bak: failed to read file");
    }
}
