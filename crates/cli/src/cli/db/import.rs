//! `admc db import <path>`: replace the encrypted database with the
//! contents of a plaintext SQLite file at the given path. Always backs up first, with the
//! user's `[backup]` settings; aborts on schema-version mismatch.

use std::path::Path;

use adamantine_app::database_replace::{self, DatabaseReplaceError};
use adamantine_backup::snapshot::Snapshot;
use adamantine_core::crypto::KeySet;
use anyhow::{Context, Result};

use crate::data_dir::{head_with_the_way_back, warn_full_backup_lost};
use crate::exit;
use crate::interactive::{DefaultAnswer, ask};

pub fn run(data_dir: &Path, keys: Option<&KeySet>, yes: bool, path: &Path) -> Result<()> {
    let db_path = data_dir.join("data.db");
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
            db_path.display(),
            path.display()
        );
        if !ask(&prompt, DefaultAnswer::No)? {
            std::process::exit(exit::USER_DECLINED);
        }
    }

    let backup_config = adamantine_config::load()
        .context("the [backup] settings for the pre-import backup could not be read")?
        .backup;
    let backup = database_replace::replace_database(data_dir, keys, path, &backup_config).map_err(
        |error| match error {
            DatabaseReplaceError::Backup(_) => head_with_the_way_back(data_dir, error.into()),
            other => other.into(),
        },
    )?;

    eprintln!("Imported {} into {}", path.display(), db_path.display());
    if backup.is_some_and(Snapshot::found_base_unreadable) {
        warn_full_backup_lost(data_dir);
    }
    Ok(())
}
