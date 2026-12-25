use std::collections::HashMap;
use std::path::Path;

use adamantine_core::crypto::sync_dir;

use super::{read, record_file, write};
use crate::crypto::{compute_kek_fingerprint, decrypt_payload, encrypt_payload, unwrap_dek};
use crate::error::{BackupError, Result};
use crate::format::{decode_base_blob, seal_base};
use crate::index::{BackupEntry, BackupIndex, BackupType, FingerprintField};

/// v1 -> v2: gives every encrypted chain a key of its own, where all of them used the backup key
/// itself.
///
/// The write that encrypts a base with its new key also puts that key, wrapped, into the file's
/// header, and only then are the diffs on it written. So no file is ever under a key that is
/// nowhere on disk: the next run finishes one that was killed, and Rebuild index reads every
/// state in between.
pub(super) fn migrate(index: &mut BackupIndex, backups_dir: &Path, kek: &[u8; 32]) -> Result<()> {
    let mut chain_deks = HashMap::new();
    for base in &mut index.entries {
        if base.entry_type == BackupType::Base && base.encrypted {
            let dek = migrate_base(base, backups_dir, kek)?;
            chain_deks.insert(base.id.clone(), dek);
        }
    }
    sync_dir(backups_dir).map_err(BackupError::io(
        "a change could not be flushed to disk",
        backups_dir,
    ))?;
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

fn decrypt(file: &[u8], kek: &[u8; 32], entry: &BackupEntry) -> Result<Vec<u8>> {
    decrypt_payload(file, kek).map_err(|source| BackupError::MigrationDecrypt {
        id: entry.id.clone(),
        source: Box::new(source),
    })
}
