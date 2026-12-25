//! Application entry point and startup orchestration for the Adamantine Chat client.

use adamantine_app::askpass;
use adamantine_app::chat::one_shot::{OneShotError, OneShotRequest, SaveMode, send_one_shot};
use adamantine_app::data_dir::{DEV_DEFAULT_DATA_DIR_ENV, dev_build_refuses_default_data_dir};
use adamantine_app::data_dir_migration::migrate_default_data_dir;
use adamantine_app::data_dir_validation::{
    DataDirContents, require_salt, validate_before_lock, validate_data_dir,
};
use adamantine_app::presets::PresetLibrary;
use adamantine_app::remembered_device::OsCredentialStore;
use adamantine_app::session_backup::{SessionBackup, snapshot_session};
use adamantine_app::settings::{Environment, resolve_connection};
use adamantine_app::writer_lock::WriterLock;
use adamantine_backup::index::backup_file_ids;
use adamantine_core::session;
use adamantine_core::text::error_chain;
use adamantine_diagnostics as diagnostics;
use adamantine_storage::db::Database;

use crate::cli;
use crate::data_dir::{find_lost_salt, open_database, require_not_lost, warn_full_backup_lost};
use crate::edit;
use crate::import;
use crate::legacy_migration;
use crate::os_reauth;
use crate::recover;
use crate::sessionless::{self, Sessionless};
use crate::update;
use crate::validation::{self, KeyUse, ResolvedKeys, UnlockSources};

use std::io::{self, IsTerminal, Read};
#[cfg(all(windows, debug_assertions))]
use std::os::windows::fs::FileTypeExt;
use std::path::Path;

use adamantine_core::crypto::KeySet;
use anyhow::{Context, Result};
#[cfg(debug_assertions)]
use chrono::Utc;
#[cfg(test)]
use clap::Parser;
use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use crossterm::execute;
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use zeroize::Zeroizing;

use cli::Args;

pub async fn run() -> anyhow::Result<()> {
    adamantine_protocol::crypto_provider::install_default_crypto_provider();
    let mut matches = Args::command().get_matches();
    let passkey_source = matches.value_source("passkey");
    let given_arguments = given_arguments(&Args::command(), &matches).join(" ");
    let mut args = Args::from_arg_matches_mut(&mut matches).unwrap_or_else(|error| error.exit());
    let askpass_program = askpass::program_from_env();
    let askpass_program = askpass_program.as_deref();
    let authenticator = os_reauth::for_admc();
    let sources =
        UnlockSources::of_this_process(&OsCredentialStore, authenticator.as_ref(), askpass_program);
    let mut passkey = validation::validate_passkey_argument(&mut args, passkey_source)
        .unwrap_or_else(|error| error.exit());
    let archived_passkey = match args.command.as_mut() {
        Some(cli::Command::Recover {
            command:
                Some(
                    cli::RecoverCommand::Verify {
                        archived_passkey, ..
                    }
                    | cli::RecoverCommand::Restore {
                        archived_passkey, ..
                    },
                ),
        }) => archived_passkey.take().map(Zeroizing::new),
        _ => None,
    };

    if args.version {
        println!("{}", crate::version::LONG);
        return Ok(());
    }

    if args.cleanup {
        let summary = diagnostics::cleanup_temp_logs()?;
        println!(
            "Removed {} temporary debug log(s); {} removal(s) failed.",
            summary.removed, summary.failed
        );
        return Ok(());
    }

    #[cfg(debug_assertions)]
    let debug_action = args.debug_trigger_destroy_all;
    #[cfg(not(debug_assertions))]
    let debug_action = false;

    if args.command.is_none() && args.message.is_none() && !debug_action {
        Args::command().print_help()?;
        println!();
        return Ok(());
    }

    {
        const CHANNEL: &str = adamantine_app::build_info::CHANNEL;
        let opt_in = std::env::var(DEV_DEFAULT_DATA_DIR_ENV).ok();
        if dev_build_refuses_default_data_dir(CHANNEL, args.data.is_some(), opt_in.as_deref()) {
            let default_data_dir = adamantine_config::data_dir();
            execute!(
                io::stderr(),
                SetAttribute(Attribute::Bold),
                SetForegroundColor(Color::Red),
                Print("You are running a dev build. Use --data/-d to specify a data directory.\n"),
                ResetColor,
                SetAttribute(Attribute::Reset),
                SetForegroundColor(Color::DarkGrey),
                Print(format!(
                    "Run with \"admc --data {}\" to bypass this warning.\n",
                    default_data_dir.display()
                )),
                ResetColor,
            )?;
            std::process::exit(crate::exit::FAILURE);
        }
    }

    if args.data.is_none()
        && let Some(moved) = migrate_default_data_dir()?
    {
        eprintln!(
            "Moved data directory from {} to {}",
            moved.from.display(),
            moved.to.display()
        );
    }

    let writes_data = writes_data(&args, debug_action, crate::interactive::is_interactive());
    let (data_dir, origin) = match &args.data {
        Some(path)
            if matches!(args.command, Some(cli::Command::Recover { .. }))
                && has_backup_files(path) =>
        {
            (path.clone(), DataDirOrigin::ExplicitWithBackups)
        }
        Some(path) => (path.clone(), DataDirOrigin::Explicit),
        None => (adamantine_config::data_dir(), DataDirOrigin::Default),
    };
    let inspects_database = match &args.command {
        Some(cli::Command::Db { command }) => cli::db::is_read_only(command),
        Some(cli::Command::Search { .. }) => true,
        Some(cli::Command::Preset { command }) => cli::preset::is_read_only(command),
        _ => false,
    };
    if inspects_database
        && !data_dir
            .try_exists()
            .with_context(|| format!("failed to inspect {}", data_dir.display()))?
    {
        Database::require_existing(&data_dir.join("data.db"))?;
    }
    if writes_data && !debug_action {
        require_salt_of_backups(&data_dir, args.command.as_ref())?;
    }
    let _writer_lock = if writes_data {
        Some(lock_data_dir(&data_dir, origin, args.no_encrypt)?)
    } else {
        None
    };
    let holds_data = match origin {
        DataDirOrigin::Default => false,
        DataDirOrigin::Explicit => {
            validate_data_dir(&data_dir, args.no_encrypt)? == DataDirContents::Existing
        }
        DataDirOrigin::ExplicitWithBackups => true,
    };
    if holds_data {
        validate_directory_encryption(&data_dir, args.no_encrypt, passkey.as_ref())?;
    }

    let build = diagnostics::banner::BuildInfo {
        version: env!("CARGO_PKG_VERSION"),
        channel: adamantine_app::build_info::CHANNEL,
        commit: adamantine_app::build_info::COMMIT,
        dirty: !adamantine_app::build_info::GIT_DIRTY.is_empty(),
    };
    let filter_env = std::env::var("ADAMANTINE_LOG").ok();
    let _diagnostics = diagnostics::init(diagnostics::InitParams {
        debug_override: args.debug.as_deref(),
        timings_path: args.timings.as_deref(),
        run_mode: infer_run_mode(&args),
        cli_args: given_arguments,
        build,
        filter_flag: args.log_filter.as_deref(),
        filter_env: filter_env.as_deref(),
    })?;

    adamantine_core::timed_result!(describe = crate::anyhow_chain;
        tracing::Level::INFO,
        "startup.phase",
        phase = "ensure_dirs" ;
        { prepare_data_dir(&data_dir, origin) }
    )?;

    #[cfg(debug_assertions)]
    if args.debug_trigger_destroy_all {
        return debug_trigger_destroy_all();
    }

    let environment = Environment::from_process();
    if let Some(cli::Command::Update { branch, yes }) = &args.command {
        return update::run(branch.clone(), *yes, environment.github_token()).await;
    }

    if let Some(cli::Command::Recover { command }) = &args.command {
        let data_dir = args
            .data
            .as_deref()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(adamantine_config::data_dir);
        let keys = resolve_recover_keys(&args, &data_dir, passkey, sources)?;
        return recover::run(
            &data_dir,
            keys.as_ref(),
            command.as_ref(),
            archived_passkey,
            askpass_program,
        );
    }

    if let Some(cli::Command::Db { command }) = &args.command {
        return cli::db::dispatch(&args, passkey, sources, command);
    }

    if let Some(cli::Command::Search {
        query,
        limit,
        json,
        full,
    }) = &args.command
    {
        return cli::search::dispatch(&args, passkey, sources, query, *limit, *json, *full);
    }

    if writes_data {
        legacy_migration::check_and_run_migration(
            args.no_encrypt,
            &mut passkey,
            askpass_program,
            environment.github_token(),
        )
        .await?;
    }

    if let Some(cli::Command::Import { files, kind }) = &args.command {
        let db = resolve_edit_db(&args, passkey, sources)?;
        return import::handle_import_command(files, kind.as_deref(), &db);
    }

    if let Some(cli::Command::Edit { kind, name }) = &args.command {
        let mut db = resolve_edit_db(&args, passkey, sources)?;
        return edit::handle_edit_command(kind, name, &mut db).await;
    }

    if let Some(cli::Command::Preset { command }) = &args.command {
        let mut db = if cli::preset::is_read_only(command) {
            crate::data_dir::open_read_only(&args, passkey, sources)?
        } else {
            resolve_edit_db(&args, passkey, sources)?
        };
        return cli::preset::dispatch(command, &mut db).await;
    }

    let Some(message) = args.message.as_ref() else {
        return Ok(());
    };
    let mut overrides = args.cli_overrides();
    if let Some(talkativeness) = args.talkativeness.as_deref() {
        overrides.talkativeness =
            cli::parse_talkativeness(talkativeness).context("parsing --talkativeness")?;
    }
    // The warning comes before any passkey prompt opening the database may show, so it is
    // read from the file as it stands; the settings themselves are read once the database is open.
    let flags = args.connection_flags();
    if resolve_connection(&adamantine_config::load()?, &environment, &flags).tls_skip_verify {
        crossterm::execute!(
            io::stderr(),
            SetForegroundColor(Color::Yellow),
            Print("Warning: TLS certificate verification is disabled.\n"),
            ResetColor,
        )?;
    }
    let (save_mode, db, keys) = adamantine_core::timed_result!(describe = crate::anyhow_chain;
        tracing::Level::INFO,
        "startup.phase",
        phase = "open_turn_database" ;
        { open_turn_database(&args, passkey, sources) }
    )?;
    // Read after the database opens, which finishes an upgrade by rewriting the preset names in
    // `config.toml` to the UUIDs that alone resolve.
    let cfg = {
        let _span = tracing::info_span!("startup.phase", phase = "config_load").entered();
        adamantine_config::load()?
    };

    let (mut db, presets, not_upgraded) = match db {
        Some(db) => {
            let presets = PresetLibrary::load(&db)?;
            (db, presets, false)
        }
        None => {
            // With --data, opening the database has already tried every key source.
            let default_directory = args.data.is_none().then_some(data_dir.as_path());
            let Sessionless {
                database,
                presets,
                not_upgraded,
            } = sessionless::resolve(sources, default_directory, &cfg)?;
            (database, presets, not_upgraded)
        }
    };
    // The upgrade rewrites the preset names a 3.x config holds. Until a directory has been
    // upgraded, they are resolved here as that rewrite would, without writing them.
    let cfg = if not_upgraded {
        presets.with_legacy_names_resolved(cfg)
    } else {
        cfg
    };
    for choice in presets.unresolved_choices(&cfg) {
        if args.template.is_some() && choice.setting == "instruct_preset" {
            continue;
        }
        eprintln!(
            "Warning: the preset {:?} named by {} in config.toml is not available to this run; \
             using {}.",
            choice.value, choice.setting, choice.used
        );
    }

    let (text, stdin) = read_message(message)?;
    let working_dir = std::env::current_dir().context("read current working directory")?;
    let request = OneShotRequest {
        text,
        stdin,
        working_dir: &working_dir,
        config: &cfg,
        connection: &resolve_connection(&cfg, &environment, &flags),
        overrides,
        presets: &presets,
        continue_session: args.continue_session.as_deref(),
        speaker: args.speaker.as_deref(),
        save_mode,
        database_key: keys.as_ref().map(KeySet::db_key),
    };
    let mut stdout = io::stdout().lock();
    let save_mode = match send_one_shot(request, &mut db, &mut stdout, &mut io::stderr()).await {
        Ok(mode) => mode,
        Err(OneShotError::Cast(error)) if error.is_refusal() => {
            eprintln!("error: {}", error_chain(&error));
            std::process::exit(crate::exit::INVALID_REQUEST);
        }
        Err(
            error @ (OneShotError::RoleLocked { .. }
            | OneShotError::GroupSettingLocked { .. }
            | OneShotError::DeletedPersonaLocked { .. }
            | OneShotError::CharacterNotFound { .. }
            | OneShotError::SpeakerOutsideGroup { .. }
            | OneShotError::SpeakerNotInCast { .. }),
        ) => {
            eprintln!("error: {}", error_chain(&error));
            std::process::exit(crate::exit::INVALID_REQUEST);
        }
        Err(error) => return Err(error.into()),
    };

    match &save_mode {
        SaveMode::Database { id } => eprintln!("Session: {id}"),
        SaveMode::PendingPasskey => eprintln!(
            "Warning: the session was not saved because no passkey for the encrypted database was \
             given."
        ),
        SaveMode::None => {}
    }
    if writes_data {
        try_backup(&data_dir, keys.as_ref(), &cfg.backup);
    }
    Ok(())
}

/// The message `-m` gives, and the bytes piped to stdin when there are any to attach. `-m -`
/// reads the message itself from stdin, leaving nothing to attach.
fn read_message(message: &str) -> Result<(String, Option<Vec<u8>>)> {
    if message == "-" {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        return Ok((text, None));
    }
    if !io::stdin().is_terminal() {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes)?;
        if !bytes.is_empty() {
            return Ok((message.to_owned(), Some(bytes)));
        }
    }
    Ok((message.to_owned(), None))
}

/// The names of the flags and subcommands `matches` was given on the command line, for the log.
/// Their values are left out, since a message, a prompt, a URL and a passkey are all private.
fn given_arguments(command: &clap::Command, matches: &ArgMatches) -> Vec<String> {
    let mut given: Vec<String> = command
        .get_arguments()
        .filter(|argument| {
            matches.value_source(argument.get_id().as_str()) == Some(ValueSource::CommandLine)
        })
        .map(|argument| match argument.get_long() {
            Some(long) => format!("--{long}"),
            None => format!("<{}>", argument.get_id()),
        })
        .collect();
    if let Some((name, matches)) = matches.subcommand() {
        given.push(name.to_owned());
        if let Some(subcommand) = command.find_subcommand(name) {
            given.extend(given_arguments(subcommand, matches));
        }
    }
    given
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DataDirOrigin {
    Default,
    Explicit,
    /// Given to `recover` and holding backup files. They are enough to recover from, also in a
    /// plaintext directory that lost the database it is otherwise known by.
    ExplicitWithBackups,
}

/// Whether `data_dir` has backup files. One that cannot be read has none here, and is then refused
/// by its validation, which gives the reason.
fn has_backup_files(data_dir: &Path) -> bool {
    backup_file_ids(&data_dir.join("backups")).is_ok_and(|ids| !ids.is_empty())
}

fn prepare_data_dir(data_dir: &Path, origin: DataDirOrigin) -> Result<()> {
    if origin != DataDirOrigin::Default {
        adamantine_config::set_data_dir(data_dir.to_path_buf())?;
    }
    adamantine_config::ensure_dirs()?;
    Ok(())
}

/// Errors when `data_dir` lost its database and the `.salt` of its encrypted backups (see
/// [`SaltLost`](adamantine_app::data_dir::SaltLost)), where a writing `command` would create new
/// ones. Call it before the lock is taken, which leaves its files behind. `recover` goes on: it
/// creates no `.salt`, and the only database it creates is one that a backup holds. A path that is
/// no directory is left to the validation, which says so.
fn require_salt_of_backups(data_dir: &Path, command: Option<&cli::Command>) -> Result<()> {
    if matches!(command, Some(cli::Command::Recover { .. })) || !data_dir.is_dir() {
        return Ok(());
    }
    let Some(lost) = find_lost_salt(data_dir)? else {
        return Ok(());
    };
    Err(match command {
        Some(cli::Command::Db {
            command: cli::DbSubcommand::Import { .. },
        }) => cli::db::import::refuse_lost_salt(&lost),
        _ => lost.into(),
    })
}

/// The default directory must stay reachable for writers and recovery even when it holds only
/// partial state. Explicit directories are checked before the lock can create entries in them.
fn lock_data_dir(data_dir: &Path, origin: DataDirOrigin, no_encrypt: bool) -> Result<WriterLock> {
    if origin == DataDirOrigin::Explicit {
        validate_before_lock(data_dir, no_encrypt)?;
    }
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("failed to create data directory: {}", data_dir.display()))?;
    Ok(WriterLock::acquire(data_dir)?)
}

fn validate_directory_encryption(
    data_dir: &Path,
    no_encrypt: bool,
    passkey: Option<&Zeroizing<String>>,
) -> Result<()> {
    let is_encrypted_dir = data_dir.join(".salt").exists();
    if is_encrypted_dir && no_encrypt {
        anyhow::bail!("Data directory is encrypted; --no-encrypt cannot be used with it.");
    }
    if !is_encrypted_dir && passkey.is_some() {
        anyhow::bail!(
            "--passkey cannot be used: the data directory has no .salt file, so it is either not \
             encrypted or has lost that file, without which no encrypted backup opens."
        );
    }
    Ok(())
}

fn writes_data(args: &Args, debug_action: bool, interactive: bool) -> bool {
    debug_action
        || match &args.command {
            Some(cli::Command::Import { .. } | cli::Command::Edit { .. }) => true,
            Some(cli::Command::Preset { command }) => !cli::preset::is_read_only(command),
            Some(cli::Command::Recover { command }) => match command {
                Some(cli::RecoverCommand::Restore { .. } | cli::RecoverCommand::RebuildIndex) => {
                    true
                }
                Some(cli::RecoverCommand::List | cli::RecoverCommand::Verify { .. }) => false,
                None => interactive,
            },
            Some(cli::Command::Db { command }) => match command {
                cli::DbSubcommand::Import { .. } => true,
                cli::DbSubcommand::Sql { write, .. } | cli::DbSubcommand::Shell { write, .. } => {
                    *write
                }
                cli::DbSubcommand::Dump { .. } => false,
            },
            Some(cli::Command::Search { .. } | cli::Command::Update { .. }) => false,
            None => {
                args.continue_session.is_some() || (args.message.is_some() && args.data.is_some())
            }
        }
}

fn infer_run_mode(args: &Args) -> &'static str {
    if args.cleanup {
        "cleanup"
    } else if let Some(command) = &args.command {
        match command {
            cli::Command::Edit { .. } => "edit_subcommand",
            cli::Command::Import { .. } => "import_subcommand",
            cli::Command::Recover { .. } => "recover_subcommand",
            cli::Command::Update { .. } => "update_subcommand",
            cli::Command::Db { .. } => "db_subcommand",
            cli::Command::Search { .. } => "search_subcommand",
            cli::Command::Preset { .. } => "preset_subcommand",
        }
    } else if args.message.is_some() {
        "single_message"
    } else {
        "debug_destroy"
    }
}

type TurnDatabase = (SaveMode, Option<Database>, Option<KeySet>);

fn open_turn_database(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
) -> Result<TurnDatabase> {
    if args.data.is_none() {
        return Ok((SaveMode::None, None, None));
    }
    let data_dir = adamantine_config::data_dir();
    require_not_lost(&data_dir)?;
    let resolved = if args.no_encrypt {
        None
    } else if let Some(passkey) = passkey {
        Some(ResolvedKeys {
            keys: validation::derive_keys(&data_dir, passkey)?,
            database: None,
        })
    } else {
        validation::automatic_keys(sources, &data_dir, KeyUse::WriteDatabase)?
    };
    if args.no_encrypt || resolved.is_some() {
        let (keys, opened_database) = resolved.map_or((None, None), |resolved| {
            (Some(resolved.keys), resolved.database)
        });
        let db = match opened_database {
            Some(database) => database,
            None => open_database(&data_dir, keys.as_ref().map(KeySet::db_key))?,
        };
        let id = args
            .continue_session
            .clone()
            .unwrap_or_else(session::generate_session_id);
        return Ok((SaveMode::Database { id }, Some(db), keys));
    }
    Ok((SaveMode::PendingPasskey, None, None))
}

/// Resolves recovery keys without creating a missing salt for an existing database.
/// Errors for a missing salt, unavailable noninteractive passkey, or failed derivation.
fn resolve_recover_keys(
    args: &Args,
    data_dir: &std::path::Path,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
) -> Result<Option<KeySet>> {
    if args.no_encrypt {
        return Ok(None);
    }
    if let Some(passkey) = passkey {
        return Ok(Some(validation::derive_keys(data_dir, passkey)?));
    }
    require_salt(data_dir)?;
    if !data_dir.join(".salt").exists() {
        return Ok(None);
    }
    if let Some(keys) = validation::automatic_keys(sources, data_dir, KeyUse::KeysOnly)? {
        return Ok(Some(keys.keys));
    }
    let entered = sources.read_current_passkey(data_dir)?;
    if entered.is_empty() {
        anyhow::bail!("no passkey provided");
    }
    Ok(Some(validation::derive_keys(data_dir, entered)?))
}

fn resolve_edit_db(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
) -> Result<Database> {
    let data_dir = adamantine_config::data_dir();
    require_not_lost(&data_dir)?;

    if args.no_encrypt {
        return open_database(&data_dir, None);
    }

    let resolved =
        validation::resolve_database_key(sources, &data_dir, passkey, KeyUse::WriteDatabase)?;
    match resolved.database {
        Some(database) => Ok(database),
        None => open_database(&data_dir, Some(&resolved.key)),
    }
}

fn try_backup(
    data_dir: &std::path::Path,
    keys: Option<&KeySet>,
    config: &adamantine_core::config::BackupConfig,
) {
    match snapshot_session(data_dir, keys, config) {
        Ok(SessionBackup::Taken {
            base_unreadable: true,
        }) => warn_full_backup_lost(data_dir),
        Ok(_) => {}
        Err(err) => eprintln!("Warning: backup failed: {}", error_chain(&err)),
    }
}

#[cfg(debug_assertions)]
fn debug_trigger_destroy_all() -> Result<()> {
    let data_dir = adamantine_config::data_dir();
    let snapshot_path = std::env::temp_dir().join(format!(
        "adamantine-{}.tar.zst",
        Utc::now().format("%Y%m%d-%H%M%S-debug")
    ));
    adamantine_core::archive::snapshot_data_dir(&data_dir, &snapshot_path, "backups")
        .context("snapshot failed")?;
    let entries = std::fs::read_dir(&data_dir)
        .with_context(|| format!("failed to list {}", data_dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to list {}", data_dir.display()))?;
        let name = entry.file_name();
        if name == ".lock" || name == ".lock.pid" {
            continue;
        }
        let path = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("failed to inspect {}", path.display()))?;
        #[cfg(windows)]
        let is_directory = kind.is_dir() || kind.is_symlink_dir();
        #[cfg(not(windows))]
        let is_directory = kind.is_dir();
        if is_directory {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        }
        .with_context(|| format!("failed to delete {}", path.display()))?;
    }
    eprintln!(
        "Adamantine Chat data destroyed. Snapshot saved to: {}",
        snapshot_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_app::writer_lock::WriterLockError;

    use super::*;

    #[cfg(target_os = "linux")]
    fn check_ephemeral_default_directory(test_name: &str, with_plaintext_database: bool) {
        if std::env::var_os("ADAMANTINE_TEST_EPHEMERAL_CHILD").is_some() {
            let args = Args::parse_from(["admc", "-m", "hi"]);
            let (save_mode, db, keys) = open_turn_database(
                &args,
                Some(Zeroizing::new("unused-test-passkey".into())),
                UnlockSources::of_this_process(
                    &OsCredentialStore,
                    &adamantine_app::os_reauth::UnsupportedOsAuthenticator,
                    None,
                ),
            )
            .expect("ephemeral session must not attempt salt handling");
            assert!(matches!(save_mode, SaveMode::None));
            assert!(db.is_none());
            assert!(keys.is_none());
            return;
        }
        let sandbox = tempfile::tempdir().unwrap();
        let data_dir = sandbox.path().join(adamantine_config::DATA_DIR_NAME);
        std::fs::create_dir(&data_dir).unwrap();
        let db_path = data_dir.join("data.db");
        let before = if with_plaintext_database {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE existing (value TEXT);")
                .unwrap();
            drop(conn);
            Some(std::fs::read(&db_path).unwrap())
        } else {
            None
        };
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name])
            .env("ADAMANTINE_TEST_EPHEMERAL_CHILD", "1")
            .env("XDG_DATA_HOME", sandbox.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout: {} stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "subprocess did not execute the selected regression test"
        );
        assert!(
            !data_dir.join(".salt").exists(),
            "ephemeral session created a salt in the default data directory"
        );
        if let Some(before) = before {
            assert_eq!(std::fs::read(db_path).unwrap(), before);
        } else {
            assert!(!db_path.exists());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ephemeral_session_with_passkey_leaves_empty_default_directory_without_salt() {
        check_ephemeral_default_directory(
            "app::tests::ephemeral_session_with_passkey_leaves_empty_default_directory_without_salt",
            false,
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ephemeral_session_with_passkey_leaves_plaintext_default_database_without_salt() {
        check_ephemeral_default_directory(
            "app::tests::ephemeral_session_with_passkey_leaves_plaintext_default_database_without_salt",
            true,
        );
    }

    #[test]
    fn default_data_directory_writer_accepts_config_without_database() {
        let dir = tempfile::tempdir().unwrap();
        let config = "# retained after an interrupted first write\n";
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
        let _guard = lock_data_dir(dir.path(), DataDirOrigin::Default, false).unwrap();

        assert!(matches!(
            WriterLock::acquire(dir.path()),
            Err(WriterLockError::Held { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            config
        );
        assert!(!dir.path().join("data.db").exists());
    }

    #[test]
    fn default_data_directory_rebuilds_index_when_database_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let salt = adamantine_core::crypto::load_or_create_salt(&dir.path().join(".salt")).unwrap();
        let keys = adamantine_core::crypto::derive_key_set(
            Zeroizing::new("test-passkey".to_owned()),
            &salt,
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("backups")).unwrap();
        let _guard = lock_data_dir(dir.path(), DataDirOrigin::Default, false).unwrap();
        recover::run(
            dir.path(),
            Some(&keys),
            Some(&cli::RecoverCommand::RebuildIndex),
            None,
            None,
        )
        .unwrap();

        assert!(dir.path().join("backups/index.json").is_file());
        assert!(!dir.path().join("data.db").exists());
        assert!(matches!(
            WriterLock::acquire(dir.path()),
            Err(WriterLockError::Held { .. })
        ));
    }

    #[test]
    fn writer_classification_includes_every_write_command() {
        let commands: &[&[&str]] = &[
            &["-d", "data", "-m", "hello"],
            &["-d", "data", "--continue", "session", "-m", "hello"],
            &["import", "card.json"],
            &["edit", "character", "alice"],
            &["recover", "restore", "backup"],
            &["recover", "rebuild-index"],
            &["db", "import", "plain.db"],
            &["db", "sql", "--write", "SELECT 1;"],
            &["db", "shell", "--write"],
            &["preset", "forget-dismissals"],
            &["preset", "rename", "--kind", "reasoning", "Off", "Quiet"],
            &["preset", "duplicate", "--kind", "sampling", "Default"],
            &["preset", "delete", "--kind", "instruct", "ChatML"],
            &["preset", "edit", "--kind", "context", "Default"],
            &["preset", "default", "--kind", "instruct", "ChatML"],
            &["preset", "restore", "--kind", "instruct", "ChatML"],
            &["preset", "restore", "--kind", "context", "--deleted"],
            &["preset", "import", "--kind", "instruct", "chatml.json"],
        ];
        for command in commands {
            let args = Args::try_parse_from(std::iter::once("admc").chain(command.iter().copied()))
                .unwrap();
            assert!(writes_data(&args, false, false), "{command:?}");
        }
    }

    #[test]
    fn writer_classification_excludes_every_read_only_command() {
        let commands: &[&[&str]] = &[
            &["db", "sql", "SELECT 1;"],
            &["db", "shell"],
            &["db", "dump", "copy.db"],
            &["search", "alice"],
            &["preset", "list", "--kind", "instruct"],
            &["preset", "show", "--kind", "context", "Default"],
            &[
                "preset", "export", "--kind", "instruct", "ChatML", "out.json",
            ],
            &["recover", "list"],
            &["recover", "verify"],
            &["-m", "hello"],
            &["update", "stable"],
            &[],
        ];
        for command in commands {
            let args = Args::try_parse_from(std::iter::once("admc").chain(command.iter().copied()))
                .unwrap();
            assert!(!writes_data(&args, false, false), "{command:?}");
            assert!(!writes_data(&args, false, true), "{command:?}");
        }
    }

    #[test]
    fn writer_classification_covers_interactive_recovery_and_debug_destroy() {
        let args = Args::try_parse_from(["admc", "recover"]).unwrap();
        assert!(!writes_data(&args, false, false));
        assert!(writes_data(&args, false, true));
        let args = Args::try_parse_from(["admc"]).unwrap();
        assert!(writes_data(&args, true, false));
    }

    #[test]
    fn try_backup_skips_when_encrypted_and_no_passkey() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path();

        std::fs::write(data_dir.join("data.db"), b"not a real database").expect("write data.db");
        std::fs::write(data_dir.join(".salt"), b"salt-bytes").expect("write .salt");

        let config = adamantine_core::config::BackupConfig::default();
        try_backup(data_dir, None, &config);

        assert!(
            !data_dir.join("backups").exists(),
            "try_backup must not touch an encrypted database without a passkey",
        );
    }
}
