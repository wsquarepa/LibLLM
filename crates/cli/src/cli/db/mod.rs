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
use adamantine_core::crypto::KeySet;
use adamantine_storage::db::Database;
use anyhow::Result;
use zeroize::Zeroizing;

use crate::cli::{Args, DbSubcommand};
use crate::validation::{self, KeyUse};

/// Resolved context shared by all four db subcommands.
pub struct DbContext {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub keys: Option<KeySet>,
    database: Option<Database>,
}

pub fn dispatch(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    askpass_program: Option<&Path>,
    command: &DbSubcommand,
) -> Result<()> {
    adamantine_storage::db::suppress_sqlcipher_log();
    let mut ctx = resolve_context(args, passkey, askpass_program, command)?;
    match command {
        DbSubcommand::Sql {
            write,
            format,
            query,
        } => sql::run(&mut ctx, *write, format, query),
        DbSubcommand::Shell { write, private } => shell::run(&mut ctx, *write, *private),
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
            database: None,
        });
    }

    let key_use = match command {
        DbSubcommand::Sql { write: true, .. } | DbSubcommand::Shell { write: true, .. } => {
            KeyUse::WriteDatabase
        }
        DbSubcommand::Sql { .. } | DbSubcommand::Shell { .. } => KeyUse::ReadDatabase,
        DbSubcommand::Dump { .. } | DbSubcommand::Import { .. } => KeyUse::KeysOnly,
    };
    let resolved = validation::resolve_derived_key(
        &OsCredentialStore,
        &data_dir,
        passkey,
        askpass_program,
        key_use,
    )?;

    Ok(DbContext {
        data_dir,
        db_path,
        keys: Some(resolved.keys),
        database: resolved.database,
    })
}

impl DbContext {
    fn open_database(&mut self, write: bool) -> Result<Database> {
        if let Some(database) = self.database.take() {
            return Ok(database);
        }
        let key = self.keys.as_ref().map(KeySet::db_key);
        // Only --write holds the writer lock, which migrating the schema needs.
        if write {
            Ok(crate::data_dir::open_database(&self.data_dir, key)?)
        } else {
            Ok(Database::open_for_reading(&self.db_path, key)?)
        }
    }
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
