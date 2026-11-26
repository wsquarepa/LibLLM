//! Application entry point and startup orchestration for the Adamantine Chat client.

use adamantine_app::data_dir_migration::{self, DataDirMigrationError, MigrationOutcome};
use adamantine_app::writer_lock::WriterLock;
use adamantine_core::character;
use adamantine_core::preset;
use adamantine_core::sampling;
use adamantine_core::session;
use adamantine_diagnostics as diagnostics;
use adamantine_protocol::client::ApiClient;
use adamantine_storage::db::Database;

use crate::cli;
use crate::edit;
use crate::import;
use crate::legacy_migration;
use crate::recover;
use crate::update;
use crate::validation;

use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;

use adamantine_app::unlock::KeySet;
use anyhow::{Context, Result};
#[cfg(debug_assertions)]
use chrono::Utc;
use clap::{CommandFactory, Parser};
use crossterm::execute;
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use zeroize::Zeroizing;

use cli::Args;
use session::{Message, Role, SaveMode};

const DEV_DEFAULT_DATA_DIR_ENV: &str = "ADAMANTINE_DEV_DEFAULT_DATA_DIR";

pub async fn run() -> anyhow::Result<()> {
    adamantine_protocol::crypto_provider::install_default_crypto_provider();
    let mut args = Args::parse();
    let passkey = args.passkey.take().map(Zeroizing::new);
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
        const CHANNEL: &str = env!("ADAMANTINE_CHANNEL");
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
            std::process::exit(1);
        }
    }

    if args.data.is_none() {
        migrate_default_data_dir()?;
    }

    let writes_data = writes_data(&args, debug_action, crate::interactive::is_interactive());
    let data_dir = args
        .data
        .clone()
        .unwrap_or_else(adamantine_config::data_dir);
    let _writer_lock = prepare_data_dir(&args, passkey.is_some(), &data_dir, writes_data)?;

    let cli_args_joined = redact_cli_args(std::env::args().skip(1));
    let build = diagnostics::BuildInfo {
        version: env!("CARGO_PKG_VERSION"),
        channel: env!("ADAMANTINE_CHANNEL"),
        commit: env!("ADAMANTINE_COMMIT"),
        dirty: !env!("ADAMANTINE_GIT_DIRTY").is_empty(),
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
        { adamantine_config::ensure_dirs() }
    )?;

    #[cfg(debug_assertions)]
    if args.debug_trigger_destroy_all {
        return debug_trigger_destroy_all();
    }

    if let Some(cli::Command::Update { branch, yes }) = &args.command {
        return update::run(branch.clone(), *yes).await;
    }

    if let Some(cli::Command::Recover { command }) = &args.command {
        let data_dir = args
            .data
            .as_deref()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(adamantine_config::data_dir);
        let keys = resolve_recover_keys(&args, &data_dir, passkey)?;
        return recover::run(&data_dir, keys.as_ref(), command.as_ref(), archived_passkey);
    }

    if let Some(cli::Command::Db { command }) = &args.command {
        return cli::db::dispatch(&args, passkey, command);
    }

    if let Some(cli::Command::Search {
        query,
        limit,
        json,
        full,
    }) = &args.command
    {
        return cli::search::dispatch(&args, passkey, query, *limit, *json, *full);
    }

    if writes_data {
        adamantine_config::migrate_config();
        legacy_migration::check_and_run_migration(
            args.no_encrypt,
            passkey.as_deref().map(String::as_str),
        )
        .await?;
    }

    if let Some(cli::Command::Import { files, kind }) = &args.command {
        let db = resolve_edit_db(&args, passkey)?;
        return import::handle_import_command(files, kind.as_deref(), &db);
    }

    if let Some(cli::Command::Edit { kind, name }) = &args.command {
        let db = resolve_edit_db(&args, passkey)?;
        return edit::handle_edit_command(kind, name, &db);
    }

    let cfg = {
        let _span = tracing::info_span!("startup.phase", phase = "config_load").entered();
        if writes_data {
            adamantine_config::load()?
        } else {
            adamantine_config::load_read_only()?
        }
    };

    let api_url = args.api_url.as_deref().unwrap_or_else(|| cfg.api_url());
    let tls_skip_verify = if args.tls_skip_verify {
        true
    } else {
        cfg.tls_skip_verify
    };
    if tls_skip_verify {
        crossterm::execute!(
            io::stderr(),
            SetForegroundColor(Color::Yellow),
            Print("Warning: TLS certificate verification is disabled.\n"),
            ResetColor,
        )?;
    }
    let cli_overrides = args.cli_overrides();
    let auth = adamantine_core::config::resolve_auth(&cfg, &cli_overrides.auth_overrides());
    let client = ApiClient::new(api_url, tls_skip_verify, auth);

    let preset_name = args
        .template
        .as_deref()
        .or(cfg.instruct_preset.as_deref())
        .unwrap_or("Mistral V3-Tekken");
    let instruct_preset =
        preset::resolve_instruct_preset(preset_name, &adamantine_config::instruct_presets_dir());
    let reasoning_preset = cfg.reasoning_preset.as_deref().and_then(|n| {
        preset::resolve_reasoning_preset(n, &adamantine_config::reasoning_presets_dir())
    });
    let template_preset_name = cfg.template_preset.as_deref().unwrap_or("Default");
    let template_preset = preset::resolve_template_preset(
        template_preset_name,
        &adamantine_config::template_presets_dir(),
    );

    let sampling = sampling::SamplingParams::default()
        .with_overrides(&cfg.sampling)
        .with_overrides(&args.sampling_overrides());

    let (mut session, mut save_mode, mut db, keys) = adamantine_core::timed_result!(
        tracing::Level::INFO,
        "startup.phase",
        phase = "resolve_session" ;
        { resolve_session(&args, passkey) }
    )?;

    session.template = Some(instruct_preset.name.clone());

    {
        if let Some(ref persona_name) = args.persona {
            session.persona = Some(character::slugify(persona_name));
        } else if session.persona.is_none() && session.tree.head().is_none() {
            session.persona = cfg.default_persona.clone();
        }

        if let Some(ref sp) = args.system_prompt {
            session.system_prompt = Some(sp.clone());
        } else if session.system_prompt.is_none()
            && let Some(ref db) = db
        {
            session.system_prompt = db
                .load_prompt(adamantine_core::system_prompt::BUILTIN_ASSISTANT)
                .ok()
                .map(|p| p.content);
        }

        if let Some(ref text) = args.note {
            if text.trim().is_empty() {
                session.author_note = None;
            } else {
                session.author_note = Some(adamantine_core::author_note::AuthorNote {
                    text: text.clone(),
                    depth: args
                        .note_depth
                        .unwrap_or(adamantine_core::author_note::DEFAULT_DEPTH),
                    at_top: args.note_top,
                });
            }
        }

        if !args.character.is_empty() {
            let talkativeness_overrides =
                cli::parse_talkativeness(args.talkativeness.as_deref().unwrap_or(""))
                    .context("parsing --talkativeness")?;

            let mut card_names_by_slug = std::collections::HashMap::new();
            let mut loaded_cards: Vec<(String, character::CharacterCard)> = Vec::new();
            for slug in &args.character {
                let card = adamantine_core::timed_result!(
                    tracing::Level::INFO,
                    "startup.phase",
                    phase = "resolve_character",
                    character = slug.as_str() ;
                    { resolve_character(slug, db.as_ref()) }
                )?;
                card_names_by_slug.insert(slug.clone(), card.name.clone());
                loaded_cards.push((slug.clone(), card));
            }

            if let Err(e) = cli::validate_group_chat_args(
                &args.character,
                &talkativeness_overrides,
                &card_names_by_slug,
            ) {
                eprintln!("error: {e}");
                std::process::exit(2);
            }

            if args.character.len() == 1 {
                let (_, card) = &loaded_cards[0];
                session.system_prompt =
                    Some(character::build_system_prompt(card, Some(&template_preset)));
                session.character = Some(card.name.clone());
                if session.tree.head().is_none() && !card.first_mes.is_empty() {
                    session
                        .tree
                        .push(None, Message::new(Role::Assistant, card.first_mes.clone()));
                }
            } else if session.tree.head().is_none() {
                for (slug, card) in &loaded_cards {
                    if card.first_mes.is_empty() {
                        continue;
                    }
                    let parent = session.tree.head();
                    let mut msg = Message::new(Role::Assistant, card.first_mes.clone());
                    msg.speaker = Some(slug.clone());
                    session.tree.push(parent, msg);
                }
            }

            let mut characters = Vec::new();
            for (slug, _) in &loaded_cards {
                let mut attachment =
                    adamantine_core::group_chat::CharacterAttachment::new(slug.clone());
                if let Some(t) = talkativeness_overrides.get(slug.as_str()) {
                    attachment.talkativeness = *t;
                }
                characters.push(attachment);
            }
            session.characters = characters;
            session.chat_mode = args.chat_mode.into();
        }

        if let Some(ref text) = args.scenario {
            session.scenario = Some(text.clone());
        }
    }

    if !args.character.is_empty() {
        let new_id = session::generate_session_id();
        save_mode.set_id(new_id);
    }

    if let Some(ref message) = args.message {
        let (text, stdin_attachment) = if message == "-" {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            (buf, None)
        } else if !io::stdin().is_terminal() {
            let mut bytes = Vec::new();
            io::stdin().read_to_end(&mut bytes)?;
            let attachment = if bytes.is_empty() {
                None
            } else {
                match adamantine_core::files::stdin_attachment(bytes, &cfg.files) {
                    Ok(rf) => Some(rf),
                    Err(err) => {
                        eprintln!("{err}");
                        std::process::exit(1);
                    }
                }
            };
            let text = if attachment.is_some() {
                format!("{message} @stdin")
            } else {
                message.clone()
            };
            (text, attachment)
        } else {
            (message.clone(), None)
        };

        let cwd = std::env::current_dir().context("read current working directory")?;
        let prepended = stdin_attachment.into_iter().collect::<Vec<_>>();
        let resolved_files = match adamantine_core::files::resolve_with_prepended_resolved(
            prepended, &text, &cwd, &cfg.files,
        ) {
            Ok(v) => v,
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        };

        if cfg.summarization.enabled && !resolved_files.is_empty() {
            let (refresh_tx, _refresh_rx) = tokio::sync::mpsc::channel(8);
            let token_counter =
                adamantine_protocol::tokenizer::TokenCounter::new(client.clone(), refresh_tx).await;
            for file in &resolved_files {
                if let Err(err) = adamantine_protocol::summarize::check_file_fits(
                    &token_counter,
                    file,
                    &cfg.files.summary_prompt,
                    cfg.summarization.context_size,
                )
                .await
                {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            }
        }

        let system_messages =
            match adamantine_core::files::assemble_snapshot_messages(resolved_files, &cfg.files) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            };

        let effective_prompt =
            adamantine_app::prompt::build_effective_system_prompt(&session, db.as_ref());

        let mut parent = session.tree.head();
        for sys_msg in system_messages {
            let id = session.tree.push(parent, sys_msg);
            parent = Some(id);
        }
        let user_node = session.tree.push(parent, Message::new(Role::User, text));

        let branch_path_msgs: Vec<Message> = session
            .tree
            .branch_path()
            .into_iter()
            .map(|m| match m.role {
                Role::User => Message {
                    role: m.role,
                    content: adamantine_core::files::rewrite_user_message(&m.content),
                    timestamp: m.timestamp.clone(),
                    thought_seconds: m.thought_seconds,
                    speaker: m.speaker.clone(),
                    pre_turn_action_points: m.pre_turn_action_points.clone(),
                },
                _ => m.clone(),
            })
            .collect();
        let branch_refs: Vec<&Message> = branch_path_msgs.iter().collect();

        let prompt_text = reasoning_preset.as_ref().map_or_else(
            || instruct_preset.render(&branch_refs, effective_prompt.as_deref()),
            |preset| {
                preset.apply_prefix(
                    &instruct_preset.render(&branch_refs, effective_prompt.as_deref()),
                )
            },
        );
        let stop_tokens = instruct_preset.stop_tokens();
        let stop_refs: Vec<&str> = stop_tokens.iter().map(String::as_str).collect();
        let mut stdout = io::stdout().lock();
        let response = client
            .stream_completion(&prompt_text, &stop_refs, &sampling, &mut stdout)
            .await?;
        writeln!(stdout)?;

        session
            .tree
            .push(Some(user_node), Message::new(Role::Assistant, response));

        adamantine_storage::db::save_session_for_mode(&save_mode, &session, db.as_mut())?;

        if let Some(id) = save_mode.id() {
            eprintln!("Session: {id}");
        }

        if writes_data {
            try_backup(&adamantine_config::data_dir(), keys.as_ref(), &cfg.backup);
        }

        return Ok(());
    }

    Ok(())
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
/// reads the default data directory. A writer-lock conflict is returned as
/// `WriterLockError` so `main` maps it to the writer-lock exit code.
fn migrate_default_data_dir() -> Result<()> {
    let old = adamantine_config::legacy_default_data_dir();
    let new = adamantine_config::default_data_dir();
    match data_dir_migration::migrate(&old, &new) {
        Ok(MigrationOutcome::Moved) => {
            eprintln!(
                "Moved data directory from {} to {}",
                old.display(),
                new.display()
            );
            Ok(())
        }
        Ok(MigrationOutcome::NotNeeded) => Ok(()),
        Err(DataDirMigrationError::Lock(error)) => Err(error.into()),
        Err(error) => Err(error.into()),
    }
}

/// Release builds have no gate; a dev build (channel `unknown`) refuses the platform
/// default data directory unless `ADAMANTINE_DEV_DEFAULT_DATA_DIR` is exactly `1`.
fn dev_build_refuses_default_data_dir(
    channel: &str,
    data_given: bool,
    opt_in: Option<&str>,
) -> bool {
    channel == "unknown" && !data_given && opt_in != Some("1")
}

/// Only an explicit `--data` directory is validated; the default directory must stay
/// reachable for writers and recovery even when it holds only partial state.
fn prepare_data_dir(
    args: &Args,
    passkey_given: bool,
    data_dir: &Path,
    writes_data: bool,
) -> Result<Option<WriterLock>> {
    let writer_lock = if writes_data {
        if let Some(data_path) = &args.data {
            validation::validate_data_dir_before_lock(data_path, args.no_encrypt)?;
        }
        std::fs::create_dir_all(data_dir)
            .with_context(|| format!("failed to create data directory: {}", data_dir.display()))?;
        Some(WriterLock::acquire(data_dir)?)
    } else {
        None
    };

    if let Some(ref data_path) = args.data {
        let is_existing_dir = validation::validate_data_dir(data_path, args.no_encrypt)?;
        adamantine_config::set_data_dir(data_path.clone())?;

        if is_existing_dir {
            let is_encrypted_dir = adamantine_config::salt_path().exists();
            if is_encrypted_dir && args.no_encrypt {
                anyhow::bail!("Data directory is encrypted; --no-encrypt cannot be used with it.");
            }
            if !is_encrypted_dir && passkey_given {
                anyhow::bail!("Data directory is not encrypted; --passkey cannot be used with it.");
            }
        }
    }

    Ok(writer_lock)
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
        "help"
    }
}

type ResolvedSession = (session::Session, SaveMode, Option<Database>, Option<KeySet>);

fn resolve_session(args: &Args, passkey: Option<Zeroizing<String>>) -> Result<ResolvedSession> {
    if args.message.is_some() && args.data.is_none() {
        return Ok((session::Session::default(), SaveMode::None, None, None));
    }

    let data_dir = adamantine_config::data_dir();
    let db_path = data_dir.join("data.db");

    if args.no_encrypt {
        let db = Database::open(&db_path, None)?;
        db.ensure_builtin_prompts()?;
        preset::ensure_default_presets(
            &adamantine_config::instruct_presets_dir(),
            &adamantine_config::reasoning_presets_dir(),
            &adamantine_config::template_presets_dir(),
        );
        let id = session::generate_session_id();
        if let Some(ref uuid) = args.continue_session {
            let session = db.load_session(uuid)?;
            return Ok((
                session,
                SaveMode::Database { id: uuid.clone() },
                Some(db),
                None,
            ));
        }
        return Ok((
            session::Session::default(),
            SaveMode::Database { id },
            Some(db),
            None,
        ));
    }

    if let Some(passkey) = passkey {
        let keys = validation::resolve_derived_key(&data_dir, Some(passkey))?;
        let db = Database::open(&db_path, Some(keys.db_key()))
            .context("Wrong passkey (or corrupt database).")?;
        db.ensure_builtin_prompts()?;
        preset::ensure_default_presets(
            &adamantine_config::instruct_presets_dir(),
            &adamantine_config::reasoning_presets_dir(),
            &adamantine_config::template_presets_dir(),
        );
        let id = session::generate_session_id();
        if let Some(ref uuid) = args.continue_session {
            let session = db.load_session(uuid)?;
            return Ok((
                session,
                SaveMode::Database { id: uuid.clone() },
                Some(db),
                Some(keys),
            ));
        }
        return Ok((
            session::Session::default(),
            SaveMode::Database { id },
            Some(db),
            Some(keys),
        ));
    }

    let id = session::generate_session_id();
    Ok((
        session::Session::default(),
        SaveMode::PendingPasskey { id },
        None,
        None,
    ))
}

fn resolve_character(char_arg: &str, db: Option<&Database>) -> Result<character::CharacterCard> {
    let path = std::path::Path::new(char_arg);
    if path.exists() {
        let card = character::import_card(path)?;
        if let Some(db) = db {
            let slug = character::slugify(&card.name);
            db.insert_character(&slug, &card)?;
        }
        return Ok(card);
    }

    let slug = character::slugify(char_arg);
    if let Some(db) = db
        && let Ok(card) = db.load_character(&slug)
    {
        return Ok(card);
    }

    anyhow::bail!("Character not found: {char_arg}");
}

/// Resolves recovery keys without creating a missing salt for an existing database.
/// Errors for a missing salt, unavailable noninteractive passkey, or failed derivation.
fn resolve_recover_keys(
    args: &Args,
    data_dir: &std::path::Path,
    passkey: Option<Zeroizing<String>>,
) -> Result<Option<KeySet>> {
    if args.no_encrypt {
        return Ok(None);
    }
    if let Some(passkey) = passkey {
        return Ok(Some(validation::resolve_derived_key(
            data_dir,
            Some(passkey),
        )?));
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
    if !crate::interactive::is_interactive() {
        anyhow::bail!(
            "data directory is encrypted but no passkey was provided; \
             pass --passkey or set ADAMANTINE_PASSKEY"
        );
    }
    eprint!("Passkey: ");
    let entered =
        Zeroizing::new(rpassword::read_password().context("failed to read interactive passkey")?);
    if entered.is_empty() {
        anyhow::bail!("no passkey provided");
    }
    Ok(Some(validation::resolve_derived_key(
        data_dir,
        Some(entered),
    )?))
}

fn resolve_edit_db(args: &Args, passkey: Option<Zeroizing<String>>) -> Result<Database> {
    let data_dir = adamantine_config::data_dir();
    let db_path = data_dir.join("data.db");

    if args.no_encrypt {
        return Ok(Database::open(&db_path, None)?);
    }

    let keys = validation::resolve_derived_key(&data_dir, passkey)?;
    Database::open(&db_path, Some(keys.db_key())).context("Wrong passkey (or corrupt database).")
}

fn try_backup(
    data_dir: &std::path::Path,
    keys: Option<&KeySet>,
    config: &adamantine_core::config::BackupConfig,
) {
    if !config.enabled {
        return;
    }

    if !data_dir.join("data.db").exists() {
        return;
    }

    if keys.is_none() && data_dir.join(".salt").exists() {
        return;
    }

    if let Err(err) = adamantine_backup::snapshot::create_snapshot(data_dir, keys, config) {
        eprintln!("Warning: backup failed: {err}");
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
        .map_err(|e| anyhow::anyhow!("snapshot failed: {e}"))?;
    std::fs::remove_dir_all(&data_dir).map_err(|e| anyhow::anyhow!("delete failed: {e}"))?;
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

    #[test]
    fn dev_gate_opens_only_for_data_flag_or_exact_opt_in() {
        assert!(dev_build_refuses_default_data_dir("unknown", false, None));
        assert!(dev_build_refuses_default_data_dir(
            "unknown",
            false,
            Some("true")
        ));
        assert!(dev_build_refuses_default_data_dir(
            "unknown",
            false,
            Some("")
        ));
        assert!(!dev_build_refuses_default_data_dir(
            "unknown",
            false,
            Some("1")
        ));
        assert!(!dev_build_refuses_default_data_dir("unknown", true, None));
        assert!(!dev_build_refuses_default_data_dir("stable", false, None));
    }

    #[cfg(target_os = "linux")]
    fn check_ephemeral_default_directory(test_name: &str, with_plaintext_database: bool) {
        if std::env::var_os("ADAMANTINE_TEST_EPHEMERAL_CHILD").is_some() {
            let args = Args::parse_from(["admc", "-m", "hi"]);
            let (_, save_mode, db, keys) =
                resolve_session(&args, Some(Zeroizing::new("unused-test-passkey".into())))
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
        let args = Args::try_parse_from(["admc", "db", "sql", "--write", "SELECT 1;"]).unwrap();

        let _guard = prepare_data_dir(&args, false, dir.path(), writes_data(&args, false, false))
            .unwrap()
            .expect("writer lock");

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
        let args = Args::try_parse_from(["admc", "recover", "rebuild-index"]).unwrap();

        let _guard = prepare_data_dir(&args, false, dir.path(), writes_data(&args, false, false))
            .unwrap()
            .expect("writer lock");
        recover::run(
            dir.path(),
            Some(&keys),
            Some(&cli::RecoverCommand::RebuildIndex),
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
