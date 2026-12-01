//! The snapshot taken when a session that may have changed the data directory ends, as 3.x took
//! one after every chat session.

use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::snapshot::create_snapshot;
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;

use crate::data_dir::{DATABASE_FILE, SALT_FILE};

/// What [`snapshot_session`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBackup {
    Taken,
    /// Nothing was written: backups are off, there is no database yet, or the directory is
    /// encrypted and no keys were given.
    Skipped,
}

/// Snapshots `data_dir` into its `backups` directory as `config` asks, with `keys` for an
/// encrypted directory and `None` for a plaintext one. Errors with the snapshot's
/// [`BackupError`].
pub fn snapshot_session(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<SessionBackup, BackupError> {
    let encrypted_without_keys = keys.is_none() && data_dir.join(SALT_FILE).exists();
    if !config.enabled || !data_dir.join(DATABASE_FILE).exists() || encrypted_without_keys {
        return Ok(SessionBackup::Skipped);
    }
    create_snapshot(data_dir, keys, config)?;
    Ok(SessionBackup::Taken)
}
