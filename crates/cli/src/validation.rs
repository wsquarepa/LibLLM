//! Passkey and key resolution. Data-directory validation is shared with the desktop app, see
//! [`adamantine_app::data_dir_validation`].

use std::path::Path;

use adamantine_app::askpass::{self, ARCHIVED_PASSKEY_PROMPT, PASSKEY_PROMPT};
use adamantine_app::data_dir::{DataDirState, classify, read_salt};
use adamantine_app::os_reauth::UnsupportedOsAuthenticator;
use adamantine_app::passkey_sources::{key_sources, obtain_passkey};
use adamantine_app::remembered_device::{self, CredentialStore};
use adamantine_core::crypto;
use adamantine_core::crypto::{KeySet, derive_key_set};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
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

    fn missing_message(self) -> &'static str {
        match self {
            Self::Current => {
                "data directory is encrypted but no passkey was provided; \
                 pass --passkey or set ADAMANTINE_PASSKEY or ADAMANTINE_ASKPASS"
            }
            Self::Archived => {
                "no archived passkey was provided; pass --archived-passkey or set \
                 ADAMANTINE_ARCHIVED_PASSKEY or ADAMANTINE_ASKPASS"
            }
        }
    }

    fn askpass_prompt(self) -> &'static str {
        match self {
            Self::Current => PASSKEY_PROMPT,
            Self::Archived => ARCHIVED_PASSKEY_PROMPT,
        }
    }
}

/// Asks for a passkey nobody supplied: the askpass program when one is set, else the terminal.
/// An askpass failure is an error; it never falls back to the terminal prompt. Without an askpass
/// program, errors when the session is not interactive: the prompt reads the controlling terminal
/// whatever stdin is, so a script would wait on a terminal nobody is watching.
pub(crate) fn read_passkey(
    kind: PasskeyKind,
    askpass_program: Option<&Path>,
) -> Result<Zeroizing<String>> {
    if let Some(outcome) = obtain_passkey(
        &key_sources(None, false, askpass_program),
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
    if !crate::interactive::is_interactive() {
        anyhow::bail!(kind.missing_message());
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

#[derive(Clone, Copy)]
pub(crate) enum KeyUse {
    ReadDatabase,
    WriteDatabase,
    KeysOnly,
}

pub(crate) struct ResolvedKeys {
    pub(crate) keys: KeySet,
    pub(crate) database: Option<Database>,
}

/// Looks up a remembered entry only when the directory opts in. Broken config, an unavailable
/// credential store, or a stale entry are reported on stderr before trying the next source.
fn remembered_keys(
    store: &dyn CredentialStore,
    data_dir: &Path,
    key_use: KeyUse,
) -> Result<Option<ResolvedKeys>> {
    if !matches!(classify(data_dir), Ok(DataDirState::Encrypted)) {
        return Ok(None);
    }
    match adamantine_config::load_at(&data_dir.join("config.toml")) {
        Ok(config) if !config.unlock.remember_device => return Ok(None),
        Ok(_) => {}
        Err(error) => {
            eprintln!(
                "Warning: {}; the remembered device was not consulted",
                error_chain(&error)
            );
            return Ok(None);
        }
    }
    if matches!(key_use, KeyUse::WriteDatabase) {
        return match remembered_device::unlock(store, &UnsupportedOsAuthenticator, data_dir) {
            Ok((opened, keys)) => {
                warn_rejected_presets(&opened.rejected_presets);
                Ok(Some(ResolvedKeys {
                    keys,
                    database: Some(opened.database),
                }))
            }
            Err(error) => {
                eprintln!("Warning: {}", error_chain(&error));
                Ok(None)
            }
        };
    }

    let salt = match read_salt(data_dir) {
        Ok(salt) => salt,
        Err(error) => {
            eprintln!(
                "Warning: Remembered device not used: {}",
                error_chain(&error)
            );
            return Ok(None);
        }
    };
    let keys = match remembered_device::recall(store, &UnsupportedOsAuthenticator, data_dir, &salt)
    {
        Ok(Some(keys)) => keys,
        Ok(None) => {
            eprintln!("Warning: Remembered device not used: no remembered entry found");
            return Ok(None);
        }
        Err(error) => {
            eprintln!("Warning: {}", error_chain(&error));
            return Ok(None);
        }
    };
    let path = data_dir.join("data.db");
    let database = match key_use {
        KeyUse::ReadDatabase => Database::open_for_reading(&path, Some(keys.db_key())).map(Some),
        _ => Database::open_read_only_at_any_version(&path, Some(keys.db_key())).map(|_| None),
    };
    match database {
        Ok(database) => Ok(Some(ResolvedKeys { keys, database })),
        Err(error @ DbError::SchemaOutdated { .. }) => Err(error.into()),
        Err(error) => {
            eprintln!(
                "Warning: Remembered device not used: {}",
                error_chain(&error)
            );
            Ok(None)
        }
    }
}

pub(crate) fn derive_keys(data_dir: &Path, passkey: Zeroizing<String>) -> Result<KeySet> {
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key_set(passkey, &salt)?)
}

/// Resolves keys without a terminal prompt. Returns an open database when the remembered device
/// already opened it for the requested use.
pub(crate) fn automatic_keys(
    store: &dyn CredentialStore,
    data_dir: &Path,
    askpass_program: Option<&Path>,
    key_use: KeyUse,
) -> Result<Option<ResolvedKeys>> {
    if let Some(resolved) = remembered_keys(store, data_dir, key_use)? {
        return Ok(Some(resolved));
    }
    if askpass_program.is_none() {
        return Ok(None);
    }
    let passkey = read_passkey(PasskeyKind::Current, askpass_program)?;
    derive_keys(data_dir, passkey).map(|keys| {
        Some(ResolvedKeys {
            keys,
            database: None,
        })
    })
}

/// Resolves a supplied passkey, a remembered device, askpass or a terminal prompt, in that order.
/// Returns an open database when the remembered device already opened it for the requested use.
pub(crate) fn resolve_derived_key(
    store: &dyn CredentialStore,
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
    key_use: KeyUse,
) -> Result<ResolvedKeys> {
    let passkey = match passkey {
        Some(passkey) => passkey,
        None => match remembered_keys(store, data_dir, key_use)? {
            Some(resolved) => return Ok(resolved),
            None => read_passkey(PasskeyKind::Current, askpass_program)?,
        },
    };
    let keys = derive_keys(data_dir, passkey)?;
    Ok(ResolvedKeys {
        keys,
        database: None,
    })
}

#[cfg(test)]
mod tests {
    use adamantine_app::data_dir::set_up_passkey;
    use adamantine_app::remembered_device::{Gate, InMemoryCredentialStore};

    use super::*;

    const PASSKEY: &str = "correct horse battery staple";

    fn remembered_directory(store: &InMemoryCredentialStore) -> (tempfile::TempDir, KeySet) {
        let dir = tempfile::tempdir().unwrap();
        let (_database, keys) =
            set_up_passkey(dir.path(), Zeroizing::new(PASSKEY.to_owned())).unwrap();
        remembered_device::remember_directory(store, dir.path(), &keys, Gate::Ungated).unwrap();
        (dir, keys)
    }

    #[test]
    fn an_opted_in_directory_unlocks_from_the_injected_store_without_a_prompt() {
        let store = InMemoryCredentialStore::new();
        let (dir, keys) = remembered_directory(&store);
        let unrelated = tempfile::tempdir().unwrap();
        adamantine_config::set_data_dir(unrelated.path().to_path_buf()).unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "[unlock]\nremember_device = true\n",
        )
        .unwrap();

        let unlocked =
            resolve_derived_key(&store, dir.path(), None, None, KeyUse::WriteDatabase).unwrap();

        assert_eq!(unlocked.keys.to_bytes(), keys.to_bytes());
        assert!(
            unlocked
                .database
                .unwrap()
                .list_sessions()
                .unwrap()
                .is_empty()
        );
        let unlocked =
            resolve_derived_key(&store, dir.path(), None, None, KeyUse::ReadDatabase).unwrap();
        assert!(
            unlocked
                .database
                .unwrap()
                .execute_batch("CREATE TABLE extra (value)")
                .is_err()
        );
    }

    #[test]
    fn a_config_that_does_not_load_skips_the_remembered_device_instead_of_failing() {
        let store = InMemoryCredentialStore::new();
        let (dir, _keys) = remembered_directory(&store);
        std::fs::write(dir.path().join("config.toml"), "not = = toml").unwrap();

        assert!(
            remembered_keys(&store, dir.path(), KeyUse::WriteDatabase)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_directory_that_never_opted_in_does_not_consult_the_store() {
        let store = InMemoryCredentialStore::new();
        let (dir, _keys) = remembered_directory(&store);

        assert!(
            remembered_keys(&store, dir.path(), KeyUse::WriteDatabase)
                .unwrap()
                .is_none()
        );
    }
}
