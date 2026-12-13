//! Typed error enum for the backup crate.

use std::path::PathBuf;

use adamantine_core::crypto::CryptoError;
use adamantine_core::redact::JsonError;

/// All errors produced by the backup crate.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    // ---- index errors ----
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

    /// The index file could not be serialized.
    #[error("failed to serialize index")]
    IndexSerialize(#[source] JsonError),

    /// The index file could not be written to disk.
    #[error("failed to write index file {path}")]
    IndexWrite {
        path: PathBuf,
        #[source]
        source: CryptoError,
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

    /// A backup id referenced in the chain was not found in the index.
    #[error("backup id not found in index: {id}")]
    ChainEntryNotFound { id: String },

    /// A diff entry is missing its `base_id` field.
    #[error("diff entry {id} has no base_id")]
    DiffMissingBaseId { id: String },

    /// A `base_id` reference in the chain could not be resolved.
    #[error("base_id {base_id} referenced by {referencing_id} not found in index")]
    ChainBaseNotFound {
        base_id: String,
        referencing_id: String,
    },

    /// A cycle was detected while walking the backup chain.
    #[error("cycle detected in backup chain at id: {id}")]
    ChainCycle { id: String },

    /// The backup chain depth exceeds the hard cap.
    #[error("backup chain exceeds maximum depth of {max} at id: {id}")]
    ChainTooDeep { max: usize, id: String },

    /// Index path has no parent directory component.
    #[error("index path {path} has no parent")]
    IndexNoParent { path: PathBuf },

    /// Backups dir path has no parent (data_dir) component.
    #[error("backups dir {path} has no parent")]
    BackupsDirNoParent { path: PathBuf },

    // ---- snapshot / file I/O errors ----
    /// The backups directory could not be created.
    #[error("failed to create backups directory")]
    CreateBackupsDir(#[source] std::io::Error),

    /// A backup file could not be written to disk.
    #[error("failed to write backup file {path}")]
    WriteBackupFile {
        path: PathBuf,
        #[source]
        source: CryptoError,
    },

    /// A backup file could not be read from disk.
    #[error("failed to read backup file {filename}")]
    ReadBackupFile {
        filename: String,
        #[source]
        source: std::io::Error,
    },

    /// The backups directory could not be enumerated.
    #[error("failed to read backups directory {path}")]
    ReadBackupsDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A directory entry inside the backups directory could not be read.
    #[error("failed to read directory entry in {path}")]
    ReadDirEntry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A pruned backup file could not be deleted.
    #[error("delete pruned backup {path}")]
    DeleteBackupFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    // ---- snapshot chain-DEK resolution ----
    /// The base entry for the current chain does not have a wrapped DEK.
    #[error("base entry {id} missing wrapped DEK")]
    BaseEntryMissingWrappedDek { id: String },

    // ---- restore / pre-restore safety backup errors ----
    /// An encrypted entry in the chain has no passkey.
    #[error("backup entry {id} is encrypted but no passkey was provided")]
    EncryptedWithoutPasskey { id: String },

    /// The pre-restore safety-backup directory could not be created.
    #[error("failed to create pre_restore directory")]
    CreatePreRestoreDir(#[source] std::io::Error),

    /// The pre-restore safety copy (copy step) failed.
    #[error("stage pre-restore safety backup at {path}")]
    StagePreRestoreBackup {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The pre-restore safety copy (rename step) failed.
    #[error("commit pre-restore safety backup")]
    CommitPreRestoreBackup(#[source] std::io::Error),

    /// The live WAL could not be staged beside the safety database.
    #[error("stage pre-restore safety WAL from {path}")]
    StagePreRestoreWal {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The staged safety WAL could not be renamed to its SQLite sidecar path.
    #[error("commit pre-restore safety WAL to {path}")]
    CommitPreRestoreWal {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The pre-restore directory could not be listed to find the earlier safety copy.
    #[error("list the safety copies in {path}")]
    ListPreRestoreDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A file of the earlier safety copy could not be removed after the new copy was written.
    #[error("remove the earlier safety copy file {path}")]
    RemoveEarlierSafetyCopy {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The target backup id was not found in the index during restore.
    #[error("unknown backup id: {id}")]
    RestoreUnknownId { id: String },

    /// A diff backup has no base_id field during restore.
    #[error("diff {id} has no base_id")]
    RestoreDiffNoBaseId { id: String },

    /// The chain root referenced during restore is missing from the index.
    #[error("chain root {id} missing")]
    RestoreChainRootMissing { id: String },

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

    /// The chain replay succeeded but the plaintext hash did not match the recorded value.
    #[error("hash mismatch after chain replay: expected {expected}, got {actual}")]
    RestoreHashMismatch { expected: String, actual: String },

    /// The restored database could not be written beside the live one.
    #[error("failed to write the restored database to {path}")]
    WriteReplacement {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The restored database could not be renamed over the live one.
    #[error("failed to put the restored database in place")]
    ReplaceDatabase(#[source] std::io::Error),

    /// The restored database is in place, but not known to survive a power cut yet.
    #[error(
        "the backup was restored and is now the live database, but the change could not be \
         flushed to disk, so a power cut may still undo it"
    )]
    FlushReplacedDatabase(#[source] std::io::Error),

    /// The live database's WAL could not be written into its file before the replacement.
    #[error("failed to write the live database's latest changes into its file before restore")]
    FoldLiveWal(#[source] rusqlite::Error),

    /// Removing a WAL or shared-memory file before replacing the database failed.
    #[error("failed to remove database sidecar {path} before restore")]
    RemoveDatabaseSidecar {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Exporting the plaintext database as encrypted failed.
    #[error("failed to export plaintext database as encrypted")]
    ExportAsEncrypted(#[source] rusqlite::Error),

    // ---- export errors ----
    /// The database could not be opened for export.
    #[error("failed to open database for export")]
    ExportOpenDatabase(#[source] rusqlite::Error),

    /// A statement on the database during export failed.
    #[error("failed to execute database statement during export")]
    ExportDatabaseStatement(#[source] rusqlite::Error),

    /// The backup API operation during export failed.
    #[error("failed to run backup API during export")]
    ExportBackupApi(#[source] rusqlite::Error),

    /// Reading the exported database bytes failed.
    #[error("failed to read exported database bytes")]
    ExportReadBytes(#[source] std::io::Error),

    /// Creating the temp file for export failed.
    #[error("failed to create temp file for export")]
    ExportCreateTempFile(#[source] std::io::Error),

    /// The plaintext copy made for export is still beside the database.
    #[error("failed to remove the temporary copy of the database")]
    ExportRemoveCopy(#[source] std::io::Error),

    // ---- compression / diff errors ----
    /// zstd decompressor initialization failed.
    #[error("failed to initialize zstd decoder")]
    DecompressInit(#[source] std::io::Error),

    /// Reading decompressed bytes failed.
    #[error("failed to decompress backup payload")]
    DecompressRead(#[source] std::io::Error),

    /// The decompressed payload exceeded the size cap.
    #[error("decompressed backup payload exceeds {cap} byte cap")]
    DecompressTooLarge { cap: u64 },

    /// bsdiff diff computation returned an I/O error.
    #[error("failed to compute binary diff")]
    DiffCompute(#[source] std::io::Error),

    /// bsdiff patch application returned an I/O error.
    #[error("failed to apply binary patch")]
    PatchApply(#[source] std::io::Error),

    /// zstd compression failed.
    #[error("failed to compress backup payload")]
    Compress(#[source] std::io::Error),

    // ---- hash errors ----
    /// A file could not be opened for hashing.
    #[error("failed to open file for hashing: {path}")]
    HashOpenFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Reading a file during hashing failed.
    #[error("failed to read file for hashing: {path}")]
    HashReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    // ---- crypto errors ----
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

    // ---- adamantine_core::crypto forwarded errors ----
    /// A call into `adamantine_core::crypto` (salt, key derivation, atomic write) failed.
    #[error("backup cryptographic operation failed")]
    AdamantineCrypto(#[source] CryptoError),

    // ---- rekey errors ----
    /// A read-only open refused a pending re-key.
    #[error("backup re-key journal {path} is pending recovery")]
    RekeyJournalPending { path: PathBuf },

    /// The rekey journal could not be serialized.
    #[error("serialize rekey journal")]
    RekeyJournalSerialize(#[source] JsonError),

    /// Atomic write of the rekey journal failed.
    #[error("atomic write of rekey journal")]
    RekeyJournalWrite(#[source] CryptoError),

    /// Reading the rekey journal file failed.
    #[error("read {path}")]
    RekeyJournalRead {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Parsing the rekey journal failed.
    #[error("parse rekey journal")]
    RekeyJournalParse(#[source] JsonError),

    /// Removing a file during rekey cleanup/rollback failed.
    #[error("remove {path}")]
    RekeyRemoveFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Reading the copy of the index an older build left failed.
    #[error("read index.json.pre-rekey")]
    RekeyReadIndexSidecar(#[source] std::io::Error),

    /// An active base chain is missing its wrapped DEK during rekey.
    #[error("active chain {id} missing wrapped DEK")]
    RekeyMissingWrappedDek { id: String },

    /// The key the index holds for the newest chain does not decrypt its base.
    #[error("the newest base backup {id} cannot be read; rebuild the backup index, then try again")]
    NewestBaseUnreadable {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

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

    /// Reading a base backup file during rekey failed.
    #[error("read base backup {id} at {path}")]
    RekeyReadBase {
        id: String,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Rewriting a base backup header during rekey failed.
    #[error("rewrite base backup {id} at {path}")]
    RekeyRewriteBase {
        id: String,
        path: PathBuf,
        #[source]
        source: CryptoError,
    },

    /// The rekey journal is present but the current passkey fingerprint matches neither old nor new.
    #[error(transparent)]
    RekeyJournalUnresolvable(Box<RekeyJournalUnresolvable>),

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

    /// The live database could not be looked for while a passkey change was pending.
    #[error("look for the database {path}")]
    FindDatabase {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Which passkey opens the live database could not be found out.
    #[error("read the database {path} to see which passkey opens it")]
    ProbeDatabase {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },

    /// The changes made in a directory could not be flushed to disk.
    #[error("flush {path} to disk")]
    SyncDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    // ---- migration errors ----
    /// Reading a backup file during migration failed.
    #[error("read {path}")]
    MigrationReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Decrypting a backup file during migration failed.
    #[error("decrypt {id} with current KEK")]
    MigrationDecrypt {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// Re-encrypting a backup file during migration failed.
    #[error("re-encrypt {id} under DEK")]
    MigrationReEncrypt {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// Staging (atomic write) a migrated file failed.
    #[error("stage {path}")]
    MigrationStageFile {
        path: PathBuf,
        #[source]
        source: CryptoError,
    },

    /// Renaming a staged migrated file to its final location failed.
    #[error("rename {src} -> {dst}")]
    MigrationRenameFile {
        src: PathBuf,
        dst: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The index could not be persisted during or after migration.
    #[error("persist index after chain {chain_id}")]
    MigrationPersistIndex {
        chain_id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// Migration of encrypted index was attempted without a KEK.
    #[error(
        "cannot migrate encrypted backup index without a KEK: \
         re-run with a passkey set (ADAMANTINE_PASSKEY or --passkey)"
    )]
    MigrationEncryptedNoKek,

    /// Migration to v3 of encrypted index was attempted without a KEK.
    #[error(
        "cannot migrate encrypted backup index to v3 without a KEK: \
         re-run with a passkey set (ADAMANTINE_PASSKEY or --passkey)"
    )]
    MigrationV3EncryptedNoKek,

    /// A base entry is encrypted but has no wrapped DEK to embed at v3.
    #[error("base {id} is encrypted but has no wrapped DEK to embed at v3")]
    MigrationV3MissingWrappedDek { id: String },

    /// The on-disk type-3 header unwraps to a different DEK than the index entry.
    #[error(
        "base {id}: on-disk header DEK does not match index wrapped DEK \
         (file may be tampered; refusing to reconcile metadata)"
    )]
    MigrationV3HeaderMismatch { id: String },

    /// A v3 migration file rewrite failed.
    #[error("rewrite {path} with header")]
    MigrationV3RewriteFile {
        path: PathBuf,
        #[source]
        source: CryptoError,
    },

    /// Persisting the index after v3 migration reconciliation failed.
    #[error("persist index after reconciling metadata for {id}")]
    MigrationV3PersistReconciled {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// Persisting the index after embedding a v3 header failed.
    #[error("persist index after embedding header for {id}")]
    MigrationV3PersistEmbedded {
        id: String,
        #[source]
        source: Box<BackupError>,
    },

    /// An unknown migration version was requested.
    #[error("no migration registered for version {version}")]
    MigrationUnknownVersion { version: u32 },

    /// A v1->v2 migration step failed.
    #[error("v1 -> v2 migration failed")]
    MigrationV1ToV2(#[source] Box<BackupError>),

    /// A v2->v3 migration step failed.
    #[error("v2 -> v3 migration failed")]
    MigrationV2ToV3(#[source] Box<BackupError>),

    // ---- chain replay ----
    /// Reading the base backup file during chain replay failed.
    #[error("failed to read base backup: {filename}")]
    ReplayReadBase {
        filename: String,
        #[source]
        source: std::io::Error,
    },

    /// Reading a diff backup file during chain replay failed.
    #[error("failed to read diff backup: {filename}")]
    ReplayReadDiff {
        filename: String,
        #[source]
        source: std::io::Error,
    },
}

impl BackupError {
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
