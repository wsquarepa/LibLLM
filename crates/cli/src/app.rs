//! Application entry point and startup orchestration for the Adamantine Chat client.

use adamantine_app::askpass;
use adamantine_app::chat::one_shot::{OneShotError, OneShotRequest, send_one_shot};
use adamantine_app::data_dir::{DEV_DEFAULT_DATA_DIR_ENV, dev_build_refuses_default_data_dir};
use adamantine_app::data_dir_migration::{self, MigrationOutcome};
use adamantine_app::data_dir_validation::DataDirContents;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::remembered_device::OsCredentialStore;
use adamantine_app::settings::Environment;
use adamantine_app::writer_lock::WriterLock;
use adamantine_core::session;
use adamantine_core::text::error_chain;
use adamantine_diagnostics as diagnostics;
use adamantine_storage::db::Database;

use crate::cli;
use crate::data_dir::open_database;
use crate::edit;
use crate::import;
use crate::legacy_migration;
use crate::recover;
use crate::sessionless;
use crate::update;
use crate::validation::{self, KeyUse, ResolvedKeys};

use std::io::{self, IsTerminal, Read, Write};
#[cfg(all(windows, debug_assertions))]
use std::os::windows::fs::FileTypeExt;
use std::path::Path;

use adamantine_app::unlock::KeySet;
use anyhow::{Context, Result};
#[cfg(debug_assertions)]
use chrono::Utc;
#[cfg(test)]
use clap::Parser;
use clap::{CommandFactory, FromArgMatches};
use crossterm::execute;
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use zeroize::Zeroizing;

use cli::Args;
use session::SaveMode;

pub async fn run() -> anyhow::Result<()> {
    adamantine_protocol::crypto_provider::install_default_crypto_provider();
    let mut matches = Args::command().get_matches();
    let passkey_source = matches.value_source("passkey");
    let mut args = Args::from_arg_matches_mut(&mut matches).unwrap_or_else(|error| error.exit());
    let askpass_program = askpass::program_from_env();
    let askpass_program = askpass_program.as_deref();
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

    if args.data.is_none() {
        migrate_default_data_dir()?;
    }

    let writes_data = writes_data(&args, debug_action, crate::interactive::is_interactive());
    let (data_dir, origin) = match &args.data {
        Some(path) => (path.clone(), DataDirOrigin::Explicit),
        None => (adamantine_config::data_dir(), DataDirOrigin::Default),
    };
    let inspects_database = match &args.command {
        Some(cli::Command::Db { command }) => cli::db::is_read_only(command),
        Some(cli::Command::Search { .. }) => true,
        _ => false,
    };
    if inspects_database
        && !data_dir
            .try_exists()
            .with_context(|| format!("failed to inspect {}", data_dir.display()))?
    {
        Database::require_existing(&data_dir.join("data.db"))?;
    }
    let _writer_lock = if writes_data {
        Some(lock_data_dir(&data_dir, origin, args.no_encrypt)?)
    } else {
        None
    };
    if origin == DataDirOrigin::Explicit
        && validation::validate_data_dir(&data_dir, args.no_encrypt)? == DataDirContents::Existing
    {
        validate_directory_encryption(&data_dir, args.no_encrypt, passkey.as_ref())?;
    }

    let cli_args_joined = redact_cli_args(std::env::args().skip(1));
    let build = diagnostics::BuildInfo {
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
        cli_args: cli_args_joined,
        build,
        filter_flag: args.log_filter.as_deref(),
        filter_env: filter_env.as_deref(),
    })?;

    adamantine_core::timed_result!(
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
        let keys = resolve_recover_keys(&args, &data_dir, passkey, askpass_program)?;
        return recover::run(
            &data_dir,
            keys.as_ref(),
            command.as_ref(),
            archived_passkey,
            askpass_program,
        );
    }

    if let Some(cli::Command::Db { command }) = &args.command {
        return cli::db::dispatch(&args, passkey, askpass_program, command);
    }

    if let Some(cli::Command::Search {
        query,
        limit,
        json,
        full,
    }) = &args.command
    {
        return cli::search::dispatch(&args, passkey, askpass_program, query, *limit, *json, *full);
    }

    if writes_data {
        adamantine_config::migrate_config();
        legacy_migration::check_and_run_migration(
            args.no_encrypt,
            &mut passkey,
            askpass_program,
            environment.github_token(),
        )
        .await?;
    }

    if let Some(cli::Command::Import { files, kind }) = &args.command {
        let db = resolve_edit_db(&args, passkey, askpass_program)?;
        return import::handle_import_command(files, kind.as_deref(), &db);
    }

    if let Some(cli::Command::Edit { kind, name }) = &args.command {
        let mut db = resolve_edit_db(&args, passkey, askpass_program)?;
        return edit::handle_edit_command(kind, name, &mut db);
    }

    let cfg = {
        let _span = tracing::info_span!("startup.phase", phase = "config_load").entered();
        if writes_data {
            adamantine_config::load()?
        } else {
            adamantine_config::load_read_only()?
        }
    };

    let Some(message) = args.message.as_ref() else {
        return Ok(());
    };
    if args.tls_skip_verify || cfg.tls_skip_verify {
        crossterm::execute!(
            io::stderr(),
            SetForegroundColor(Color::Yellow),
            Print("Warning: TLS certificate verification is disabled.\n"),
            ResetColor,
        )?;
    }
    let mut overrides = args.cli_overrides();
    if !args.character.is_empty() {
        overrides.talkativeness =
            cli::parse_talkativeness(args.talkativeness.as_deref().unwrap_or(""))
                .context("parsing --talkativeness")?;
    }
    let (save_mode, mut db, keys) = adamantine_core::timed_result!(
        tracing::Level::INFO,
        "startup.phase",
        phase = "open_turn_database" ;
        { open_turn_database(&args, passkey, askpass_program) }
    )?;
    let (presets, sessionless_sampling) = match db.as_ref() {
        Some(db) => (PresetLibrary::load(db)?, None),
        None => {
            // With --data, opening the database has already tried every key source.
            let default_directory = args.data.is_none().then_some(data_dir.as_path());
            let sessionless =
                sessionless::resolve(&OsCredentialStore, default_directory, &cfg, askpass_program);
            (sessionless.presets, Some(sessionless.sampling))
        }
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

    let (text, attachments) = read_message(message, &cfg.files)?;
    let working_dir = std::env::current_dir().context("read current working directory")?;
    let request = OneShotRequest {
        text,
        attachments,
        working_dir: &working_dir,
        config: &cfg,
        environment: &environment,
        overrides,
        presets: &presets,
        sessionless_sampling,
        continue_session: args.continue_session.as_deref(),
        save_mode,
    };
    let mut stdout = io::stdout().lock();
    let save_mode = match send_one_shot(request, db.as_mut(), &mut stdout).await {
        Ok(mode) => mode,
        Err(OneShotError::Group(error)) => {
            eprintln!("error: {error}");
            std::process::exit(crate::exit::INVALID_REQUEST);
        }
        Err(error) => return Err(error.into()),
    };
    writeln!(stdout)?;

    if let Some(id) = save_mode.id() {
        eprintln!("Session: {id}");
    }
    if writes_data {
        try_backup(&data_dir, keys.as_ref(), &cfg.backup);
    }
    Ok(())
}

fn read_message(
    message: &str,
    files: &adamantine_core::config::FilesConfig,
) -> Result<(String, Vec<adamantine_core::files::ResolvedFile>)> {
    if message == "-" {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        return Ok((text, Vec::new()));
    }
    if !io::stdin().is_terminal() {
        let mut bytes = Vec::new();
        io::stdin().read_to_end(&mut bytes)?;
        if !bytes.is_empty() {
            let attachment = adamantine_core::files::stdin_attachment(bytes, files)?;
            return Ok((format!("{message} @stdin"), vec![attachment]));
        }
    }
    Ok((message.to_owned(), Vec::new()))
}

fn redact_cli_args(args: impl IntoIterator<Item = String>) -> String {
    let mut redact_next = false;
    args.into_iter()
        .map(|arg| {
            let arg = Zeroizing::new(arg);
            if redact_next {
                redact_next = false;
                return "[REDACTED]".to_owned();
            }
            if matches!(arg.as_str(), "--passkey" | "--archived-passkey") {
                redact_next = true;
            } else if let Some((name, _)) = arg.split_once('=')
                && matches!(name, "--passkey" | "--archived-passkey")
            {
                return format!("{name}=[REDACTED]");
            }
            arg.to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Moves the 3.x default data directory to its 4.x name. Must run before anything else
/// reads the default data directory.
fn migrate_default_data_dir() -> Result<()> {
    let old = adamantine_config::legacy_default_data_dir();
    let new = adamantine_config::default_data_dir();
    if data_dir_migration::migrate(&old, &new)? == MigrationOutcome::Moved {
        eprintln!(
            "Moved data directory from {} to {}",
            old.display(),
            new.display()
        );
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DataDirOrigin {
    Default,
    Explicit,
}

fn prepare_data_dir(data_dir: &Path, origin: DataDirOrigin) -> Result<()> {
    if origin == DataDirOrigin::Explicit {
        adamantine_config::set_data_dir(data_dir.to_path_buf())?;
    }
    adamantine_config::ensure_dirs()?;
    Ok(())
}

/// The default directory must stay reachable for writers and recovery even when it holds only
/// partial state. Explicit directories are checked before the lock can create entries in them.
fn lock_data_dir(data_dir: &Path, origin: DataDirOrigin, no_encrypt: bool) -> Result<WriterLock> {
    if origin == DataDirOrigin::Explicit {
        validation::validate_data_dir_before_lock(data_dir, no_encrypt)?;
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
        anyhow::bail!("Data directory is not encrypted; --passkey cannot be used with it.");
    }
    Ok(())
}

fn writes_data(args: &Args, debug_action: bool, interactive: bool) -> bool {
    debug_action
        || match &args.command {
            Some(cli::Command::Import { .. } | cli::Command::Edit { .. }) => true,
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
    askpass_program: Option<&Path>,
) -> Result<TurnDatabase> {
    if args.data.is_none() {
        return Ok((SaveMode::None, None, None));
    }
    let data_dir = adamantine_config::data_dir();
    let resolved = if args.no_encrypt {
        None
    } else if let Some(passkey) = passkey {
        Some(ResolvedKeys {
            keys: validation::derive_keys(&data_dir, passkey)?,
            database: None,
        })
    } else {
        validation::automatic_keys(
            &OsCredentialStore,
            &data_dir,
            askpass_program,
            KeyUse::WriteDatabase,
        )?
    };
    if args.no_encrypt || resolved.is_some() {
        let (keys, opened_database) = resolved.map_or((None, None), |resolved| {
            (Some(resolved.keys), resolved.database)
        });
        let db = match opened_database {
            Some(database) => database,
            None => open_database(&data_dir, keys.as_ref().map(KeySet::db_key))?,
        };
        db.ensure_builtin_prompts()?;
        let id = args
            .continue_session
            .clone()
            .unwrap_or_else(session::generate_session_id);
        return Ok((SaveMode::Database { id }, Some(db), keys));
    }
    let id = session::generate_session_id();
    Ok((SaveMode::PendingPasskey { id }, None, None))
}

/// Resolves recovery keys without creating a missing salt for an existing database.
/// Errors for a missing salt, unavailable noninteractive passkey, or failed derivation.
fn resolve_recover_keys(
    args: &Args,
    data_dir: &std::path::Path,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
) -> Result<Option<KeySet>> {
    if args.no_encrypt {
        return Ok(None);
    }
    if let Some(passkey) = passkey {
        return Ok(Some(validation::derive_keys(data_dir, passkey)?));
    }
    if !data_dir.join(".salt").exists() {
        if data_dir.join("data.db").exists() {
            anyhow::bail!(
                "data directory has data.db but no .salt: {}\n\
                 pass --no-encrypt to open it as plaintext, or restore the .salt file before proceeding",
                data_dir.display()
            );
        }
        return Ok(None);
    }
    if let Some(keys) = validation::automatic_keys(
        &OsCredentialStore,
        data_dir,
        askpass_program,
        KeyUse::KeysOnly,
    )? {
        return Ok(Some(keys.keys));
    }
    if !crate::interactive::is_interactive() {
        anyhow::bail!(
            "data directory is encrypted but no passkey was provided; \
             pass --passkey or set ADAMANTINE_PASSKEY or ADAMANTINE_ASKPASS"
        );
    }
    let entered = validation::read_passkey(validation::PasskeyKind::Current, askpass_program)?;
    if entered.is_empty() {
        anyhow::bail!("no passkey provided");
    }
    Ok(Some(validation::derive_keys(data_dir, entered)?))
}

fn resolve_edit_db(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
) -> Result<Database> {
    let data_dir = adamantine_config::data_dir();

    if args.no_encrypt {
        return Ok(open_database(&data_dir, None)?);
    }

    let resolved = validation::resolve_derived_key(
        &OsCredentialStore,
        &data_dir,
        passkey,
        askpass_program,
        KeyUse::WriteDatabase,
    )?;
    match resolved.database {
        Some(database) => Ok(database),
        None => Ok(open_database(&data_dir, Some(resolved.keys.db_key()))?),
    }
}

fn try_backup(
    data_dir: &std::path::Path,
    keys: Option<&KeySet>,
    config: &adamantine_core::config::BackupConfig,
) {
    if let Err(err) = adamantine_app::session_backup::snapshot_session(data_dir, keys, config) {
        eprintln!("Warning: backup failed: {}", error_chain(&err));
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
                None,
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
        let keys = adamantine_app::unlock::derive_key_set(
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
