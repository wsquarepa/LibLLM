//! `admc db` subcommand group: direct inspection and editing of the encrypted
//! database via the existing decryption pipeline.

pub mod dump;
pub mod format;
pub mod import;
pub mod parser;
pub mod shell;
pub mod sql;

use std::path::{Path, PathBuf};

use adamantine_core::crypto::DerivedKey;
use adamantine_storage::db::Database;
use anyhow::Result;
use zeroize::Zeroizing;

use crate::cli::{Args, DbSubcommand};
use crate::validation::{self, KeyUse, UnlockSources};

/// Resolved context shared by the db subcommands that open the database themselves.
pub struct DbContext {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub key: Option<DerivedKey>,
    database: Option<Database>,
}

pub(crate) fn dispatch(
    args: &Args,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
    command: &DbSubcommand,
) -> Result<()> {
    adamantine_storage::db::suppress_sqlcipher_log();
    let data_dir = args
        .data
        .clone()
        .unwrap_or_else(adamantine_config::data_dir);
    let context = |passkey, key_use| resolve_context(args, &data_dir, passkey, sources, key_use);
    match command {
        DbSubcommand::Sql {
            write,
            format,
            query,
        } => {
            let mut ctx = context(passkey, opening_use(*write))?;
            sql::run(&mut ctx, *write, format, query)
        }
        DbSubcommand::Shell { write, private } => {
            let mut ctx = context(passkey, opening_use(*write))?;
            shell::run(&mut ctx, *write, *private)
        }
        DbSubcommand::Dump { yes, path } => {
            let ctx = context(passkey, KeyUse::KeysOnly)?;
            dump::run(&ctx, *yes, path)
        }
        DbSubcommand::Import { yes, path } => {
            let keys = if args.no_encrypt {
                None
            } else {
                // Deriving keys creates a missing salt.
                import::require_salt_of_encrypted_backups(&data_dir)?;
                Some(validation::resolve_key_set(sources, &data_dir, passkey)?)
            };
            import::run(&data_dir, keys.as_ref(), *yes, path)
        }
    }
}

fn opening_use(write: bool) -> KeyUse {
    if write {
        KeyUse::WriteDatabase
    } else {
        KeyUse::ReadDatabase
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
    data_dir: &Path,
    passkey: Option<Zeroizing<String>>,
    sources: UnlockSources<'_>,
    key_use: KeyUse,
) -> Result<DbContext> {
    match key_use {
        KeyUse::WriteDatabase => crate::data_dir::require_not_lost(data_dir)?,
        KeyUse::ReadDatabase | KeyUse::KeysOnly => crate::data_dir::require_database(data_dir)?,
    }
    let (key, database) = if args.no_encrypt {
        (None, None)
    } else {
        let resolved = validation::resolve_database_key(sources, data_dir, passkey, key_use)?;
        (Some(resolved.key), resolved.database)
    };
    Ok(DbContext {
        data_dir: data_dir.to_owned(),
        db_path: data_dir.join("data.db"),
        key,
        database,
    })
}

impl DbContext {
    fn open_database(&mut self, write: bool) -> Result<Database> {
        if let Some(database) = self.database.take() {
            return Ok(database);
        }
        let key = self.key.as_ref();
        // Only --write holds the writer lock, which migrating the schema needs.
        if write {
            crate::data_dir::open_database(&self.data_dir, key)
        } else {
            crate::data_dir::open_for_reading(&self.data_dir, key)
        }
    }
}
