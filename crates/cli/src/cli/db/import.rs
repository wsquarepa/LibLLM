//! `admc db import <path>`: replace the encrypted database with the
//! contents of a plaintext SQLite file at the given path. Always backs up first, with the
//! user's `[backup]` settings; aborts on schema-version mismatch.

use std::path::{Path, PathBuf};

use adamantine_app::backup_points::backup_points;
use adamantine_app::data_dir::{DatabaseLost, SaltLost};
use adamantine_app::database_replace::{self, DatabaseReplaceError};
use adamantine_backup::crypto::{compute_kek_fingerprint, unwrap_dek};
use adamantine_backup::index::{BackupIndex, KeyStatus, load_index, open_index};
use adamantine_backup::snapshot::Snapshot;
use adamantine_core::crypto::KeySet;
use anyhow::{Context, Result};

use crate::data_dir::{head_with_the_way_back, warn_full_backup_lost};
use crate::exit;
use crate::interactive::{DefaultAnswer, ask};
use crate::recover::require_listed_backups;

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
    if let Some(keys) = keys {
        require_passkey_of_a_lost_database(data_dir, keys)?;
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

/// What an import into a directory that lost its `.salt` is refused with.
pub(crate) fn refuse_lost_salt(lost: &SaltLost) -> anyhow::Error {
    anyhow::anyhow!(
        "{}. If you have no copy of the .salt file, import into an empty directory instead",
        lost.cause()
    )
}

/// Refuses `data_dir` when its `.salt` is missing and its backup index does not list the backups
/// there are, as [`load_index`] and [`require_listed_backups`] do: they may be encrypted (see
/// [`SaltLost::find`]). Call it before any key is derived, which creates a missing salt.
pub(crate) fn require_listed_backups_without_salt(data_dir: &Path) -> Result<()> {
    let salt = data_dir.join(".salt");
    let has_salt = salt
        .try_exists()
        .with_context(|| format!("failed to inspect {}", salt.display()))?;
    if !has_salt {
        require_listed_backups(data_dir, load_index(&index_path(data_dir)))?;
    }
    Ok(())
}

fn index_path(data_dir: &Path) -> PathBuf {
    data_dir.join("backups/index.json")
}

/// Refuses `keys` when the database of `data_dir` is lost and there are encrypted backups of which
/// they open none. No database is there to refuse a mistyped passkey, and one stored under it could
/// not be opened with the right one. Unencrypted backups, and those whose base is missing, cannot
/// tell, so with only such backups any passkey is taken.
///
/// Errors also when the backup index cannot be opened, as [`open_index`] and
/// [`require_listed_backups`] do.
fn require_passkey_of_a_lost_database(data_dir: &Path, keys: &KeySet) -> Result<()> {
    let lost = DatabaseLost::find(data_dir)
        .with_context(|| format!("failed to inspect {}", data_dir.display()))?;
    if lost.is_none() {
        return Ok(());
    }
    let opened = open_index(&index_path(data_dir), Some(keys));
    let index = require_listed_backups(data_dir, opened)?;
    if is_refused_by_every_backup(&index, keys.backup_key()) {
        anyhow::bail!(
            "wrong passkey: it opens no backup of this directory. If you no longer have the \
             passkey, import the copy into an empty directory instead"
        );
    }
    Ok(())
}

/// Whether `index` has backups made under another key than `backup_key` and none under it. A backup
/// whose key the index does not know, as a rebuild under a wrong passkey leaves them all, is tried
/// with `backup_key`.
fn is_refused_by_every_backup(index: &BackupIndex, backup_key: &[u8; 32]) -> bool {
    let points = backup_points(index, Some(&compute_kek_fingerprint(backup_key)));
    let opens_one = points
        .iter()
        .any(|point| point.key_status == KeyStatus::Current)
        || index
            .entries
            .iter()
            .filter_map(|entry| entry.wrapped_dek.as_ref())
            .any(|wrapped| unwrap_dek(wrapped, backup_key).is_ok());
    !opens_one && points.iter().any(|point| point.key_status.is_archived())
}
