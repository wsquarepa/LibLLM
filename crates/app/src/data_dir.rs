//! Opening and unlocking a data directory.
//!
//! A data directory is one of three kinds, told apart by its marker files: no `data.db` and no
//! `.salt` is a first run, unless encrypted backups show that both are lost ([`SaltLost`]);
//! `data.db` with a `.salt` is encrypted; `data.db` alone is plaintext. A `.salt` without a
//! `data.db` is a half-finished set-up or, beside backups, a lost database ([`DatabaseLost`]), and
//! is refused. Opening a directory takes the writer lock, which the returned [`OpenedDataDir`]
//! keeps until dropped.
//!
//! The operations that touch the database take the directory path rather than the
//! [`OpenedDataDir`], so a caller can move them onto a worker thread: passkey derivation is
//! deliberately slow. They do not take the lock themselves; the caller must hold it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use adamantine_backup::BackupError;
use adamantine_backup::index::{BackupIndex, backup_file_ids, holds_encrypted_base, load_index};
use adamantine_backup::snapshot::holds_database;
use adamantine_config::ConfigError;
use adamantine_core::crypto::{
    self, CryptoError, DerivedKey, KeySet, SALT_LEN, derive_key_set, with_suffix,
};
use adamantine_core::identity::migrated_id;
use adamantine_core::persona::{PERSONA_KIND, PersonaId};
use adamantine_core::preset::{
    PRESET_FOLDERS, PresetScan, PresetScanError, RejectedPresetFile, scan_preset_files,
};
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::error_chain;
use adamantine_core::worldinfo::{names_legacy_worldbooks, resolve_configured_worldbooks};
use adamantine_storage::DbError;
use adamantine_storage::db::{
    Database, LegacyMacro, MACRO_IMPORT_VERSION, MigrationInputs, PRESET_IMPORT_VERSION,
};
use rusqlite::ErrorCode;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::data_dir_validation::has_legacy_data;
use crate::macro_migration::{self, MacroMigrationReport};
use crate::presets::PresetLibrary;
use crate::regex_rules;
use crate::unimported_regex::{self, UnimportedRegexRules};
use crate::writer_lock::{WriterLock, WriterLockError};

pub(crate) const DATABASE_FILE: &str = "data.db";
pub(crate) const SALT_FILE: &str = ".salt";
/// Where presets lived before the database held them. Only the import reads it.
const PRESET_FILES_DIR: &str = "presets";
const DEFAULT_PERSONA_KEY: &str = "default_persona";
const SQLITE_SIDECAR_SUFFIXES: [&str; 2] = ["-wal", "-shm"];

/// The release channel of a build that was not given one: a developer build.
pub const DEV_CHANNEL: &str = "unknown";

/// Set to exactly `1` to let a developer build use the platform default data directory.
pub const DEV_DEFAULT_DATA_DIR_ENV: &str = "ADAMANTINE_DEV_DEFAULT_DATA_DIR";

/// What a data directory holds, which decides how it is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataDirState {
    FirstRun,
    Encrypted,
    Plaintext,
}

#[derive(Debug, Error)]
pub enum DataDirError {
    #[error(transparent)]
    Lock(#[from] WriterLockError),
    #[error("failed to create data directory {}", .path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "{} holds data in the 3.x file format; run `admc {}` once (with --passkey, or --no-encrypt for a plaintext directory) to migrate it, then start this app again",
        .path.display(), data_flag(.path)
    )]
    LegacyData { path: PathBuf },
    #[error(transparent)]
    Inspect(#[from] InspectError),
    #[error(
        "data directory {} has a .salt but no data.db and no backups; put data.db back if you \
         still have it, otherwise remove .salt to start fresh",
        .path.display()
    )]
    SaltWithoutDatabase { path: PathBuf },
    #[error(transparent)]
    DatabaseLost(#[from] DatabaseLost),
    #[error(transparent)]
    SaltLost(#[from] SaltLost),
    #[error("data directory {} is {found:?}, but this operation needs {expected:?}", .path.display())]
    UnexpectedState {
        path: PathBuf,
        expected: DataDirState,
        found: DataDirState,
    },
    #[error(transparent)]
    Salt(#[from] CryptoError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    PresetFiles(#[from] PresetScanError),
    #[error(
        "the database in {} cannot be read as plaintext; if it is encrypted, its .salt file is missing",
        .path.display()
    )]
    PlaintextUnreadable {
        path: PathBuf,
        #[source]
        source: Box<DbError>,
    },
    #[error("failed to open the database in {}", .path.display())]
    Storage {
        path: PathBuf,
        #[source]
        source: Box<DbError>,
    },
}

/// Why the files of a data directory do not say what it holds. It names the one that failed.
#[derive(Debug, Error)]
pub enum InspectError {
    #[error("failed to inspect {}", .path.display())]
    File {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Backups(#[from] BackupError),
}

fn exists(path: &Path) -> Result<bool, InspectError> {
    path.try_exists().map_err(|source| InspectError::File {
        path: path.to_path_buf(),
        source,
    })
}

/// Whether `data.db` in the directory `path` holds a database (see [`holds_database`]).
fn has_database(path: &Path) -> Result<bool, InspectError> {
    let database = path.join(DATABASE_FILE);
    holds_database(&database).map_err(|source| InspectError::File {
        path: database,
        source,
    })
}

/// An encrypted data directory whose database is gone while backups of it remain. They open only
/// with keys derived from its `.salt`, so nothing may suggest removing that file.
#[derive(Debug, Error)]
#[error(
    "the database in {} is missing or empty, but there are backups of it: {way_back}. Keep the \
     .salt file, because no backup opens without it",
    .path.display()
)]
pub struct DatabaseLost {
    path: PathBuf,
    way_back: RestoreCommands,
}

impl DatabaseLost {
    /// Whether the directory `path` lost its database: `data.db` is missing or empty. Files of 3.x
    /// awaiting migration never had one.
    pub fn find(path: &Path) -> Result<Option<Self>, InspectError> {
        if has_database(path)? || has_legacy_data(path) || !exists(&path.join(SALT_FILE))? {
            return Ok(None);
        }
        Ok(way_back(path)?.map(|way_back| Self {
            path: path.to_path_buf(),
            way_back,
        }))
    }
}

/// A data directory that lost both its database and its `.salt` while encrypted backups of it remain.
/// It must not be set up again: beside a new `.salt`, every message about those backups would blame
/// the passkey instead of the loss.
#[derive(Debug, Error)]
#[error(
    "{cause}. If you have no copy of the .salt file, you can start fresh: use another, empty data \
     directory, or move the folder {} out of this one first",
    .backups_dir.display()
)]
pub struct SaltLost {
    cause: String,
    backups_dir: PathBuf,
}

impl SaltLost {
    /// Whether the directory `path` has encrypted backups and neither a `.salt` nor a database
    /// (`data.db` is missing or empty). Files of 3.x awaiting migration never had one.
    ///
    /// The backup index says whether a backup is encrypted, and so do the full backup files, which
    /// an index rebuilt without the salt leaves out. Those older than their header do not tell, and
    /// nor do diffs (see [`holds_encrypted_base`]), so with only such files that no index lists the
    /// directory still counts as a first run.
    pub fn find(path: &Path) -> Result<Option<Self>, InspectError> {
        if exists(&path.join(SALT_FILE))? || has_database(path)? || has_legacy_data(path) {
            return Ok(None);
        }
        let backups_dir = path.join("backups");
        let index = load_index(&backups_dir.join("index.json"))
            .inspect_err(|error| {
                tracing::warn!(error = %error_chain(error), "data_dir.backup_index_unreadable");
            })
            .ok();
        let lists_an_encrypted_backup = index
            .as_ref()
            .is_some_and(|index| index.entries.iter().any(|entry| entry.encrypted));
        if !lists_an_encrypted_backup && !holds_encrypted_base(&backups_dir)? {
            return Ok(None);
        }
        let mut cause = BackupError::SaltMissing {
            path: path.join(SALT_FILE),
        }
        .to_string();
        let index = index.filter(|index| !index.entries.is_empty());
        if index.is_some() && !lists_an_encrypted_backup {
            let command = encrypted_cli_command(path, &adamantine_config::default_data_dir());
            cause.push_str(&format!(
                ". The backup index leaves the encrypted backups out, so once the file is back, \
                 first run `{command} recover rebuild-index`"
            ));
        }
        if index.is_some_and(|index| lists_an_open_point(&index, &backups_dir)) {
            // Not `cli_command`: what a restore brings back here is a plaintext directory.
            let RestoreCommands { list, restore } =
                RestoreCommands::through(&plaintext_cli_command(path));
            cause.push_str(&format!(
                ". Backups that are not encrypted open without it: `{list}` shows \"no\" \
                 under Encrypted for them, and `{restore}` brings one back"
            ));
        }
        Ok(Some(Self { cause, backups_dir }))
    }

    /// What is wrong, how to put it right, and how to bring back a backup that opens without the
    /// `.salt` if there is one. How to start fresh is left out.
    pub fn cause(&self) -> &str {
        &self.cause
    }
}

/// Whether `index` lists a point that opens without any key: neither it nor the base it needs is
/// encrypted, and the files of both are in `backups_dir`.
fn lists_an_open_point(index: &BackupIndex, backups_dir: &Path) -> bool {
    index
        .entries
        .iter()
        .filter_map(|entry| index.point(&entry.id).ok())
        .any(|point| {
            point
                .entries()
                .all(|entry| !entry.encrypted && backups_dir.join(&entry.filename).is_file())
        })
}

/// What to do about a database that did not open, when its file may be damaged and there are
/// backups to go back to.
#[derive(Debug)]
pub struct DamageAdvice {
    /// What is wrong, or what to do first when that may put it right.
    first: &'static str,
    /// What is wrong if `first` was of no help, for damage that shows as something else.
    otherwise: Option<&'static str>,
    /// `Err` when the backups could not be listed.
    way_back: Result<RestoreCommands, BackupError>,
}

impl DamageAdvice {
    /// The advice as sentences, for a terminal. `app` is what the reader knows the desktop app
    /// as, which has to close before a restore.
    pub fn in_sentences(&self, app: &str) -> String {
        let (first, way_back) = (self.first, self.steps(app));
        let way_back = match &self.way_back {
            Ok(commands) => format!("{way_back}, then: {commands}."),
            Err(_) => way_back,
        };
        match self.otherwise {
            Some(otherwise) => format!("{first} {otherwise} {way_back}"),
            None => format!("{first}\n{way_back}"),
        }
    }

    /// The advice as paragraphs with each command on a line of its own, for a dialog or a screen.
    /// `app` as in [`Self::in_sentences`].
    pub fn in_paragraphs(&self, app: &str) -> String {
        let otherwise = self
            .otherwise
            .map_or_else(String::new, |otherwise| format!("{otherwise} "));
        let steps = self.steps(app);
        let commands = match &self.way_back {
            Ok(RestoreCommands { list, restore }) => format!(
                ". The first command shows the backups, the second brings one back:\n{list}\n{restore}"
            ),
            Err(_) => String::new(),
        };
        format!("{}\n\n{otherwise}{steps}{commands}", self.first)
    }

    /// What comes before the commands, without a full stop, or why there are none.
    fn steps(&self, app: &str) -> String {
        match &self.way_back {
            Ok(_) => format!(
                "A restore replaces your current sessions with those of the backup. To do that, \
                 close {app}"
            ),
            Err(error) => format!("The backups could not be listed: {}.", error_chain(error)),
        }
    }
}

/// The [`DamageAdvice`] for `error`, of opening the database of `path`, or `None` when the error is
/// no sign of damage or there is no backup. Damage to the first page looks like a wrong key, so the
/// advice then is to check the passkey first.
pub fn damage_advice(
    path: &Path,
    error: &(dyn std::error::Error + 'static),
) -> Option<DamageAdvice> {
    let encrypted = path.join(SALT_FILE).exists();
    let (first, otherwise) = error_causes(error).find_map(|cause| {
        let code = cause
            .downcast_ref()
            .and_then(rusqlite::Error::sqlite_error_code);
        match (cause.downcast_ref(), code) {
            (_, Some(ErrorCode::DatabaseCorrupt)) => Some(("The database is damaged.", None)),
            (Some(UnlockError::WrongPasskey), _) => Some(CHECK_THE_PASSKEY),
            (_, Some(ErrorCode::NotADatabase)) if encrypted => Some(CHECK_THE_PASSKEY),
            (_, Some(ErrorCode::NotADatabase)) => Some(PUT_THE_SALT_BACK),
            _ => None,
        }
    })?;
    Some(DamageAdvice {
        first,
        otherwise,
        way_back: way_back(path).transpose()?,
    })
}

const CHECK_THE_PASSKEY: (&str, Option<&str>) = (
    "Check Caps Lock and the keyboard layout, and whether the passkey was changed.",
    Some("If you are sure it is right, the database or its .salt file may be damaged."),
);

const PUT_THE_SALT_BACK: (&str, Option<&str>) = (
    "If your data was encrypted, put the .salt file back first: no backup opens without it.",
    Some("If it was not, the database is damaged."),
);

fn error_causes<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> impl Iterator<Item = &'a (dyn std::error::Error + 'static)> {
    std::iter::successors(Some(error), |error| error.source())
}

/// The `admc` commands that show the backups of a directory and bring one back.
#[derive(Debug)]
struct RestoreCommands {
    list: String,
    restore: String,
}

impl RestoreCommands {
    /// The commands as `command`, which is `admc` on the directory, runs them.
    fn through(command: &str) -> Self {
        Self {
            list: format!("{command} recover list"),
            restore: format!("{command} recover restore <id>"),
        }
    }
}

impl fmt::Display for RestoreCommands {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { list, restore } = self;
        write!(
            formatter,
            "`{list}` shows the backups and `{restore}` brings one back"
        )
    }
}

/// The commands that bring the chats of the directory `path` back from its backups, or `None` when
/// it has no backup files.
fn way_back(path: &Path) -> Result<Option<RestoreCommands>, BackupError> {
    if backup_file_ids(&path.join("backups"))?.is_empty() {
        return Ok(None);
    }
    Ok(Some(RestoreCommands::through(&cli_command(path))))
}

#[derive(Debug, Error)]
pub enum UnlockError {
    /// The passkey does not decrypt the database.
    #[error("wrong passkey")]
    WrongPasskey,
    #[error(transparent)]
    Directory(#[from] DataDirError),
    #[error("failed to derive the encryption keys")]
    KeyDerivation(#[source] CryptoError),
    #[error("failed to open the database in {}", .path.display())]
    Storage {
        path: PathBuf,
        #[source]
        source: Box<DbError>,
    },
}

/// The main database as opening it leaves it.
pub struct MainDatabase {
    pub database: Database,
    pub report: OpeningReport,
}

/// What one open of the database has to tell the user. No later open finds it again, so whoever
/// opens the database says it, or passes it on.
pub struct OpeningReport {
    /// The preset files a migration run by this call could not import. They are still on disk.
    pub rejected_presets: Vec<RejectedPresetFile>,
    /// The `[[regex]]` entries this call found in `config.toml` after the regex rule import that
    /// the database did not already hold, and where their text went.
    pub unimported_regex_rules: Option<UnimportedRegexRules>,
    /// The `[macros]` entries the macro import run by this call renamed, and those of a
    /// `[macros]` table this call removed from `config.toml` that the database did not hold.
    /// `None` when there are neither.
    pub macro_migration: Option<MacroMigrationReport>,
}

/// A database that has just been opened.
struct Opening {
    database: Database,
    /// What the migrations took from the preset files, if the preset import ran just now.
    import: Option<PresetScan>,
    /// The entries the macro import renamed, if it ran just now.
    renamed_macros: Vec<LegacyMacro>,
}

/// A data directory whose writer lock this process holds.
#[derive(Debug)]
pub struct OpenedDataDir {
    path: PathBuf,
    state: DataDirState,
    lock: WriterLock,
}

impl OpenedDataDir {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn state(&self) -> DataDirState {
        self.state
    }

    /// The database file inside the directory.
    pub fn database_path(&self) -> PathBuf {
        self.path.join(DATABASE_FILE)
    }

    /// Refuses the directory after all: releases the writer lock and removes the lock files
    /// that taking it created.
    pub fn discard(self) {
        self.lock.discard();
    }
}

/// Whether a developer build must refuse the platform default data directory: the channel is
/// [`DEV_CHANNEL`], no data directory was given, and [`DEV_DEFAULT_DATA_DIR_ENV`] is not exactly
/// `1`. Release builds have no gate.
pub fn dev_build_refuses_default_data_dir(
    channel: &str,
    data_given: bool,
    opt_in: Option<&str>,
) -> bool {
    channel == DEV_CHANNEL && !data_given && opt_in != Some("1")
}

/// Creates `path` when missing, takes its writer lock and classifies it.
///
/// Errors with `Lock(Held { pid, .. })` while another process writes to the directory, and with
/// [`DataDirError::SaltWithoutDatabase`] for a half-finished set-up, and with
/// [`DataDirError::DatabaseLost`] when only backups of the database remain, or with
/// [`DataDirError::SaltLost`] when their `.salt` is gone too. A directory refused
/// after the lock is taken is left without the lock files that taking it created.
pub fn open_data_dir(path: &Path) -> Result<OpenedDataDir, DataDirError> {
    std::fs::create_dir_all(path).map_err(|source| DataDirError::CreateDir {
        path: path.to_path_buf(),
        source,
    })?;
    let lock = WriterLock::acquire(path)?;
    match classify(path) {
        Ok(state) => Ok(OpenedDataDir {
            path: path.to_path_buf(),
            state,
            lock,
        }),
        Err(error) => {
            lock.discard();
            Err(error)
        }
    }
}

/// Reads the marker files of `path`.
pub fn classify(path: &Path) -> Result<DataDirState, DataDirError> {
    let database_file_exists = exists(&path.join(DATABASE_FILE))?;
    let has_salt = exists(&path.join(SALT_FILE))?;
    // Legacy files outrank the salt check: their encrypted layout has a salt and no database, and
    // that salt is the only key material for the files awaiting migration.
    if !database_file_exists && has_legacy_data(path) {
        return Err(DataDirError::LegacyData {
            path: path.to_path_buf(),
        });
    }
    if let Some(lost) = DatabaseLost::find(path)? {
        return Err(lost.into());
    }
    if let Some(lost) = SaltLost::find(path)? {
        return Err(lost.into());
    }
    match (database_file_exists, has_salt) {
        (false, false) => Ok(DataDirState::FirstRun),
        (true, true) => Ok(DataDirState::Encrypted),
        (true, false) => Ok(DataDirState::Plaintext),
        (false, true) => Err(DataDirError::SaltWithoutDatabase {
            path: path.to_path_buf(),
        }),
    }
}

/// How `admc` is called on `path` once it holds data. Plain `admc` only reaches the platform default,
/// and that one only when it is encrypted, since `--no-encrypt` needs `--data`.
///
/// Without a `.salt` the directory counts as plaintext, unless its newest backup is encrypted: then
/// it has lost that file, and `--no-encrypt` is refused once it is back. A backup index that is
/// missing, empty or unreadable does not say, so the directory still counts as plaintext.
pub fn cli_command(path: &Path) -> String {
    cli_command_unless_default(path, &adamantine_config::default_data_dir())
}

fn cli_command_unless_default(path: &Path, default: &Path) -> String {
    let plaintext =
        matches!(path.join(SALT_FILE).try_exists(), Ok(false)) && !newest_backup_is_encrypted(path);
    if plaintext {
        plaintext_cli_command(path)
    } else {
        encrypted_cli_command(path, default)
    }
}

fn encrypted_cli_command(path: &Path, default: &Path) -> String {
    if path == default {
        "admc".to_owned()
    } else {
        format!("admc {}", data_flag(path))
    }
}

fn plaintext_cli_command(path: &Path) -> String {
    format!("admc {} --no-encrypt", data_flag(path))
}

/// Whether the backup index of the directory `path` says that its newest backup is encrypted. An
/// index that cannot be read says nothing.
fn newest_backup_is_encrypted(path: &Path) -> bool {
    load_index(&path.join("backups/index.json"))
        .is_ok_and(|index| index.entries.last().is_some_and(|newest| newest.encrypted))
}

/// The flag that gives `admc` the directory `path`, quoted for a shell.
pub fn data_flag(path: &Path) -> String {
    format!("--data {}", quote_path(&path.to_string_lossy()))
}

#[cfg(not(windows))]
fn quote_path(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn quote_path(path: &str) -> String {
    // Windows argv parsing doubles backslashes before a literal or closing quote.
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in path.chars() {
        match ch {
            '\\' => backslashes += 1,
            ch => {
                let escapes = if ch == '"' {
                    2 * backslashes + 1
                } else {
                    backslashes
                };
                quoted.extend(std::iter::repeat_n('\\', escapes));
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', 2 * backslashes));
    quoted.push('"');
    quoted
}

fn require_state(path: &Path, expected: DataDirState) -> Result<(), DataDirError> {
    let found = classify(path)?;
    if found == expected {
        Ok(())
    } else {
        Err(DataDirError::UnexpectedState {
            path: path.to_path_buf(),
            expected,
            found,
        })
    }
}

pub(crate) fn is_not_a_database(error: &DbError) -> bool {
    let code = match error {
        DbError::Query { source, .. } | DbError::Sqlite(source) => source.sqlite_error_code(),
        _ => None,
    };
    code == Some(ErrorCode::NotADatabase)
}

/// Derives the keys from `passkey` and the directory's salt and opens the encrypted database.
/// Slow by design (Argon2): call it off the UI thread.
///
/// Errors with [`UnlockError::WrongPasskey`] when the key does not decrypt the database, which
/// is kept apart from [`UnlockError::Storage`] so a typo is not reported as damage.
pub fn unlock(
    path: &Path,
    passkey: Zeroizing<String>,
) -> Result<(MainDatabase, KeySet), UnlockError> {
    unlock_with_keys(path, derive_keys(path, passkey)?)
}

/// Derives the keys of the encrypted directory `path` from `passkey`, without checking that they
/// open its database. Slow by design (Argon2): call it off the UI thread.
pub fn derive_keys(path: &Path, passkey: Zeroizing<String>) -> Result<KeySet, UnlockError> {
    let salt = read_salt(path)?;
    derive_key_set(passkey, &salt).map_err(UnlockError::KeyDerivation)
}

/// The salt of the encrypted directory `path`, which binds a remembered device to it.
pub fn read_salt(path: &Path) -> Result<[u8; SALT_LEN], DataDirError> {
    require_state(path, DataDirState::Encrypted)?;
    Ok(crypto::load_or_create_salt(&path.join(SALT_FILE))?)
}

/// Opens the encrypted database of `path` with keys that were derived earlier, so no Argon2 runs.
///
/// Errors with [`UnlockError::WrongPasskey`] when the keys do not decrypt the database.
pub fn unlock_with_keys(path: &Path, keys: KeySet) -> Result<(MainDatabase, KeySet), UnlockError> {
    require_state(path, DataDirState::Encrypted)?;
    match open_database(path, Some(keys.db_key())) {
        Ok(opened) => Ok((opened, keys)),
        Err(DataDirError::Storage { source, .. }) if is_not_a_database(&source) => {
            Err(UnlockError::WrongPasskey)
        }
        Err(DataDirError::Storage { path, source }) => Err(UnlockError::Storage { path, source }),
        Err(error) => Err(error.into()),
    }
}

/// Creates the salt and an encrypted database in a first-run directory. Slow by design (Argon2):
/// call it off the UI thread. A failure part-way removes what it created, so the directory is
/// a first run again instead of a refused half-finished set-up.
pub fn set_up_passkey(
    path: &Path,
    passkey: Zeroizing<String>,
) -> Result<(MainDatabase, KeySet), DataDirError> {
    require_state(path, DataDirState::FirstRun)?;
    let (opening, keys) =
        create_encrypted(path, passkey).inspect_err(|_| discard_partial_setup(path))?;
    Ok((finish_migrations(path, opening), keys))
}

fn create_encrypted(
    path: &Path,
    passkey: Zeroizing<String>,
) -> Result<(Opening, KeySet), DataDirError> {
    let salt: [u8; SALT_LEN] = crypto::load_or_create_salt(&path.join(SALT_FILE))?;
    let keys = derive_key_set(passkey, &salt)?;
    let opening = migrate_database(path, Some(keys.db_key()), 0)?;
    Ok((opening, keys))
}

/// Opens the database of a plaintext directory.
///
/// Errors with [`DataDirError::PlaintextUnreadable`] for a database that is not plaintext, which
/// is what an encrypted database looks like when its salt has been lost.
pub fn open_plaintext(path: &Path) -> Result<MainDatabase, DataDirError> {
    require_state(path, DataDirState::Plaintext)?;
    open_database(path, None)
}

/// Creates a plaintext database in a first-run directory.
pub fn set_up_plaintext(path: &Path) -> Result<MainDatabase, DataDirError> {
    require_state(path, DataDirState::FirstRun)?;
    let opening = migrate_database(path, None, 0).inspect_err(|_| discard_partial_setup(path))?;
    Ok(finish_migrations(path, opening))
}

/// Opens the main database in a directory whose writer lock the caller holds, applying database
/// and config migrations. Preset files are imported by the migration that creates the preset
/// tables, then deleted; those it cannot read or parse are left on disk, logged and returned. A
/// config rewrite that fails after the database has committed is logged and retried on the next
/// open. Errors if the database cannot be opened, if a pending migration fails, or if a preset
/// folder cannot be listed.
/// An already-migrated database can open while its config is unreadable or has invalid TOML.
pub fn open_database(path: &Path, key: Option<&DerivedKey>) -> Result<MainDatabase, DataDirError> {
    let db_path = path.join(DATABASE_FILE);
    let mut schema_version = 0;
    if exists(&db_path)? {
        match Database::open_current(&db_path, key) {
            Ok(database) => {
                let opening = Opening {
                    database,
                    import: None,
                    renamed_macros: Vec::new(),
                };
                return Ok(finish_migrations(path, opening));
            }
            Err(DbError::SchemaOutdated { found, .. }) => schema_version = found,
            Err(source) => return Err(database_open_error(path, key, source)),
        }
    }
    let opening = migrate_database(path, key, schema_version)?;
    Ok(finish_migrations(path, opening))
}

/// Migrates a database at `schema_version`. The preset files are read first, and only while the
/// import is still pending: a file that appears after it must never be taken for an imported one.
fn migrate_database(
    path: &Path,
    key: Option<&DerivedKey>,
    schema_version: i64,
) -> Result<Opening, DataDirError> {
    let config = adamantine_config::load_at(&path.join("config.toml"))?;
    let import = (schema_version < PRESET_IMPORT_VERSION)
        .then(|| scan_preset_files(&path.join(PRESET_FILES_DIR)))
        .transpose()?;
    let renamed_macros = if schema_version < MACRO_IMPORT_VERSION {
        macro_migration::renames(&config.macros)
    } else {
        Vec::new()
    };
    let inputs = MigrationInputs {
        sampling: SamplingParams::default().with_overrides(&config.sampling),
        preset_files: import
            .as_ref()
            .map(|scan| scan.files.clone())
            .unwrap_or_default(),
        regex_rules: config.regex,
        macros: config.macros,
    };
    let database = Database::open_with_inputs(&path.join(DATABASE_FILE), key, &inputs)
        .map_err(|source| database_open_error(path, key, source))?;
    for rejected in import.iter().flat_map(|scan| &scan.rejected) {
        tracing::warn!(
            path = %rejected.path.display(),
            reason = %error_chain(&rejected.reason),
            "preset_migration.file_not_imported"
        );
    }
    Ok(Opening {
        database,
        import,
        renamed_macros,
    })
}

fn database_open_error(path: &Path, key: Option<&DerivedKey>, source: DbError) -> DataDirError {
    if key.is_none() && is_not_a_database(&source) {
        DataDirError::PlaintextUnreadable {
            path: path.to_path_buf(),
            source: Box::new(source),
        }
    } else {
        DataDirError::Storage {
            path: path.to_path_buf(),
            source: Box::new(source),
        }
    }
}

/// Removes the file summaries earlier builds never finished, then finishes what the committed
/// migrations left outside the database: `config.toml` is rewritten, and its `[macros]` table
/// removed, then, whether or not either succeeded, the imported preset files are deleted along
/// with the preset folders that leaves empty.
fn finish_migrations(path: &Path, opening: Opening) -> MainDatabase {
    let Opening {
        database,
        import,
        renamed_macros,
    } = opening;
    if let Err(error) = database.delete_unfinished_file_summaries() {
        // They read as absent and the next summary of the file replaces them, so they can stay.
        tracing::warn!(error = %error_chain(&error), "data_dir.unfinished_file_summaries");
    }
    let unimported_regex_rules = rewrite_config_after_migrations(path, &database);
    let unheld_macros = macro_migration::remove_config_macros(&path.join("config.toml"), &database);
    let rejected_presets = import.map_or_else(Vec::new, |scan| {
        delete_imported_files(&scan.imported);
        remove_empty_preset_folders(&path.join(PRESET_FILES_DIR));
        scan.rejected
    });
    MainDatabase {
        database,
        report: OpeningReport {
            rejected_presets,
            unimported_regex_rules,
            macro_migration: MacroMigrationReport::of(renamed_macros, unheld_macros),
        },
    }
}

/// Finishes the imports in `config.toml`: drops the imported `[sampling]` section and turns preset
/// and World book names into identities, then drops the `[[regex]]` table. Each step changes
/// nothing once it has been done. The database has already committed by now, so a file that
/// cannot be read, parsed or replaced is logged and left for the next open to retry. Settings
/// loading reports an unreadable file on its own.
///
/// Returns the `[[regex]]` entries the database does not hold, once the file without them has
/// been written. Right after the import the database holds every entry, so this is only ever an
/// entry added after it.
fn rewrite_config_after_migrations(
    path: &Path,
    database: &Database,
) -> Option<UnimportedRegexRules> {
    let config = path.join("config.toml");
    rewrite_config_identities(&config, database);
    remove_config_regex_rules(path, &config, database)
}

/// Drops `[sampling]` from `config`, and names its presets, World books and default persona by
/// their identities.
fn rewrite_config_identities(config: &Path, database: &Database) {
    let library = PresetLibrary::load(database)
        .inspect_err(|error| tracing::warn!(error = %error_chain(&error), "preset_migration.library_unreadable"))
        .ok();
    let worldbooks = database
        .list_worldbooks()
        .inspect_err(|error| tracing::warn!(error = %error_chain(&error), "worldbook_migration.books_unreadable"))
        .ok()
        .map(|books| books.into_iter().map(|book| book.id).collect::<HashSet<_>>());
    let personas = database
        .list_personas()
        .inspect_err(|error| tracing::warn!(error = %error_chain(&error), "persona_migration.personas_unreadable"))
        .ok()
        .map(|personas| personas.into_iter().map(|(id, _)| id).collect::<HashSet<_>>());
    let rewritten = adamantine_config::rewrite_config(config, |document| {
        let mut changed = document.remove("sampling").is_some();
        if let Some(library) = &library {
            for (key, rewrite) in library.config_rewrites() {
                changed |= adamantine_config::replace_string(document, key, rewrite);
            }
        }
        if let Some(worldbooks) = &worldbooks {
            changed |= adamantine_config::replace_string_array(document, "worldbooks", |entries| {
                rewritten_worldbook_list(entries, worldbooks)
            });
        }
        if let Some(personas) = &personas {
            let stored_value = document
                .get(DEFAULT_PERSONA_KEY)
                .and_then(|item| item.as_str())
                .map(str::to_owned);
            let migrated = stored_value
                .as_deref()
                .map(|value| migrated_default_persona(value, personas));
            match migrated {
                Some(DefaultPersonaMigration::Replaced(id)) => {
                    changed |=
                        adamantine_config::replace_string(document, DEFAULT_PERSONA_KEY, |_| {
                            Some(id)
                        });
                }
                Some(DefaultPersonaMigration::Dropped) => {
                    tracing::warn!(
                        slug = stored_value.as_deref(),
                        "persona_migration.default_persona_dropped"
                    );
                    changed |= document.remove(DEFAULT_PERSONA_KEY).is_some();
                }
                Some(DefaultPersonaMigration::Kept) | None => {}
            }
        }
        changed
    });
    if let Err(error) = rewritten {
        tracing::warn!(error = %error_chain(&error), "migration.config_rewrite_failed");
    }
}

/// Drops the `[[regex]]` table from `config`, the file of the data `directory`. The text of the
/// entries `database` does not hold is first written to a new file in `directory`, so removing
/// them loses nothing; when that fails the table stays where it is. Returns those entries and
/// where their text went, once the file without them is written.
fn remove_config_regex_rules(
    directory: &Path,
    config: &Path,
    database: &Database,
) -> Option<UnimportedRegexRules> {
    let mut unimported = None;
    let rewritten = adamantine_config::rewrite_config(config, |document| {
        let found = adamantine_config::legacy_regex_rules(config, document);
        let Some(found) = found.and_then(|found| regex_entries_to_remove(found, database)) else {
            return false;
        };
        if !found.is_empty() {
            let text = adamantine_config::legacy_regex_text(document, |position| {
                found.iter().any(|(index, _)| *index == position)
            })
            .unwrap_or_default();
            let saved = unimported_regex::save_removed_entries(
                directory,
                &adamantine_core::session::now_compact(),
                &text,
            );
            let kept = saved.is_err();
            unimported = Some(match saved {
                Ok(file) => UnimportedRegexRules::Saved {
                    rules: rules_of(found),
                    file,
                },
                Err(error) => UnimportedRegexRules::Kept {
                    rules: rules_of(found),
                    error,
                },
            });
            if kept {
                return false;
            }
        }
        document.remove(adamantine_config::LEGACY_REGEX_KEY);
        true
    });
    match rewritten {
        Ok(()) => {
            match &unimported {
                Some(UnimportedRegexRules::Saved { rules, file }) => tracing::warn!(
                    count = rules.len(),
                    file = %file.display(),
                    "regex_migration.config_entries_not_imported"
                ),
                Some(UnimportedRegexRules::Kept { error, .. }) => tracing::warn!(
                    error = %error_chain(error),
                    "regex_migration.config_entries_not_saved"
                ),
                None => {}
            }
            unimported
        }
        Err(error) => {
            tracing::warn!(error = %error_chain(&error), "regex_migration.config_rewrite_failed");
            None
        }
    }
}

fn rules_of(found: Vec<(usize, RegexRule)>) -> Vec<RegexRule> {
    found.into_iter().map(|(_, rule)| rule).collect()
}

/// The `[[regex]]` entries `found` that `database` does not hold, each with its position in the
/// table, when the table can be removed. A table that cannot be read as 3.x rules, or compared
/// because the stored rules cannot be read, is logged and kept, so no entry goes unreported.
fn regex_entries_to_remove(
    found: Result<Vec<RegexRule>, ConfigError>,
    database: &Database,
) -> Option<Vec<(usize, RegexRule)>> {
    let found = found
        .inspect_err(|error| {
            tracing::warn!(error = %error_chain(error), "regex_migration.config_table_unreadable");
        })
        .ok()?;
    let stored = regex_rules::rules(database)
        .inspect_err(|error| {
            tracing::warn!(error = %error_chain(error), "regex_migration.stored_rules_unreadable");
        })
        .ok()?;
    Some(
        found
            .into_iter()
            .enumerate()
            .filter(|(_, rule)| !stored.contains(rule))
            .collect(),
    )
}

/// What becomes of `config.toml`'s 4.0 `default_persona` value.
#[derive(Debug, PartialEq, Eq)]
enum DefaultPersonaMigration {
    /// The value is already a UUID, so a rewritten file is never changed again.
    Kept,
    /// The value becomes this UUID, which the persona's migration gave it (ADR-0018).
    Replaced(String),
    /// The value names no stored persona, so the key is dropped.
    Dropped,
}

/// What `config.toml`'s 4.0 `default_persona` `value`, a persona's slug, becomes when `stored`
/// holds the personas the migration kept.
fn migrated_default_persona(value: &str, stored: &HashSet<PersonaId>) -> DefaultPersonaMigration {
    if Uuid::parse_str(value).is_ok() {
        return DefaultPersonaMigration::Kept;
    }
    let id = PersonaId::from_uuid(migrated_id(PERSONA_KIND, value));
    if stored.contains(&id) {
        DefaultPersonaMigration::Replaced(id.to_string())
    } else {
        DefaultPersonaMigration::Dropped
    }
}

/// The `config.toml` `worldbooks` entries with each 3.x name replaced by the UUID of the book in
/// `stored` it names, resolved by [`resolve_configured_worldbooks`], and the names that name none
/// dropped with one warning counting them. `None` when every entry is already a UUID, so a
/// rewritten list is never changed again.
fn rewritten_worldbook_list(entries: &[&str], stored: &HashSet<Uuid>) -> Option<Vec<String>> {
    if !names_legacy_worldbooks(entries) {
        return None;
    }
    let (ids, dropped) = resolve_configured_worldbooks(entries, stored);
    if !dropped.is_empty() {
        tracing::warn!(
            dropped = dropped.len(),
            "worldbook_migration.global_names_dropped"
        );
    }
    Some(ids.iter().map(Uuid::to_string).collect())
}

fn delete_imported_files(files: &[PathBuf]) {
    for file in files {
        if let Err(error) = std::fs::remove_file(file) {
            tracing::warn!(
                path = %file.display(),
                error = %error_chain(&error),
                "preset_migration.imported_file_not_deleted"
            );
        }
    }
}

fn remove_empty_preset_folders(presets_dir: &Path) {
    let folders = PRESET_FOLDERS.map(|folder| presets_dir.join(folder));
    for folder in folders
        .iter()
        .map(PathBuf::as_path)
        .chain(std::iter::once(presets_dir))
    {
        match std::fs::remove_dir(folder) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => tracing::warn!(
                path = %folder.display(),
                error = %error_chain(&error),
                "preset_migration.empty_folder_not_removed"
            ),
        }
    }
}

/// The WAL and SHM files of the `SQLite` database at `database`.
pub(crate) fn sidecar_paths(database: &Path) -> [PathBuf; 2] {
    SQLITE_SIDECAR_SUFFIXES.map(|suffix| with_suffix(database, suffix))
}

/// Removes the salt and database files of a set-up that failed. Only called on a directory that
/// was a first run, so nothing removed here was there before. A file that cannot be removed is
/// logged; the directory then reports `SaltWithoutDatabase` or an existing database next launch.
fn discard_partial_setup(path: &Path) {
    let database = path.join(DATABASE_FILE);
    let sidecars = sidecar_paths(&database);
    for file in [path.join(SALT_FILE), database].into_iter().chain(sidecars) {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %file.display(), error = %error_chain(&error), "data_dir.discard_partial_setup");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    use adamantine_backup::index::{BackupIndex, load_index, save_index};
    use adamantine_backup::snapshot::create_snapshot;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::regex_rules::{RegexRule, Scope, Target};
    use adamantine_core::text::error_chain;
    use adamantine_storage::db::migrations::rewind::{rewind_schema, stamp_newer_schema};
    use zeroize::Zeroizing;

    use super::{
        DataDirError, DataDirState, DefaultPersonaMigration, UnlockError, classify,
        cli_command_unless_default, data_flag, dev_build_refuses_default_data_dir,
        discard_partial_setup, migrated_default_persona, open_data_dir, open_plaintext,
        set_up_passkey, set_up_plaintext, unlock,
    };
    use crate::regex_rules;
    use crate::unimported_regex::UnimportedRegexRules;
    use crate::writer_lock::{WriterLock, WriterLockError};

    const PASSKEY: &str = "correct horse battery staple";

    #[test]
    fn a_default_persona_slug_becomes_its_migrated_uuid_or_is_dropped_and_a_uuid_is_kept() {
        let charles =
            adamantine_core::persona::PersonaId::from_uuid(adamantine_core::identity::migrated_id(
                adamantine_core::persona::PERSONA_KIND,
                "charles",
            ));
        let stored = std::collections::HashSet::from([charles.clone()]);

        assert_eq!(
            migrated_default_persona("charles", &stored),
            DefaultPersonaMigration::Replaced(charles.to_string())
        );
        assert_eq!(
            migrated_default_persona("ghost", &stored),
            DefaultPersonaMigration::Dropped
        );
        assert_eq!(
            migrated_default_persona(&charles.to_string(), &stored),
            DefaultPersonaMigration::Kept
        );
    }

    fn passkey(text: &str) -> Zeroizing<String> {
        Zeroizing::new(text.to_owned())
    }

    fn encrypted_directory_with_a_backup() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let (_database, keys) = set_up_passkey(dir.path(), passkey(PASSKEY)).unwrap();
        create_snapshot(dir.path(), Some(&keys), &BackupConfig::default()).unwrap();
        dir
    }

    fn populate_legacy_sessions(dir: &std::path::Path) {
        let sessions = dir.join("sessions");
        fs::create_dir(&sessions).unwrap();
        fs::write(sessions.join("one.json"), "{}").unwrap();
    }

    #[test]
    fn the_cli_command_reaches_the_directory_as_it_is_encrypted() {
        let encrypted = tempfile::tempdir().unwrap();
        fs::write(encrypted.path().join(".salt"), [0; 16]).unwrap();
        let salt_lost = encrypted_directory_with_a_backup();
        fs::remove_file(salt_lost.path().join(".salt")).unwrap();
        let plaintext = tempfile::tempdir().unwrap();
        let elsewhere = Path::new("/elsewhere");
        for (directory, default, flags) in [
            (&encrypted, encrypted.path(), None),
            (&encrypted, elsewhere, Some("")),
            (&salt_lost, salt_lost.path(), None),
            (&salt_lost, elsewhere, Some("")),
            (&plaintext, plaintext.path(), Some(" --no-encrypt")),
            (&plaintext, elsewhere, Some(" --no-encrypt")),
        ] {
            let path = directory.path();
            let expected = flags.map_or_else(
                || "admc".to_owned(),
                |flags| format!("admc {}{flags}", data_flag(path)),
            );
            assert_eq!(cli_command_unless_default(path, default), expected);
        }
    }

    #[test]
    fn the_data_flag_quotes_the_path_for_a_shell() {
        #[cfg(not(windows))]
        let examples = [
            ("/elsewhere/chat files", "--data '/elsewhere/chat files'"),
            (
                "/elsewhere/ada's chat",
                r"--data '/elsewhere/ada'\''s chat'",
            ),
        ];
        #[cfg(windows)]
        let examples = [
            (r"C:\chat files\", r#"--data "C:\chat files\\""#),
            (r#"C:\ada"chat"#, r#"--data "C:\ada\"chat""#),
        ];
        for (path, flag) in examples {
            assert_eq!(data_flag(Path::new(path)), flag);
        }
    }

    #[test]
    fn plaintext_legacy_files_are_refused_with_the_migration_instruction() {
        let dir = tempfile::tempdir().unwrap();
        populate_legacy_sessions(dir.path());

        let error = classify(dir.path()).unwrap_err();

        assert!(matches!(error, DataDirError::LegacyData { .. }));
        let message = error.to_string();
        assert!(
            message.contains(&dir.path().display().to_string()),
            "{message}"
        );
        assert!(message.contains(&data_flag(dir.path())), "{message}");
    }

    #[test]
    fn encrypted_legacy_files_are_refused_without_advising_to_remove_the_salt() {
        let dir = tempfile::tempdir().unwrap();
        populate_legacy_sessions(dir.path());
        fs::write(dir.path().join(".salt"), [0u8; 16]).unwrap();

        let error = classify(dir.path()).unwrap_err();

        assert!(matches!(error, DataDirError::LegacyData { .. }));
        assert!(!error.to_string().contains("remove .salt"), "{error}");
        assert!(dir.path().join(".salt").exists());
    }

    #[test]
    fn leftover_legacy_files_beside_a_database_do_not_block_opening() {
        let dir = tempfile::tempdir().unwrap();
        populate_legacy_sessions(dir.path());
        fs::write(dir.path().join("data.db"), "").unwrap();

        assert_eq!(classify(dir.path()).unwrap(), DataDirState::Plaintext);
    }

    #[test]
    fn opening_a_legacy_directory_is_refused_and_releases_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        populate_legacy_sessions(dir.path());

        assert!(matches!(
            open_data_dir(dir.path()),
            Err(DataDirError::LegacyData { .. })
        ));
        assert!(!dir.path().join(".lock").exists());
        assert!(!dir.path().join(".lock.pid").exists());
        WriterLock::acquire(dir.path()).unwrap();
        assert!(!dir.path().join("data.db").exists());
    }

    #[test]
    fn an_empty_directory_is_a_first_run() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::FirstRun);
    }

    #[test]
    fn housekeeping_files_do_not_stop_a_first_run() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("config.toml"), "").unwrap();
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::FirstRun);
    }

    #[test]
    fn a_database_without_a_salt_is_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("data.db"), "").unwrap();
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::Plaintext);
    }

    #[test]
    fn a_database_with_a_salt_is_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("data.db"), "").unwrap();
        fs::write(dir.path().join(".salt"), "").unwrap();
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::Encrypted);
    }

    #[test]
    fn a_salt_without_a_database_is_refused_and_names_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".salt"), "").unwrap();
        let error = classify(dir.path()).unwrap_err();
        assert!(matches!(error, DataDirError::SaltWithoutDatabase { .. }));
        assert!(
            error
                .to_string()
                .contains(&dir.path().display().to_string())
        );
    }

    #[test]
    fn encrypted_backups_without_database_and_salt_are_refused_and_the_salt_is_named() {
        let dir = encrypted_directory_with_a_backup();
        let (salt, backups) = (dir.path().join(".salt"), dir.path().join("backups"));
        let (database, index) = (dir.path().join("data.db"), backups.join("index.json"));
        fs::remove_file(&salt).unwrap();
        let expected = format!(
            "{} is missing, and no encrypted backup opens without it, whatever the passkey; put it \
             back from a copy of the data directory, then try again. If you have no copy of the \
             .salt file, you can start fresh: use another, empty data directory, or move the folder \
             {} out of this one first",
            salt.display(),
            backups.display()
        );
        let assert_refused = |state: &str| {
            let error = classify(dir.path()).expect_err(state);
            assert_eq!(error.to_string(), expected, "{state}");
        };

        fs::write(&database, "").unwrap();
        assert_refused("an empty database");
        fs::remove_file(&database).unwrap();
        assert_refused("no database");
        // The backup files say that they are encrypted when the index does not.
        save_index(&index, &BackupIndex::new()).unwrap();
        assert_refused("an empty index");
        fs::write(&index, "{").unwrap();
        assert_refused("an unreadable index");
        fs::remove_file(&index).unwrap();
        assert_refused("no index");

        fs::rename(&backups, dir.path().join("moved-out")).unwrap();
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::FirstRun);
    }

    #[test]
    fn a_lost_salt_names_the_way_back_only_when_a_listed_point_opens_without_it() {
        let dir = encrypted_directory_with_a_backup();
        for lost in ["data.db", ".salt"] {
            fs::remove_file(dir.path().join(lost)).unwrap();
        }
        let (backups, aside) = (dir.path().join("backups"), dir.path().join("aside"));
        fs::rename(&backups, &aside).unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        fs::rename(&aside, &backups).unwrap();
        for _ in 0..2 {
            create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        }
        fs::remove_file(dir.path().join("data.db")).unwrap();
        let index_path = backups.join("index.json");
        let index = || load_index(&index_path).unwrap();
        let [encrypted, base, diff] = &index().entries[..] else {
            panic!("an encrypted point and two that are not");
        };
        assert!(encrypted.encrypted && !base.encrypted && !diff.encrypted);
        assert_eq!(diff.base_id.as_ref(), Some(&base.id));
        let names_the_way_back = || {
            let message = classify(dir.path()).unwrap_err().to_string();
            let command = format!("`admc {} --no-encrypt recover", data_flag(dir.path()));
            let list = message.find(&format!("{command} list`"));
            let restore = message.find(&format!("{command} restore <id>`"));
            let fresh = message.find("start fresh");
            assert!(fresh.is_some(), "{message}");
            assert_eq!(list.is_some(), restore.is_some(), "{message}");
            assert!(list <= restore && restore < fresh, "{message}");
            list.is_some()
        };

        let names_the_rebuild = || {
            let message = classify(dir.path()).unwrap_err().to_string();
            let command = format!("`admc {} recover rebuild-index`", data_flag(dir.path()));
            message.contains(&command)
        };

        assert!(names_the_way_back() && !names_the_rebuild());
        let listed = index();
        let mut rebuilt_without_the_salt = index();
        rebuilt_without_the_salt.entries.remove(0);
        save_index(&index_path, &rebuilt_without_the_salt).unwrap();
        assert!(names_the_way_back(), "the encrypted file is not listed");
        assert!(names_the_rebuild(), "the encrypted file is not listed");
        save_index(&index_path, &listed).unwrap();

        let mut without_base = index();
        without_base.entries.remove(1);
        save_index(&index_path, &without_base).unwrap();
        assert!(!names_the_way_back(), "the diff's base is not listed");
        without_base.entries[1].base_id = Some(encrypted.id.clone());
        save_index(&index_path, &without_base).unwrap();
        assert!(!names_the_way_back(), "the diff's base is encrypted");
        without_base.entries[1] = base.clone();
        save_index(&index_path, &without_base).unwrap();
        fs::remove_file(backups.join(&base.filename)).unwrap();
        assert!(!names_the_way_back(), "the base's file is gone");
    }

    #[test]
    fn a_backups_folder_or_file_that_cannot_be_read_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        // A folder in its place cannot be read as a file by any user.
        let backup = backups.join("20200101T000000.000Z-base.bak");
        let assert_names = |path: &Path| {
            let message = error_chain(&classify(dir.path()).unwrap_err());
            assert!(
                message.contains(&format!("could not be read: {}: ", path.display())),
                "{message}"
            );
        };

        fs::create_dir_all(&backup).unwrap();
        assert_names(&backup);

        fs::remove_dir_all(&backups).unwrap();
        fs::write(&backups, "").unwrap();
        assert_names(&backups);
        fs::write(dir.path().join(".salt"), [0; 16]).unwrap();
        assert_names(&backups);
    }

    #[test]
    fn unencrypted_backups_alone_are_a_first_run_whether_or_not_the_index_lists_them() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        fs::remove_file(dir.path().join("data.db")).unwrap();

        assert_eq!(classify(dir.path()).unwrap(), DataDirState::FirstRun);
        fs::remove_file(dir.path().join("backups/index.json")).unwrap();
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::FirstRun);
    }

    #[test]
    fn opening_creates_a_missing_directory_and_holds_the_writer_lock() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("nested").join("data");

        let opened = open_data_dir(&path).unwrap();

        assert_eq!(opened.state(), DataDirState::FirstRun);
        assert_eq!(opened.path(), path);
        assert!(matches!(
            WriterLock::acquire(&path),
            Err(WriterLockError::Held { pid: Some(pid), .. }) if pid == std::process::id()
        ));
        drop(opened);
        WriterLock::acquire(&path).unwrap();
    }

    #[test]
    fn opening_a_held_directory_reports_the_holder() {
        let dir = tempfile::tempdir().unwrap();
        let _held = WriterLock::acquire(dir.path()).unwrap();
        assert!(matches!(
            open_data_dir(dir.path()),
            Err(DataDirError::Lock(WriterLockError::Held { .. }))
        ));
    }

    #[test]
    fn setting_up_a_passkey_creates_an_encrypted_database_that_unlocks() {
        let dir = tempfile::tempdir().unwrap();

        set_up_passkey(dir.path(), passkey(PASSKEY)).unwrap();

        assert!(dir.path().join(".salt").is_file());
        assert!(dir.path().join("data.db").is_file());
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::Encrypted);
        unlock(dir.path(), passkey(PASSKEY)).unwrap();
    }

    #[test]
    fn a_wrong_passkey_is_reported_as_such_and_a_retry_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        set_up_passkey(dir.path(), passkey(PASSKEY)).unwrap();

        let wrong = unlock(dir.path(), passkey("not the passkey"));
        assert!(matches!(wrong, Err(UnlockError::WrongPasskey)));

        unlock(dir.path(), passkey(PASSKEY)).unwrap();
    }

    #[test]
    fn unlocking_a_directory_that_is_not_encrypted_is_refused_without_creating_a_salt() {
        let dir = tempfile::tempdir().unwrap();
        let error = unlock(dir.path(), passkey(PASSKEY)).err().unwrap();
        assert!(matches!(
            error,
            UnlockError::Directory(DataDirError::UnexpectedState {
                found: DataDirState::FirstRun,
                ..
            })
        ));
        assert!(!dir.path().join(".salt").exists());
    }

    #[test]
    fn setting_up_over_existing_data_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        set_up_passkey(dir.path(), passkey(PASSKEY)).unwrap();
        assert!(matches!(
            set_up_passkey(dir.path(), passkey("another")),
            Err(DataDirError::UnexpectedState { .. })
        ));
        assert!(matches!(
            set_up_plaintext(dir.path()),
            Err(DataDirError::UnexpectedState { .. })
        ));
        unlock(dir.path(), passkey(PASSKEY)).unwrap();
    }

    #[test]
    fn plaintext_set_up_then_open() {
        let dir = tempfile::tempdir().unwrap();

        set_up_plaintext(dir.path()).unwrap();

        assert!(dir.path().join("data.db").is_file());
        assert!(!dir.path().join(".salt").exists());
        assert_eq!(classify(dir.path()).unwrap(), DataDirState::Plaintext);
        open_plaintext(dir.path()).unwrap();
    }

    #[test]
    fn opening_an_encrypted_database_as_plaintext_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        set_up_passkey(dir.path(), passkey(PASSKEY)).unwrap();
        fs::remove_file(dir.path().join(".salt")).unwrap();

        let error = open_plaintext(dir.path()).err().unwrap();

        assert!(matches!(error, DataDirError::PlaintextUnreadable { .. }));
    }

    /// The bytes of `config.toml` and the database in `dir`.
    fn stored(dir: &Path) -> [Vec<u8>; 2] {
        ["config.toml", "data.db"].map(|name| fs::read(dir.join(name)).unwrap())
    }

    #[test]
    fn a_directory_a_newer_build_wrote_is_refused_and_left_as_it_was() {
        for passkey_text in [None, Some(PASSKEY)] {
            let dir = tempfile::tempdir().unwrap();
            let connection = match passkey_text {
                None => {
                    set_up_plaintext(dir.path()).unwrap();
                    rusqlite::Connection::open(dir.path().join("data.db")).unwrap()
                }
                Some(text) => {
                    let (_, keys) = set_up_passkey(dir.path(), passkey(text)).unwrap();
                    let connection =
                        rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
                    connection
                        .execute_batch(&keys.db_key().key_pragma())
                        .unwrap();
                    connection
                }
            };
            stamp_newer_schema(&connection).unwrap();
            drop(connection);
            fs::write(dir.path().join("config.toml"), "[macros]\nhi = \"there\"\n").unwrap();
            let before = stored(dir.path());

            let message = match passkey_text {
                None => open_plaintext(dir.path())
                    .err()
                    .map(|error| error_chain(&error)),
                Some(text) => unlock(dir.path(), passkey(text))
                    .err()
                    .map(|error| error_chain(&error)),
            }
            .expect("a newer schema is refused");

            assert!(message.contains("update the app to open it"), "{message}");
            assert!(
                stored(dir.path()) == before,
                "encrypted: {}",
                passkey_text.is_some()
            );
        }
    }

    #[test]
    fn discarding_a_partial_set_up_removes_the_salt_and_database() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".salt"), "").unwrap();
        fs::write(dir.path().join("data.db"), "").unwrap();
        fs::write(dir.path().join("config.toml"), "").unwrap();

        discard_partial_setup(dir.path());

        assert_eq!(classify(dir.path()).unwrap(), DataDirState::FirstRun);
        assert!(dir.path().join("config.toml").exists());
    }

    /// Turns the database of `dir` back into one the regex rule import has yet to run on.
    fn rewind_before_regex_import(dir: &Path) {
        let connection = rusqlite::Connection::open(dir.join("data.db")).unwrap();
        rewind_schema(&connection, 19).unwrap();
    }

    const LEGACY_REGEX: &str = r#"
[[regex]]
name = "hide-thoughts"
pattern = "(?s)<think>.*?</think>"
replacement = ""
scope = ["display", "export"]
target = ["assistant"]
compile_error = "a 3.x note"

[[regex]]
name = "broken"
pattern = "(unclosed"
replacement = "x"
scope = ["prompt_send"]
target = ["user"]
enabled = false

[[regex]]
name = "colour"
pattern = "colour"
replacement = "color"
scope = ["prompt_recv"]
target = ["assistant", "system"]
"#;

    const KEPT_CONFIG: &str = "# Keep this comment\napi_url = \"http://example.test/v1\"\n";

    fn legacy_rules() -> Vec<RegexRule> {
        vec![
            RegexRule {
                name: "hide-thoughts".to_owned(),
                pattern: "(?s)<think>.*?</think>".to_owned(),
                replacement: String::new(),
                scopes: BTreeSet::from([Scope::Display, Scope::Export]),
                targets: BTreeSet::from([Target::Assistant]),
                enabled: true,
            },
            RegexRule {
                name: "broken".to_owned(),
                pattern: "(unclosed".to_owned(),
                replacement: "x".to_owned(),
                scopes: BTreeSet::from([Scope::PromptSend]),
                targets: BTreeSet::from([Target::User]),
                enabled: false,
            },
            RegexRule {
                name: "colour".to_owned(),
                pattern: "colour".to_owned(),
                replacement: "color".to_owned(),
                scopes: BTreeSet::from([Scope::PromptRecv]),
                targets: BTreeSet::from([Target::Assistant, Target::System]),
                enabled: true,
            },
        ]
    }

    #[test]
    fn upgrading_imports_the_config_regex_rules_in_order_and_removes_them_from_the_config() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        rewind_before_regex_import(dir.path());
        let config = dir.path().join("config.toml");
        fs::write(&config, format!("{KEPT_CONFIG}{LEGACY_REGEX}")).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(
            regex_rules::rules(&opened.database).unwrap(),
            legacy_rules()
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
        assert!(opened.report.unimported_regex_rules.is_none());
    }

    #[test]
    fn a_regex_table_a_failed_rewrite_left_is_removed_on_the_next_open_and_not_imported_again() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        rewind_before_regex_import(dir.path());
        let config = dir.path().join("config.toml");
        fs::write(&config, format!("{KEPT_CONFIG}{LEGACY_REGEX}")).unwrap();
        drop(open_plaintext(dir.path()).unwrap());
        fs::write(&config, format!("{KEPT_CONFIG}{LEGACY_REGEX}")).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(
            regex_rules::rules(&opened.database).unwrap(),
            legacy_rules()
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
        assert!(opened.report.unimported_regex_rules.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_config_rewrite_that_fails_keeps_the_regex_table_until_an_open_that_can_remove_it() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        rewind_before_regex_import(dir.path());
        let config = dir.path().join("config.toml");
        let legacy = format!("{KEPT_CONFIG}{LEGACY_REGEX}");
        fs::write(&config, &legacy).unwrap();
        let set_mode = |mode| {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        // A held connection keeps the WAL sidecars, so the database stays writable while the
        // read-only directory refuses the config's replacement file.
        let sidecar_holder = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
        sidecar_holder
            .execute_batch("PRAGMA journal_mode = WAL; SELECT * FROM sessions;")
            .unwrap();
        set_mode(0o500);
        // Root, and anyone else who may override file permissions, can still write here.
        if fs::write(dir.path().join("write-probe"), "").is_ok() {
            set_mode(0o700);
            eprintln!(
                "skipped: this user can write into a read-only directory, so the config rewrite \
                 cannot be made to fail"
            );
            return;
        }

        let failed = open_plaintext(dir.path()).map(|opened| opened.report.unimported_regex_rules);
        let kept = fs::read_to_string(&config);
        set_mode(0o700);
        let retried = open_plaintext(dir.path()).unwrap();

        assert!(failed.unwrap().is_none());
        assert_eq!(kept.unwrap(), legacy);
        assert_eq!(
            regex_rules::rules(&retried.database).unwrap(),
            legacy_rules()
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
        assert!(retried.report.unimported_regex_rules.is_none());
    }

    fn saved_regex_rules(report: Option<UnimportedRegexRules>) -> (Vec<RegexRule>, PathBuf) {
        match report {
            Some(UnimportedRegexRules::Saved { rules, file }) => (rules, file),
            other => panic!("expected the entries to be saved, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn entries_that_cannot_be_saved_stay_in_the_config_and_are_saved_by_a_later_open() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        let config = dir.path().join("config.toml");
        let original = format!("{KEPT_CONFIG}{LEGACY_REGEX}");
        fs::write(&config, &original).unwrap();
        let set_mode = |mode| {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        // A held connection keeps the WAL sidecars, so the database stays openable while the
        // read-only directory refuses the file for the removed entries.
        let sidecar_holder = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
        sidecar_holder
            .execute_batch("PRAGMA journal_mode = WAL; SELECT * FROM sessions;")
            .unwrap();
        set_mode(0o500);
        if fs::write(dir.path().join("write-probe"), "").is_ok() {
            set_mode(0o700);
            eprintln!(
                "skipped: this user can write into a read-only directory, so the file for the \
                 removed entries cannot be made to fail"
            );
            return;
        }

        let failed = open_plaintext(dir.path()).map(|opened| opened.report.unimported_regex_rules);
        let kept = fs::read_to_string(&config);
        set_mode(0o700);
        let retried = open_plaintext(dir.path()).unwrap();

        let Some(UnimportedRegexRules::Kept { rules, error }) = failed.unwrap() else {
            panic!("expected the entries to be reported as kept");
        };
        assert_eq!(rules, legacy_rules());
        assert_eq!(error.directory, dir.path());
        assert_eq!(kept.unwrap(), original);
        let (saved, file) = saved_regex_rules(retried.report.unimported_regex_rules);
        assert_eq!(saved, legacy_rules());
        assert_eq!(fs::read_to_string(file).unwrap(), LEGACY_REGEX);
        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
    }

    #[test]
    fn a_regex_table_added_after_the_import_is_removed_and_only_its_new_entries_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let db = set_up_plaintext(dir.path()).unwrap().database;
        let [held, _, colour] = <[RegexRule; 3]>::try_from(legacy_rules()).unwrap();
        regex_rules::create(&db, &held).unwrap();
        drop(db);
        let config = dir.path().join("config.toml");
        fs::write(&config, format!("{KEPT_CONFIG}{LEGACY_REGEX}")).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
        assert_eq!(regex_rules::rules(&opened.database).unwrap(), [held]);
        let broken = legacy_rules().swap_remove(1);
        let (rules, file) = saved_regex_rules(opened.report.unimported_regex_rules);
        assert_eq!(rules, [broken, colour]);
        let from_broken = LEGACY_REGEX.find("\n[[regex]]\nname = \"broken\"").unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            LEGACY_REGEX[from_broken..]
        );
        assert_eq!(file.parent().unwrap(), dir.path());
        assert!(
            file.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("regex-rules-not-imported-")
        );
    }

    #[test]
    fn a_regex_entry_that_differs_from_a_stored_rule_in_one_field_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let db = set_up_plaintext(dir.path()).unwrap().database;
        let stored = legacy_rules().remove(0);
        regex_rules::create(&db, &stored).unwrap();
        drop(db);
        fs::write(
            dir.path().join("config.toml"),
            "[[regex]]\nname = \"hide-thoughts\"\npattern = \"(?s)<think>.*?</think>\"\n\
             replacement = \"\"\nscope = [\"export\", \"display\"]\ntarget = [\"assistant\"]\n\
             enabled = false\n",
        )
        .unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        let (rules, _) = saved_regex_rules(opened.report.unimported_regex_rules);
        assert_eq!(
            rules,
            [RegexRule {
                enabled: false,
                ..stored
            }]
        );
    }

    #[test]
    fn a_regex_table_that_is_not_valid_rules_stays_in_the_config_and_nothing_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        let config = dir.path().join("config.toml");
        let unparsable = format!(
            "{KEPT_CONFIG}[[regex]]\nname = \"typo\"\npattern = \"a\"\nreplacement = \"b\"\n\
             scope = [\"bogus\"]\ntarget = [\"assistant\"]\n"
        );
        fs::write(&config, &unparsable).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(fs::read_to_string(&config).unwrap(), unparsable);
        assert!(opened.report.unimported_regex_rules.is_none());
    }

    #[test]
    fn a_regex_table_stays_in_the_config_while_the_stored_rules_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let db = set_up_plaintext(dir.path()).unwrap().database;
        regex_rules::create(&db, &legacy_rules().remove(0)).unwrap();
        drop(db);
        rusqlite::Connection::open(dir.path().join("data.db"))
            .unwrap()
            .execute_batch("UPDATE regex_rules SET scopes = 'not json';")
            .unwrap();
        let config = dir.path().join("config.toml");
        let legacy = format!("{KEPT_CONFIG}{LEGACY_REGEX}");
        fs::write(&config, &legacy).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(fs::read_to_string(&config).unwrap(), legacy);
        assert!(opened.report.unimported_regex_rules.is_none());
    }

    #[test]
    fn dev_gate_opens_only_for_data_flag_or_exact_opt_in() {
        assert!(dev_build_refuses_default_data_dir("unknown", false, None));
        assert!(dev_build_refuses_default_data_dir(
            "unknown",
            false,
            Some("true")
        ));
        assert!(dev_build_refuses_default_data_dir(
            "unknown",
            false,
            Some("")
        ));
        assert!(!dev_build_refuses_default_data_dir(
            "unknown",
            false,
            Some("1")
        ));
        assert!(!dev_build_refuses_default_data_dir("unknown", true, None));
        assert!(!dev_build_refuses_default_data_dir("stable", false, None));
    }

    #[test]
    fn opening_for_writing_removes_the_unfinished_file_summaries_of_earlier_builds() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        let file = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
        file.execute_batch(
            "INSERT INTO sessions (id, created_at, updated_at) VALUES ('s', 'now', 'now');
             INSERT INTO file_summaries VALUES
                 ('s', 'unfinished', 'a.md', '', 'pending', 'now', 'now'),
                 ('s', 'finished', 'b.md', 'A summary', 'done', 'now', 'now'),
                 ('s', 'refused', 'c.md', 'Too large', 'failed', 'now', 'now');",
        )
        .unwrap();

        drop(open_plaintext(dir.path()).unwrap());

        let kept: String = file
            .query_row(
                "SELECT group_concat(content_hash, ' ' ORDER BY content_hash) FROM file_summaries",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, "finished refused");
    }
}
