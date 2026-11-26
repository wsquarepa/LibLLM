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

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use zeroize::Zeroizing;

    use super::{AutomaticUnlockError, PasskeySource, passkey_sources, unlock_automatically};
    use crate::data_dir::set_up_passkey;

    const PASSKEY: &str = "correct horse battery staple";

    fn askpass_printing(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("askpass");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn encrypted_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        set_up_passkey(dir.path(), Zeroizing::new(PASSKEY.to_owned())).unwrap();
        dir
    }

    fn unlock_with(program: &Path, data: &Path) -> Option<Result<(), AutomaticUnlockError>> {
        unlock_automatically(data, &passkey_sources(Some(program))).map(|result| result.map(|_| ()))
    }

    #[test]
    fn without_an_askpass_program_there_are_no_sources() {
        assert!(passkey_sources(None).is_empty());
        let data = encrypted_dir();
        assert!(unlock_automatically(data.path(), &[]).is_none());
    }

    #[test]
    fn the_askpass_program_is_the_source() {
        assert_eq!(
            passkey_sources(Some(Path::new("/bin/pw"))),
            vec![PasskeySource::Askpass {
                program: PathBuf::from("/bin/pw")
            }]
        );
    }

    #[test]
    fn a_correct_askpass_passkey_unlocks_the_directory() {
        let data = encrypted_dir();
        let tools = tempfile::tempdir().unwrap();
        let program = askpass_printing(tools.path(), &format!("echo '{PASSKEY}'"));
        assert!(matches!(unlock_with(&program, data.path()), Some(Ok(()))));
    }

    #[test]
    fn a_wrong_askpass_passkey_is_reported_as_wrong() {
        let data = encrypted_dir();
        let tools = tempfile::tempdir().unwrap();
        let program = askpass_printing(tools.path(), "echo nope");
        let Some(Err(error)) = unlock_with(&program, data.path()) else {
            panic!("a wrong passkey unlocked the directory");
        };
        assert!(matches!(error, AutomaticUnlockError::WrongPasskey));
        assert_eq!(error.to_string(), "Askpass passkey was wrong");
    }

    #[test]
    fn a_failing_askpass_program_is_reported_with_its_message() {
        let data = encrypted_dir();
        let tools = tempfile::tempdir().unwrap();
        let program = askpass_printing(tools.path(), "echo 'vault is locked' >&2\nexit 1");
        let Some(Err(error)) = unlock_with(&program, data.path()) else {
            panic!("a failing program unlocked the directory");
        };
        let message = error.to_string();
        assert!(message.starts_with("Askpass program failed: "), "{message}");
        assert!(message.contains("vault is locked"), "{message}");
    }
}
