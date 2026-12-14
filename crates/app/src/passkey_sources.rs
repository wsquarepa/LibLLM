//! Where the keys to an encrypted directory can come from without the user typing a passkey, in
//! the order to try them: the remembered device (when enabled), then the askpass program.
//!
//! Callers ask [`key_sources`] instead of deciding the order themselves, so a new source is
//! added in one place.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use adamantine_core::text::error_chain;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::askpass::{self, AskpassError};
use crate::data_dir::{self, MainDatabase, UnlockError};
use crate::os_reauth::OsAuthenticator;
use crate::remembered_device::{self, CredentialStore, RememberedDeviceError};
use adamantine_core::crypto::KeySet;

#[derive(Clone, Debug)]
pub enum KeySource {
    /// The key set remembered in the credential store. Only present when the user enabled the
    /// remembered device for the directory, so a missing entry is a stale one. A gated entry
    /// runs `authenticator` before its keys are used.
    RememberedDevice {
        store: Arc<dyn CredentialStore>,
        authenticator: Arc<dyn OsAuthenticator>,
    },
    Askpass {
        program: PathBuf,
    },
}

/// What went wrong with one source. The messages are shown to the user as they are.
#[derive(Debug, Error)]
pub enum AutomaticUnlockError {
    #[error(transparent)]
    Remembered(#[from] RememberedDeviceError),
    #[error("Askpass program failed")]
    Askpass(#[from] AskpassError),
    #[error("Askpass passkey was wrong")]
    WrongPasskey,
    #[error("Askpass passkey could not be used")]
    Unlock(#[source] UnlockError),
}

/// Every source that was tried and failed, in the order tried, none having unlocked the
/// directory. Displays one failure per line.
#[derive(Debug)]
pub struct AutomaticUnlockFailure(Vec<AutomaticUnlockError>);

impl AutomaticUnlockFailure {
    pub fn errors(&self) -> &[AutomaticUnlockError] {
        &self.0
    }
}

impl fmt::Display for AutomaticUnlockFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, error) in self.0.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            f.write_str(&error_chain(error))?;
        }
        Ok(())
    }
}

impl std::error::Error for AutomaticUnlockFailure {}

/// The sources to try when no passkey was given, best first. `remembered` is the credential
/// store holding the remembered device and the OS authenticator a gated entry runs, if the caller
/// has a store, and is only used when `remember_enabled` (`[unlock] remember_device` in the
/// config): with it off neither is touched. `askpass` is the program named by the environment,
/// read once at start-up.
pub fn key_sources(
    remembered: Option<(Arc<dyn CredentialStore>, Arc<dyn OsAuthenticator>)>,
    remember_enabled: bool,
    askpass: Option<&Path>,
) -> Vec<KeySource> {
    let remembered = remembered
        .filter(|_| remember_enabled)
        .map(|(store, authenticator)| KeySource::RememberedDevice {
            store,
            authenticator,
        });
    let askpass = askpass.map(|program| KeySource::Askpass {
        program: program.to_path_buf(),
    });
    remembered.into_iter().chain(askpass).collect()
}

impl KeySource {
    /// Asks this source for a passkey, showing `prompt` where the source can display one. `None`
    /// for a source that yields keys instead of a passkey. Blocks, so call it off the UI thread.
    fn passkey(&self, prompt: &str) -> Option<Result<Zeroizing<String>, AskpassError>> {
        match self {
            Self::RememberedDevice { .. } => None,
            Self::Askpass { program } => Some(askpass::run_askpass(program, prompt)),
        }
    }

    /// Gets the keys of the encrypted directory `path` from this source.
    fn keys(&self, path: &Path) -> Result<KeySet, AutomaticUnlockError> {
        match self {
            Self::RememberedDevice {
                store,
                authenticator,
            } => Ok(remembered_device::remembered_keys(
                store.as_ref(),
                authenticator.as_ref(),
                path,
            )?),
            Self::Askpass { program } => {
                let passkey = askpass::run_askpass(program, askpass::PASSKEY_PROMPT)?;
                data_dir::derive_keys(path, passkey).map_err(AutomaticUnlockError::Unlock)
            }
        }
    }

    /// Opens the database of `path` with the `keys` this source gave.
    fn open(
        &self,
        path: &Path,
        keys: KeySet,
    ) -> Result<(MainDatabase, KeySet), AutomaticUnlockError> {
        data_dir::unlock_with_keys(path, keys).map_err(|error| match (self, error) {
            (Self::RememberedDevice { .. }, error) => remembered_device::unlock_error(error).into(),
            (Self::Askpass { .. }, UnlockError::WrongPasskey) => AutomaticUnlockError::WrongPasskey,
            (Self::Askpass { .. }, error) => AutomaticUnlockError::Unlock(error),
        })
    }
}

/// Tries each source that yields a passkey in turn and returns the first one, or the last error
/// when none gave one. `None` when no source yields a passkey.
pub fn obtain_passkey(
    sources: &[KeySource],
    prompt: &str,
) -> Option<Result<Zeroizing<String>, AskpassError>> {
    let mut outcome = None;
    for source in sources {
        match source.passkey(prompt) {
            None => {}
            Some(Ok(passkey)) => return Some(Ok(passkey)),
            Some(Err(error)) => outcome = Some(Err(error)),
        }
    }
    outcome
}

/// An encrypted directory opened by a source, and the sources tried before it that failed.
pub struct AutomaticUnlock<G> {
    pub database: MainDatabase,
    pub keys: KeySet,
    /// Why earlier sources were not used, for the caller to show: nothing else would.
    pub skipped: Vec<AutomaticUnlockError>,
    /// What `still_wanted` of [`unlock_automatically`] gave to open the directory with.
    pub held: G,
}

/// Unlocks the encrypted directory `path` with the first of `sources` that works, or fails with
/// why each did not. Slow (Argon2) and blocking, so call it off the UI thread.
///
/// A source can take as long as the user does to answer, so `still_wanted` is asked after each one:
/// `None` ends the attempt, with the database not opened and no further source asked. What it
/// returns is held while the database is opened, and handed over with it.
pub fn unlock_automatically<G>(
    path: &Path,
    sources: &[KeySource],
    still_wanted: impl Fn() -> Option<G>,
) -> Result<AutomaticUnlock<G>, AutomaticUnlockFailure> {
    let mut failures = Vec::new();
    for source in sources {
        let keys = source.keys(path);
        let Some(held) = still_wanted() else {
            break;
        };
        match keys.and_then(|keys| source.open(path, keys)) {
            Ok((database, keys)) => {
                return Ok(AutomaticUnlock {
                    database,
                    keys,
                    skipped: failures,
                    held,
                });
            }
            Err(error) => failures.push(error),
        }
    }
    Err(AutomaticUnlockFailure(failures))
}
