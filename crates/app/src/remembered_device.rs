//! The remembered device: an opt-in entry in the operating system's credential store that holds
//! the key set of one data directory, so launching skips the passkey.
//!
//! The entry never holds the passkey. It lives under the service name [`SERVICE`], in an account
//! named by the lowercase hex SHA-256 of the canonical data directory path (as the UTF-8 bytes
//! of its display string), and its value has this layout (format version 2):
//!
//! | bytes | content                                                        |
//! |-------|----------------------------------------------------------------|
//! | 1     | format version, `2`                                            |
//! | 1     | flags: bit 0 set means the entry is [`Gate::Gated`]            |
//! | 4     | length of the path in bytes, big endian                        |
//! | n     | the canonical data directory path, UTF-8                       |
//! | 32    | SHA-256 of the directory's salt                                |
//! | 64    | the key set: database key then backup key ([`KeySet::to_bytes`]) |
//!
//! Writes always produce version 2. A version 1 entry, written by earlier 4.0 builds, is the same
//! without the flags byte and reads as ungated. Any other version, or any other flag bit set, is
//! [`RememberedDeviceError::Stale`].
//!
//! Binding the entry to the path and the salt hash means a moved directory or a re-salted one
//! (what a passkey change leaves behind) is refused as [`RememberedDeviceError::Stale`] instead
//! of being tried. A stale entry is left in place until the user forgets it or remembers again.
//!
//! A gated entry runs OS re-authentication ([`crate::os_reauth`]) in [`recall`] before its keys
//! are returned, and so before [`unlock`] opens the database. The gate is a UI check, not
//! encryption: it lives in the entry so that turning it off costs as much as reading the keys out
//! of the store (ADR-0026).
//!
//! On Linux the entry is as safe as the login session: any process the user runs can ask Secret
//! Service for it.

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::num::TryFromIntError;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use adamantine_config::ConfigError;
use adamantine_core::crypto::{CryptoError, KEY_SET_BYTES, KeySet, SALT_LEN};
use adamantine_core::text::error_chain;
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::data_dir::{self, DataDirError, MainDatabase, UnlockError};
use crate::os_reauth::{self, OsAuthenticator, OsReauthError};

/// The service name every entry is stored under.
pub const SERVICE: &str = "dev.wsquarepa.Adamantine";

const FORMAT_VERSION: u8 = 2;
const UNFLAGGED_FORMAT_VERSION: u8 = 1;
const GATED_FLAG: u8 = 0b1;
const PATH_LENGTH_BYTES: usize = 4;
const HASH_BYTES: usize = 32;
const HEADER_BYTES: usize = 2 + PATH_LENGTH_BYTES;

/// Whether a remembered entry requires OS re-authentication before its key set is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Ungated,
    Gated,
}

/// A credential store that could not do what was asked. The message is shown to the user.
#[derive(Debug, Error)]
#[error("{message}")]
pub struct CredentialStoreError {
    pub message: String,
}

/// Somewhere to keep one secret per account. Implementations: [`OsCredentialStore`] and, for
/// tests, [`InMemoryCredentialStore`].
pub trait CredentialStore: Send + Sync + fmt::Debug {
    /// The secret of `account`, or `None` when there is none.
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError>;

    /// Stores `secret`, replacing any earlier one.
    fn set(&self, account: &str, secret: &[u8]) -> Result<(), CredentialStoreError>;

    /// Removes the secret of `account`. Succeeds when there is none.
    fn delete(&self, account: &str) -> Result<(), CredentialStoreError>;
}

#[derive(Debug, Error)]
pub enum RememberedDeviceError {
    /// The entry does not fit this directory, or cannot be read. The reason is shown to the user.
    #[error("Remembered device not used: {reason}")]
    Stale { reason: String },
    /// The operating system's store could not be reached, for example without a Secret Service
    /// or with a locked keychain.
    #[error("Remembered device not used: the system credential store is unavailable: {message}")]
    Unavailable { message: String },
    #[error("cannot resolve the data directory {}", .path.display())]
    DataDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Opening the database with the remembered keys failed for a reason other than the keys.
    #[error("Remembered device not used: the data directory could not be unlocked with it")]
    Unlock(#[source] UnlockError),
    #[error("cannot read the salt that binds the remembered device to the data directory")]
    Salt(#[source] Box<DataDirError>),
    /// The user dismissed the OS re-authentication prompt of a gated entry.
    #[error("Remembered device not used: {}", os_reauth::CANCELLED)]
    ReauthCancelled,
    /// The operating system refused the user's identity for a gated entry.
    #[error("Remembered device not used: {}", os_reauth::DENIED)]
    ReauthDenied,
    /// A gated entry's OS re-authentication cannot run here. The reason is shown to the user.
    #[error("Remembered device not used: {}: {reason}", os_reauth::UNAVAILABLE)]
    ReauthUnavailable { reason: String },
    #[error(
        "cannot remember this device: the data directory path is {length} bytes, more than an entry can record"
    )]
    PathTooLong {
        length: usize,
        #[source]
        source: TryFromIntError,
    },
}

fn unavailable(error: CredentialStoreError) -> RememberedDeviceError {
    RememberedDeviceError::Unavailable {
        message: error.message,
    }
}

impl From<OsReauthError> for RememberedDeviceError {
    fn from(error: OsReauthError) -> Self {
        match error {
            OsReauthError::Cancelled => Self::ReauthCancelled,
            OsReauthError::Denied => Self::ReauthDenied,
            OsReauthError::Unavailable { reason } => Self::ReauthUnavailable { reason },
        }
    }
}

fn stale(reason: impl Into<String>) -> RememberedDeviceError {
    RememberedDeviceError::Stale {
        reason: reason.into(),
    }
}

/// The directory an entry is bound to: its canonical path and the account derived from it.
struct Binding {
    path: String,
    account: String,
}

impl Binding {
    fn of(data_dir: &Path) -> Result<Self, RememberedDeviceError> {
        let canonical =
            data_dir
                .canonicalize()
                .map_err(|source| RememberedDeviceError::DataDir {
                    path: data_dir.to_path_buf(),
                    source,
                })?;
        let path = canonical.display().to_string();
        Ok(Self {
            account: hex(&Sha256::digest(path.as_bytes())),
            path,
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The account name of the entry for `data_dir`. Errors with [`RememberedDeviceError::DataDir`]
/// when the directory cannot be canonicalised.
pub fn account(data_dir: &Path) -> Result<String, RememberedDeviceError> {
    Ok(Binding::of(data_dir)?.account)
}

/// The path-length field of an entry. Errors with [`RememberedDeviceError::PathTooLong`] when
/// `length` does not fit it.
fn path_length_field(length: usize) -> Result<[u8; PATH_LENGTH_BYTES], RememberedDeviceError> {
    u32::try_from(length)
        .map(u32::to_be_bytes)
        .map_err(|source| RememberedDeviceError::PathTooLong { length, source })
}

fn encode(
    binding: &Binding,
    salt: &[u8; SALT_LEN],
    keys: &KeySet,
    gate: Gate,
) -> Result<Zeroizing<Vec<u8>>, RememberedDeviceError> {
    let path = binding.path.as_bytes();
    let mut bytes = Zeroizing::new(Vec::with_capacity(
        HEADER_BYTES + path.len() + HASH_BYTES + KEY_SET_BYTES,
    ));
    bytes.push(FORMAT_VERSION);
    bytes.push(match gate {
        Gate::Ungated => 0,
        Gate::Gated => GATED_FLAG,
    });
    bytes.extend_from_slice(&path_length_field(path.len())?);
    bytes.extend_from_slice(path);
    bytes.extend_from_slice(&Sha256::digest(salt));
    bytes.extend_from_slice(&*keys.to_bytes());
    Ok(bytes)
}

fn decode(
    bytes: &[u8],
    binding: &Binding,
    salt: &[u8; SALT_LEN],
) -> Result<(KeySet, Gate), RememberedDeviceError> {
    let Some((&version, rest)) = bytes.split_first() else {
        return Err(stale("the entry is empty"));
    };
    let (flags, rest) = match version {
        UNFLAGGED_FORMAT_VERSION => (0, rest),
        FORMAT_VERSION => {
            let Some((&flags, rest)) = rest.split_first() else {
                return Err(stale("the entry is truncated"));
            };
            (flags, rest)
        }
        _ => {
            return Err(stale(format!(
                "the entry has an unknown format version ({version})"
            )));
        }
    };
    let gate = match flags {
        0 => Gate::Ungated,
        GATED_FLAG => Gate::Gated,
        _ => return Err(stale(format!("the entry has unknown flags ({flags:#04x})"))),
    };
    let Some((length, rest)) = rest.split_first_chunk::<PATH_LENGTH_BYTES>() else {
        return Err(stale("the entry is truncated"));
    };
    let path_length = usize::try_from(u32::from_be_bytes(*length)).unwrap_or(usize::MAX);
    if rest.len().checked_sub(HASH_BYTES + KEY_SET_BYTES) != Some(path_length) {
        return Err(stale("the entry is truncated or has extra data"));
    }
    let (path, rest) = rest.split_at(path_length);
    let (salt_hash, keys) = rest.split_at(HASH_BYTES);
    let Ok(path) = std::str::from_utf8(path) else {
        return Err(stale("the entry's data directory is not valid text"));
    };
    if path != binding.path {
        return Err(stale(format!(
            "it was remembered for {path}, not {}",
            binding.path
        )));
    }
    if salt_hash != Sha256::digest(salt).as_slice() {
        return Err(stale(
            "the data directory's salt changed after the device was remembered",
        ));
    }
    let keys = KeySet::from_bytes(keys).map_err(|error: CryptoError| stale(error_chain(&error)))?;
    Ok((keys, gate))
}

/// Stores `keys` for `data_dir`, whose salt is `salt`, gated by `gate`, replacing any entry
/// already there. Changing the gate of an existing entry is remembering its keys again.
///
/// Errors with [`RememberedDeviceError::DataDir`] or [`RememberedDeviceError::PathTooLong`] for
/// a directory an entry cannot be bound to, and with [`RememberedDeviceError::Unavailable`] when
/// the store cannot be written.
pub fn remember(
    store: &dyn CredentialStore,
    data_dir: &Path,
    salt: &[u8; SALT_LEN],
    keys: &KeySet,
    gate: Gate,
) -> Result<(), RememberedDeviceError> {
    let binding = Binding::of(data_dir)?;
    let entry = encode(&binding, salt, keys, gate)?;
    store.set(&binding.account, &entry).map_err(unavailable)
}

/// Deletes the entry for `data_dir`. Succeeds when there is none.
pub fn forget(store: &dyn CredentialStore, data_dir: &Path) -> Result<(), RememberedDeviceError> {
    store
        .delete(&Binding::of(data_dir)?.account)
        .map_err(unavailable)
}

/// The key set remembered for `data_dir`, or `None` when nothing was remembered. A gated entry
/// runs `authenticator` after it decodes and before its keys are returned; an ungated one never
/// runs it. Blocks on the credential store and the authenticator, so call it off the UI thread.
///
/// Errors with [`RememberedDeviceError::Stale`] for an entry bound to another path or salt, of
/// an unknown version or flag, or that does not decode; with
/// [`RememberedDeviceError::ReauthCancelled`], [`RememberedDeviceError::ReauthDenied`] or
/// [`RememberedDeviceError::ReauthUnavailable`] when a gated entry's check does not pass; and
/// with [`RememberedDeviceError::Unavailable`] when the store cannot be read.
pub fn recall(
    store: &dyn CredentialStore,
    authenticator: &dyn OsAuthenticator,
    data_dir: &Path,
    salt: &[u8; SALT_LEN],
) -> Result<Option<KeySet>, RememberedDeviceError> {
    let Some((keys, gate)) = read(store, &Binding::of(data_dir)?, salt)? else {
        return Ok(None);
    };
    if gate == Gate::Gated {
        reauthenticate(authenticator)?;
    }
    Ok(Some(keys))
}

/// The decoded entry bound to `binding`, or `None` when there is none.
fn read(
    store: &dyn CredentialStore,
    binding: &Binding,
    salt: &[u8; SALT_LEN],
) -> Result<Option<(KeySet, Gate)>, RememberedDeviceError> {
    let Some(bytes) = store.get(&binding.account).map_err(unavailable)? else {
        return Ok(None);
    };
    decode(&bytes, binding, salt).map(Some)
}

/// Runs the OS check and logs its outcome, the one place both front ends' checks pass.
fn reauthenticate(authenticator: &dyn OsAuthenticator) -> Result<(), OsReauthError> {
    let result = authenticator.authenticate();
    let mechanism = authenticator.mechanism();
    match &result {
        Ok(()) => tracing::info!(mechanism, outcome = "passed", "remembered_device.os_reauth"),
        Err(OsReauthError::Cancelled) => {
            tracing::info!(
                mechanism,
                outcome = "cancelled",
                "remembered_device.os_reauth"
            );
        }
        Err(OsReauthError::Denied) => {
            tracing::warn!(mechanism, outcome = "denied", "remembered_device.os_reauth");
        }
        Err(OsReauthError::Unavailable { reason }) => tracing::warn!(
            mechanism,
            outcome = "unavailable",
            reason = reason.as_str(),
            "remembered_device.os_reauth"
        ),
    }
    result
}

fn salt_of(path: &Path) -> Result<[u8; SALT_LEN], RememberedDeviceError> {
    data_dir::read_salt(path).map_err(|error| RememberedDeviceError::Salt(Box::new(error)))
}

/// [`remember`] for the unlocked encrypted directory `path`, whose salt it reads itself.
pub fn remember_directory(
    store: &dyn CredentialStore,
    path: &Path,
    keys: &KeySet,
    gate: Gate,
) -> Result<(), RememberedDeviceError> {
    remember(store, path, &salt_of(path)?, keys, gate)
}

/// The gate of the entry remembered for the encrypted directory `path`, or `None` when nothing
/// is remembered. Never runs the OS check. Blocks on the credential store, so call it off the UI
/// thread.
///
/// Errors as [`recall`] does before its check: [`RememberedDeviceError::Stale`] for an entry that
/// does not fit the directory, [`RememberedDeviceError::Unavailable`] when the store cannot be
/// read, and [`RememberedDeviceError::Salt`] when the directory's salt cannot be read.
pub fn remembered_gate(
    store: &dyn CredentialStore,
    path: &Path,
) -> Result<Option<Gate>, RememberedDeviceError> {
    let entry = read(store, &Binding::of(path)?, &salt_of(path)?)?;
    Ok(entry.map(|(_, gate)| gate))
}

/// Why the gate of an entry was not changed. The message is shown to the user.
#[derive(Debug, Error)]
pub enum GateChangeError {
    /// The OS check that turning the gate on runs did not pass.
    #[error(transparent)]
    Reauth(#[from] OsReauthError),
    /// The entry could not be rewritten.
    #[error(transparent)]
    Remember(#[from] RememberedDeviceError),
}

/// Rewrites the entry of the unlocked encrypted directory `path` from `keys` with `gate`.
/// Turning the gate on runs `authenticator` once first, so the user proves the check works for
/// them before it guards the next launch; turning it off runs no check. Blocks on the credential
/// store and the authenticator, so call it off the UI thread.
///
/// Errors with [`GateChangeError::Reauth`] when the check does not pass, leaving the entry as it
/// was, and with [`GateChangeError::Remember`] when the entry cannot be rewritten (see
/// [`remember_directory`]).
pub fn set_gate(
    store: &dyn CredentialStore,
    authenticator: &dyn OsAuthenticator,
    path: &Path,
    keys: &KeySet,
    gate: Gate,
) -> Result<(), GateChangeError> {
    if gate == Gate::Gated {
        reauthenticate(authenticator)?;
    }
    Ok(remember_directory(store, path, keys, gate)?)
}

/// [`remember_directory`] with the gate of the entry already remembered for `path`, so that
/// remembering again never turns OS re-authentication off. An entry that is missing or does not
/// fit the directory leaves the new one ungated.
///
/// Errors as [`remember_directory`] does, and with [`RememberedDeviceError::Unavailable`] when
/// the store cannot be read.
pub fn remember_directory_keeping_gate(
    store: &dyn CredentialStore,
    path: &Path,
    keys: &KeySet,
) -> Result<(), RememberedDeviceError> {
    let gate = match remembered_gate(store, path) {
        Ok(gate) => gate.unwrap_or(Gate::Ungated),
        Err(RememberedDeviceError::Stale { .. }) => Gate::Ungated,
        Err(error) => return Err(error),
    };
    remember_directory(store, path, keys, gate)
}

/// Opens the encrypted directory `path` with the remembered key set, with no Argon2. Call it only
/// for a directory the user chose to remember (see [`set_enabled`]); an entry that is missing
/// then is as stale as one that does not fit. A gated entry runs `authenticator` (see [`recall`])
/// before the database is opened. Blocks on the credential store and the authenticator, so call
/// it off the UI thread.
///
/// Errors with [`RememberedDeviceError::Stale`] for a missing entry, one bound to another path
/// or salt, and keys that decode but do not open the database; with
/// [`RememberedDeviceError::ReauthCancelled`], [`RememberedDeviceError::ReauthDenied`] or
/// [`RememberedDeviceError::ReauthUnavailable`] when a gated entry's check does not pass; with
/// [`RememberedDeviceError::Salt`] when the directory's salt cannot be read; and with
/// [`RememberedDeviceError::Unlock`] when opening the database fails for any other reason.
pub fn unlock(
    store: &dyn CredentialStore,
    authenticator: &dyn OsAuthenticator,
    path: &Path,
) -> Result<(MainDatabase, KeySet), RememberedDeviceError> {
    let keys = remembered_keys(store, authenticator, path)?;
    data_dir::unlock_with_keys(path, keys).map_err(unlock_error)
}

/// The key set remembered for `path`, as [`unlock`] gets it and with its errors.
pub(crate) fn remembered_keys(
    store: &dyn CredentialStore,
    authenticator: &dyn OsAuthenticator,
    path: &Path,
) -> Result<KeySet, RememberedDeviceError> {
    recall(store, authenticator, path, &salt_of(path)?)?
        .ok_or_else(|| stale("no remembered entry found"))
}

/// What `error`, of opening the database with the remembered keys, says about them.
pub(crate) fn unlock_error(error: UnlockError) -> RememberedDeviceError {
    match error {
        UnlockError::WrongPasskey => stale("the remembered keys do not open this database"),
        error => RememberedDeviceError::Unlock(error),
    }
}

/// Records in the `config.toml` at `config_path` (`[unlock] remember_device`) whether this
/// directory has a remembered device, which is what makes the credential store get consulted at
/// all. Re-reads the file and replaces only that section, so edits made elsewhere survive. Call it
/// while the session is open. Errors when the file cannot be loaded or written, without touching
/// it.
pub fn set_enabled(config_path: &Path, enabled: bool) -> Result<(), ConfigError> {
    let mut config = adamantine_config::edit_at(config_path)?;
    config.unlock.remember_device = enabled;
    config.save()
}

fn os_error(operation: &str, error: &keyring::Error) -> CredentialStoreError {
    CredentialStoreError {
        message: format!("could not {operation}: {error}"),
    }
}

/// Secret Service on Linux (GNOME Keyring, KWallet), Keychain on macOS and Credential Manager on
/// Windows.
#[derive(Debug, Default)]
pub struct OsCredentialStore;

impl OsCredentialStore {
    fn entry(account: &str, operation: &str) -> Result<keyring::Entry, CredentialStoreError> {
        keyring::Entry::new(SERVICE, account).map_err(|error| os_error(operation, &error))
    }
}

impl CredentialStore for OsCredentialStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        match Self::entry(account, "open the entry")?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(os_error("read the entry", &error)),
        }
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), CredentialStoreError> {
        Self::entry(account, "open the entry")?
            .set_secret(secret)
            .map_err(|error| os_error("store the entry", &error))
    }

    fn delete(&self, account: &str) -> Result<(), CredentialStoreError> {
        match Self::entry(account, "open the entry")?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(os_error("delete the entry", &error)),
        }
    }
}

/// A store that keeps its entries in memory, for tests. [`InMemoryCredentialStore::unavailable`]
/// makes every call fail the way an unreachable Secret Service does.
#[derive(Debug, Default)]
pub struct InMemoryCredentialStore {
    entries: Mutex<HashMap<String, Vec<u8>>>,
    unavailable: Option<String>,
}

impl InMemoryCredentialStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// A store whose every operation fails with `message`.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            entries: Mutex::default(),
            unavailable: Some(message.into()),
        }
    }

    fn entries(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<String, Vec<u8>>>, CredentialStoreError> {
        match &self.unavailable {
            Some(message) => Err(CredentialStoreError {
                message: message.clone(),
            }),
            None => Ok(self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)),
        }
    }
}

impl CredentialStore for InMemoryCredentialStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        Ok(self
            .entries()?
            .get(account)
            .map(|secret| Zeroizing::new(secret.clone())))
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), CredentialStoreError> {
        self.entries()?.insert(account.to_owned(), secret.to_vec());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), CredentialStoreError> {
        self.entries()?.remove(account);
        Ok(())
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::{RememberedDeviceError, path_length_field};

    #[test]
    fn a_path_length_the_entry_cannot_record_is_refused_with_its_size() {
        let longest = u32::MAX as usize;
        assert_eq!(path_length_field(longest).unwrap(), u32::MAX.to_be_bytes());

        assert!(matches!(
            path_length_field(longest + 1),
            Err(RememberedDeviceError::PathTooLong { length, .. }) if length == longest + 1
        ));
    }
}
