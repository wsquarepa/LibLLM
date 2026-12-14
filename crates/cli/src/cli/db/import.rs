//! `admc db import <path>`: replace the encrypted database with the
//! contents of a plaintext SQLite file at the given path. Always backs up first, with the
//! user's `[backup]` settings; aborts on schema-version mismatch.

use std::path::Path;

use adamantine_app::database_replace::{self, DatabaseReplaceError};
use anyhow::{Context, Result};

use super::DbContext;
use crate::data_dir::head_with_the_way_back;
use crate::exit;
use crate::interactive::{DefaultAnswer, ask};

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
        if !ask(&prompt, DefaultAnswer::No)? {
            std::process::exit(exit::USER_DECLINED);
        }
    }

    let backup_config = adamantine_config::load()
        .context("the [backup] settings for the pre-import backup could not be read")?
        .backup;
    database_replace::replace_database(&ctx.data_dir, ctx.keys.as_ref(), path, &backup_config)
        .map_err(|error| match error {
            DatabaseReplaceError::Backup(_) => head_with_the_way_back(&ctx.data_dir, error.into()),
            other => other.into(),
        })?;

    eprintln!("Imported {} into {}", path.display(), ctx.db_path.display());
    Ok(())
}
