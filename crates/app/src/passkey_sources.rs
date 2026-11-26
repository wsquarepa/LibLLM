//! Where the keys to an encrypted directory can come from without the user typing a passkey, in
//! the order to try them: the remembered device, then the askpass program.
//!
//! Callers ask [`key_sources`] instead of deciding the order themselves, so a new source is
//! added in one place.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;
use zeroize::Zeroizing;

use crate::askpass::{self, AskpassError};
use crate::data_dir::{self, Database, UnlockError};
use crate::remembered_device::{self, CredentialStore, RememberedDeviceError};
use crate::unlock::KeySet;

#[derive(Clone, Debug)]
pub enum KeySource {
    /// The key set remembered in the credential store. Whether an entry exists is only known by
    /// asking the store, which can be slow, so it is asked when the source is tried: no entry
    /// means the source has nothing to offer, which is not an error.
    RememberedDevice {
        store: Arc<dyn CredentialStore>,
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
    #[error("Askpass program failed: {0}")]
    Askpass(#[from] AskpassError),
    #[error("Askpass passkey was wrong")]
    WrongPasskey,
    #[error("Askpass passkey could not be used: {0}")]
    Unlock(UnlockError),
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
            write!(f, "{error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for AutomaticUnlockFailure {}

/// The sources to try when no passkey was given, best first. `remembered` is the credential
/// store holding the remembered device, if the caller has one; `askpass` is the program named by
/// the environment, read once at start-up.
pub fn key_sources(
    remembered: Option<Arc<dyn CredentialStore>>,
    askpass: Option<&Path>,
) -> Vec<KeySource> {
    let remembered = remembered.map(|store| KeySource::RememberedDevice { store });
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

    /// Tries to open `path` with this source. `Ok(None)` when the source has nothing to offer.
    fn unlock(&self, path: &Path) -> Result<Option<(Database, KeySet)>, AutomaticUnlockError> {
        match self {
            Self::RememberedDevice { store } => {
                Ok(remembered_device::unlock(store.as_ref(), path)?)
            }
            Self::Askpass { program } => {
                let passkey = askpass::run_askpass(program, askpass::PASSKEY_PROMPT)?;
                data_dir::unlock(path, passkey)
                    .map(Some)
                    .map_err(|error| match error {
                        UnlockError::WrongPasskey => AutomaticUnlockError::WrongPasskey,
                        other => AutomaticUnlockError::Unlock(other),
                    })
            }
        }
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

/// Unlocks the encrypted directory `path` with the first source that works. `None` when no
/// source had anything to offer (none configured, or the remembered device has no entry), so the
/// caller shows its own prompt. When a later source works, the earlier failures are logged
/// because nothing else shows them. Slow (Argon2) and blocking, so call it off the UI thread.
pub fn unlock_automatically(
    path: &Path,
    sources: &[KeySource],
) -> Option<Result<(Database, KeySet), AutomaticUnlockFailure>> {
    let mut failures = Vec::new();
    for source in sources {
        match source.unlock(path) {
            Ok(Some(unlocked)) => {
                for failure in &failures {
                    tracing::warn!(error = %failure, "passkey_sources.skipped");
                }
                return Some(Ok(unlocked));
            }
            Ok(None) => {}
            Err(error) => failures.push(error),
        }
    }
    (!failures.is_empty()).then(|| Err(AutomaticUnlockFailure(failures)))
}
