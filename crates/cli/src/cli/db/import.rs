//! `admc db import <path>`: replace the encrypted database with the
//! contents of a plaintext SQLite file at the given path. Always backs up first, with the
//! user's `[backup]` settings; aborts on schema-version mismatch.

use std::path::Path;

use adamantine_app::database_replace::{self, DatabaseReplaceError};
use adamantine_core::config::BackupConfig;
use anyhow::{Context, Result};

use super::exit;
use super::{DbContext, confirm_yes};

pub fn run(ctx: &DbContext, yes: bool, path: &Path) -> Result<()> {
    if !path.exists() {
        anyhow::bail!("plaintext file does not exist: {}", path.display());
    }

    match database_replace::check_copy_version(path) {
        Err(DatabaseReplaceError::SchemaMismatch { found, expected }) => {
            eprintln!(
                "plaintext schema version {found} does not match \
                 binary schema version {expected}; aborting import to avoid corruption"
            );
            std::process::exit(exit::SCHEMA_MISMATCH);
        }
        checked => checked?,
    }

    if !yes {
        let prompt = format!(
            "Replace contents of {} with {}?",
            ctx.db_path.display(),
            path.display()
        );
        if !confirm_yes(&prompt)? {
            std::process::exit(exit::USER_DECLINED);
        }
    }

    // Read only when there is a database to back up, so a missing database never needs it.
    let backup_config = if ctx.db_path.exists() {
        adamantine_config::load()
            .context("the [backup] settings for the pre-import backup could not be read")?
            .backup
    } else {
        BackupConfig::default()
    };
    database_replace::replace_database(&ctx.data_dir, ctx.keys.as_ref(), path, &backup_config)?;

    eprintln!("Imported {} into {}", path.display(), ctx.db_path.display());
    Ok(())
}
