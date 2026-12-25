//! The database and presets of a run that opens no session database, such as `admc -m` without
//! `--data`.

use std::path::Path;

use adamantine_app::data_dir::read_salt;
use adamantine_app::presets::{self, PresetLibrary, StoredPresets, StoredRead};
use adamantine_app::regex_rules;
use adamantine_app::remembered_device;
use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::sampling::{
    DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME, SamplingOverrides, SamplingParams,
};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use anyhow::{Context, Result};

use crate::validation::{self, UnlockSources};

/// What a run without a session can learn about the stored presets and regex rules.
enum Lookup {
    Read(Box<StoredPresets>),
    /// There is no database yet, or none upgraded far enough to hold the presets, so the upgrade
    /// has not rewritten the preset names in the config either.
    NotUpgraded,
    /// The database could not be read with the key at hand, or its read failed and has been
    /// reported.
    Unavailable,
    /// The database is encrypted and no usable key for it is available without a prompt.
    Locked,
}

/// What a run without a session renders and samples with, before its command-line flags.
pub(crate) struct Sessionless {
    /// A database in memory (see [`Database::open_in_memory`]) that holds only what the turn
    /// reads. Its Default sampling preset is that of the stored database when that could be read,
    /// else the `[sampling]` settings still awaiting import in the config, else the built-in
    /// values. Its regex rules are those of the stored database when that could be read, else
    /// none: the config's `[[regex]]` table is only a migration input.
    pub(crate) database: Database,
    /// The preset library of the stored database when it could be read, else the built-ins.
    pub(crate) presets: PresetLibrary,
    /// Whether the directory is known not to be upgraded yet, so the config may still name its
    /// presets as a 3.x config did.
    pub(crate) not_upgraded: bool,
}

/// Reads the presets and regex rules of `default_directory` when that needs no prompt. Says so on
/// stderr when the built-in sampling values stand in for a Default preset it could not unlock.
///
/// Pass `None` for `default_directory` when the run's directory has already been found locked.
/// Reading never migrates or writes the database. The lookup never fails the run: whatever stops
/// it, the askpass program included, is warned about on stderr and the next source applies. Errors
/// when the database in memory cannot be created, or cannot hold a sampling parameter because it
/// is not finite.
pub(crate) fn resolve(
    sources: UnlockSources<'_>,
    default_directory: Option<&Path>,
    config: &Config,
) -> Result<Sessionless> {
    let lookup = match default_directory {
        Some(data_dir) => {
            look_up(sources, data_dir, config.unlock.remember_device).unwrap_or_else(|error| {
                warn_lookup_failed(&error);
                Lookup::Unavailable
            })
        }
        None => Lookup::Locked,
    };
    if config.sampling.is_empty() && matches!(lookup, Lookup::Locked) {
        eprintln!(
            "Warning: using built-in sampling because the Default preset is in the encrypted database."
        );
    }
    sessionless(lookup, &config.sampling)
}

fn warn_lookup_failed(error: &anyhow::Error) {
    eprintln!("Warning: the stored presets and regex rules were not read: {error:#}");
}

fn sessionless(lookup: Lookup, unimported: &SamplingOverrides) -> Result<Sessionless> {
    let not_upgraded = matches!(lookup, Lookup::NotUpgraded);
    let stored = match lookup {
        Lookup::Read(stored) => *stored,
        Lookup::NotUpgraded | Lookup::Unavailable | Lookup::Locked => StoredPresets {
            sampling: SamplingParams::default().with_overrides(unimported),
            library: PresetLibrary::builtin(),
            regex_rules: Vec::new(),
        },
    };
    let database = Database::open_in_memory()?;
    database
        .save_sampling_preset(
            DEFAULT_SAMPLING_PRESET_ID,
            DEFAULT_SAMPLING_PRESET_NAME,
            &stored.sampling,
        )
        .context("the [sampling] settings in config.toml cannot be used")?;
    for rule in &stored.regex_rules {
        regex_rules::create(&database, rule)?;
    }
    Ok(Sessionless {
        database,
        presets: stored.library,
        not_upgraded,
    })
}

fn look_up(sources: UnlockSources<'_>, data_dir: &Path, remember_device: bool) -> Result<Lookup> {
    let database = data_dir.join("data.db");
    if !exists(&database)? {
        return Ok(Lookup::NotUpgraded);
    }
    // A salt marks the directory as encrypted. Keys are only derived below it, so reading never
    // creates one.
    if !exists(&data_dir.join(".salt"))? {
        return Ok(match read_with_key(&database, None)? {
            StoredRead::Presets(stored) => Lookup::Read(stored),
            StoredRead::NotImported => Lookup::NotUpgraded,
            StoredRead::WrongKey => Lookup::Unavailable,
        });
    }
    if remember_device {
        let salt = read_salt(data_dir)?;
        match remembered_device::recall(sources.store, sources.os_check(), data_dir, &salt) {
            Ok(Some(keys)) => match read_with_key(&database, Some(keys.db_key()))? {
                StoredRead::Presets(stored) => return Ok(Lookup::Read(stored)),
                StoredRead::NotImported => return Ok(Lookup::NotUpgraded),
                StoredRead::WrongKey => eprintln!(
                    "Warning: Remembered device not used: the remembered keys do not open this database"
                ),
            },
            Ok(None) => eprintln!("Warning: Remembered device not used: no remembered entry found"),
            Err(error) => eprintln!("Warning: {}", error_chain(&error)),
        }
    }
    if sources.askpass_program.is_none() {
        return Ok(Lookup::Locked);
    }
    Ok(
        read_with_askpass(sources, data_dir, &database).unwrap_or_else(|error| {
            warn_lookup_failed(&error);
            Lookup::Locked
        }),
    )
}

/// Reads the presets with the key derived from the askpass program's passkey. A read that fails is
/// reported here. Errors when the program fails, no key can be derived, or the passkey does not
/// open the database.
fn read_with_askpass(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    database: &Path,
) -> Result<Lookup> {
    let key = validation::derive_database_key(data_dir, sources.read_current_passkey(data_dir)?)?;
    let read = match read_with_key(database, Some(&key)) {
        Ok(read) => read,
        Err(error) => {
            warn_lookup_failed(&error);
            return Ok(Lookup::Unavailable);
        }
    };
    match read {
        StoredRead::Presets(stored) => Ok(Lookup::Read(stored)),
        StoredRead::NotImported => Ok(Lookup::NotUpgraded),
        StoredRead::WrongKey => anyhow::bail!(
            "the passkey from the program named by ADAMANTINE_ASKPASS does not open {}",
            database.display()
        ),
    }
}

fn exists(path: &Path) -> Result<bool> {
    path.try_exists()
        .with_context(|| format!("failed to inspect {}", path.display()))
}

fn read_with_key(database: &Path, key: Option<&DerivedKey>) -> Result<StoredRead> {
    presets::read_stored(database, key)
        .with_context(|| format!("failed to read the presets from {}", database.display()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_app::data_dir::{set_up_passkey, set_up_plaintext};
    use adamantine_app::os_reauth::ScriptedAuthenticator;
    use adamantine_app::remembered_device::{Gate, InMemoryCredentialStore};
    use adamantine_core::regex_rules::{RegexRule, Scope, Target};
    use adamantine_storage::db::migrations::rewind::stamp_newer_schema;
    use zeroize::Zeroizing;

    use super::*;

    fn stored() -> SamplingParams {
        SamplingParams {
            temperature: 0.31,
            ..SamplingParams::default()
        }
    }

    fn sampling(resolved: &Sessionless) -> SamplingParams {
        resolved
            .database
            .get_sampling_preset(DEFAULT_SAMPLING_PRESET_ID)
            .unwrap()
            .params
    }

    /// An encrypted directory remembered in `store` with `gate`, holding a Default preset of
    /// [`stored`] and an instruct preset named `Mine`, and a config that opts it in.
    fn remembered_directory(
        store: &InMemoryCredentialStore,
        gate: Gate,
    ) -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let instruct = dir.path().join("presets").join("instruct");
        std::fs::create_dir_all(&instruct).unwrap();
        std::fs::write(instruct.join("Mine.json"), r#"{"name":"Mine"}"#).unwrap();
        let (opened, keys) =
            set_up_passkey(dir.path(), Zeroizing::new("test-passkey".to_owned())).unwrap();
        opened
            .database
            .save_sampling_preset(
                DEFAULT_SAMPLING_PRESET_ID,
                DEFAULT_SAMPLING_PRESET_NAME,
                &stored(),
            )
            .unwrap();
        drop(opened);
        remembered_device::remember_directory(store, dir.path(), &keys, gate).unwrap();
        let mut config = Config::default();
        config.unlock.remember_device = true;
        (dir, config)
    }

    fn sources<'a>(
        store: &'a InMemoryCredentialStore,
        authenticator: &'a ScriptedAuthenticator,
        stdin_is_terminal: bool,
    ) -> UnlockSources<'a> {
        UnlockSources {
            store,
            authenticator,
            askpass_program: None,
            stdin_is_terminal,
            stderr_is_terminal: false,
        }
    }

    #[test]
    fn a_remembered_device_unlocks_the_stored_presets() {
        let store = InMemoryCredentialStore::new();
        let (dir, config) = remembered_directory(&store, Gate::Ungated);
        let authenticator = ScriptedAuthenticator::passing();

        let resolved = resolve(
            sources(&store, &authenticator, true),
            Some(dir.path()),
            &config,
        )
        .unwrap();

        assert_eq!(sampling(&resolved), stored());
        assert!(resolved.presets.instruct_named("Mine").is_ok());
    }

    #[test]
    fn a_gated_device_reads_the_stored_presets_once_the_check_passes() {
        let store = InMemoryCredentialStore::new();
        let (dir, config) = remembered_directory(&store, Gate::Gated);
        let authenticator = ScriptedAuthenticator::passing();

        let resolved = resolve(
            sources(&store, &authenticator, true),
            Some(dir.path()),
            &config,
        )
        .unwrap();

        assert_eq!(sampling(&resolved), stored());
        assert_eq!(authenticator.checks(), 1);
    }

    #[test]
    fn without_a_terminal_on_stdin_a_gated_device_is_not_checked_for_the_presets() {
        let store = InMemoryCredentialStore::new();
        let (dir, config) = remembered_directory(&store, Gate::Gated);
        let authenticator = ScriptedAuthenticator::passing();

        let resolved = resolve(
            sources(&store, &authenticator, false),
            Some(dir.path()),
            &config,
        )
        .unwrap();

        assert_eq!(sampling(&resolved), SamplingParams::default());
        assert!(resolved.presets.instruct_named("Mine").is_err());
        assert_eq!(authenticator.checks(), 0);
    }

    #[test]
    fn a_database_of_a_newer_build_leaves_the_run_on_the_built_ins() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        let newer = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
        stamp_newer_schema(&newer).unwrap();
        drop(newer);
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();

        let resolved = resolve(
            sources(&store, &authenticator, true),
            Some(dir.path()),
            &Config::default(),
        )
        .unwrap();

        assert_eq!(sampling(&resolved), SamplingParams::default());
        assert!(!resolved.not_upgraded);
    }

    fn rule(name: &str) -> RegexRule {
        RegexRule {
            name: name.to_owned(),
            pattern: name.to_owned(),
            replacement: String::new(),
            scopes: BTreeSet::from([Scope::PromptSend]),
            targets: BTreeSet::from([Target::User]),
            enabled: true,
        }
    }

    #[test]
    fn a_readable_default_directory_gives_its_stored_regex_rules_and_never_the_configs() {
        let dir = tempfile::tempdir().unwrap();
        let db = set_up_plaintext(dir.path()).unwrap().database;
        regex_rules::create(&db, &rule("stored")).unwrap();
        drop(db);
        let config = Config {
            regex: vec![rule("config")],
            ..Config::default()
        };
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();

        let resolved = resolve(
            sources(&store, &authenticator, true),
            Some(dir.path()),
            &config,
        )
        .unwrap();

        assert_eq!(
            regex_rules::rules(&resolved.database).unwrap(),
            [rule("stored")]
        );
    }

    #[test]
    fn a_locked_directory_gives_no_regex_rules_not_even_the_configs() {
        let config = Config {
            regex: vec![rule("config")],
            ..Config::default()
        };
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();

        let resolved = resolve(sources(&store, &authenticator, true), None, &config).unwrap();

        assert_eq!(regex_rules::rules(&resolved.database).unwrap(), []);
    }
}
