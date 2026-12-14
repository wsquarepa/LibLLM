//! Typed error enum for the backup crate.

use std::path::{Path, PathBuf};

use adamantine_core::crypto::CryptoError;
use adamantine_core::redact::JsonError;
use adamantine_core::text::format_size;

/// Which passkey an archived chain can be under. A passkey change moves the chains of the passkey
/// before it along, and may have been killed once it had moved them.
const PASSKEYS_TO_TRY: &str = "Try each passkey this data directory has had since the backup was \
                               taken, and the new passkey of a change that was interrupted";

/// All errors produced by the backup crate.
///
/// The first five say what was tried and what went wrong. Each of the others is one that a caller
/// acts on, or that tells the user what to do or which point is wrong.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    /// A file or directory could not be read, written, moved or removed.
    #[error("{action} {path}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A file could not be replaced as a whole. It is as it was before.
    #[error("{action} {path}")]
    Write {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: CryptoError,
    },

    /// A copy or a checkpoint of the database failed.
    #[error("{action}")]
    Sqlite {
        action: &'static str,
        #[source]
        source: rusqlite::Error,
    },

    /// The index or the re-key journal could not be turned into JSON.
    #[error("{action}")]
    Json {
        action: &'static str,
        #[source]
        source: JsonError,
    },

    /// What a backup file holds could not be compressed, decompressed, diffed or patched.
    #[error("{action}")]
    Payload {
        action: &'static str,
        #[source]
        source: std::io::Error,
    },

    // ---- index ----
    /// The index file could not be read from disk.
    #[error("failed to read index file {path}")]
    IndexRead {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The index file could not be deserialized.
    #[error("failed to parse index file {path}")]
    IndexParse {
        path: PathBuf,
        #[source]
        source: JsonError,
    },

    /// A read-only open refused an index that needs migration.
    #[error("backup index {path} is at version {version} and must be migrated to {current}")]
    IndexOutdated {
        path: PathBuf,
        version: u32,
        current: u32,
    },

    /// The index contains an entry with an unsafe filename (path traversal, absolute path, etc.).
    #[error("backup index contains unsafe filename: {filename}")]
    UnsafeFilename { filename: String },

    /// A path that must be in a data directory has no parent.
    #[error("{path} has no parent")]
    NoParent { path: PathBuf },

    /// No backup point of the index has this id.
    #[error("unknown backup id: {id}")]
    UnknownPoint { id: String },

    /// A diff entry is missing its `base_id` field.
    #[error("diff entry {id} has no base_id")]
    DiffWithoutBase { id: String },

    /// The base a diff names is not in the index.
    #[error("base_id {base_id} referenced by {id} not found in index")]
    BaseNotFound { id: String, base_id: String },

    /// The base a diff names is a diff.
    #[error(
        "the backup index is corrupt: the diff {id} is based on {base_id}, which is a diff itself"
    )]
    DiffOnDiff { id: String, base_id: String },

    /// The index has no key for the chain of an encrypted base.
    #[error("base {id} is encrypted but has no wrapped DEK")]
    MissingWrappedDek { id: String },

    // ---- restore ----
    /// An encrypted entry in the chain has no passkey.
    #[error("backup entry {id} is encrypted but no passkey was provided")]
    EncryptedWithoutPasskey { id: String },

    /// There is an encrypted backup, but not the salt that every key is derived with.
    #[error(
        "{path} is missing, and no encrypted backup opens without it, whatever the passkey; put \
         it back from a copy of the data directory, then try again"
    )]
    SaltMissing { path: PathBuf },

    /// The backup chain is archived under a different passkey.
    #[error(
        "backup chain {target_id} is archived under passkey fingerprint {fingerprint}. \
         Provide that passkey with --archived-passkey (or ADAMANTINE_ARCHIVED_PASSKEY) to restore."
    )]
    ArchivedChainKnown {
        target_id: String,
        fingerprint: String,
    },

    /// The backup chain has no recorded passkey fingerprint and is likely from a different passkey.
    #[error(
        "backup chain {target_id} has no recorded passkey fingerprint \
         (likely produced by `rebuild index` on a blob from a different passkey). \
         Provide the originating passkey with --archived-passkey to restore."
    )]
    ArchivedChainUnknown { target_id: String },

    /// The archived passkey given is another one than the chain was made under.
    #[error(
        "the archived passkey given is not the one for backup chain {target_id}: the chain is \
         archived under passkey fingerprint {needed}, and the passkey given has {given}. \
         {PASSKEYS_TO_TRY}"
    )]
    WrongArchivedPasskey {
        target_id: String,
        needed: String,
        given: String,
    },

    /// The archived passkey given does not open a chain that records no passkey fingerprint, so
    /// nothing says whether the passkey is wrong or the stored key is damaged.
    #[error(
        "the archived passkey given does not open backup chain {target_id}. The chain has no \
         recorded passkey fingerprint, so this can be a wrong passkey or a damaged backup file. \
         {PASSKEYS_TO_TRY}"
    )]
    ArchivedPasskeyRefused { target_id: String },

    /// No stored copy of the chain's key opens with the passkey that was tried, or, for a chain
    /// without one, the base itself does not.
    #[error("the passkey does not open backup chain {id}")]
    ChainLocked {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// The chain's key is the right one, but the file does not decrypt with it.
    #[error("the backup file {path} is damaged: the passkey opens its chain, but not this file")]
    DamagedFile {
        path: PathBuf,
        #[source]
        source: Box<BackupError>,
    },

    /// The chain replay succeeded but the plaintext hash did not match the recorded value.
    #[error("hash mismatch after chain replay: expected {expected}, got {actual}")]
    RestoreHashMismatch { expected: String, actual: String },

    /// The restored database is in place, but not known to survive a power cut yet.
    #[error(
        "the backup was restored and is now the live database, but the change could not be \
         flushed to disk, so a power cut may still undo it"
    )]
    FlushReplacedDatabase(#[source] std::io::Error),

    // ---- payload and crypto ----
    /// The database is larger than a backup point can hold.
    #[error(
        "the database is too large to back up: a backup point holds at most {}",
        format_size(max_bytes.unsigned_abs())
    )]
    DatabaseTooLarge { bytes: i64, max_bytes: i64 },

    /// The decompressed payload exceeded the size cap.
    #[error("decompressed backup payload exceeds {cap} byte cap")]
    DecompressTooLarge { cap: u64 },

    /// XChaCha20-Poly1305 encryption failed.
    #[error("encryption failed: {0}")]
    Encrypt(chacha20poly1305::Error),

    /// XChaCha20-Poly1305 decryption failed (authentication error).
    #[error("decryption failed: {0}")]
    Decrypt(chacha20poly1305::Error),

    /// The ciphertext blob is too short to contain a nonce and tag.
    #[error("ciphertext too short: expected at least {expected} bytes, got {actual}")]
    CiphertextTooShort { expected: usize, actual: usize },

    /// An unwrapped DEK has the wrong byte length.
    #[error("unwrapped DEK has wrong length: got {actual}, expected 32")]
    UnwrappedDekWrongLength { actual: usize },

    /// A wrapped DEK exceeds the u16 length field used in the type-3 base header.
    #[error("wrapped DEK too large for base header: {len} bytes exceeds u16::MAX")]
    WrappedDekTooLarge { len: usize },

    /// The key the index holds for the newest chain does not decrypt its base.
    #[error("the newest base backup {id} cannot be read; rebuild the backup index, then try again")]
    NewestBaseUnreadable {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    // ---- rekey ----
    /// The header of an active base holds another key than the index.
    #[error(
        "base {id}: the key in its header is not the one in the backup index; \
         rebuild the backup index, then try again"
    )]
    RekeyHeaderMismatch { id: String },

    /// Unwrapping a DEK during rekey failed.
    #[error("unwrap DEK of active chain {id}")]
    RekeyUnwrapDek {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// The rekey journal is present but the current passkey fingerprint matches neither old nor new.
    #[error(transparent)]
    RekeyJournalUnresolvable(Box<RekeyJournalUnresolvable>),

    /// The journal of an interrupted passkey change does not parse, so it does not name the two
    /// passkeys. The chain keys are safe without it: the index or its copy from before the change
    /// has them under the old passkey, and the headers have those already moved under the new
    /// one. A rebuild takes whichever of the two the passkey opens, but only once the journal is
    /// gone, because it would settle the change first.
    #[error(
        "a passkey change was interrupted, and its journal is damaged, so nothing was changed. \
         The backups still open with the old passkey or the new one: (1) keep a copy of {}, \
         (2) move {} out of it, (3) rebuild the backup index with the passkey that opens the \
         database, or with either one when the database is gone, (4) try again",
        path.with_file_name("").display(),
        path.display()
    )]
    RekeyJournalDamaged {
        path: PathBuf,
        #[source]
        source: JsonError,
    },

    /// No KEK was supplied but a rekey journal was found.
    #[error(
        "rekey journal found but no KEK supplied; \
         run with the passkey active at rekey time"
    )]
    RekeyJournalNoKek,

    /// A passkey change is pending and the given passkey does not open the database.
    #[error(
        "a passkey change was interrupted, and this passkey does not open {database}; \
         give the one that does, the old or the new. If the database is damaged and neither \
         does, move it and its -wal file out of the data directory, then try again"
    )]
    RekeyWrongPasskey { database: PathBuf },

    /// Which passkey opens the live database could not be found out.
    #[error("read the database {path} to see which passkey opens it")]
    ProbeDatabase {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },

    // ---- migration ----
    /// Decrypting a backup file during migration failed.
    #[error("decrypt {id} with current KEK")]
    MigrationDecrypt {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// Migration of encrypted index was attempted without a KEK.
    #[error(
        "cannot migrate encrypted backup index without a KEK: \
         re-run with a passkey set (ADAMANTINE_PASSKEY or --passkey)"
    )]
    MigrationEncryptedNoKek,

    /// The on-disk type-3 header unwraps to a different DEK than the index entry.
    #[error(
        "base {id}: on-disk header DEK does not match index wrapped DEK \
         (file may be tampered; refusing to reconcile metadata)"
    )]
    MigrationV3HeaderMismatch { id: String },

    /// An unknown migration version was requested.
    #[error("no migration registered for version {version}")]
    MigrationUnknownVersion { version: u32 },

    /// A migration of the index to the next format failed.
    #[error("v{from} -> v{to} migration failed")]
    Migration {
        from: u32,
        to: u32,
        #[source]
        source: Box<BackupError>,
    },
}

impl BackupError {
    /// Maps the error of a step on the file or directory at `path` to [`Self::Io`]. `action` names
    /// the step and stands before the path in the message.
    pub(crate) fn io(action: &'static str, path: &Path) -> impl Fn(std::io::Error) -> Self + use<> {
        let path = path.to_owned();
        move |source| Self::Io {
            action,
            path: path.clone(),
            source,
        }
    }

    /// Maps the error of replacing the file at `path` to [`Self::Write`], as [`Self::io`] does.
    pub(crate) fn write(
        action: &'static str,
        path: &Path,
    ) -> impl FnOnce(CryptoError) -> Self + use<> {
        let path = path.to_owned();
        move |source| Self::Write {
            action,
            path,
            source,
        }
    }

    /// Whether the index file itself cannot be used, which Rebuild index is for.
    pub fn is_unreadable_index(&self) -> bool {
        matches!(
            self,
            Self::IndexRead { .. } | Self::IndexParse { .. } | Self::UnsafeFilename { .. }
        )
    }
}

/// Detail payload for [`BackupError::RekeyJournalUnresolvable`]. Boxed inside the
/// enum so the common `BackupError` stays small (clippy `result_large_err`).
#[derive(Debug, thiserror::Error)]
#[error(
    "a passkey change was interrupted, and this passkey (fingerprint {current}) is neither the \
     old one ({old_fp}) nor the new one ({new_fp}); check the passkey and try again. \
     If it is right, abandon the change by hand: {}",
    self.manual_steps()
)]
pub struct RekeyJournalUnresolvable {
    pub current: String,
    pub old_fp: String,
    pub new_fp: String,
    /// The index from before the change, when an older build left one. Without it `index` is
    /// still the one from before.
    pub sidecar: Option<PathBuf>,
    pub index: PathBuf,
    pub journal: PathBuf,
}

impl RekeyJournalUnresolvable {
    fn manual_steps(&self) -> String {
        let journal = self.journal.display();
        match &self.sidecar {
            Some(sidecar) => format!(
                "(1) rename '{}' over '{}' to restore the pre-rekey index, \
                 (2) delete '{journal}' to remove the journal.",
                sidecar.display(),
                self.index.display()
            ),
            None => format!("delete '{journal}' to remove the journal."),
        }
    }
}

/// Convenience alias used throughout the backup crate.
pub type Result<T> = std::result::Result<T, BackupError>;
