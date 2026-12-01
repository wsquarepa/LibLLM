//! Data-directory validation (shared with the desktop app, see
//! [`adamantine_app::data_dir_validation`]) and key resolution.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use adamantine_app::askpass::{self, ARCHIVED_PASSKEY_PROMPT, PASSKEY_PROMPT};
use adamantine_app::data_dir::{DataDirState, classify};
pub(crate) use adamantine_app::data_dir_validation::validate_before_lock as validate_data_dir_before_lock;
pub use adamantine_app::data_dir_validation::{is_adamantine_data_dir, validate_data_dir};
use adamantine_app::passkey_sources::{key_sources, obtain_passkey};
use adamantine_app::remembered_device::{self, CredentialStore};
use adamantine_app::unlock::{KeySet, derive_key_set};
use adamantine_core::crypto;
use anyhow::{Context, Result};
use clap::{CommandFactory, error::ErrorKind, parser::ValueSource};
use zeroize::Zeroizing;

use crate::cli::Args;
use crate::data_dir::warn_rejected_presets;

pub(crate) fn validate_passkey_argument(
    args: &mut Args,
    source: Option<ValueSource>,
) -> Result<Option<Zeroizing<String>>, clap::Error> {
    let passkey = args.passkey.take().map(Zeroizing::new);
    if args.data.is_some() {
        return Ok(passkey);
    }
    if source == Some(ValueSource::CommandLine) {
        return Err(Args::command().error(
            ErrorKind::MissingRequiredArgument,
            "the following required arguments were not provided:\n  --data <DATA>",
        ));
    }
    Ok(None)
}

static ASKPASS_PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Which passkey is wanted, which decides the prompt text.
#[derive(Clone, Copy)]
pub(crate) enum PasskeyKind {
    Current,
    Archived,
}

impl PasskeyKind {
    fn name(self) -> &'static str {
        match self {
            Self::Current => "passkey",
            Self::Archived => "archived passkey",
        }
    }

    fn askpass_prompt(self) -> &'static str {
        match self {
            Self::Current => PASSKEY_PROMPT,
            Self::Archived => ARCHIVED_PASSKEY_PROMPT,
        }
    }
}

/// Reads `ADAMANTINE_ASKPASS` once. Call at start-up, before any passkey is needed.
pub(crate) fn init_askpass_from_env() {
    ASKPASS_PROGRAM.get_or_init(askpass::program_from_env);
}

fn askpass_program() -> Option<&'static Path> {
    ASKPASS_PROGRAM
        .get_or_init(askpass::program_from_env)
        .as_deref()
}

/// Whether an askpass program will supply passkeys, so the terminal is never prompted.
pub(crate) fn askpass_configured() -> bool {
    askpass_program().is_some()
}

/// Asks for a passkey nobody supplied: the askpass program when one is set, else the terminal.
/// An askpass failure is an error; it never falls back to the terminal prompt.
pub(crate) fn read_passkey(kind: PasskeyKind) -> Result<Zeroizing<String>> {
    if let Some(outcome) = obtain_passkey(
        &key_sources(None, false, askpass_program()),
        kind.askpass_prompt(),
    ) {
        return outcome.with_context(|| {
            format!(
                "failed to get the {} from the program named by {}",
                kind.name(),
                askpass::ASKPASS_ENV
            )
        });
    }
    let label = match kind {
        PasskeyKind::Current => "Passkey: ",
        PasskeyKind::Archived => "Archived passkey: ",
    };
    eprint!("{label}");
    Ok(Zeroizing::new(rpassword::read_password().with_context(
        || format!("failed to read interactive {}", kind.name()),
    )?))
}

/// The key set remembered for the encrypted directory `data_dir`, when the user enabled the
/// remembered device for it (`[unlock] remember_device` in config.toml). Without that opt-in the
/// credential store is never touched. The CLI only reads the remembered device. An entry that
/// does not fit or is missing, a store that cannot be reached, and a config.toml that cannot be
/// loaded are each reported on stderr and the next source is tried, so a broken config never
/// blocks a user who did not opt in.
fn remembered_keys(store: &dyn CredentialStore, data_dir: &Path) -> Option<KeySet> {
    if !matches!(classify(data_dir), Ok(DataDirState::Encrypted)) {
        return None;
    }
    match adamantine_config::load() {
        Ok(config) if !config.unlock.remember_device => return None,
        Ok(_) => {}
        Err(error) => {
            eprintln!("Warning: {error}; the remembered device was not consulted");
            return None;
        }
    }
    match remembered_device::unlock(store, data_dir) {
        Ok((opened, keys)) => {
            warn_rejected_presets(&opened.rejected_presets);
            Some(keys)
        }
        Err(error) => {
            eprintln!("Warning: {error}");
            None
        }
    }
}

pub(crate) fn derive_keys(data_dir: &Path, passkey: Zeroizing<String>) -> Result<KeySet> {
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key_set(passkey, &salt)?)
}

/// The keys from a source that needs no typing: the remembered device, then the askpass
/// program. `None` when neither is available. Errors when askpass fails or derivation fails.
pub(crate) fn automatic_keys(
    store: &dyn CredentialStore,
    data_dir: &Path,
) -> Result<Option<KeySet>> {
    if let Some(keys) = remembered_keys(store, data_dir) {
        return Ok(Some(keys));
    }
    if !askpass_configured() {
        return Ok(None);
    }
    derive_keys(data_dir, read_passkey(PasskeyKind::Current)?).map(Some)
}

/// Derives both data-directory keys from a supplied passkey; without one, takes the remembered
/// device's keys, else obtains a passkey (askpass, else a prompt on stderr). Errors when no
/// passkey can be obtained, the salt cannot be loaded, or derivation fails.
pub(crate) fn resolve_derived_key(
    store: &dyn CredentialStore,
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
) -> Result<KeySet> {
    let passkey = match passkey {
        Some(passkey) => passkey,
        None => match remembered_keys(store, data_dir) {
            Some(keys) => return Ok(keys),
            None => read_passkey(PasskeyKind::Current)?,
        },
    };
    derive_keys(data_dir, passkey)
}

#[cfg(test)]
mod tests {
    use adamantine_app::data_dir::set_up_passkey;
    use adamantine_app::remembered_device::InMemoryCredentialStore;
    use adamantine_core::config::Config;

    use super::*;

    const PASSKEY: &str = "correct horse battery staple";

    fn remembered_directory(store: &InMemoryCredentialStore) -> (tempfile::TempDir, KeySet) {
        let dir = tempfile::tempdir().unwrap();
        let (_database, keys) =
            set_up_passkey(dir.path(), Zeroizing::new(PASSKEY.to_owned())).unwrap();
        remembered_device::remember_directory(store, dir.path(), &keys).unwrap();
        adamantine_config::set_data_dir(dir.path().to_path_buf()).unwrap();
        (dir, keys)
    }

    #[test]
    fn an_opted_in_directory_unlocks_from_the_injected_store_without_a_prompt() {
        let store = InMemoryCredentialStore::new();
        let (dir, keys) = remembered_directory(&store);
        let mut config = Config::default();
        config.unlock.remember_device = true;
        adamantine_config::save(&config).unwrap();

        let unlocked = resolve_derived_key(&store, dir.path(), None).unwrap();

        assert_eq!(unlocked.to_bytes(), keys.to_bytes());
    }

    #[test]
    fn a_config_that_does_not_load_skips_the_remembered_device_instead_of_failing() {
        let store = InMemoryCredentialStore::new();
        let (dir, _keys) = remembered_directory(&store);
        std::fs::write(adamantine_config::config_path(), "not = = toml").unwrap();

        assert!(remembered_keys(&store, dir.path()).is_none());
    }

    #[test]
    fn a_directory_that_never_opted_in_does_not_consult_the_store() {
        let store = InMemoryCredentialStore::new();
        let (dir, _keys) = remembered_directory(&store);

        assert!(remembered_keys(&store, dir.path()).is_none());
    }
}
