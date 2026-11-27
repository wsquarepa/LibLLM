//! Sampling for a run that opens no session database, such as `admc -m` without `--data`.

use std::path::Path;

use adamantine_app::data_dir::read_salt;
use adamantine_app::remembered_device::{self, CredentialStore};
use adamantine_app::sampling_presets::{self, StoredDefault};
use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::sampling::{SamplingOverrides, SamplingParams};
use anyhow::{Context, Result};

use crate::validation::{self, PasskeyKind};

/// What a run without a session can learn about the Default preset.
enum DefaultPreset {
    Read(SamplingParams),
    /// There is no database, none that has imported sampling, or one whose read failed and has
    /// been reported.
    Unavailable,
    /// The database is encrypted and no usable key for it is available without a prompt.
    Locked,
}

/// The sampling of a run without a session, before its command-line flags: the Default preset of
/// `default_directory` when it is readable without a prompt, else the `[sampling]` settings still
/// awaiting import in `config`, else the built-in values. Says so on stderr when the built-in
/// values stand in for a Default preset it could not unlock.
///
/// Pass `None` for `default_directory` when the run's directory has already been found locked.
/// Reading never migrates or writes the database. The lookup never fails the run: whatever stops
/// it, the askpass program included, is warned about on stderr and the next source applies.
pub(crate) fn resolve(
    store: &dyn CredentialStore,
    default_directory: Option<&Path>,
    config: &Config,
) -> SamplingParams {
    let preset = match default_directory {
        Some(data_dir) => read_default_preset(store, data_dir, config.unlock.remember_device)
            .unwrap_or_else(|error| {
                warn_lookup_failed(&error);
                DefaultPreset::Unavailable
            }),
        None => DefaultPreset::Locked,
    };
    let (params, locked_out) = choose(preset, &config.sampling);
    if locked_out {
        eprintln!(
            "Warning: using built-in sampling because the Default preset is in the encrypted database."
        );
    }
    params
}

fn warn_lookup_failed(error: &anyhow::Error) {
    eprintln!("Warning: the Default sampling preset was not read: {error:#}");
}

/// The sampling to use, and whether it is the built-in values only because Default is locked.
fn choose(preset: DefaultPreset, unimported: &SamplingOverrides) -> (SamplingParams, bool) {
    match preset {
        DefaultPreset::Read(params) => (params, false),
        other => (
            SamplingParams::default().with_overrides(unimported),
            unimported.is_empty() && matches!(other, DefaultPreset::Locked),
        ),
    }
}

fn read_default_preset(
    store: &dyn CredentialStore,
    data_dir: &Path,
    remember_device: bool,
) -> Result<DefaultPreset> {
    let database = data_dir.join("data.db");
    if !exists(&database)? {
        return Ok(DefaultPreset::Unavailable);
    }
    // A salt marks the directory as encrypted. Keys are only derived below it, so reading never
    // creates one.
    if !exists(&data_dir.join(".salt"))? {
        return Ok(match read_with_key(&database, None)? {
            StoredDefault::Params(params) => DefaultPreset::Read(params),
            StoredDefault::NotImported | StoredDefault::WrongKey => DefaultPreset::Unavailable,
        });
    }
    if remember_device {
        let salt = read_salt(data_dir)?;
        match remembered_device::recall(store, data_dir, &salt) {
            Ok(Some(keys)) => match read_with_key(&database, Some(keys.db_key()))? {
                StoredDefault::Params(params) => return Ok(DefaultPreset::Read(params)),
                StoredDefault::NotImported => return Ok(DefaultPreset::Unavailable),
                StoredDefault::WrongKey => eprintln!(
                    "Warning: Remembered device not used: the remembered keys do not open this database"
                ),
            },
            Ok(None) => eprintln!("Warning: Remembered device not used: no remembered entry found"),
            Err(error) => eprintln!("Warning: {error}"),
        }
    }
    if !validation::askpass_configured() {
        return Ok(DefaultPreset::Locked);
    }
    Ok(
        read_with_askpass(data_dir, &database).unwrap_or_else(|error| {
            warn_lookup_failed(&error);
            DefaultPreset::Locked
        }),
    )
}

/// Reads Default with the key derived from the askpass program's passkey. Errors when the program
/// fails, no key can be derived, the passkey does not open the database, or the read fails.
fn read_with_askpass(data_dir: &Path, database: &Path) -> Result<DefaultPreset> {
    let keys = validation::derive_keys(data_dir, validation::read_passkey(PasskeyKind::Current)?)?;
    match read_with_key(database, Some(keys.db_key()))? {
        StoredDefault::Params(params) => Ok(DefaultPreset::Read(params)),
        StoredDefault::NotImported => Ok(DefaultPreset::Unavailable),
        StoredDefault::WrongKey => anyhow::bail!(
            "the passkey from the program named by ADAMANTINE_ASKPASS does not open {}",
            database.display()
        ),
    }
}

fn exists(path: &Path) -> Result<bool> {
    path.try_exists()
        .with_context(|| format!("failed to inspect {}", path.display()))
}

fn read_with_key(database: &Path, key: Option<&DerivedKey>) -> Result<StoredDefault> {
    sampling_presets::read_stored_default(database, key).with_context(|| {
        format!(
            "failed to read the Default sampling preset from {}",
            database.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use adamantine_app::data_dir::set_up_passkey;
    use adamantine_app::remembered_device::InMemoryCredentialStore;
    use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
    use zeroize::Zeroizing;

    use super::*;

    #[test]
    fn a_remembered_device_unlocks_the_default_preset() {
        let store = InMemoryCredentialStore::new();
        let dir = tempfile::tempdir().unwrap();
        let (database, keys) =
            set_up_passkey(dir.path(), Zeroizing::new("test-passkey".to_owned())).unwrap();
        let stored = SamplingParams {
            temperature: 0.31,
            ..SamplingParams::default()
        };
        sampling_presets::update(&database, DEFAULT_SAMPLING_PRESET_ID, &stored).unwrap();
        drop(database);
        remembered_device::remember_directory(&store, dir.path(), &keys).unwrap();
        let mut config = Config::default();
        config.unlock.remember_device = true;

        let resolved = resolve(&store, Some(dir.path()), &config);

        assert_eq!(resolved, stored);
    }
}
