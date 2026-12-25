//! Passkey and key resolution. Data-directory validation is shared with the desktop app, see
//! [`adamantine_app::data_dir_validation`].

use std::io::{self, IsTerminal};
use std::path::Path;

use adamantine_app::askpass::{self, ARCHIVED_PASSKEY_PROMPT, PASSKEY_PROMPT};
use adamantine_app::data_dir::{DataDirState, UnlockError, classify, data_flag, read_salt};
use adamantine_app::data_dir_validation::require_salt;
use adamantine_app::os_reauth::OsAuthenticator;
use adamantine_app::passkey_sources::{key_sources, obtain_passkey};
use adamantine_app::remembered_device::{self, CredentialStore, RememberedDeviceError};
use adamantine_core::crypto;
use adamantine_core::crypto::{DerivedKey, KeySet, derive_key, derive_key_set};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use anyhow::{Context, Result};
use clap::{CommandFactory, error::ErrorKind, parser::ValueSource};
use zeroize::Zeroizing;

use crate::cli::Args;
use crate::data_dir::warn_skipped_imports;
use crate::os_reauth::NoTerminalAuthenticator;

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
pub(crate) enum PasskeyKind<'a> {
    /// The passkey that `data_dir` is encrypted with now.
    Current {
        data_dir: &'a Path,
    },
    Archived,
}

impl PasskeyKind<'_> {
    fn name(self) -> &'static str {
        match self {
            Self::Current { .. } => "passkey",
            Self::Archived => "earlier passkey",
        }
    }

    /// What to do when nobody gave the passkey. For the current one it names `--data`, without which
    /// `--passkey` is refused and `ADAMANTINE_PASSKEY` ignored (see [`validate_passkey_argument`]).
    fn missing_message(self) -> String {
        match self {
            Self::Current { data_dir } => format!(
                "data directory is encrypted but no passkey was provided; pass {} with --passkey \
                 or ADAMANTINE_PASSKEY, or set ADAMANTINE_ASKPASS",
                data_flag(data_dir)
            ),
            Self::Archived => "no earlier passkey was provided; pass --archived-passkey or set \
                 ADAMANTINE_ARCHIVED_PASSKEY or ADAMANTINE_ASKPASS"
                .to_owned(),
        }
    }

    fn askpass_prompt(self) -> &'static str {
        match self {
            Self::Current { .. } => PASSKEY_PROMPT,
            Self::Archived => ARCHIVED_PASSKEY_PROMPT,
        }
    }
}

/// What `admc` can unlock with when no passkey is supplied, read once at start-up.
#[derive(Clone, Copy)]
pub(crate) struct UnlockSources<'a> {
    pub(crate) store: &'a dyn CredentialStore,
    /// The OS check a gated remembered device runs while stdin is a terminal.
    pub(crate) authenticator: &'a dyn OsAuthenticator,
    pub(crate) askpass_program: Option<&'a Path>,
    pub(crate) stdin_is_terminal: bool,
    pub(crate) stderr_is_terminal: bool,
}

impl<'a> UnlockSources<'a> {
    /// The sources of this process, with `authenticator` as the OS check.
    pub(crate) fn of_this_process(
        store: &'a dyn CredentialStore,
        authenticator: &'a dyn OsAuthenticator,
        askpass_program: Option<&'a Path>,
    ) -> Self {
        Self {
            store,
            authenticator,
            askpass_program,
            stdin_is_terminal: io::stdin().is_terminal(),
            stderr_is_terminal: io::stderr().is_terminal(),
        }
    }

    /// The OS check a gated remembered device runs. Without a terminal on stdin it never calls
    /// the platform's check, which could raise a desktop prompt a script would block on, and
    /// reports it unavailable instead.
    pub(crate) fn os_check(&self) -> &'a dyn OsAuthenticator {
        if self.stdin_is_terminal {
            self.authenticator
        } else {
            &NoTerminalAuthenticator
        }
    }

    /// Whether the terminal prompt may ask for the passkey: it writes to stderr and reads the
    /// controlling terminal, so both have to be a terminal somebody is watching.
    pub(crate) fn interactive(&self) -> bool {
        self.stdin_is_terminal && self.stderr_is_terminal
    }

    /// Asks for the current passkey of `data_dir` through these sources' askpass program, else the
    /// terminal prompt when [`Self::interactive`]. Errors as [`read_passkey`] does.
    pub(crate) fn read_current_passkey(&self, data_dir: &Path) -> Result<Zeroizing<String>> {
        read_passkey(
            PasskeyKind::Current { data_dir },
            self.askpass_program,
            self.interactive(),
        )
    }
}

/// Asks for a passkey nobody supplied: the askpass program when one is set, else the terminal.
/// An askpass failure is an error; it never falls back to the terminal prompt. Without an askpass
/// program, errors when `interactive` is false: the prompt reads the controlling terminal
/// whatever stdin is, so a script would wait on a terminal nobody is watching.
pub(crate) fn read_passkey(
    kind: PasskeyKind<'_>,
    askpass_program: Option<&Path>,
    interactive: bool,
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
    if !interactive {
        anyhow::bail!(kind.missing_message());
    }
    let label = match kind {
        PasskeyKind::Current { .. } => "Passkey: ",
        PasskeyKind::Archived => "Earlier passkey: ",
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

/// The key of a command that only opens the database, which has no use for the backup key.
pub(crate) struct ResolvedDatabaseKey {
    pub(crate) key: DerivedKey,
    /// The database, when the remembered device already opened it for the requested use.
    pub(crate) database: Option<Database>,
}

enum KeySource {
    Passkey(Zeroizing<String>),
    Remembered(ResolvedKeys),
}

/// What the remembered device gave for a directory.
enum Remembered {
    Keys(ResolvedKeys),
    /// The directory never opted in, so the credential store was not consulted.
    NotConsulted,
    /// The remembered device was consulted and not used. Holds the stderr line saying why, which
    /// names the outcome and never carries key material.
    NotUsed(String),
}

/// Looks up a remembered entry only when the directory opts in. Broken config, an unavailable
/// credential store, a stale entry, or an OS check that does not pass is reported on stderr
/// before trying the next source.
fn remembered_keys(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    key_use: KeyUse,
) -> Result<Option<ResolvedKeys>> {
    match consult_remembered(sources, data_dir, key_use)? {
        Remembered::Keys(resolved) => Ok(Some(resolved)),
        Remembered::NotConsulted => Ok(None),
        Remembered::NotUsed(warning) => {
            eprintln!("{warning}");
            Ok(None)
        }
    }
}

/// [`remembered_keys`] without its warning on stderr. Errors only for a database of a newer build,
/// or one too old to open read-only, which no other key source would open either.
fn consult_remembered(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    key_use: KeyUse,
) -> Result<Remembered> {
    if !matches!(classify(data_dir), Ok(DataDirState::Encrypted)) {
        return Ok(Remembered::NotConsulted);
    }
    match adamantine_config::load_at(&data_dir.join("config.toml")) {
        Ok(config) if !config.unlock.remember_device => return Ok(Remembered::NotConsulted),
        Ok(_) => {}
        Err(error) => {
            return Ok(Remembered::NotUsed(format!(
                "Warning: {}; the remembered device was not consulted",
                error_chain(&error)
            )));
        }
    }
    if matches!(key_use, KeyUse::WriteDatabase) {
        return match remembered_device::unlock(sources.store, sources.os_check(), data_dir) {
            Ok((opened, keys)) => {
                warn_skipped_imports(&opened.report);
                Ok(Remembered::Keys(ResolvedKeys {
                    keys,
                    database: Some(opened.database),
                }))
            }
            Err(RememberedDeviceError::Unlock(error)) if is_newer_schema(&error) => {
                Err(error.into())
            }
            Err(error) => Ok(Remembered::NotUsed(format!(
                "Warning: {}",
                error_chain(&error)
            ))),
        };
    }

    let salt = match read_salt(data_dir) {
        Ok(salt) => salt,
        Err(error) => {
            return Ok(Remembered::NotUsed(format!(
                "Warning: Remembered device not used: {}",
                error_chain(&error)
            )));
        }
    };
    let keys = match remembered_device::recall(sources.store, sources.os_check(), data_dir, &salt) {
        Ok(Some(keys)) => keys,
        Ok(None) => {
            return Ok(Remembered::NotUsed(
                "Warning: Remembered device not used: no remembered entry found".to_owned(),
            ));
        }
        Err(error) => {
            return Ok(Remembered::NotUsed(format!(
                "Warning: {}",
                error_chain(&error)
            )));
        }
    };
    let path = data_dir.join("data.db");
    let database = match key_use {
        KeyUse::ReadDatabase => Database::open_for_reading(&path, Some(keys.db_key())).map(Some),
        _ => match Database::open_read_only_allowing_older(&path, Some(keys.db_key())) {
            // The keys read the version, so they are the right ones.
            Ok(_) | Err(DbError::SchemaNewer { .. }) => Ok(None),
            Err(error) => Err(error),
        },
    };
    match database {
        Ok(database) => Ok(Remembered::Keys(ResolvedKeys { keys, database })),
        Err(error @ (DbError::SchemaOutdated { .. } | DbError::SchemaNewer { .. })) => {
            Err(error.into())
        }
        Err(error) => Ok(Remembered::NotUsed(format!(
            "Warning: Remembered device not used: {}",
            error_chain(&error)
        ))),
    }
}

fn is_newer_schema(error: &UnlockError) -> bool {
    matches!(
        error,
        UnlockError::Storage { source, .. } if matches!(**source, DbError::SchemaNewer { .. })
    )
}

pub(crate) fn derive_keys(data_dir: &Path, passkey: Zeroizing<String>) -> Result<KeySet> {
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key_set(passkey, &salt)?)
}

/// [`derive_keys`] without the backup key, which costs a second Argon2id run.
pub(crate) fn derive_database_key(
    data_dir: &Path,
    passkey: Zeroizing<String>,
) -> Result<DerivedKey> {
    let salt = crypto::load_or_create_salt(&data_dir.join(".salt"))?;
    Ok(derive_key(&passkey, &salt)?)
}

/// Resolves keys without a terminal prompt. Returns an open database when the remembered device
/// already opened it for the requested use.
pub(crate) fn automatic_keys(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    key_use: KeyUse,
) -> Result<Option<ResolvedKeys>> {
    if let Some(resolved) = remembered_keys(sources, data_dir, key_use)? {
        return Ok(Some(resolved));
    }
    if sources.askpass_program.is_none() {
        return Ok(None);
    }
    let passkey = sources.read_current_passkey(data_dir)?;
    derive_keys(data_dir, passkey).map(|keys| {
        Some(ResolvedKeys {
            keys,
            database: None,
        })
    })
}

/// Finds a supplied passkey, a remembered device, askpass or a terminal prompt, in that order.
/// Errors without asking for anything when the directory has a database and no `.salt`.
fn find_key_source(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
    key_use: KeyUse,
) -> Result<KeySource> {
    require_salt(data_dir)?;
    if let Some(passkey) = passkey {
        return Ok(KeySource::Passkey(passkey));
    }
    match remembered_keys(sources, data_dir, key_use)? {
        Some(resolved) => Ok(KeySource::Remembered(resolved)),
        None => sources
            .read_current_passkey(data_dir)
            .map(KeySource::Passkey),
    }
}

/// Resolves the database key alone, from the first source [`find_key_source`] finds. Errors as it
/// does, or when the key cannot be derived.
pub(crate) fn resolve_database_key(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
    key_use: KeyUse,
) -> Result<ResolvedDatabaseKey> {
    Ok(
        match find_key_source(sources, data_dir, passkey, key_use)? {
            KeySource::Passkey(passkey) => ResolvedDatabaseKey {
                key: derive_database_key(data_dir, passkey)?,
                database: None,
            },
            KeySource::Remembered(ResolvedKeys { keys, database }) => ResolvedDatabaseKey {
                key: keys.db_key().clone(),
                database,
            },
        },
    )
}

/// Resolves the database and backup keys without opening the database, from the first source
/// [`find_key_source`] finds. Errors as it does, or when the keys cannot be derived.
pub(crate) fn resolve_key_set(
    sources: UnlockSources<'_>,
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
) -> Result<KeySet> {
    match find_key_source(sources, data_dir, passkey, KeyUse::KeysOnly)? {
        KeySource::Passkey(passkey) => derive_keys(data_dir, passkey),
        KeySource::Remembered(resolved) => Ok(resolved.keys),
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::data_dir::set_up_passkey;
    use adamantine_app::os_reauth::{OsReauthError, ScriptedAuthenticator};
    use adamantine_app::remembered_device::{Gate, InMemoryCredentialStore};
    use adamantine_storage::db::migrations::rewind::stamp_newer_schema;

    use super::*;

    const PASSKEY: &str = "correct horse battery staple";

    /// Sources with `authenticator` as the OS check, no askpass program, a terminal on stdin and
    /// none on stderr, so the check may run and the passkey prompt never waits on a terminal.
    fn sources<'a>(
        store: &'a InMemoryCredentialStore,
        authenticator: &'a ScriptedAuthenticator,
    ) -> UnlockSources<'a> {
        UnlockSources {
            store,
            authenticator,
            askpass_program: None,
            stdin_is_terminal: true,
            stderr_is_terminal: false,
        }
    }

    fn remembered_directory(store: &InMemoryCredentialStore) -> (tempfile::TempDir, KeySet) {
        remembered_directory_with(store, Gate::Ungated)
    }

    fn remembered_directory_with(
        store: &InMemoryCredentialStore,
        gate: Gate,
    ) -> (tempfile::TempDir, KeySet) {
        let dir = tempfile::tempdir().unwrap();
        let (_database, keys) =
            set_up_passkey(dir.path(), Zeroizing::new(PASSKEY.to_owned())).unwrap();
        remembered_device::remember_directory(store, dir.path(), &keys, gate).unwrap();
        (dir, keys)
    }

    fn opted_in_directory(
        store: &InMemoryCredentialStore,
        gate: Gate,
    ) -> (tempfile::TempDir, KeySet) {
        let (dir, keys) = remembered_directory_with(store, gate);
        std::fs::write(
            dir.path().join("config.toml"),
            "[unlock]\nremember_device = true\n",
        )
        .unwrap();
        (dir, keys)
    }

    #[test]
    fn an_opted_in_directory_unlocks_from_the_injected_store_without_a_prompt() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, keys) = opted_in_directory(&store, Gate::Ungated);
        let unrelated = tempfile::tempdir().unwrap();
        adamantine_config::set_data_dir(unrelated.path().to_path_buf()).unwrap();

        let unlocked = resolve_database_key(
            sources(&store, &authenticator),
            dir.path(),
            None,
            KeyUse::WriteDatabase,
        )
        .unwrap();

        assert_eq!(unlocked.key.as_bytes(), keys.db_key().as_bytes());
        assert!(
            unlocked
                .database
                .unwrap()
                .list_sessions()
                .unwrap()
                .is_empty()
        );
        let unlocked = resolve_database_key(
            sources(&store, &authenticator),
            dir.path(),
            None,
            KeyUse::ReadDatabase,
        )
        .unwrap();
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
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, _keys) = remembered_directory(&store);
        std::fs::write(dir.path().join("config.toml"), "not = = toml").unwrap();

        assert!(
            remembered_keys(
                sources(&store, &authenticator),
                dir.path(),
                KeyUse::WriteDatabase
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn a_directory_that_never_opted_in_does_not_consult_the_store() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, _keys) = remembered_directory(&store);

        assert!(
            remembered_keys(
                sources(&store, &authenticator),
                dir.path(),
                KeyUse::WriteDatabase
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn without_a_terminal_on_stdin_a_gated_device_is_not_checked_and_a_passkey_is_required() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, _keys) = opted_in_directory(&store, Gate::Gated);
        let sources = UnlockSources {
            stdin_is_terminal: false,
            ..sources(&store, &authenticator)
        };

        let Err(error) = resolve_database_key(sources, dir.path(), None, KeyUse::WriteDatabase)
        else {
            panic!("the gated remembered device unlocked without a terminal");
        };

        assert_eq!(authenticator.checks(), 0);
        assert_eq!(
            error.to_string(),
            PasskeyKind::Current {
                data_dir: dir.path()
            }
            .missing_message()
        );
    }

    #[test]
    fn each_failed_os_check_is_one_warning_naming_its_outcome_and_reason() {
        let store = InMemoryCredentialStore::new();
        let (dir, _keys) = opted_in_directory(&store, Gate::Gated);
        let cases = [
            (
                OsReauthError::Cancelled,
                "Warning: Remembered device not used: OS sign-in was cancelled",
            ),
            (
                OsReauthError::Denied,
                "Warning: Remembered device not used: OS sign-in was denied",
            ),
            (
                OsReauthError::Unavailable {
                    reason: "no polkit authentication agent answered".to_owned(),
                },
                "Warning: Remembered device not used: OS sign-in is unavailable: \
                 no polkit authentication agent answered",
            ),
        ];

        for key_use in [
            KeyUse::WriteDatabase,
            KeyUse::ReadDatabase,
            KeyUse::KeysOnly,
        ] {
            for (outcome, line) in cases.clone() {
                let authenticator = ScriptedAuthenticator::failing(outcome);

                let consulted =
                    consult_remembered(sources(&store, &authenticator), dir.path(), key_use)
                        .unwrap();

                let Remembered::NotUsed(warning) = consulted else {
                    panic!("expected a warning for {line:?}");
                };
                assert_eq!(warning, line);
                assert_eq!(authenticator.checks(), 1);
            }
        }
    }

    #[test]
    fn without_a_terminal_on_stdin_the_check_is_reported_unavailable_for_every_use() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, _keys) = opted_in_directory(&store, Gate::Gated);
        let sources = UnlockSources {
            stdin_is_terminal: false,
            ..sources(&store, &authenticator)
        };

        for key_use in [
            KeyUse::WriteDatabase,
            KeyUse::ReadDatabase,
            KeyUse::KeysOnly,
        ] {
            let Remembered::NotUsed(warning) =
                consult_remembered(sources, dir.path(), key_use).unwrap()
            else {
                panic!("the gated remembered device was used without a terminal");
            };
            assert_eq!(
                warning,
                "Warning: Remembered device not used: OS sign-in is unavailable: \
                 stdin is not a terminal"
            );
        }
        assert_eq!(authenticator.checks(), 0);
    }

    #[test]
    fn a_newer_database_stops_every_use_but_one_that_needs_only_its_keys() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, keys) = opted_in_directory(&store, Gate::Ungated);
        let connection = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
        connection
            .execute_batch(&keys.db_key().key_pragma())
            .unwrap();
        stamp_newer_schema(&connection).unwrap();
        drop(connection);
        let resolve = |key_use| {
            resolve_database_key(sources(&store, &authenticator), dir.path(), None, key_use)
        };

        for key_use in [KeyUse::WriteDatabase, KeyUse::ReadDatabase] {
            let error = resolve(key_use).err().expect("a newer schema is refused");
            assert!(
                format!("{error:#}").contains("update the app to open it"),
                "{error:#}"
            );
        }
        assert_eq!(
            resolve(KeyUse::KeysOnly).unwrap().key.as_bytes(),
            keys.db_key().as_bytes()
        );
        assert_eq!(
            resolve_key_set(sources(&store, &authenticator), dir.path(), None)
                .unwrap()
                .to_bytes(),
            keys.to_bytes()
        );
    }

    /// Writes an executable `/bin/sh` askpass program printing [`PASSKEY`] into `dir`. A child
    /// process does the writing: were this process to hold a writable descriptor to the script,
    /// a test forking on another thread would inherit it, and running the script would fail with
    /// "Text file busy".
    #[cfg(unix)]
    fn askpass_printing_the_passkey(dir: &Path) -> std::path::PathBuf {
        let path = dir.join("askpass");
        let output = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\nprintf "%%s\\n" "%s"\n' "$2" > "$1" && chmod 755 "$1""#,
                "sh",
            ])
            .arg(&path)
            .arg(PASSKEY)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        path
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_os_check_falls_to_askpass_then_to_the_no_passkey_error() {
        let store = InMemoryCredentialStore::new();
        let (dir, keys) = opted_in_directory(&store, Gate::Gated);
        let tools = tempfile::tempdir().unwrap();
        let program = askpass_printing_the_passkey(tools.path());
        let outcomes = [
            OsReauthError::Cancelled,
            OsReauthError::Denied,
            OsReauthError::Unavailable {
                reason: "no polkit authentication agent answered".to_owned(),
            },
        ];

        for outcome in outcomes {
            let authenticator = ScriptedAuthenticator::failing(outcome.clone());
            let with_askpass = UnlockSources {
                askpass_program: Some(&program),
                ..sources(&store, &authenticator)
            };

            let unlocked =
                resolve_database_key(with_askpass, dir.path(), None, KeyUse::WriteDatabase)
                    .unwrap();
            let Err(error) = resolve_database_key(
                sources(&store, &authenticator),
                dir.path(),
                None,
                KeyUse::WriteDatabase,
            ) else {
                panic!("unlocked without askpass or a passkey after {outcome:?}");
            };

            assert_eq!(
                unlocked.key.as_bytes(),
                keys.db_key().as_bytes(),
                "{outcome:?}"
            );
            assert_eq!(
                error.to_string(),
                PasskeyKind::Current {
                    data_dir: dir.path()
                }
                .missing_message()
            );
            assert_eq!(authenticator.checks(), 2);
        }
    }

    #[test]
    fn a_supplied_passkey_never_runs_the_check() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, keys) = opted_in_directory(&store, Gate::Gated);

        let unlocked = resolve_database_key(
            sources(&store, &authenticator),
            dir.path(),
            Some(Zeroizing::new(PASSKEY.to_owned())),
            KeyUse::WriteDatabase,
        )
        .unwrap();

        assert_eq!(unlocked.key.as_bytes(), keys.db_key().as_bytes());
        assert_eq!(authenticator.checks(), 0);
    }

    #[test]
    fn a_passing_check_unlocks_a_gated_device_on_a_terminal() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, keys) = opted_in_directory(&store, Gate::Gated);

        let unlocked = automatic_keys(
            sources(&store, &authenticator),
            dir.path(),
            KeyUse::KeysOnly,
        )
        .unwrap()
        .unwrap();

        assert_eq!(unlocked.keys.to_bytes(), keys.to_bytes());
        assert_eq!(authenticator.checks(), 1);
    }

    #[test]
    fn without_a_terminal_on_stdin_an_ungated_device_still_unlocks() {
        let store = InMemoryCredentialStore::new();
        let authenticator = ScriptedAuthenticator::passing();
        let (dir, keys) = opted_in_directory(&store, Gate::Ungated);
        let sources = UnlockSources {
            stdin_is_terminal: false,
            ..sources(&store, &authenticator)
        };

        let unlocked = automatic_keys(sources, dir.path(), KeyUse::WriteDatabase)
            .unwrap()
            .unwrap();

        assert_eq!(unlocked.keys.to_bytes(), keys.to_bytes());
        assert_eq!(authenticator.checks(), 0);
    }
}
