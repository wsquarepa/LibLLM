//! Backup index types and persistence for tracking backup chains.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use adamantine_core::crypto::{KeySet, sync_dir, write_atomic};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::crypto::compute_kek_fingerprint;
use crate::error::{BackupError, Result};
use crate::format::file_has_header;

mod base64_bytes {
    use base64::engine::{Engine, general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<u8>, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        match value {
            serde_json::Value::String(s) => STANDARD.decode(&s).map_err(D::Error::custom),
            serde_json::Value::Array(arr) => arr
                .iter()
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(|| D::Error::custom("blob array element is not a valid byte"))
                })
                .collect(),
            _ => Err(D::Error::custom(
                "blob must be a base64 string or byte array",
            )),
        }
    }
}

/// Whether a backup entry is a full base snapshot or an incremental diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupType {
    Base,
    Diff,
}

impl fmt::Display for BackupType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupType::Base => f.write_str("base"),
            BackupType::Diff => f.write_str("diff"),
        }
    }
}

/// Identifies which key-encryption key wrapped the data-encryption key for a backup chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FingerprintField {
    Known(String),
    Unknown,
}

impl serde::Serialize for FingerprintField {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            FingerprintField::Known(hex) => s.serialize_str(&format!("known:{hex}")),
            FingerprintField::Unknown => s.serialize_str("unknown"),
        }
    }
}

impl<'de> serde::Deserialize<'de> for FingerprintField {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        if raw == "unknown" {
            return Ok(FingerprintField::Unknown);
        }
        if let Some(hex) = raw.strip_prefix("known:") {
            if hex.is_empty() {
                return Err(serde::de::Error::custom("empty fingerprint hex"));
            }
            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(serde::de::Error::custom(
                    "fingerprint contains non-hex characters",
                ));
            }
            return Ok(FingerprintField::Known(hex.to_string()));
        }
        Err(serde::de::Error::custom(
            "fingerprint field is neither `unknown` nor `known:<hex>`",
        ))
    }
}

/// DEK (data-encryption key) encrypted under a KEK (key-encryption key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedDek {
    /// Output of `crypto::encrypt_payload(dek_bytes, kek)`; XChaCha20-Poly1305
    /// nonce is embedded in the first 24 bytes of this blob.
    #[serde(with = "base64_bytes")]
    pub blob: Vec<u8>,
}

/// Metadata for a single backup file: type, hashes, sizes, and timestamps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub entry_type: BackupType,
    pub filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
    /// The hash of the database the point restores to, or empty for a point of a chain under
    /// an unknown key that Rebuild index could not read (see [`expected_plaintext_hash`]).
    pub plaintext_hash: String,
    pub file_hash: String,
    pub plaintext_size: u64,
    pub stored_size: u64,
    pub encrypted: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapped_dek: Option<WrappedDek>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kek_fingerprint: Option<FingerprintField>,
}

/// The content hash a replay of `entry`, in the chain whose base is `root`, must match, or
/// `None` when there is nothing to match: Rebuild index could not read a chain under a key it
/// could not identify, so its points record none. Every other point is held to its recorded
/// hash, an empty one included, which then never matches, because the content hash is the only
/// end-to-end check that a chain's patches were applied to the right base.
pub fn expected_plaintext_hash<'a>(root: &BackupEntry, entry: &'a BackupEntry) -> Option<&'a str> {
    let unread =
        root.kek_fingerprint == Some(FingerprintField::Unknown) && entry.plaintext_hash.is_empty();
    (!unread).then_some(entry.plaintext_hash.as_str())
}

/// The size of the database `entry`, in the chain whose base is `root`, restores to, or `None`
/// for a point Rebuild index could not read, which records no size.
pub fn known_plaintext_size(root: &BackupEntry, entry: &BackupEntry) -> Option<u64> {
    expected_plaintext_hash(root, entry).map(|_| entry.plaintext_size)
}

/// The persistent backup index: a versioned list of all backup entries in chronological order.
#[derive(Debug, Serialize, Deserialize)]
pub struct BackupIndex {
    pub version: u32,
    pub entries: Vec<BackupEntry>,
    /// The ids of the backup files the rebuild that made this index could not use, which tells
    /// them from files the index lost. Only looked at while `entries` is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unusable: Vec<String>,
}

/// On-disk schema version for the backup index. Version 2 introduces per-chain DEK wrapping.
/// Version 3 embeds the wrapped DEK in the base-file header for self-describing recovery.
pub const SCHEMA_VERSION: u32 = 3;

impl Default for BackupIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl BackupIndex {
    pub fn new() -> Self {
        Self {
            version: SCHEMA_VERSION,
            entries: Vec::new(),
            unusable: Vec::new(),
        }
    }

    pub fn latest_base(&self) -> Option<&BackupEntry> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.entry_type == BackupType::Base)
    }

    pub fn diffs_since_last_base(&self) -> usize {
        self.entries
            .iter()
            .rev()
            .take_while(|e| e.entry_type == BackupType::Diff)
            .count()
    }

    pub fn find_entry(&self, id: &str) -> Option<&BackupEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub(crate) fn validate_filenames(&self) -> Result<()> {
        for entry in &self.entries {
            if !is_safe_backup_filename(&entry.filename) {
                return Err(BackupError::UnsafeFilename {
                    filename: entry.filename.clone(),
                });
            }
        }
        Ok(())
    }

    /// The backup point `id` with the base it needs.
    ///
    /// Errors with [`BackupError::UnknownPoint`] when there is none, and when its diff names no
    /// base, one that is not in the index, or another diff. No build has written a diff on a
    /// diff, so an index that has one is corrupt.
    pub fn point(&self, id: &str) -> Result<Point<'_>> {
        let entry = self
            .find_entry(id)
            .ok_or_else(|| BackupError::UnknownPoint { id: id.to_owned() })?;
        if entry.entry_type == BackupType::Base {
            return Ok(Point::of_base(entry));
        }
        let base_id = entry
            .base_id
            .as_deref()
            .ok_or_else(|| BackupError::DiffWithoutBase { id: id.to_owned() })?;
        let base = self
            .find_entry(base_id)
            .ok_or_else(|| BackupError::BaseNotFound {
                id: id.to_owned(),
                base_id: base_id.to_owned(),
            })?;
        match base.entry_type {
            BackupType::Base => Ok(Point {
                base,
                diff: Some(entry),
            }),
            BackupType::Diff => Err(BackupError::DiffOnDiff {
                id: id.to_owned(),
                base_id: base_id.to_owned(),
            }),
        }
    }
}

/// A backup point as a restore reads it: a base, or a base and the one diff taken against it.
#[derive(Debug, Clone, Copy)]
pub struct Point<'a> {
    pub base: &'a BackupEntry,
    pub diff: Option<&'a BackupEntry>,
}

impl<'a> Point<'a> {
    pub(crate) fn of_base(base: &'a BackupEntry) -> Self {
        Self { base, diff: None }
    }

    /// The entry of the point itself.
    pub fn entry(self) -> &'a BackupEntry {
        self.diff.unwrap_or(self.base)
    }

    /// The entries of the files the point is restored from.
    pub fn entries(self) -> impl Iterator<Item = &'a BackupEntry> {
        std::iter::once(self.base).chain(self.diff)
    }
}

/// The backup key the chain on `base` opens with: that of `current`, the data directory's keys, or
/// that of `archived` for a chain made under another passkey. `Err` holds what the index says of
/// that passkey's key when `archived` is needed and not given. Without `current` there is no key,
/// whatever the chain.
pub fn chain_key<'k, 'b>(
    base: &'b BackupEntry,
    current: Option<&'k KeySet>,
    archived: Option<&'k KeySet>,
) -> std::result::Result<Option<&'k [u8; 32]>, &'b FingerprintField> {
    let Some(current) = current.map(KeySet::backup_key) else {
        return Ok(None);
    };
    let made_with = match &base.kek_fingerprint {
        None => return Ok(Some(current)),
        Some(FingerprintField::Known(fingerprint))
            if *fingerprint == compute_kek_fingerprint(current) =>
        {
            return Ok(Some(current));
        }
        Some(other) => other,
    };
    match archived {
        Some(archived) => Ok(Some(archived.backup_key())),
        None => Err(made_with),
    }
}

/// Which key a chain was encrypted with, compared to the key the data directory uses now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStatus {
    /// The chain's key fingerprint is the current one.
    Current,
    /// The chain was made under an earlier passkey whose key has this fingerprint.
    Archived(String),
    /// The chain was made under an earlier passkey that left no usable fingerprint.
    ArchivedUnknown,
    /// The chain carries no fingerprint at all: it is not encrypted.
    Unencrypted,
    /// The point is an encrypted diff whose base is not in the index, so which key the chain
    /// was made with is unknown.
    BaseMissing,
}

impl KeyStatus {
    /// Whether the chain opens only with another passkey than the directory uses now.
    pub fn is_archived(&self) -> bool {
        matches!(self, Self::Archived(_) | Self::ArchivedUnknown)
    }
}

/// The base of `entry`'s chain in `index`: `entry` itself for a base, its base for a diff, and
/// `entry` again for a diff whose base is not in `index`.
pub fn chain_root<'a>(index: &'a BackupIndex, entry: &'a BackupEntry) -> &'a BackupEntry {
    match (&entry.entry_type, &entry.base_id) {
        (BackupType::Diff, Some(base_id)) => index.find_entry(base_id).unwrap_or(entry),
        _ => entry,
    }
}

/// Classifies the chain whose base is `root` (see [`chain_root`]) against
/// `current_fingerprint`, the fingerprint of the current backup key, or `None` for a plaintext
/// directory. A diff as `root` is one whose base is missing: only its own `encrypted` flag is
/// known, because a diff records no key fingerprint.
pub fn key_status(root: &BackupEntry, current_fingerprint: Option<&str>) -> KeyStatus {
    if root.entry_type == BackupType::Diff {
        return if root.encrypted {
            KeyStatus::BaseMissing
        } else {
            KeyStatus::Unencrypted
        };
    }
    match &root.kek_fingerprint {
        Some(FingerprintField::Known(fingerprint))
            if Some(fingerprint.as_str()) == current_fingerprint =>
        {
            KeyStatus::Current
        }
        Some(FingerprintField::Known(fingerprint)) => KeyStatus::Archived(fingerprint.clone()),
        Some(FingerprintField::Unknown) => KeyStatus::ArchivedUnknown,
        None => KeyStatus::Unencrypted,
    }
}

/// Generates a backup identifier from the current UTC time.
///
/// Format: "YYYYMMDDTHHmmss.mmmZ" (20 characters, e.g. "20260414T153000.123Z").
/// Millisecond resolution prevents collisions between snapshots taken within the same second.
pub fn generate_backup_id() -> String {
    Utc::now().format(BACKUP_ID_FORMAT).to_string()
}

const BACKUP_ID_FORMAT: &str = "%Y%m%dT%H%M%S.%3fZ";
/// The second-resolution ids written before ids carried milliseconds.
const SECOND_BACKUP_ID_FORMAT: &str = "%Y%m%dT%H%M%SZ";

/// When the backup point `id` was taken, read from the id: a [`generate_backup_id`] id, an
/// older second-resolution one ("20260414T153000Z"), either with the "-1a2b" suffix that
/// separates ids taken in the same millisecond. `None` for an id that carries no such time.
pub fn backup_id_time(id: &str) -> Option<DateTime<Utc>> {
    let stamp = id.split_once('-').map_or(id, |(stamp, _)| stamp);
    [BACKUP_ID_FORMAT, SECOND_BACKUP_ID_FORMAT]
        .into_iter()
        .find_map(|format| NaiveDateTime::parse_from_str(stamp, format).ok())
        .map(|time| time.and_utc())
}

/// What a backup file's name says about the point it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupFileKind {
    /// `<id>-base.bak`.
    Base,
    /// `<id>-diff-<base id>.bak`: a diff that names the base it was taken against.
    Diff { base_id: String },
    /// `<id>-diff.bak`: a diff named before diffs named their base, 3.x ones included. Its base
    /// is the newest base taken before it.
    UnnamedBaseDiff,
}

impl BackupFileKind {
    pub fn backup_type(&self) -> BackupType {
        match self {
            BackupFileKind::Base => BackupType::Base,
            BackupFileKind::Diff { .. } | BackupFileKind::UnnamedBaseDiff => BackupType::Diff,
        }
    }
}

const DIFF_BASE_SEPARATOR: &str = "-diff-";

/// Constructs the filename for a backup file given its id and kind: "20260414T153000Z-base.bak",
/// "20260414T153001Z-diff-20260414T153000Z.bak" or "20260414T153001Z-diff.bak".
pub fn backup_filename(id: &str, kind: &BackupFileKind) -> String {
    match kind {
        BackupFileKind::Base => format!("{id}-base.bak"),
        BackupFileKind::Diff { base_id } => format!("{id}{DIFF_BASE_SEPARATOR}{base_id}.bak"),
        BackupFileKind::UnnamedBaseDiff => format!("{id}-diff.bak"),
    }
}

/// Parses a backup filename written by [`backup_filename`] back into its id and kind.
///
/// Returns None for any filename that does not match one of its patterns. A backup id never
/// holds "-diff", so the first "-diff-" separates a diff's id from its base's.
pub fn parse_backup_filename(filename: &str) -> Option<(String, BackupFileKind)> {
    let stem = filename.strip_suffix(".bak")?;
    if let Some((id, base_id)) = stem.split_once(DIFF_BASE_SEPARATOR) {
        return (!id.is_empty() && !base_id.is_empty()).then(|| {
            (
                id.to_owned(),
                BackupFileKind::Diff {
                    base_id: base_id.to_owned(),
                },
            )
        });
    }
    let (id, type_str) = stem.rsplit_once('-')?;
    let kind = match type_str {
        "base" => BackupFileKind::Base,
        "diff" => BackupFileKind::UnnamedBaseDiff,
        _ => return None,
    };
    Some((id.to_owned(), kind))
}

/// The id of every file in `backups_dir` named as a backup, whatever the index lists. A name whose
/// id does not say when it was taken (see [`backup_id_time`]), such as another program's
/// "mysql-base.bak", is not one: no build has written it, and a rebuild skips it. A missing
/// directory has none. Errors with [`BackupError::Io`] when the directory cannot be read.
pub fn backup_file_ids(backups_dir: &Path) -> Result<HashSet<String>> {
    let unreadable = BackupError::io("the backups folder could not be read", backups_dir);
    let entries = match std::fs::read_dir(backups_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(error) => return Err(unreadable(error)),
    };
    let mut ids = HashSet::new();
    for entry in entries {
        if let Some((id, _)) =
            parse_backup_filename(&entry.map_err(&unreadable)?.file_name().to_string_lossy())
            && backup_id_time(&id).is_some()
        {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// Whether a full backup in `backups_dir` says on its own that it is encrypted, whatever the index
/// lists. Reads only the first bytes of each, so it stays cheap beside large backups. An encrypted
/// one from before those files carried a header looks like a damaged one and does not count, and nor
/// does a diff, which never carries one. A missing directory has none. Errors with [`BackupError::Io`], which names the directory or the
/// file that cannot be read.
pub fn holds_encrypted_base(backups_dir: &Path) -> Result<bool> {
    for id in backup_file_ids(backups_dir)? {
        let base = backups_dir.join(backup_filename(&id, &BackupFileKind::Base));
        match file_has_header(&base) {
            Ok(false) => {}
            Ok(true) => return Ok(true),
            // The id is that of a diff.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(BackupError::io("a backup file could not be read", &base)(
                    error,
                ));
            }
        }
    }
    Ok(false)
}

/// Returns true when `name` is safe to use as a backup filename inside the backups directory.
///
/// Rejects empty strings, path separators, parent-directory references, absolute paths, and
/// ASCII control characters so that `Path::join(&name)` cannot escape the backups directory
/// and filenames cannot inject terminal escape sequences into rebuild warnings.
pub fn is_safe_backup_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && name != "."
        && name != ".."
        && !std::path::Path::new(name).is_absolute()
        && !name.chars().any(|c| c.is_ascii_control())
}

/// Loads a `BackupIndex` from the given path.
///
/// Returns an empty index at `SCHEMA_VERSION` when the file does not exist.
/// Returns an error if any entry contains an unsafe filename (absolute path, `..`, separators).
///
/// Low-level load with no migrations. Use [`open_index_read_only`] for read-only
/// access to a live index or [`open_index`] when holding the writer lock.
pub fn load_index(path: &Path) -> Result<BackupIndex> {
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BackupIndex::new()),
        Err(source) => {
            return Err(BackupError::IndexRead {
                path: path.to_owned(),
                source,
            });
        }
    };

    let index: BackupIndex =
        serde_json::from_slice(&data).map_err(|source| BackupError::IndexParse {
            path: path.to_owned(),
            source: source.into(),
        })?;

    index.validate_filenames()?;
    Ok(index)
}

/// Opens the index at `path` without writing. A missing index returns an empty index.
///
/// While a passkey change is pending (see [`crate::rekey::change_is_pending`]), the index lists every
/// point, but the keys and file hashes it has for them can be those from before the change.
///
/// Returns [`BackupError::IndexOutdated`] if the index requires migration. Index read, parse, and
/// validation errors are propagated.
pub fn open_index_read_only(path: &Path) -> Result<BackupIndex> {
    let index = load_index(path)?;
    if index.version < SCHEMA_VERSION {
        return Err(BackupError::IndexOutdated {
            path: path.to_owned(),
            version: index.version,
            current: SCHEMA_VERSION,
        });
    }
    Ok(index)
}

/// Persists a `BackupIndex` to the given path using an atomic write.
pub fn save_index(path: &Path, index: &BackupIndex) -> Result<()> {
    let data = serde_json::to_vec_pretty(index).map_err(|source| BackupError::Json {
        action: "failed to serialize index",
        source: source.into(),
    })?;
    write_atomic(path, &data).map_err(BackupError::write(
        "the list of backup points could not be written",
        path,
    ))
}

/// Loads an index under the caller's writer lock, settling any pending passkey change (see
/// [`crate::rekey::settle_rekey`] for what it refuses) and persisting any pending migrations.
/// Callers without keys (e.g., unencrypted data dirs, or ops that will only read raw file
/// hashes) pass `None`; in that case only the unencrypted migration branch runs.
pub fn open_index(path: &Path, keys: Option<&KeySet>) -> Result<BackupIndex> {
    let backups_dir = path.parent().ok_or_else(|| BackupError::NoParent {
        path: path.to_owned(),
    })?;
    let data_dir = backups_dir.parent().ok_or_else(|| BackupError::NoParent {
        path: backups_dir.to_owned(),
    })?;
    crate::rekey::settle_rekey(data_dir, keys)?;
    let mut index = load_index(path)?;
    let starting_version = index.version;
    crate::migrations::run_migrations(&mut index, backups_dir, keys.map(KeySet::backup_key))?;
    if index.version != starting_version {
        // A migrated index must not outlive, in a power cut, the files it describes.
        sync_dir(backups_dir).map_err(BackupError::io(
            "a change could not be flushed to disk",
            backups_dir,
        ))?;
        save_index(path, &index)?;
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::key_set;
    use tempfile::TempDir;

    fn make_base_entry(id: &str) -> BackupEntry {
        BackupEntry {
            id: id.to_string(),
            entry_type: BackupType::Base,
            filename: backup_filename(id, &BackupFileKind::Base),
            base_id: None,
            plaintext_hash: "aabbcc".to_string(),
            file_hash: "ddeeff".to_string(),
            plaintext_size: 1024,
            stored_size: 512,
            encrypted: true,
            created_at: Utc::now(),
            wrapped_dek: None,
            kek_fingerprint: None,
        }
    }

    fn make_diff_entry(id: &str, base_id: &str) -> BackupEntry {
        BackupEntry {
            id: id.to_string(),
            entry_type: BackupType::Diff,
            filename: backup_filename(
                id,
                &BackupFileKind::Diff {
                    base_id: base_id.to_owned(),
                },
            ),
            base_id: Some(base_id.to_string()),
            plaintext_hash: "112233".to_string(),
            file_hash: "445566".to_string(),
            plaintext_size: 100,
            stored_size: 50,
            encrypted: false,
            created_at: Utc::now(),
            wrapped_dek: None,
            kek_fingerprint: None,
        }
    }

    #[test]
    fn a_backup_id_gives_the_time_it_was_taken() {
        let at = |text: &str| Some(text.parse::<DateTime<Utc>>().unwrap());

        assert_eq!(
            backup_id_time("20260414T153000.123Z"),
            at("2026-04-14T15:30:00.123Z")
        );
        assert_eq!(
            backup_id_time("20260414T153000.123Z-1a2b"),
            at("2026-04-14T15:30:00.123Z")
        );
        assert_eq!(
            backup_id_time("20260414T153000Z"),
            at("2026-04-14T15:30:00Z")
        );
        assert!(backup_id_time(&generate_backup_id()).is_some());
        assert_eq!(backup_id_time("stray"), None);
    }

    #[test]
    fn round_trip_base_entry() {
        let entry = make_base_entry("20260414T153000Z");
        let json = serde_json::to_string(&entry).unwrap();
        let restored: BackupEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.id, entry.id);
        assert_eq!(restored.entry_type, BackupType::Base);
        assert!(restored.base_id.is_none());
        // base_id must not appear in JSON for base entries
        assert!(!json.contains("base_id"));
    }

    #[test]
    fn generate_id_format() {
        let id = generate_backup_id();
        assert_eq!(id.len(), 20, "id must be 20 characters: {id}");
        assert!(id.ends_with('Z'), "id must end with Z: {id}");
        assert!(id.contains('T'), "id must contain T: {id}");
        assert!(
            id.contains('.'),
            "id must contain millisecond separator: {id}"
        );
    }

    #[test]
    fn generate_id_millisecond_resolution_differs_across_ms_boundary() {
        let id1 = generate_backup_id();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let id2 = generate_backup_id();
        assert_ne!(
            id1, id2,
            "ids separated by 2ms must differ: id1={id1} id2={id2}"
        );
    }

    #[test]
    fn every_backup_file_kind_parses_back_from_its_name() {
        let id = "20260414T153001.000Z-0001";
        for (kind, name) in [
            (BackupFileKind::Base, "20260414T153001.000Z-0001-base.bak"),
            (
                BackupFileKind::Diff {
                    base_id: "20260414T153000.000Z-0002".to_owned(),
                },
                "20260414T153001.000Z-0001-diff-20260414T153000.000Z-0002.bak",
            ),
            (
                BackupFileKind::UnnamedBaseDiff,
                "20260414T153001.000Z-0001-diff.bak",
            ),
        ] {
            assert_eq!(backup_filename(id, &kind), name);
            assert_eq!(parse_backup_filename(name), Some((id.to_owned(), kind)));
        }
    }

    #[test]
    fn parse_backup_filename_invalid() {
        assert!(parse_backup_filename("notafile.txt").is_none());
        assert!(parse_backup_filename("20260414T153000Z-unknown.bak").is_none());
        assert!(parse_backup_filename("").is_none());
        assert!(parse_backup_filename("nodash.bak").is_none());
        assert!(parse_backup_filename("20260414T153000Z-diff-.bak").is_none());
        assert!(parse_backup_filename("-diff-20260414T153000Z.bak").is_none());
        assert!(parse_backup_filename("index.json.pre-rebuild.bak").is_none());
    }

    #[test]
    fn load_and_save_index_file_round_trip() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("index.json");

        let mut index = BackupIndex::new();
        index.entries.push(make_base_entry("20260414T153000Z"));
        index
            .entries
            .push(make_diff_entry("20260414T153001Z", "20260414T153000Z"));

        save_index(&path, &index).unwrap();

        let loaded = load_index(&path).unwrap();
        assert_eq!(loaded.version, SCHEMA_VERSION);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.entries[0].id, "20260414T153000Z");
        assert_eq!(loaded.entries[1].id, "20260414T153001Z");
    }

    #[test]
    fn load_index_returns_empty_when_file_missing() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nonexistent.json");

        let index = load_index(&path).unwrap();
        assert_eq!(index.version, SCHEMA_VERSION);
        assert!(index.entries.is_empty());
    }

    #[test]
    fn is_safe_backup_filename_accepts_valid_name() {
        assert!(is_safe_backup_filename("20260414T073656Z-base.bak"));
        assert!(is_safe_backup_filename("20260414T073656Z-diff.bak"));
        assert!(is_safe_backup_filename("20260414T073656.123Z-base.bak"));
        assert!(is_safe_backup_filename("20260414T073656.123Z-diff.bak"));
    }

    #[test]
    fn is_safe_backup_filename_rejects_unsafe_names() {
        assert!(!is_safe_backup_filename(""));
        assert!(!is_safe_backup_filename("."));
        assert!(!is_safe_backup_filename(".."));
        assert!(!is_safe_backup_filename("../evil"));
        assert!(!is_safe_backup_filename("/etc/passwd"));
        assert!(!is_safe_backup_filename("sub/dir"));
        assert!(!is_safe_backup_filename("back\\slash"));
    }

    #[test]
    fn is_safe_backup_filename_rejects_ascii_control_chars() {
        assert!(!is_safe_backup_filename("evil\x1b[31m-base.bak"));
        assert!(!is_safe_backup_filename("evil\n-base.bak"));
        assert!(!is_safe_backup_filename("evil\t-base.bak"));
        assert!(!is_safe_backup_filename("evil\x00-base.bak"));
        assert!(!is_safe_backup_filename("evil\x7f-base.bak"));
        assert!(!is_safe_backup_filename("\x1b[2J20260414T073656Z-base.bak"));
    }

    #[test]
    fn load_index_rejects_unsafe_filename_in_entry() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("index.json");

        let mut index = BackupIndex::new();
        let mut entry = make_base_entry("20260414T153000Z");
        entry.filename = "../evil.bak".to_string();
        index.entries.push(entry);

        save_index(&path, &index).unwrap();

        let result = load_index(&path);
        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("unsafe filename"), "unexpected error: {msg}");
    }

    #[test]
    fn diffs_since_last_base_counts_correctly() {
        let mut index = BackupIndex::new();
        assert_eq!(index.diffs_since_last_base(), 0);

        index.entries.push(make_base_entry("20260414T153000Z"));
        assert_eq!(index.diffs_since_last_base(), 0);

        index
            .entries
            .push(make_diff_entry("20260414T153001Z", "20260414T153000Z"));
        index
            .entries
            .push(make_diff_entry("20260414T153002Z", "20260414T153000Z"));
        assert_eq!(index.diffs_since_last_base(), 2);

        index.entries.push(make_base_entry("20260414T153003Z"));
        assert_eq!(index.diffs_since_last_base(), 0);

        index
            .entries
            .push(make_diff_entry("20260414T153004Z", "20260414T153003Z"));
        assert_eq!(index.diffs_since_last_base(), 1);
    }

    #[test]
    fn latest_base_returns_most_recent() {
        let mut index = BackupIndex::new();
        assert!(index.latest_base().is_none());

        index.entries.push(make_base_entry("20260414T150000Z"));
        index
            .entries
            .push(make_diff_entry("20260414T150001Z", "20260414T150000Z"));
        index.entries.push(make_base_entry("20260414T160000Z"));
        index
            .entries
            .push(make_diff_entry("20260414T160001Z", "20260414T160000Z"));

        let base = index.latest_base().unwrap();
        assert_eq!(base.id, "20260414T160000Z");
    }

    #[test]
    fn a_point_is_a_base_or_one_diff_on_a_base() {
        let mut index = BackupIndex::new();
        index.entries.push(make_base_entry("base"));
        index.entries.push(make_diff_entry("diff", "base"));
        index.entries.push(make_diff_entry("diff-on-diff", "diff"));
        index.entries.push(make_diff_entry("orphan", "gone"));
        let mut unnamed = make_diff_entry("unnamed", "");
        unnamed.base_id = None;
        index.entries.push(unnamed);
        let ids = |id: &str| -> Result<Vec<&str>> {
            let point = index.point(id)?;
            assert_eq!(point.entry().id, id);
            Ok(point.entries().map(|entry| entry.id.as_str()).collect())
        };

        assert_eq!(ids("base").unwrap(), ["base"]);
        assert_eq!(ids("diff").unwrap(), ["base", "diff"]);
        assert_eq!(
            ids("diff-on-diff").unwrap_err().to_string(),
            "the backup index is damaged: it says that diff-on-diff needs diff, which is not a \
             full backup; rebuild the index"
        );
        assert!(matches!(
            ids("orphan"),
            Err(BackupError::BaseNotFound { .. })
        ));
        assert!(matches!(
            ids("unnamed"),
            Err(BackupError::DiffWithoutBase { .. })
        ));
        assert!(matches!(
            ids("absent"),
            Err(BackupError::UnknownPoint { .. })
        ));
    }

    #[test]
    fn open_index_runs_migrations_on_outdated_index() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();
        let backups_dir = data_dir.join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        let keys = key_set(data_dir, "pw");

        let plaintext = b"x" as &[u8];
        let id = "20260421T010000.000Z".to_string();
        let filename = backup_filename(&id, &crate::index::BackupFileKind::Base);
        let payload = crate::crypto::encrypt_payload(plaintext, keys.backup_key()).unwrap();
        adamantine_core::crypto::write_atomic(&backups_dir.join(&filename), &payload).unwrap();

        let legacy = BackupIndex {
            version: 1,
            unusable: Vec::new(),
            entries: vec![BackupEntry {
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
            }],
        };
        let index_path = backups_dir.join("index.json");
        save_index(&index_path, &legacy).unwrap();

        let opened = open_index(&index_path, Some(&keys)).unwrap();
        assert_eq!(opened.version, SCHEMA_VERSION);
        assert!(opened.entries[0].wrapped_dek.is_some());
    }
}

#[cfg(test)]
mod wrapped_dek_tests {
    use super::WrappedDek;

    #[test]
    fn blob_serializes_as_base64_string() {
        let w = WrappedDek {
            blob: vec![0xde, 0xad, 0xbe, 0xef],
        };
        let json = serde_json::to_string(&w).unwrap();
        assert!(
            json.contains("\"blob\":\"3q2+7w==\""),
            "unexpected encoding: {json}"
        );
    }

    #[test]
    fn deserializes_old_byte_array_format() {
        // Older builds serialized WrappedDek.blob as a JSON byte array (serde's
        // default Vec<u8> encoding). This test proves the backward-compatible
        // deserializer accepts that legacy format.
        let json = r#"{"blob":[222,173,190,239]}"#;
        let result: std::result::Result<WrappedDek, _> = serde_json::from_str(json);
        let w = result.expect("legacy byte-array format must deserialize without error");
        assert_eq!(w.blob, vec![0xde, 0xad, 0xbe, 0xef]);
    }

    #[test]
    fn deserializes_new_base64_format() {
        let json = r#"{"blob":"3q2+7w=="}"#;
        let w: WrappedDek = serde_json::from_str(json).expect("base64 format must deserialize");
        assert_eq!(w.blob, vec![0xde, 0xad, 0xbe, 0xef]);
    }

    #[test]
    fn rejects_invalid_blob_type() {
        let json = r#"{"blob":42}"#;
        let result: std::result::Result<WrappedDek, _> = serde_json::from_str(json);
        assert!(result.is_err(), "numeric blob must be rejected");
    }
}

#[cfg(test)]
mod fingerprint_field_tests {
    use super::FingerprintField;

    #[test]
    fn serializes_known_as_prefixed_string() {
        let f = FingerprintField::Known("abc12345".into());
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(json, "\"known:abc12345\"");
    }

    #[test]
    fn serializes_unknown_as_literal() {
        let f = FingerprintField::Unknown;
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(json, "\"unknown\"");
    }

    #[test]
    fn deserializes_known() {
        let f: FingerprintField = serde_json::from_str("\"known:deadbeef\"").unwrap();
        assert!(matches!(f, FingerprintField::Known(ref h) if h == "deadbeef"));
    }

    #[test]
    fn deserializes_unknown() {
        let f: FingerprintField = serde_json::from_str("\"unknown\"").unwrap();
        assert!(matches!(f, FingerprintField::Unknown));
    }

    #[test]
    fn rejects_malformed() {
        assert!(serde_json::from_str::<FingerprintField>("\"garbage\"").is_err());
        assert!(serde_json::from_str::<FingerprintField>("\"known:\"").is_err());
    }

    #[test]
    fn rejects_non_hex_characters() {
        assert!(serde_json::from_str::<FingerprintField>("\"known:xyz!\"").is_err());
    }
}
