//! Where a passkey can come from without the user typing it, in the order to try them.
//!
//! Callers ask [`passkey_sources`] instead of deciding the order themselves, so a new source
//! (a remembered device, say) is added in one place.

use std::path::{Path, PathBuf};

use thiserror::Error;
use zeroize::Zeroizing;

use crate::askpass::{self, AskpassError};
use crate::data_dir::{self, Database, UnlockError};
use crate::unlock::KeySet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasskeySource {
    Askpass { program: PathBuf },
}

/// What went wrong with the last source tried. The messages are shown to the user as they are.
#[derive(Debug, Error)]
pub enum AutomaticUnlockError {
    #[error("Askpass program failed: {0}")]
    Askpass(#[from] AskpassError),
    #[error("Askpass passkey was wrong")]
    WrongPasskey,
    #[error("Askpass passkey could not be used: {0}")]
    Unlock(UnlockError),
}

/// The sources to try when no passkey was given, best first. `askpass` is the program named by
/// the environment, read once at start-up.
pub fn passkey_sources(askpass: Option<&Path>) -> Vec<PasskeySource> {
    askpass
        .map(|program| PasskeySource::Askpass {
            program: program.to_path_buf(),
        })
        .into_iter()
        .collect()
}

impl PasskeySource {
    /// Asks this source for the passkey, showing `prompt` where the source can display one.
    /// Blocks, so call it off the UI thread.
    pub fn obtain(&self, prompt: &str) -> Result<Zeroizing<String>, AskpassError> {
        match self {
            Self::Askpass { program } => askpass::run_askpass(program, prompt),
        }
    }
}

/// Tries each source in turn and returns the first passkey, or the last error when none gave one.
/// `None` when there are no sources.
pub fn obtain_passkey(
    sources: &[PasskeySource],
    prompt: &str,
) -> Option<Result<Zeroizing<String>, AskpassError>> {
    let mut outcome = None;
    for source in sources {
        match source.obtain(prompt) {
            Ok(passkey) => return Some(Ok(passkey)),
            Err(error) => outcome = Some(Err(error)),
        }
    }
    outcome
}

/// Unlocks the encrypted directory `path` with the first source whose passkey works. `None` when
/// there are no sources, so the caller shows its own prompt. Slow (Argon2) and blocking, so call
/// it off the UI thread.
pub fn unlock_automatically(
    path: &Path,
    sources: &[PasskeySource],
) -> Option<Result<(Database, KeySet), AutomaticUnlockError>> {
    let mut outcome = None;
    for source in sources {
        let attempt = source
            .obtain(askpass::PASSKEY_PROMPT)
            .map_err(AutomaticUnlockError::from)
            .and_then(|passkey| {
                data_dir::unlock(path, passkey).map_err(|error| match error {
                    UnlockError::WrongPasskey => AutomaticUnlockError::WrongPasskey,
                    other => AutomaticUnlockError::Unlock(other),
                })
            });
        match attempt {
            Ok(unlocked) => return Some(Ok(unlocked)),
            Err(error) => outcome = Some(Err(error)),
        }
    }
    outcome
}
