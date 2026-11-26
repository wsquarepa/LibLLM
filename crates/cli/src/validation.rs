//! Data-directory validation (shared with the desktop app, see
//! [`adamantine_app::data_dir_validation`]) and key resolution.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use adamantine_app::askpass::{self, ARCHIVED_PASSKEY_PROMPT, PASSKEY_PROMPT};
pub(crate) use adamantine_app::data_dir_validation::validate_before_lock as validate_data_dir_before_lock;
pub use adamantine_app::data_dir_validation::{is_adamantine_data_dir, validate_data_dir};
use adamantine_app::passkey_sources::{obtain_passkey, passkey_sources};
use adamantine_app::unlock::{KeySet, derive_key_set};
use adamantine_core::crypto;
use anyhow::{Context, Result};
use zeroize::Zeroizing;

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
    if let Some(outcome) =
        obtain_passkey(&passkey_sources(askpass_program()), kind.askpass_prompt())
    {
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

/// Consumes a supplied passkey or obtains one (askpass, else a prompt on stderr), then derives
/// both data-directory keys. Errors when no passkey can be obtained, the salt cannot be loaded,
/// or derivation fails.
pub(crate) fn resolve_derived_key(
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
) -> Result<KeySet> {
    let passkey = match passkey {
        Some(passkey) => passkey,
        None => read_passkey(PasskeyKind::Current)?,
    };
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key_set(passkey, &salt)?)
}
