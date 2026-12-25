//! Snapshot creation pipeline with automatic base/diff decision logic.

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::{KeySet, sync_dir, write_atomic};
use adamantine_core::text::{error_chain, strip_terminal_controls};
use chrono::{DateTime, Utc};

use crate::crypto::{
    compute_kek_fingerprint, decrypt_payload, encrypt_payload, require_salt, unwrap_dek,
};
use crate::error::{BackupError, Result};
use crate::format::{decode_base_blob, encode_base_blob, seal_base};
use crate::hash::hash_bytes;
use crate::index::{
    BackupEntry, BackupFileKind, BackupIndex, BackupType, FingerprintField, Point, WrappedDek,
    backup_file_ids, backup_filename, backup_id_time, generate_backup_id, is_safe_backup_filename,
    load_index, open_index, parse_backup_filename,
};
use crate::restore::{ChainReplayer, OpenedBase, check_content};

/// Creates a new backup snapshot (base or diff) of the database at `data_dir/data.db`.
///
/// Automatically decides between a base and diff snapshot based on the rebase threshold
/// and hard ceiling in `config`, and writes a base when a diff could not be restored, or when the
/// latest base cannot be opened or no longer holds what was backed up: its file and its entry are
/// then left as they are, since a good copy may be put back. Runs retention thinning after writing
/// the snapshot.
pub fn create_snapshot(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<Snapshot> {
    snapshot(data_dir, keys, config, false)
}

/// What [`create_snapshot`] or [`create_snapshot_if_changed`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snapshot {
    Taken {
        /// The latest base could not be opened or held other content, so the point is a new base.
        /// That one and every diff made from it are lost unless a good copy of its file is put back.
        base_unreadable: bool,
    },
    /// The database's plaintext hash matches the newest entry's, so nothing was written.
    /// [`create_snapshot`] writes a point all the same.
    Unchanged,
}

impl Snapshot {
    /// Whether a new base was taken because the latest one is lost (see [`Snapshot::Taken`]).
    pub fn found_base_unreadable(self) -> bool {
        matches!(
            self,
            Self::Taken {
                base_unreadable: true
            }
        )
    }
}

/// Whether there is a database in the file `path`. An empty file counts as none: a database in use
/// holds at least its first page, and SQLite would start a new one in it.
pub fn holds_database(path: &Path) -> std::io::Result<bool> {
    match std::fs::metadata(path) {
        Ok(file) => Ok(file.len() > 0),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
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
    reason = "in an encrypted directory a diff is made only against an encrypted base, and \
              opening one gives its key"
)]
fn snapshot(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
    only_when_changed: bool,
) -> Result<Snapshot> {
    let backups_dir = data_dir.join("backups");
    std::fs::create_dir_all(&backups_dir).map_err(BackupError::io(
        "the backups folder could not be created",
        &backups_dir,
    ))?;

    let index_path = backups_dir.join("index.json");
    let backup_key = keys.map(KeySet::backup_key);
    let mut index = open_index(&index_path, keys)?;
    let db_key = keys.map(KeySet::db_key);

    // Only a chain the index has under this passkey is continued. After any other, such as one
    // whose key a rebuild could not name, a new one starts.
    let current = backup_key.map(|kek| FingerprintField::Known(compute_kek_fingerprint(kek)));
    let latest_base = index
        .latest_base()
        .filter(|base| base.encrypted == backup_key.is_some() && base.kek_fingerprint == current);

    let plaintext = crate::export::export_plaintext_db(&data_dir.join("data.db"), db_key)?;
    let plaintext_hash = hash_bytes(&plaintext);
    let newest = index.entries.iter().max_by_key(|entry| entry.created_at);
    if only_when_changed
        && latest_base.is_some()
        && newest.is_some_and(|entry| entry.plaintext_hash == plaintext_hash)
    {
        return Ok(Snapshot::Unchanged);
    }

    let opened = latest_base
        .filter(|_| index.diffs_since_last_base() < config.rebase_hard_ceiling as usize)
        .map(|base| {
            let point = Point::of_base(base);
            OpenedBase::open(&backups_dir, point, backup_key)
                .and_then(|opened| check_content(point, &opened.plaintext).map(|()| opened))
                .inspect_err(|error| {
                    tracing::warn!(
                        base_id = %base.id,
                        error = %error_chain(error),
                        "backup.snapshot.base_unreadable"
                    );
                })
        });
    // Were it an error, every later backup would fail with it too: the base stays the latest one until
    // a new one is stored.
    let base_unreadable = matches!(opened, Some(Err(_)));
    let base = opened.and_then(Result::ok);
    let (kind, compressed) = build_payload(&plaintext, base.as_ref(), config)?;
    let chain_dek = base.and_then(|base| base.chain_dek);

    let entry_type = kind.backup_type();
    let (stored, wrapped_dek, kek_fingerprint) = match (backup_key, entry_type) {
        (Some(kek), BackupType::Base) => {
            let sealed = seal_base(&compressed, kek)?;
            (sealed.file, Some(sealed.wrapped_dek), current)
        }
        (Some(_), BackupType::Diff) => {
            let dek = chain_dek.expect("encrypted diff requires a base key");
            (encrypt_payload(&compressed, &dek)?, None, None)
        }
        (None, _) => (compressed, None, None),
    };

    let (id, filename, file_path) = unique_backup_id(&backups_dir, &kind)?;

    write_atomic(&file_path, &stored).map_err(BackupError::write(
        "a backup file could not be written",
        &file_path,
    ))?;
    crate::kill_point::reached("backup point file");

    let file_hash = hash_bytes(&stored);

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
    crate::retention::run_retention(index, config, &backups_dir)?;
    crate::kill_point::reached("backup point index");

    Ok(Snapshot::Taken { base_unreadable })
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
    let taken = backup_file_ids(backups_dir).map_err(BackupError::io(
        "the backups folder could not be read",
        backups_dir,
    ))?;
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

/// Returns the kind of file to write, a diff of `base` or a new base, and its payload, already
/// zstd-compressed. Without a `base` to continue from, the file is a new one.
fn build_payload(
    plaintext: &[u8],
    base: Option<&OpenedBase>,
    config: &BackupConfig,
) -> Result<(BackupFileKind, Vec<u8>)> {
    let Some(base) = base else {
        return base_payload(plaintext);
    };

    let patch = crate::diff::compute_diff(&base.plaintext, plaintext);
    let compressed_patch = crate::diff::compress(&patch)?;
    drop(patch);

    let threshold = (base.plaintext.len() as u64 * config.rebase_threshold_percent as u64) / 100;
    if compressed_patch.len() as u64 > threshold {
        return base_payload(plaintext);
    }
    checked_diff_payload(
        &base.base_id,
        &base.plaintext,
        compressed_patch,
        plaintext,
        crate::diff::MAX_DECOMPRESSED_BYTES,
    )
}

fn base_payload(plaintext: &[u8]) -> Result<(BackupFileKind, Vec<u8>)> {
    Ok((BackupFileKind::Base, crate::diff::compress(plaintext)?))
}

/// Returns `compressed_patch` as a diff of the base `base_id`, or `plaintext` as a new base when a
/// restore that accepts at most `restore_cap` decompressed bytes could not rebuild `plaintext`
/// from the patch. The base stays the same until a new one is stored, so an error in its place
/// would come back at every later snapshot. Errors as [`crate::diff::check_patch`] does otherwise.
fn checked_diff_payload(
    base_id: &str,
    base_plaintext: &[u8],
    compressed_patch: Vec<u8>,
    plaintext: &[u8],
    restore_cap: u64,
) -> Result<(BackupFileKind, Vec<u8>)> {
    match crate::diff::check_patch(base_plaintext, &compressed_patch, plaintext, restore_cap) {
        Ok(()) => Ok((
            BackupFileKind::Diff {
                base_id: base_id.to_owned(),
            },
            compressed_patch,
        )),
        Err(error @ (BackupError::DiffMismatch | BackupError::DecompressTooLarge { .. })) => {
            tracing::warn!(
                error = %error_chain(&error),
                base_id,
                patch_bytes = compressed_patch.len(),
                database_bytes = plaintext.len(),
                "backup.snapshot.diff_unusable"
            );
            base_payload(plaintext)
        }
        Err(error) => Err(error),
    }
}

/// Reconstructs `backups/index.json` from the on-disk backup files, as
/// [`rebuild_index_stepwise`] does, in one go. Test support only: both front ends rebuild through
/// `adamantine_app::backup_rebuild`.
#[cfg(any(test, feature = "test-support"))]
pub fn rebuild_index(
    backups_dir: &Path,
    keys: Option<&KeySet>,
) -> Result<(BackupIndex, Vec<String>)> {
    let ControlFlow::Continue(rebuilt) = rebuild_index_stepwise(backups_dir, keys, |_, _| {
        ControlFlow::<std::convert::Infallible>::Continue(())
    })?;
    let warnings = rebuilt.warnings.iter().map(ToString::to_string).collect();
    Ok((rebuilt.index, warnings))
}

/// Reconstructs `backups/index.json` from the on-disk backup files, without saving it.
///
/// Returns the rebuilt index and, as [`SkippedFile`]s in its `warnings`, the files that were
/// skipped due to read/decompression/patch failures, if any. Callers should surface these to the
/// user; they are also emitted via `tracing::warn!` for debug-log subscribers.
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
/// - **Header present, whose DEK only the old index opens under the KEK:** the header gets the
///   old index's copy, so that the file opens without an index.
/// - **Header present, but neither its DEK nor the one the old index has for the base unwraps
///   under the KEK:** the chain was made under an earlier passkey. The base and the diffs after
///   it are kept as an archived chain whose key is unknown (`FingerprintField::Unknown`), with
///   the base's wrapped DEK from the header and no recorded plaintext hash or size, since nothing
///   of them can be read.
/// - **No header, KEK decrypt fails (type-2):** the DEK is only in the old index. The base
///   gets a header that holds it, and then counts as one that had it. Without the old index, or
///   the base in it, the file is skipped with a warning, because its DEK is lost, and so it is
///   when the old index has a DEK for this passkey that does not open.
/// - **No header, KEK decrypt fails, no DEK in the old index, and the file is a bare zstd stream:**
///   it was never encrypted. The base and the diffs made from it are kept as unencrypted points,
///   and their files are left as they are.
///
/// When `keys` is `None`, all encrypted entries are skipped with a warning.
///
/// A pending passkey change is settled first (see [`crate::rekey::settle_rekey`]), and its errors
/// stop the rebuild, except those of reading the index, which is about to be replaced.
pub fn rebuild_index_stepwise<B>(
    backups_dir: &Path,
    keys: Option<&KeySet>,
    mut step: impl FnMut(usize, usize) -> ControlFlow<B>,
) -> Result<ControlFlow<B, RebuiltFiles>> {
    let data_dir = backups_dir.parent().ok_or_else(|| BackupError::NoParent {
        path: backups_dir.to_owned(),
    })?;

    // While a passkey change is pending, the index may hold the only copy of a chain key that the
    // current passkey opens, so the change is settled before that index is replaced. An index
    // that cannot be read has no such copy, and is what a rebuild is for.
    let old_index = match crate::rekey::settle_rekey(data_dir, keys)
        .and_then(|()| load_index(&backups_dir.join("index.json")))
    {
        Ok(old_index) => old_index,
        Err(error) if error.is_unreadable_index() => {
            tracing::warn!(error = %error_chain(&error), "backup.rebuild_index.old_index_unreadable");
            BackupIndex::new()
        }
        Err(error) => return Err(error),
    };
    let mut rebuild = Rebuild {
        backups_dir,
        directory_is_encrypted: data_dir.join(".salt").exists(),
        backup_key: keys.map(KeySet::backup_key),
        old_index,
        index: BackupIndex::new(),
    };
    let mut replayer = ChainReplayer::new(backups_dir);
    let mut warnings = Vec::new();
    let mut salt_missing = false;
    let files = backup_files(backups_dir, &mut warnings)?;

    for (done, BackupFile { id, name, .. }) in files.iter().enumerate() {
        if let ControlFlow::Break(stopped) = step(done, files.len()) {
            return Ok(ControlFlow::Break(stopped));
        }
        match rebuild.entry_of(&files, done, &mut replayer) {
            Ok(entry) => rebuild.index.entries.push(entry),
            Err(skipped) => {
                salt_missing |= matches!(skipped, Skipped::SaltMissing(_));
                rebuild.index.unusable.push(id.clone());
                warnings.push(skipped.warning(name));
            }
        }
    }
    if let ControlFlow::Break(stopped) = step(files.len(), files.len()) {
        return Ok(ControlFlow::Break(stopped));
    }
    Ok(ControlFlow::Continue(RebuiltFiles {
        index: rebuild.index,
        warnings,
        salt_missing,
    }))
}

/// What [`rebuild_index_stepwise`] made of the backup files.
#[derive(Debug)]
pub struct RebuiltFiles {
    pub index: BackupIndex,
    /// Every file it left out of the index.
    pub warnings: Vec<SkippedFile>,
    /// Whether a file was left out because it is encrypted and the `.salt` is missing.
    pub salt_missing: bool,
}

/// A file a rebuild left out of the index, and why. `Display` is the line `admc` prints,
/// `skipping <name>: <reason>`. Names and system errors are not trusted, so neither that line nor
/// [`Self::listed`] holds a terminal control sequence.
#[derive(Clone, Debug)]
pub struct SkippedFile {
    name: String,
    reason: String,
}

impl SkippedFile {
    /// `<name>: <reason>`, for a list whose heading says that the files are skipped.
    pub fn listed(&self) -> String {
        strip_terminal_controls(&format!("{}: {}", self.name, self.reason))
    }
}

impl std::fmt::Display for SkippedFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let line = format!("skipping {}: {}", self.name, self.reason);
        formatter.write_str(&strip_terminal_controls(&line))
    }
}

/// Why a rebuild leaves a file out of the index.
enum Skipped {
    Unusable(String),
    /// It is encrypted, and the `.salt` every key is derived with is missing.
    SaltMissing(BackupError),
}

impl Skipped {
    /// Logs the skipped file `name` and returns it with why, for the user.
    fn warning(self, name: &str) -> SkippedFile {
        let reason = match self {
            Self::Unusable(reason) => reason,
            Self::SaltMissing(error) => format!("it is encrypted: {}", error_chain(&error)),
        };
        tracing::warn!(result = "error", filename = %name, reason = %reason, "backup.rebuild_index.file_skipped");
        SkippedFile {
            name: name.to_owned(),
            reason,
        }
    }
}

const UNREADABLE: &str = "it cannot be read";

/// Maps the error of a step to the reason to skip the file: what failed, then the error.
fn because<E: std::error::Error + 'static>(failed: &'static str) -> impl FnOnce(E) -> Skipped {
    move |error| Skipped::Unusable(format!("{failed}: {}", error_chain(&error)))
}

/// A backup file as its name describes it.
struct BackupFile {
    /// From the id, not the file's mtime: a passkey change rewrites every current base, which
    /// would then sort after its own diffs.
    taken_at: DateTime<Utc>,
    id: String,
    name: String,
    kind: BackupFileKind,
}

impl BackupFile {
    fn is_base(&self) -> bool {
        self.kind.backup_type() == BackupType::Base
    }
}

/// The backup files in `backups_dir`, oldest first. One whose name does not say when it was taken
/// is left out and added to `warnings`.
fn backup_files(backups_dir: &Path, warnings: &mut Vec<SkippedFile>) -> Result<Vec<BackupFile>> {
    let mut files = Vec::new();
    for dir_entry in std::fs::read_dir(backups_dir).map_err(BackupError::io(
        "the backups folder could not be read",
        backups_dir,
    ))? {
        let dir_entry = dir_entry.map_err(BackupError::io(
            "the backups folder could not be read",
            backups_dir,
        ))?;
        let name = dir_entry.file_name().to_string_lossy().into_owned();
        if !is_safe_backup_filename(&name) {
            continue;
        }
        let Some((id, kind)) = parse_backup_filename(&name) else {
            continue;
        };
        match backup_id_time(&id) {
            Some(taken_at) => files.push(BackupFile {
                taken_at,
                id,
                name,
                kind,
            }),
            None => warnings.push(
                Skipped::Unusable("its name does not say when it was taken".to_owned())
                    .warning(&name),
            ),
        }
    }
    // A base before a diff of the same id: second-resolution ids could give a base and its
    // first diff the same one.
    files.sort_by(|a, b| (a.taken_at, &a.id, !a.is_base()).cmp(&(b.taken_at, &b.id, !b.is_base())));
    Ok(files)
}

struct Rebuild<'a> {
    backups_dir: &'a Path,
    directory_is_encrypted: bool,
    backup_key: Option<&'a [u8; 32]>,
    old_index: BackupIndex,
    /// The entries of the files that were usable so far.
    index: BackupIndex,
}

impl Rebuild<'_> {
    /// The index entry of the file at `position` in `files`, the [`backup_files`].
    fn entry_of(
        &self,
        files: &[BackupFile],
        position: usize,
        replayer: &mut ChainReplayer<'_>,
    ) -> std::result::Result<BackupEntry, Skipped> {
        let file = &files[position];
        let stored = std::fs::read(self.backups_dir.join(&file.name))
            .map_err(because("failed to read file"))?;
        let named_base = match &file.kind {
            BackupFileKind::Base => return self.base(file, &stored),
            BackupFileKind::Diff { base_id } => Some(base_id.as_str()),
            BackupFileKind::UnnamedBaseDiff => None,
        };
        let base = self.base_of_diff(named_base, files, position)?;
        self.diff(file, stored, base, replayer)
    }

    /// The key that encrypted files need, or `None` in a plaintext directory.
    fn kek(&self) -> std::result::Result<Option<&[u8; 32]>, Skipped> {
        match (self.directory_is_encrypted, self.backup_key) {
            (false, _) => Ok(None),
            (true, Some(kek)) => Ok(Some(kek)),
            (true, None) => Err(Skipped::Unusable(
                "it is encrypted, and no passkey was given".to_owned(),
            )),
        }
    }

    fn base(&self, file: &BackupFile, stored: &[u8]) -> std::result::Result<BackupEntry, Skipped> {
        let unpack =
            |compressed: &[u8]| crate::diff::decompress(compressed).map_err(because(UNREADABLE));
        let old_entry = self.old_index.find_entry(&file.id);
        let Some(kek) = self.kek()? else {
            // A file without a header only looks damaged, but the old index may know it.
            if decode_base_blob(stored).is_some() || old_entry.is_some_and(|entry| entry.encrypted)
            {
                require_salt(self.backups_dir).map_err(Skipped::SaltMissing)?;
            }
            return Ok(self.entry(file, stored, Some(&unpack(stored)?)));
        };
        let current = Some(FingerprintField::Known(compute_kek_fingerprint(kek)));

        let in_old_index = old_entry.and_then(|entry| entry.wrapped_dek.clone());

        let Some((header, payload)) = decode_base_blob(stored) else {
            // 2.0 encrypted files with the backup key itself. A later file without a header has
            // its key only in the index.
            let Ok(compressed) = decrypt_payload(stored, kek) else {
                let Some(wrapped) = in_old_index else {
                    // Only now, since an encrypted file can start with the same bytes by chance.
                    if crate::diff::is_compressed(stored) {
                        return Ok(BackupEntry {
                            encrypted: false,
                            ..self.entry(file, stored, Some(&unpack(stored)?))
                        });
                    }
                    return Err(Skipped::Unusable(
                        "it does not open with this passkey, and the old index has no key for it"
                            .to_owned(),
                    ));
                };
                // A key for another passkey cannot be tried here. One for this passkey must open
                // before it goes into the file.
                let made_with = old_entry.and_then(|entry| entry.kek_fingerprint.as_ref());
                if made_with.is_none() || made_with == current.as_ref() {
                    unwrap_dek(&wrapped, kek)
                        .map_err(because("the key the old index has for it does not open"))?;
                }
                return self.base_with_header(file, &wrapped, stored);
            };
            let plaintext = unpack(&compressed)?;
            let sealed = seal_base(&compressed, kek).map_err(because("re-encryption failed"))?;
            self.rewrite(file, &sealed.file)?;
            return Ok(BackupEntry {
                wrapped_dek: Some(sealed.wrapped_dek),
                kek_fingerprint: current,
                ..self.entry(file, &sealed.file, Some(&plaintext))
            });
        };

        let Ok(dek) = unwrap_dek(&header, kek) else {
            if let Some(wrapped) = in_old_index.filter(|wrapped| unwrap_dek(wrapped, kek).is_ok()) {
                return self.base_with_header(file, &wrapped, payload);
            }
            tracing::info!(
                result = "archived_unknown",
                filename = %file.name,
                "backup.rebuild_index.foreign_key"
            );
            return Ok(BackupEntry {
                wrapped_dek: Some(header),
                kek_fingerprint: Some(FingerprintField::Unknown),
                ..self.entry(file, stored, None)
            });
        };
        let compressed = decrypt_payload(payload, &dek).map_err(because(UNREADABLE))?;
        Ok(BackupEntry {
            wrapped_dek: Some(header),
            kek_fingerprint: current,
            ..self.entry(file, stored, Some(&unpack(&compressed)?))
        })
    }

    /// The entry of the base `file` once its header holds `wrapped`, the key that only the old
    /// index had, ahead of `payload`. The file is replaced only when it can be used with that
    /// header.
    fn base_with_header(
        &self,
        file: &BackupFile,
        wrapped: &WrappedDek,
        payload: &[u8],
    ) -> std::result::Result<BackupEntry, Skipped> {
        let with_header = encode_base_blob(wrapped, payload)
            .map_err(because("failed to put its key in the file"))?;
        let entry = self.base(file, &with_header)?;
        self.rewrite(file, &with_header)?;
        Ok(entry)
    }

    fn diff(
        &self,
        file: &BackupFile,
        mut stored: Vec<u8>,
        base: &BackupEntry,
        replayer: &mut ChainReplayer<'_>,
    ) -> std::result::Result<BackupEntry, Skipped> {
        if base.kek_fingerprint == Some(FingerprintField::Unknown) {
            // It cannot be read before the chain's passkey is given.
            return Ok(BackupEntry {
                base_id: Some(base.id.clone()),
                ..self.entry(file, &stored, None)
            });
        }
        let kek = self.kek()?.filter(|_| base.encrypted);
        let compressed = match kek {
            None => stored.clone(),
            Some(kek) => {
                let dek = unwrap_chain_dek(base, kek)
                    .map_err(because("the key of its full backup cannot be read"))?;
                match decrypt_payload(&stored, &dek) {
                    Ok(compressed) => compressed,
                    Err(_) => {
                        // 2.0 encrypted it with the backup key itself. A restore opens the whole
                        // chain with one key.
                        let compressed =
                            decrypt_payload(&stored, kek).map_err(because(UNREADABLE))?;
                        stored = encrypt_payload(&compressed, &dek)
                            .map_err(because("re-encryption failed"))?;
                        self.rewrite(file, &stored)?;
                        compressed
                    }
                }
            }
        };
        let base_plaintext = replayer
            .replay(Point::of_base(base), kek)
            .map_err(because("its full backup cannot be read"))?;
        let patch = crate::diff::decompress(&compressed).map_err(because(UNREADABLE))?;
        let plaintext =
            crate::diff::apply_patch(&base_plaintext, &patch).map_err(because(UNREADABLE))?;
        Ok(BackupEntry {
            base_id: Some(base.id.clone()),
            encrypted: base.encrypted,
            ..self.entry(file, &stored, Some(&plaintext))
        })
    }

    /// The base that the diff at `position` in `files` joins: the one its name names, or for a name
    /// that names none the newest base file before it. When that one was skipped there is no
    /// other, because the diff cannot be placed in an older chain.
    fn base_of_diff(
        &self,
        named_base: Option<&str>,
        files: &[BackupFile],
        position: usize,
    ) -> std::result::Result<&BackupEntry, Skipped> {
        let newest_base = files[..position].iter().rev().find(|file| file.is_base());
        let Some(id) = named_base.or(newest_base.map(|file| file.id.as_str())) else {
            return Err(Skipped::Unusable(
                "it needs a full backup, and there is none before it".to_owned(),
            ));
        };
        self.index
            .entries
            .iter()
            .find(|entry| entry.id == id && entry.entry_type == BackupType::Base)
            .ok_or_else(|| {
                Skipped::Unusable(
                    if files.iter().any(|file| file.is_base() && file.id == id) {
                        format!("its full backup {id} could not be used")
                    } else {
                        format!("its full backup {id} is missing")
                    },
                )
            })
    }

    /// Replaces `file`, flushed to disk, so that in a power cut no diff outlives the base that holds
    /// its key, and no saved index the files it describes.
    fn rewrite(&self, file: &BackupFile, contents: &[u8]) -> std::result::Result<(), Skipped> {
        write_atomic(&self.backups_dir.join(&file.name), contents)
            .map_err(because("failed to persist re-encrypted file"))?;
        crate::kill_point::reached("backup file rewritten");
        sync_dir(self.backups_dir).map_err(because("failed to flush the re-encrypted file"))
    }

    /// The entry of `file`, which holds `stored`, without what only a base or a diff has.
    /// `plaintext` is the database it restores to, or `None` for one that cannot be read.
    fn entry(&self, file: &BackupFile, stored: &[u8], plaintext: Option<&[u8]>) -> BackupEntry {
        BackupEntry {
            id: file.id.clone(),
            entry_type: file.kind.backup_type(),
            filename: file.name.clone(),
            base_id: None,
            plaintext_hash: plaintext.map(hash_bytes).unwrap_or_default(),
            file_hash: hash_bytes(stored),
            plaintext_size: plaintext.map_or(0, |plaintext| plaintext.len() as u64),
            stored_size: stored.len() as u64,
            encrypted: self.directory_is_encrypted,
            created_at: file.taken_at,
            wrapped_dek: None,
            kek_fingerprint: None,
        }
    }
}

/// Unwraps the data-encryption key of the chain whose base is `base` with `kek`.
fn unwrap_chain_dek(base: &BackupEntry, kek: &[u8; 32]) -> Result<[u8; 32]> {
    let wrapped = base
        .wrapped_dek
        .as_ref()
        .ok_or_else(|| BackupError::MissingWrappedDek {
            id: base.id.clone(),
        })?;
    unwrap_dek(wrapped, kek)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{self, BackupType};
    use crate::test_support::key_set;
    use chrono::Datelike as _;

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
    fn a_diff_that_could_not_be_restored_becomes_a_base() {
        let (base, database) = (b"one".as_slice(), b"two".as_slice());
        let patch = |new| crate::diff::compress(&crate::diff::compute_diff(base, new)).unwrap();
        let payload = |patch, cap| checked_diff_payload("id", base, patch, database, cap);
        let cap = crate::diff::MAX_DECOMPRESSED_BYTES;

        let (kind, _) = payload(patch(database), cap).unwrap();
        assert_eq!(kind.backup_type(), BackupType::Diff);

        for (unusable, cap) in [(patch(b"six"), cap), (patch(database), 1)] {
            let (kind, stored) = payload(unusable, cap).unwrap();
            assert_eq!(kind.backup_type(), BackupType::Base);
            assert_eq!(crate::diff::decompress(&stored).unwrap(), database);
        }

        let other = payload(b"not compressed".to_vec(), cap);
        assert!(matches!(other, Err(BackupError::Payload { .. })));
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

    /// Damages the newest base in each way a file can be damaged, and checks that the next backup is
    /// a new base that restores, and that the one after that continues from it.
    fn a_backup_goes_on_after_an_unreadable_base(passkey: Option<&str>) {
        type Damage = fn(&std::path::Path);
        let damages: [(&str, Damage); 4] = [
            ("overwritten", |file| {
                std::fs::write(file, b"damaged").unwrap();
            }),
            ("cut short", |file| {
                let bytes = std::fs::read(file).unwrap();
                std::fs::write(file, &bytes[..bytes.len() / 2]).unwrap();
            }),
            ("removed", |file| std::fs::remove_file(file).unwrap()),
            ("a folder", |file| {
                std::fs::remove_file(file).unwrap();
                std::fs::create_dir(file).unwrap();
            }),
        ];
        for (case, damage) in damages {
            let dir = tempfile::TempDir::new().unwrap();
            let keys = passkey.map(|passkey| key_set(dir.path(), passkey));
            match passkey {
                Some(passkey) => setup_encrypted_test_db(dir.path(), passkey),
                None => setup_test_db(dir.path()),
            };
            let database = dir.path().join("data.db");
            let change = || match passkey {
                Some(passkey) => modify_encrypted_test_db(&database, passkey),
                None => modify_test_db(&database),
            };
            let back_up =
                || create_snapshot(dir.path(), keys.as_ref(), &BackupConfig::default()).unwrap();
            back_up();
            change();
            back_up();
            let before = load_test_index(dir.path());
            let base_file = dir.path().join("backups").join(&before.entries[0].filename);
            damage(&base_file);
            let damaged = std::fs::read(&base_file).ok();
            change();

            let taken = back_up();

            assert_eq!(
                taken,
                Snapshot::Taken {
                    base_unreadable: true
                },
                "{case}"
            );
            let after = load_test_index(dir.path());
            let [base, diff, new_base] = after.entries.as_slice() else {
                panic!("{case}: {:?}", after.entries);
            };
            assert_eq!(
                format!("{:?}", [base, diff]),
                format!("{:?}", before.entries),
                "{case}"
            );
            assert_eq!(std::fs::read(&base_file).ok(), damaged, "{case}");
            assert_eq!(new_base.entry_type, BackupType::Base, "{case}");

            change();
            assert_eq!(
                back_up(),
                Snapshot::Taken {
                    base_unreadable: false
                },
                "{case}"
            );
            let continued = load_test_index(dir.path());
            let newest = &continued.entries[3];
            assert_eq!(newest.base_id.as_ref(), Some(&new_base.id), "{case}");
            for point in [new_base, newest] {
                crate::restore::replay_point(dir.path(), &point.id, keys.as_ref(), None)
                    .unwrap_or_else(|error| panic!("{case}: {error:?}"));
            }
        }
    }

    #[test]
    fn a_plaintext_backup_goes_on_after_an_unreadable_base() {
        a_backup_goes_on_after_an_unreadable_base(None);
    }

    #[test]
    fn an_encrypted_backup_goes_on_after_an_unreadable_base() {
        a_backup_goes_on_after_an_unreadable_base(Some("pw"));
    }

    #[test]
    fn a_backup_goes_on_when_the_index_has_no_usable_key_for_the_newest_base() {
        type Edit = fn(&mut BackupEntry);
        let edits: [(&str, bool, Edit); 3] = [
            ("no key", false, |base| base.wrapped_dek = None),
            ("a damaged key", false, |base| {
                base.wrapped_dek.as_mut().unwrap().blob = vec![0; 72];
            }),
            // Nothing is ever stored in the clear beside encrypted files.
            ("said to be unencrypted", true, |base| {
                base.encrypted = false
            }),
        ];
        for (case, starts_a_chain, edit) in edits {
            let dir = tempfile::TempDir::new().unwrap();
            let database = setup_encrypted_test_db(dir.path(), "pw");
            let keys = key_set(dir.path(), "pw");
            let back_up =
                || create_snapshot(dir.path(), Some(&keys), &BackupConfig::default()).unwrap();
            back_up();
            let mut index = load_test_index(dir.path());
            edit(&mut index.entries[0]);
            index::save_index(&dir.path().join("backups/index.json"), &index).unwrap();
            modify_encrypted_test_db(&database, "pw");

            back_up();

            let newest = &load_test_index(dir.path()).entries[1];
            assert_eq!(
                newest.entry_type == BackupType::Base,
                starts_a_chain,
                "{case}"
            );
            assert!(newest.encrypted, "{case}");
            crate::restore::replay_point(dir.path(), &newest.id, Some(&keys), None)
                .unwrap_or_else(|error| panic!("{case}: {error:?}"));
        }
    }

    #[test]
    fn a_plaintext_base_that_unpacks_to_other_content_is_unreadable() {
        let dir = tempfile::TempDir::new().unwrap();
        let database = setup_test_db(dir.path());
        let back_up = || create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        back_up();
        let base = load_test_index(dir.path()).entries[0].clone();
        let base_file = dir.path().join("backups").join(&base.filename);
        let mut content = crate::diff::decompress(&std::fs::read(&base_file).unwrap()).unwrap();
        *content.last_mut().unwrap() ^= 1;
        std::fs::write(&base_file, crate::diff::compress(&content).unwrap()).unwrap();
        modify_test_db(&database);

        let taken = back_up();

        let base_unreadable = true;
        assert_eq!(taken, Snapshot::Taken { base_unreadable });
        let newest = &load_test_index(dir.path()).entries[1];
        assert_eq!(newest.entry_type, BackupType::Base);
        crate::restore::replay_point(dir.path(), &newest.id, None, None).unwrap();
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
    fn retention_never_prunes_a_good_point_for_a_damaged_one() {
        let dir = tempfile::TempDir::new().unwrap();
        let database = setup_test_db(dir.path());
        let backups_dir = dir.path().join("backups");
        let back_up = |rebase_hard_ceiling| {
            modify_test_db(&database);
            let config = BackupConfig {
                rebase_hard_ceiling,
                ..BackupConfig::default()
            };
            create_snapshot(dir.path(), None, &config).unwrap()
        };
        // Two chains of a base and a diff each.
        for ceiling in [10, 10, 1, 10] {
            back_up(ceiling);
        }
        let mut index = load_test_index(dir.path());
        assert_eq!(
            index.entries[3].base_id.as_ref(),
            Some(&index.entries[2].id)
        );
        let old_month = (Utc::now() - chrono::Duration::days(200))
            .date_naive()
            .with_day(1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        for (entry, day) in index.entries.iter_mut().zip(0..) {
            entry.created_at = old_month + chrono::Duration::days(day);
        }
        index::save_index(&backups_dir.join("index.json"), &index).unwrap();
        std::fs::write(backups_dir.join(&index.entries[2].filename), b"damaged").unwrap();

        let taken = back_up(10);

        let base_unreadable = true;
        assert_eq!(taken, Snapshot::Taken { base_unreadable });
        let after = load_test_index(dir.path());
        for entry in &index.entries {
            assert!(after.find_entry(&entry.id).is_some(), "{}", entry.filename);
            assert!(backups_dir.join(&entry.filename).exists());
        }
        for good in &index.entries[..2] {
            crate::restore::replay_point(dir.path(), &good.id, None, None).unwrap();
        }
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
        let patch = crate::diff::compute_diff(&base_plain, &after_diff_plain);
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
            &mut ChainReplayer::new(&backups_dir),
            rebuilt.point(&diff.id).unwrap(),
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
                "skipping {}: its full backup {} is missing",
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

    /// A file of [`MIXED_FILES`]: its name, and what it holds under the current key, an earlier one
    /// and the key of the chain it belongs to.
    type MixedFile = (&'static str, fn(&MixedKeys) -> Vec<u8>, MixedResult);

    struct MixedKeys {
        current: [u8; 32],
        earlier: [u8; 32],
        chain: [u8; 32],
    }

    enum MixedResult {
        /// The point is in the index and restores to this content.
        Point(&'static [u8]),
        /// The point is in the index, under a key that is not known.
        Archived,
        /// The file is skipped for this reason.
        Skipped(&'static str),
    }

    const ONE: &[u8] = b"the first content";
    const TWO: &[u8] = b"the first content, changed";

    fn base_under(kek: &[u8; 32], dek: &[u8; 32], compressed: &[u8]) -> Vec<u8> {
        let payload = crate::crypto::encrypt_payload(compressed, dek).unwrap();
        let wrapped = crate::crypto::wrap_dek(dek, kek).unwrap();
        crate::format::encode_base_blob(&wrapped, &payload).unwrap()
    }

    fn under(key: &[u8; 32], compressed: &[u8]) -> Vec<u8> {
        crate::crypto::encrypt_payload(compressed, key).unwrap()
    }

    fn packed(content: &[u8]) -> Vec<u8> {
        crate::diff::compress(content).unwrap()
    }

    fn patch() -> Vec<u8> {
        packed(&crate::diff::compute_diff(ONE, TWO))
    }

    /// Every kind of file an encrypted directory can hold, oldest first.
    const MIXED_FILES: [MixedFile; 22] = {
        use MixedResult::{Archived, Point, Skipped};
        [
            (
                "20260101T000000Z-diff.bak",
                |keys| under(&keys.chain, &patch()),
                Skipped("it needs a full backup, and there is none before it"),
            ),
            (
                "20260102T000000Z-base.bak",
                |keys| base_under(&keys.earlier, &keys.chain, &packed(ONE)),
                Archived,
            ),
            (
                "20260102T000001Z-diff-20260102T000000Z.bak",
                |keys| under(&keys.chain, &patch()),
                Archived,
            ),
            (
                "20260103T000000Z-base.bak",
                |keys| under(&keys.current, &packed(ONE)),
                Point(ONE),
            ),
            (
                "20260103T000001Z-diff.bak",
                |keys| under(&keys.current, &patch()),
                Point(TWO),
            ),
            (
                "20260104T000000Z-base.bak",
                |keys| under(&keys.current, b"not compressed"),
                Skipped(
                    "it cannot be read: failed to decompress the backup: Unknown frame descriptor",
                ),
            ),
            (
                "20260105T000000Z-base.bak",
                |keys| under(&keys.chain, &packed(ONE)),
                Skipped("it does not open with this passkey, and the old index has no key for it"),
            ),
            (
                "20260105T000001Z-diff.bak",
                |keys| under(&keys.chain, &patch()),
                Skipped("its full backup 20260105T000000Z could not be used"),
            ),
            (
                "20260106T000000Z-base.bak",
                |keys| {
                    let mut file = base_under(&keys.current, &keys.chain, &packed(ONE));
                    *file.last_mut().unwrap() ^= 1;
                    file
                },
                Skipped("it cannot be read: decryption failed"),
            ),
            (
                "20260106T000001Z-diff-20260106T000000Z.bak",
                |keys| under(&keys.chain, &patch()),
                Skipped("its full backup 20260106T000000Z could not be used"),
            ),
            (
                "20260107T000000Z-base.bak",
                |keys| base_under(&keys.current, &keys.chain, b"not compressed"),
                Skipped(
                    "it cannot be read: failed to decompress the backup: Unknown frame descriptor",
                ),
            ),
            (
                "20260108T000000Z-base.bak",
                |keys| base_under(&keys.current, &keys.chain, &packed(ONE)),
                Point(ONE),
            ),
            (
                "20260108T000001Z-diff-20260108T000000Z.bak",
                |keys| under(&keys.chain, &patch()),
                Point(TWO),
            ),
            (
                "20260108T000002Z-diff-20260108T000000Z.bak",
                |_| vec![0; 128],
                Skipped("it cannot be read: decryption failed"),
            ),
            (
                "20260108T000003Z-diff-20260108T000000Z.bak",
                |_| vec![0; 3],
                Skipped(
                    "it cannot be read: the encrypted data is cut short: 3 bytes, where at least 40 are needed",
                ),
            ),
            (
                "20260108T000004Z-diff-20260108T000000Z.bak",
                |keys| under(&keys.chain, b"not compressed"),
                Skipped(
                    "it cannot be read: failed to decompress the backup: Unknown frame descriptor",
                ),
            ),
            (
                "20260108T000005Z-diff-20260108T000000Z.bak",
                |keys| under(&keys.chain, &packed(b"not a patch")),
                Skipped(
                    "it cannot be read: failed to apply the changes to the full backup: unexpected end of file",
                ),
            ),
            (
                "20260108T000006Z-diff-gone\u{9b}31m.bak",
                |keys| under(&keys.chain, &patch()),
                Skipped("its full backup gone31m is missing"),
            ),
            (
                "20260108T000007Z-diff-20260103T000000Z.bak",
                // A diff can name a base that is not the newest one.
                |keys| under(&keys.current, &patch()),
                Point(TWO),
            ),
            (UNENCRYPTED[0], |_| packed(ONE), Point(ONE)),
            (UNENCRYPTED[1], |_| patch(), Point(TWO)),
            (
                "20260108T020000Z-base.bak",
                |_| {
                    let mut cut_short = packed(ONE);
                    cut_short.truncate(cut_short.len() - 4);
                    cut_short
                },
                Skipped("it cannot be read: failed to decompress the backup: incomplete frame"),
            ),
        ]
    };

    /// The points of [`MIXED_FILES`] that are not encrypted.
    const UNENCRYPTED: [&str; 2] = [
        "20260108T010000Z-base.bak",
        "20260108T010001Z-diff-20260108T010000Z.bak",
    ];

    #[test]
    fn a_rebuild_keeps_every_usable_file_and_gives_one_line_for_every_other() {
        let dir = tempfile::TempDir::new().unwrap();
        let backups_dir = dir.path().join("backups");
        std::fs::create_dir_all(&backups_dir).unwrap();
        let current = key_set(dir.path(), "current");
        let earlier = key_set(dir.path(), "earlier");
        let keys = MixedKeys {
            current: *current.backup_key(),
            earlier: *earlier.backup_key(),
            chain: [7; 32],
        };
        for (name, content, _) in &MIXED_FILES {
            std::fs::write(backups_dir.join(name), content(&keys)).unwrap();
        }
        // A name that gives no time is found before any file is read.
        std::fs::write(backups_dir.join("stray-base.bak"), b"").unwrap();
        let folder = "20260109T000000Z-base.bak";
        std::fs::create_dir(backups_dir.join(folder)).unwrap();
        let unreadable = std::fs::read(backups_dir.join(folder)).unwrap_err();
        std::fs::write(backups_dir.join("not a backup.txt"), b"").unwrap();

        let (index, warnings) = rebuild_index(&backups_dir, Some(&current)).unwrap();

        let mut skipped =
            vec!["skipping stray-base.bak: its name does not say when it was taken".to_owned()];
        let mut points = Vec::new();
        for (name, _, result) in &MIXED_FILES {
            match result {
                MixedResult::Skipped(reason) => {
                    skipped.push(format!("skipping {}: {reason}", name.replace('\u{9b}', "")));
                }
                MixedResult::Archived => points.push((*name, String::new(), 0)),
                MixedResult::Point(content) => {
                    let hash = crate::hash::hash_bytes(content);
                    points.push((*name, hash, content.len() as u64));
                }
            }
        }
        skipped.push(format!(
            "skipping {folder}: failed to read file: {unreadable}"
        ));
        assert_eq!(warnings, skipped);
        let found: Vec<_> = index
            .entries
            .iter()
            .map(|entry| {
                let name = entry.filename.as_str();
                (name, entry.plaintext_hash.clone(), entry.plaintext_size)
            })
            .collect();
        assert_eq!(found, points);
        let unencrypted: Vec<_> = index
            .entries
            .iter()
            .filter(|entry| !entry.encrypted)
            .map(|entry| entry.filename.as_str())
            .collect();
        assert_eq!(unencrypted, UNENCRYPTED);

        // The files 2.0 encrypted with the backup key itself are under a chain key now, and every
        // point opens: the archived ones with the earlier passkey.
        crate::index::save_index(&backups_dir.join("index.json"), &index).unwrap();
        for entry in &index.entries {
            crate::verify::check_point_file(&backups_dir, entry).unwrap();
            let file = std::fs::read(backups_dir.join(&entry.filename)).unwrap();
            assert!(
                crate::crypto::decrypt_payload(&file, current.backup_key()).is_err(),
                "{} is still under the backup key",
                entry.filename
            );
            crate::restore::replay_point(dir.path(), &entry.id, Some(&current), Some(&earlier))
                .unwrap_or_else(|error| panic!("{}: {error:?}", entry.filename));
        }

        let (index, warnings) = rebuild_index(&backups_dir, None).unwrap();
        assert!(index.entries.is_empty());
        assert_eq!(
            warnings[2],
            "skipping 20260102T000000Z-base.bak: it is encrypted, and no passkey was given"
        );
        assert_eq!(warnings.len(), skipped.len() + points.len());
    }

    #[test]
    fn a_rebuild_of_a_plaintext_directory_skips_a_base_that_does_not_decompress() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        let backups_dir = dir.path().join("backups");
        std::fs::write(backups_dir.join("19700101T000000.001Z-base.bak"), b"short").unwrap();

        let (index, warnings) = rebuild_index(&backups_dir, None).unwrap();

        assert_eq!(index.entries.len(), 1);
        let [warning] = warnings.as_slice() else {
            panic!("one line: {warnings:?}");
        };
        assert!(
            warning.starts_with("skipping 19700101T000000.001Z-base.bak: it cannot be read: "),
            "{warning}"
        );
    }

    #[test]
    fn a_rebuild_opens_the_base_of_a_chain_once_for_all_its_diffs() {
        let dir = tempfile::TempDir::new().unwrap();
        setup_test_db(dir.path());
        for _ in 0..3 {
            create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        }
        let backups_dir = dir.path().join("backups");
        let base = backups_dir.join(&load_test_index(dir.path()).entries[0].filename);

        let finished = rebuild_index_stepwise(&backups_dir, None, |done, _| {
            if done == 2 {
                std::fs::remove_file(&base).unwrap();
            }
            ControlFlow::<()>::Continue(())
        })
        .unwrap();

        let ControlFlow::Continue(rebuilt) = finished else {
            panic!("nothing stopped it");
        };
        assert!(rebuilt.warnings.is_empty(), "{:?}", rebuilt.warnings);
        assert_eq!(rebuilt.index.entries.len(), 3);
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
            matches!(&finished, std::ops::ControlFlow::Continue(files) if files.index.entries.len() == 2)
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
}
