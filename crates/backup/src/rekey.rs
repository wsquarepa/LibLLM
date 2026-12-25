//! Moving the backup chains to a new passkey, and settling a change that was interrupted.
//!
//! A chain's key is stored twice, wrapped under the backup key: in the header of its base file and
//! in the index. A passkey change is a journal naming both backup keys, then the headers
//! ([`prepare_rekey`]), then the database (the caller's step), then the index and the journal's
//! removal ([`settle_rekey`]). From the journal until the database has changed, the index still
//! holds every key as it was before, and from then on the headers hold every key as it is after,
//! so whichever passkey opens the database, the other copy can be rebuilt from the one that
//! passkey opens. Each stage is flushed to disk before the next one starts.

use adamantine_core::crypto::{KeySet, sync_dir, write_atomic};
use adamantine_core::text::error_chain;
use rusqlite::{ErrorCode, OpenFlags};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::crypto::{compute_kek_fingerprint, decrypt_payload, unwrap_dek, wrap_dek};
use crate::error::{BackupError, RekeyJournalUnresolvable, Result};
use crate::format::{decode_base_blob, encode_base_blob};
use crate::hash::hash_bytes;
use crate::index::{
    BackupEntry, BackupIndex, BackupType, FingerprintField, WrappedDek, load_index, open_index,
    save_index,
};
use crate::kill_point;
use crate::restore::read_backup_file;
use crate::snapshot::holds_database;

pub const JOURNAL_FILENAME: &str = ".rekey.journal";
/// The index from before the change. Older builds copied it aside, because they saved the new
/// index before the database had changed; no change writes it now.
pub const PRE_REKEY_SIDECAR: &str = "index.json.pre-rekey";

#[derive(Debug, Serialize, Deserialize)]
pub struct RekeyJournal {
    pub old_fp: String,
    pub new_fp: String,
}

/// Whether a passkey change has left its journal in `backups_dir`: one that is running now, or one
/// that was interrupted and that [`settle_rekey`] finishes or undoes. Writes nothing. Errors with
/// [`BackupError::RekeyJournalDamaged`] for one that no passkey settles, and when the journal
/// cannot be read.
pub fn change_is_pending(backups_dir: &Path) -> Result<bool> {
    Ok(read_journal(backups_dir)?.is_some())
}

pub fn journal_path(backups_dir: &Path) -> PathBuf {
    backups_dir.join(JOURNAL_FILENAME)
}

pub fn sidecar_path(backups_dir: &Path) -> PathBuf {
    backups_dir.join(PRE_REKEY_SIDECAR)
}

pub fn write_journal(backups_dir: &Path, journal: &RekeyJournal) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(journal).map_err(|source| BackupError::Json {
        action: "serialize rekey journal",
        source: source.into(),
    })?;
    let path = journal_path(backups_dir);
    write_atomic(&path, &bytes).map_err(BackupError::write(
        "the record of a passkey change could not be written",
        &path,
    ))
}

fn read_journal(backups_dir: &Path) -> Result<Option<RekeyJournal>> {
    let path = journal_path(backups_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(BackupError::io(
                "a file of the backups could not be read",
                &path,
            )(source));
        }
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| BackupError::RekeyJournalDamaged {
            path,
            source: source.into(),
        })
}

/// Re-wraps the key of every chain under `old_keys` in its base file's header, after writing the
/// journal. The caller must then rekey the database and call [`settle_rekey`], with the new
/// keys once the database has changed and with the old ones when it has not.
///
/// Errors when the index, a base file or the journal cannot be read or written. An error before
/// the journal is written has changed nothing.
pub fn prepare_rekey(data_dir: &Path, old_keys: &KeySet, new_keys: &KeySet) -> Result<()> {
    let backups_dir = data_dir.join("backups");
    let index_path = backups_dir.join("index.json");
    if !index_path.exists() {
        return Ok(());
    }

    let old_kek = old_keys.backup_key();
    let new_kek = new_keys.backup_key();
    let index = open_index(&index_path, Some(old_keys))?;
    let old_fp = compute_kek_fingerprint(old_kek);
    let rewraps = index
        .entries
        .iter()
        .filter(|entry| is_base_under(entry, &old_fp))
        .map(|entry| {
            let dek = chain_dek(&backups_dir, entry, old_kek)?;
            Ok((entry, wrap_dek(&dek, new_kek)?))
        })
        .collect::<Result<Vec<_>>>()?;
    if rewraps.is_empty() {
        return Ok(());
    }

    write_journal(
        &backups_dir,
        &RekeyJournal {
            old_fp,
            new_fp: compute_kek_fingerprint(new_kek),
        },
    )?;
    sync(&backups_dir)?;
    kill_point::reached("journal");
    for (entry, wrapped) in &rewraps {
        embed_wrap(&backups_dir, entry, wrapped)?;
    }
    sync(&backups_dir)
}

/// Finishes or undoes an interrupted passkey change, so that the chains it touched open with
/// `keys`. Does nothing when no change is pending. A kill part-way leaves a state this settles
/// again.
///
/// Which way to settle rests on which passkey opens the database, so `keys` are tried on it first.
/// Without a database file, either passkey the journal names will do. Without a journal either, only
/// the backups can show a mistyped one: while `keys` open no chain, the copy of the index that an
/// older build left stays, since it can hold the only keys under the right one.
///
/// With a journal, this errors with [`BackupError::RekeyJournalDamaged`] when it does not parse,
/// with [`BackupError::RekeyJournalNoKek`] when there are no `keys`, with
/// [`BackupError::RekeyWrongPasskey`] when they do not open the database, and with
/// [`BackupError::RekeyJournalUnresolvable`] when they do but the journal names another two
/// passkeys. Each of them, and a failure to read or write a file, leaves the journal in place.
pub fn settle_rekey(data_dir: &Path, keys: Option<&KeySet>) -> Result<()> {
    let backups_dir = data_dir.join("backups");
    let sidecar = sidecar_path(&backups_dir);
    let journal = read_journal(&backups_dir)?;
    let has_journal = journal.is_some();
    if !has_journal && !sidecar.exists() {
        return Ok(());
    }
    let database = data_dir.join("data.db");
    let proven = match keys {
        None => Err(BackupError::RekeyJournalNoKek),
        Some(keys) if opens_database(&database, keys)? => Ok(keys.backup_key()),
        Some(_) => Err(BackupError::RekeyWrongPasskey {
            database: database.clone(),
        }),
    };
    let kek = match proven {
        Ok(kek) => kek,
        // Only a sidecar, which an older build left before its journal or after removing it:
        // nothing is blocked, so it waits for the passkey that opens the database.
        Err(_) if !has_journal => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let current = compute_kek_fingerprint(kek);
    if let Some(journal) = journal
        && current != journal.old_fp
        && current != journal.new_fp
    {
        return Err(BackupError::RekeyJournalUnresolvable(Box::new(
            RekeyJournalUnresolvable {
                current,
                old_fp: journal.old_fp,
                new_fp: journal.new_fp,
                sidecar: sidecar.exists().then_some(sidecar),
                index: backups_dir.join("index.json"),
                journal: journal_path(&backups_dir),
            },
        )));
    }
    restore_index_from_sidecar(&backups_dir, &current)?;
    restore_headers(&backups_dir, kek)?;
    adopt_headers(&backups_dir, kek, &current)?;
    sync(&backups_dir)?;
    let settled = load_index(&backups_dir.join("index.json"))?;
    let opens_a_chain = settled
        .entries
        .iter()
        .any(|entry| is_base_under(entry, &current));
    if !has_journal && !opens_a_chain && !has_database(&database)? {
        return Ok(());
    }
    remove(&sidecar, "sidecar removed")?;
    remove(&journal_path(&backups_dir), "journal removed")
}

fn has_database(path: &Path) -> Result<bool> {
    holds_database(path).map_err(BackupError::io(
        "the database could not be looked for",
        path,
    ))
}

/// Whether `keys` open the database at `path`, or there is none (see [`holds_database`]). Only the
/// first page is read, so damage further in does not hide which key is the right one. Damage to the
/// first page cannot be told from a wrong key.
fn opens_database(path: &Path, keys: &KeySet) -> Result<bool> {
    let probe = || {
        let connection =
            rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.execute_batch(&keys.db_key().key_pragma())?;
        connection.query_row("PRAGMA schema_version", [], |_| Ok(()))
    };
    if !has_database(path)? {
        return Ok(true);
    }
    match probe() {
        Ok(()) => Ok(true),
        Err(source) => match source.sqlite_error_code() {
            Some(ErrorCode::NotADatabase) => Ok(false),
            // SQLite looks at what the first page says, here that the file is longer than it is,
            // only once the key has authenticated that page.
            Some(ErrorCode::DatabaseCorrupt) => Ok(true),
            _ => Err(BackupError::ProbeDatabase {
                path: path.to_owned(),
                source,
            }),
        },
    }
}

/// Takes the chain keys that `kek`, of the fingerprint `current`, opens from the headers into the
/// index, and what the files hash to with those headers. A base whose file is missing keeps its old
/// wrap and so shows as archived under the old passkey.
///
/// A file whose payload does not decrypt keeps the hash recorded for it, so that a check still
/// names it as damaged and takes a good copy that is put back.
fn adopt_headers(backups_dir: &Path, kek: &[u8; 32], current: &str) -> Result<()> {
    let index_path = backups_dir.join("index.json");
    let mut index = load_index(&index_path)?;
    let mut adopted = false;
    for entry in &mut index.entries {
        let Some(FingerprintField::Known(fingerprint)) = &entry.kek_fingerprint else {
            continue;
        };
        let under_another = fingerprint != current;
        if !backups_dir.join(&entry.filename).exists() {
            continue;
        }
        let bytes = read_backup_file(&backups_dir.join(&entry.filename))?;
        let Some((wrapped, payload)) = decode_base_blob(&bytes) else {
            continue;
        };
        let Ok(dek) = unwrap_dek(&wrapped, kek) else {
            continue;
        };
        // A chain already under `current` differs too when a good copy with an older header was put
        // back and `restore_headers` gave it the header of today.
        let file_hash = hash_bytes(&bytes);
        if entry.file_hash != file_hash && decrypt_payload(payload, &dek).is_ok() {
            entry.file_hash = file_hash;
            entry.stored_size = bytes.len() as u64;
            adopted = true;
        }
        if under_another {
            entry.wrapped_dek = Some(wrapped);
            entry.kek_fingerprint = Some(FingerprintField::Known(current.to_owned()));
            adopted = true;
        }
    }
    if adopted {
        save_index(&index_path, &index)?;
        kill_point::reached("index");
    }
    Ok(())
}

/// Puts the chain keys that `kek` opens from the index back into the headers. The payloads never
/// changed, and the index holds the wraps the headers had.
fn restore_headers(backups_dir: &Path, kek: &[u8; 32]) -> Result<()> {
    let index = load_index(&backups_dir.join("index.json"))?;
    for entry in &index.entries {
        if let Some(wrapped) = &entry.wrapped_dek
            && unwrap_dek(wrapped, kek).is_ok()
            && backups_dir.join(&entry.filename).exists()
        {
            embed_wrap(backups_dir, entry, wrapped)?;
        }
    }
    Ok(())
}

/// Undoes the index an older build saved before the database had changed: puts its copy of the
/// one before back, when only the copy has chains under `current`, the fingerprint of the key
/// that opens the database. The copy itself stays until the headers are back too, since it can be
/// the only sign that they are not.
///
/// The copy was never flushed, so a power cut may have left it cut short. The index then stays,
/// and chains the older build had already moved in it open with the new passkey only.
fn restore_index_from_sidecar(backups_dir: &Path, current: &str) -> Result<()> {
    let sidecar = sidecar_path(backups_dir);
    let index_path = backups_dir.join("index.json");
    let has_current = |index: &BackupIndex| {
        index
            .entries
            .iter()
            .any(|entry| is_base_under(entry, current))
    };
    let copy = match load_index(&sidecar) {
        Ok(copy) => copy,
        // Not as an index that cannot be read, which a rebuild would replace.
        Err(BackupError::IndexRead { path, source }) => {
            return Err(BackupError::io(
                "a file of the backups could not be read",
                &path,
            )(source));
        }
        Err(error) => {
            tracing::warn!(error = %error_chain(&error), "backup.rekey.index_copy_damaged");
            return Ok(());
        }
    };
    if has_current(&copy) && !load_index(&index_path).is_ok_and(|index| has_current(&index)) {
        save_index(&index_path, &copy)?;
        kill_point::reached("index");
    }
    Ok(())
}

fn is_base_under(entry: &BackupEntry, fingerprint: &str) -> bool {
    entry.entry_type == BackupType::Base
        && matches!(&entry.kek_fingerprint, Some(FingerprintField::Known(known)) if known == fingerprint)
}

/// The key of the chain based on `entry`, from the index. The index's copy is the one an
/// interrupted change falls back to, so a header that holds another key errors with
/// [`BackupError::RekeyHeaderMismatch`] rather than be replaced. A header `kek` does not open was
/// left by an older build that was killed before its journal.
fn chain_dek(backups_dir: &Path, entry: &BackupEntry, kek: &[u8; 32]) -> Result<[u8; 32]> {
    let wrapped = entry
        .wrapped_dek
        .as_ref()
        .ok_or_else(|| BackupError::MissingWrappedDek {
            id: entry.id.clone(),
        })?;
    let dek = unwrap_dek(wrapped, kek).map_err(|source| BackupError::RekeyUnwrapDek {
        id: entry.id.clone(),
        source: Box::new(source),
    })?;
    let bytes = read_backup_file(&backups_dir.join(&entry.filename))?;
    if let Some((header, _)) = decode_base_blob(&bytes)
        && unwrap_dek(&header, kek).is_ok_and(|header_dek| header_dek != dek)
    {
        return Err(BackupError::RekeyHeaderMismatch {
            id: entry.id.clone(),
        });
    }
    Ok(dek)
}

/// Writes `wrapped` ahead of the payload of the base `entry`, unless its header already holds it.
fn embed_wrap(backups_dir: &Path, entry: &BackupEntry, wrapped: &WrappedDek) -> Result<()> {
    let bytes = read_backup_file(&backups_dir.join(&entry.filename))?;
    let payload = match decode_base_blob(&bytes) {
        Some((header, _)) if header == *wrapped => return Ok(()),
        Some((_, payload)) => payload,
        None => &bytes,
    };
    let path = backups_dir.join(&entry.filename);
    write_atomic(&path, &encode_base_blob(wrapped, payload)?).map_err(BackupError::write(
        "a backup file could not be rewritten",
        &path,
    ))?;
    kill_point::reached("base header");
    Ok(())
}

fn sync(backups_dir: &Path) -> Result<()> {
    sync_dir(backups_dir).map_err(BackupError::io(
        "a change could not be flushed to disk",
        backups_dir,
    ))
}

/// Removes the file at `path` if there is one; `change` names that to [`kill_point`].
fn remove(path: &Path, change: &'static str) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            kill_point::reached(change);
            Ok(())
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(BackupError::io(
            "a file of the backups could not be removed",
            path,
        )(source)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::encrypt_payload;
    use crate::index::{BackupIndex, SCHEMA_VERSION, backup_filename};
    use crate::test_support::key_set;
    use chrono::Utc;
    use tempfile::TempDir;

    /// Type-3 base plus a diff encrypted under the same chain DEK.
    fn make_populated_with_diff(
        data_dir: &Path,
        passkey: &str,
    ) -> ([u8; 32], [u8; 32], String, String) {
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        let kek = *key_set(data_dir, passkey).backup_key();
        let dek = [7u8; 32];

        let base_plain = b"base-database-bytes";
        let base_compressed = crate::diff::compress(base_plain).unwrap();
        let base_payload = encrypt_payload(&base_compressed, &dek).unwrap();
        let base_id = "20260421T040000.000Z".to_string();
        let base_filename = backup_filename(&base_id, &crate::index::BackupFileKind::Base);
        let base_wrapped = wrap_dek(&dek, &kek).unwrap();
        let base_blob = encode_base_blob(&base_wrapped, &base_payload).unwrap();
        write_atomic(&backups_dir.join(&base_filename), &base_blob).unwrap();

        let final_plain = b"base-database-bytes-with-diff";
        let patch = crate::diff::compute_diff(base_plain, final_plain);
        let diff_compressed = crate::diff::compress(&patch).unwrap();
        let diff_payload = encrypt_payload(&diff_compressed, &dek).unwrap();
        let diff_id = "20260421T040001.000Z".to_string();
        let diff_filename = backup_filename(
            &diff_id,
            &crate::index::BackupFileKind::Diff {
                base_id: base_id.clone(),
            },
        );
        write_atomic(&backups_dir.join(&diff_filename), &diff_payload).unwrap();

        let base_entry = BackupEntry {
            id: base_id.clone(),
            entry_type: BackupType::Base,
            filename: base_filename,
            base_id: None,
            plaintext_hash: hash_bytes(base_plain),
            file_hash: hash_bytes(&base_blob),
            plaintext_size: base_plain.len() as u64,
            stored_size: base_blob.len() as u64,
            encrypted: true,
            created_at: Utc::now(),
            wrapped_dek: Some(base_wrapped),
            kek_fingerprint: Some(FingerprintField::Known(compute_kek_fingerprint(&kek))),
        };
        let diff_entry = BackupEntry {
            id: diff_id.clone(),
            entry_type: BackupType::Diff,
            filename: diff_filename,
            base_id: Some(base_id.clone()),
            plaintext_hash: hash_bytes(final_plain),
            file_hash: hash_bytes(&diff_payload),
            plaintext_size: final_plain.len() as u64,
            stored_size: diff_payload.len() as u64,
            encrypted: true,
            created_at: Utc::now(),
            wrapped_dek: None,
            kek_fingerprint: None,
        };
        let index = BackupIndex {
            version: SCHEMA_VERSION,
            unusable: Vec::new(),
            entries: vec![base_entry, diff_entry],
        };
        save_index(&backups_dir.join("index.json"), &index).unwrap();
        (kek, dek, base_id, diff_id)
    }

    /// The header wrap of the base `id`.
    fn header(backups_dir: &Path, index: &BackupIndex, id: &str) -> WrappedDek {
        let base = index.find_entry(id).unwrap();
        let bytes = std::fs::read(backups_dir.join(&base.filename)).unwrap();
        decode_base_blob(&bytes).expect("type-3 base").0
    }

    #[test]
    fn prepare_rekey_skips_entries_whose_fingerprint_does_not_match_old_kek() {
        // When the wrong key is passed as the old one, no entry fingerprint matches it,
        // so nothing is re-wrapped and no journal is written.
        let tmp = TempDir::new().unwrap();
        let _ = make_populated_with_diff(tmp.path(), "old-pw");

        prepare_rekey(
            tmp.path(),
            &key_set(tmp.path(), "wrong"),
            &key_set(tmp.path(), "new-pw"),
        )
        .unwrap();

        assert!(!journal_path(&tmp.path().join("backups")).exists());
    }

    #[test]
    fn a_key_that_is_neither_old_nor_new_is_refused_with_the_manual_steps() {
        let tmp = TempDir::new().unwrap();
        make_populated_with_diff(tmp.path(), "old-pw");
        let other = key_set(tmp.path(), "other");
        prepare_rekey(
            tmp.path(),
            &key_set(tmp.path(), "old-pw"),
            &key_set(tmp.path(), "new-pw"),
        )
        .unwrap();
        let backups_dir = tmp.path().join("backups");
        let refusal = || {
            settle_rekey(tmp.path(), Some(&other))
                .unwrap_err()
                .to_string()
        };
        let journal = journal_path(&backups_dir);

        let without_sidecar = refusal();
        std::fs::write(sidecar_path(&backups_dir), "").unwrap();
        let with_sidecar = refusal();

        assert!(without_sidecar.contains("check the passkey and try again"));
        assert!(
            without_sidecar.ends_with(&format!(
                "abandon the change by hand: delete '{}' to remove the journal.",
                journal.display()
            )),
            "{without_sidecar}"
        );
        assert!(
            with_sidecar.ends_with(&format!(
                "abandon the change by hand: (1) rename '{}' over '{}' to restore the \
                 index from before the change, (2) delete '{}' to remove the journal.",
                sidecar_path(&backups_dir).display(),
                backups_dir.join("index.json").display(),
                journal.display()
            )),
            "{with_sidecar}"
        );
        assert!(journal.exists());
    }

    #[test]
    fn a_rekey_rewrites_only_the_wraps_and_the_old_key_opens_none_of_them() {
        let tmp = TempDir::new().unwrap();
        let (old_kek, dek, base_id, diff_id) = make_populated_with_diff(tmp.path(), "old-pw");
        let new_keys = key_set(tmp.path(), "new-pw");
        let new_kek = *new_keys.backup_key();
        let backups_dir = tmp.path().join("backups");
        let files = |index: &BackupIndex| {
            let read = |id: &str| {
                std::fs::read(backups_dir.join(&index.find_entry(id).unwrap().filename)).unwrap()
            };
            let payload = decode_base_blob(&read(&base_id)).unwrap().1.to_vec();
            (payload, read(&diff_id))
        };
        let before = files(&load_index(&backups_dir.join("index.json")).unwrap());

        prepare_rekey(
            tmp.path(),
            &key_set(tmp.path(), "old-pw"),
            &key_set(tmp.path(), "new-pw"),
        )
        .unwrap();
        settle_rekey(tmp.path(), Some(&new_keys)).unwrap();

        let index = load_index(&backups_dir.join("index.json")).unwrap();
        assert_eq!(files(&index), before, "no ciphertext changed");
        let in_index = index.find_entry(&base_id).unwrap().wrapped_dek.clone();
        let in_header = header(&backups_dir, &index, &base_id);
        assert_eq!(in_index.as_ref(), Some(&in_header));
        assert_eq!(unwrap_dek(&in_header, &new_kek).unwrap(), dek);
        for id in [&base_id, &diff_id] {
            let point = index.point(id).unwrap();
            assert!(
                crate::restore::replay(&backups_dir, point, Some(&old_kek)).is_err(),
                "{id} must not open with the old key"
            );
        }
    }

    #[test]
    fn a_header_holding_another_key_than_the_index_stops_the_rekey_before_it_writes() {
        let tmp = TempDir::new().unwrap();
        let (old_kek, _dek, base_id, _diff_id) = make_populated_with_diff(tmp.path(), "old-pw");
        let backups_dir = tmp.path().join("backups");
        let mut index = load_index(&backups_dir.join("index.json")).unwrap();
        let in_header = header(&backups_dir, &index, &base_id);
        index.entries[0].wrapped_dek = Some(wrap_dek(&[1; 32], &old_kek).unwrap());
        save_index(&backups_dir.join("index.json"), &index).unwrap();

        let error = prepare_rekey(
            tmp.path(),
            &key_set(tmp.path(), "old-pw"),
            &key_set(tmp.path(), "new-pw"),
        )
        .unwrap_err();

        assert!(
            matches!(&error, BackupError::RekeyHeaderMismatch { id } if *id == base_id),
            "{error:?}"
        );
        assert!(!journal_path(&backups_dir).exists());
        assert_eq!(header(&backups_dir, &index, &base_id), in_header);
    }

    #[test]
    fn a_chain_whose_file_has_gone_does_not_stop_the_others_from_being_settled() {
        let tmp = TempDir::new().unwrap();
        let (_old_kek, _dek, base_id, _diff_id) = make_populated_with_diff(tmp.path(), "old-pw");
        let new_keys = key_set(tmp.path(), "new-pw");
        let new_kek = *new_keys.backup_key();
        let backups_dir = tmp.path().join("backups");
        let index_path = backups_dir.join("index.json");
        let mut index = load_index(&index_path).unwrap();
        let mut second = index.entries[0].clone();
        second.id = "20260421T050000.000Z".to_owned();
        second.filename = backup_filename(&second.id, &crate::index::BackupFileKind::Base);
        let gone = backups_dir.join(&index.entries[0].filename);
        std::fs::copy(&gone, backups_dir.join(&second.filename)).unwrap();
        let second_id = second.id.clone();
        index.entries.push(second);
        save_index(&index_path, &index).unwrap();
        prepare_rekey(
            tmp.path(),
            &key_set(tmp.path(), "old-pw"),
            &key_set(tmp.path(), "new-pw"),
        )
        .unwrap();
        std::fs::remove_file(gone).unwrap();

        settle_rekey(tmp.path(), Some(&new_keys)).unwrap();

        let index = load_index(&index_path).unwrap();
        let fingerprint = |id: &str| index.find_entry(id).unwrap().kek_fingerprint.clone();
        let new = Some(FingerprintField::Known(compute_kek_fingerprint(&new_kek)));
        assert_eq!(fingerprint(&second_id), new);
        assert_ne!(fingerprint(&base_id), new, "nothing shows its key changed");
        assert!(!journal_path(&backups_dir).exists());
    }

    #[test]
    fn rebuilding_the_index_settles_a_pending_rekey_first() {
        let tmp = TempDir::new().unwrap();
        make_populated_with_diff(tmp.path(), "old-pw");
        let old_keys = key_set(tmp.path(), "old-pw");
        prepare_rekey(tmp.path(), &old_keys, &key_set(tmp.path(), "new-pw")).unwrap();
        let backups_dir = tmp.path().join("backups");

        let (index, warnings) =
            crate::snapshot::rebuild_index(&backups_dir, Some(&old_keys)).unwrap();

        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(
            index.entries[0].kek_fingerprint,
            Some(FingerprintField::Known(compute_kek_fingerprint(
                old_keys.backup_key()
            )))
        );
        assert!(!journal_path(&backups_dir).exists());

        // An index that cannot be read has no wraps to put back, and a rebuild replaces it.
        prepare_rekey(tmp.path(), &old_keys, &key_set(tmp.path(), "new-pw")).unwrap();
        std::fs::write(backups_dir.join("index.json"), "not an index").unwrap();
        let (index, _) = crate::snapshot::rebuild_index(&backups_dir, Some(&old_keys)).unwrap();
        assert_eq!(index.entries.len(), 2);
        assert_eq!(
            index.entries[0].kek_fingerprint,
            Some(FingerprintField::Unknown),
            "only the new passkey, given as an archived one, opens it"
        );
    }
}
