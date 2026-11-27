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
    /// There is no database, or none that has imported sampling.
    Absent,
    /// The database is encrypted and no key for it is available without a prompt.
    Locked,
}

/// The sampling of a run without a session, before its command-line flags: the Default preset of
/// `default_directory` when it is readable without a prompt, else the `[sampling]` settings still
/// awaiting import in `config`, else the built-in values. Says so on stderr when the built-in
/// values stand in for a Default preset it could not unlock.
///
/// Pass `None` for `default_directory` when the run's directory has already been found locked.
/// Reading never migrates or writes the database. Errors when a database that should be readable
/// is not, and when the askpass program fails or prints a passkey that does not open it.
pub(crate) fn resolve(
    store: &dyn CredentialStore,
    default_directory: Option<&Path>,
    config: &Config,
) -> Result<SamplingParams> {
    let preset = match default_directory {
        Some(data_dir) => read_default_preset(store, data_dir, config.unlock.remember_device)?,
        None => DefaultPreset::Locked,
    };
    let (params, locked_out) = choose(preset, &config.sampling);
    if locked_out {
        eprintln!(
            "Warning: using built-in sampling because the Default preset is in the encrypted database."
        );
    }
    Ok(params)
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
    let exists = |path: &Path| {
        path.try_exists()
            .with_context(|| format!("failed to inspect {}", path.display()))
    };
    if !exists(&database)? {
        return Ok(DefaultPreset::Absent);
    }
    let read = |key: Option<&DerivedKey>| {
        sampling_presets::read_stored_default(&database, key).with_context(|| {
            format!(
                "failed to read the Default sampling preset from {}",
                database.display()
            )
        })
    };
    // A salt marks the directory as encrypted. Keys are only derived below it, so reading never
    // creates one.
    if !exists(&data_dir.join(".salt"))? {
        return Ok(match read(None)? {
            StoredDefault::Params(params) => DefaultPreset::Read(params),
            StoredDefault::NotImported | StoredDefault::WrongKey => DefaultPreset::Absent,
        });
    }
    if remember_device {
        let salt = read_salt(data_dir)?;
        match remembered_device::recall(store, data_dir, &salt) {
            Ok(Some(keys)) => match read(Some(keys.db_key()))? {
                StoredDefault::Params(params) => return Ok(DefaultPreset::Read(params)),
                StoredDefault::NotImported => return Ok(DefaultPreset::Absent),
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
    let keys = validation::derive_keys(data_dir, validation::read_passkey(PasskeyKind::Current)?)?;
    match read(Some(keys.db_key()))? {
        StoredDefault::Params(params) => Ok(DefaultPreset::Read(params)),
        StoredDefault::NotImported => Ok(DefaultPreset::Absent),
        StoredDefault::WrongKey => anyhow::bail!(
            "the passkey from the program named by ADAMANTINE_ASKPASS does not open {}",
            database.display()
        ),
    }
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

        let resolved = resolve(&store, Some(dir.path()), &config).unwrap();

        assert_eq!(resolved, stored);
    }
}
