//! Data-directory validation (shared with the desktop app, see
//! [`adamantine_app::data_dir_validation`]) and key resolution.

use std::path::Path;

pub(crate) use adamantine_app::data_dir_validation::validate_before_lock as validate_data_dir_before_lock;
pub use adamantine_app::data_dir_validation::{is_adamantine_data_dir, validate_data_dir};
use adamantine_app::unlock::{KeySet, derive_key_set};
use adamantine_core::crypto;
use anyhow::{Context, Result};
use zeroize::Zeroizing;

/// Consumes a supplied passkey or prompts on stderr, then derives both data-directory keys.
/// Errors when the prompt cannot be read, the salt cannot be loaded, or derivation fails.
pub(crate) fn resolve_derived_key(
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
) -> Result<KeySet> {
    let passkey = match passkey {
        Some(passkey) => passkey,
        None => {
            eprint!("Passkey: ");
            Zeroizing::new(
                rpassword::read_password().context("failed to read interactive passkey")?,
            )
        }
    };
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key_set(passkey, &salt)?)
}
