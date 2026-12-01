//! `admc db` subcommand group: direct inspection and editing of the encrypted
//! database via the existing decryption pipeline.

pub mod dump;
pub mod format;
pub mod import;
pub mod parser;
pub mod shell;
pub mod sql;

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use adamantine_app::remembered_device::OsCredentialStore;
use adamantine_app::unlock::KeySet;
use adamantine_storage::db::Database;
use anyhow::Result;
use zeroize::Zeroizing;

use crate::cli::{Args, DbSubcommand};
use crate::validation;

/// Resolved context shared by all four db subcommands.
pub struct DbContext {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub keys: Option<KeySet>,
}

pub fn dispatch(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
    command: &DbSubcommand,
) -> Result<()> {
    adamantine_storage::db::suppress_sqlcipher_log();
    let ctx = resolve_context(args, passkey, askpass_program, command)?;
    match command {
        DbSubcommand::Sql {
            write,
            format,
            query,
        } => sql::run(&ctx, *write, format, query),
        DbSubcommand::Shell { write, private } => shell::run(&ctx, *write, *private),
        DbSubcommand::Dump { yes, path } => dump::run(&ctx, *yes, path),
        DbSubcommand::Import { yes, path } => import::run(&ctx, *yes, path),
    }
}

pub(crate) fn is_read_only(command: &DbSubcommand) -> bool {
    matches!(
        command,
        DbSubcommand::Sql { write: false, .. }
            | DbSubcommand::Shell { write: false, .. }
            | DbSubcommand::Dump { .. }
    )
}

fn resolve_context(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
    command: &DbSubcommand,
) -> Result<DbContext> {
    let data_dir = args
        .data
        .clone()
        .unwrap_or_else(adamantine_config::data_dir);
    let db_path = data_dir.join("data.db");

    if is_read_only(command) {
        Database::require_existing(&db_path)?;
    }

    if args.no_encrypt {
        return Ok(DbContext {
            data_dir,
            db_path,
            keys: None,
        });
    }

    let keys =
        validation::resolve_derived_key(&OsCredentialStore, &data_dir, passkey, askpass_program)?;

    Ok(DbContext {
        data_dir,
        db_path,
        keys: Some(keys),
    })
}

/// Prompt the user for `y/N` confirmation. Returns true on `y`/`Y`/`yes`,
/// false otherwise (including EOF and empty input).
pub fn confirm_yes(message: &str) -> Result<bool> {
    eprint!("{message} [y/N] ");
    io::stderr().flush().ok();
    let mut line = String::new();
    let read = io::stdin().lock().read_line(&mut line)?;
    if read == 0 {
        return Ok(false);
    }
    let trimmed = line.trim();
    Ok(trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes"))
}
