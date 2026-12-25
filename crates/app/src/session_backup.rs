//! The snapshot taken when a session that may have changed the data directory ends, unless the
//! newest backup point already holds the same database (ADR-0024).

use std::path::Path;

use adamantine_backup::BackupError;
use adamantine_backup::snapshot::{Snapshot, create_snapshot_if_changed};
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;

use crate::data_dir::{DATABASE_FILE, SALT_FILE};

/// What [`snapshot_session`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBackup {
    Taken {
        /// The last full backup could not be read, so the point is a new full one (see
        /// [`Snapshot::Taken`]).
        base_unreadable: bool,
    },
    /// The database's plaintext hash matches the newest backup point's, so no point was added.
    Unchanged,
    /// No backup was tried: backups are off, there is no database yet, or the directory is
    /// encrypted and no keys were given.
    Skipped,
}

/// Snapshots `data_dir` into its `backups` directory as `config` asks, with `keys` for an
/// encrypted directory and `None` for a plaintext one, unless the database's plaintext hash
/// matches the newest point's. Errors with the snapshot's [`BackupError`].
pub fn snapshot_session(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<SessionBackup, BackupError> {
    let encrypted_without_keys = keys.is_none() && data_dir.join(SALT_FILE).exists();
    if !config.enabled || !data_dir.join(DATABASE_FILE).exists() || encrypted_without_keys {
        return Ok(SessionBackup::Skipped);
    }
    Ok(match create_snapshot_if_changed(data_dir, keys, config)? {
        Snapshot::Taken { base_unreadable } => SessionBackup::Taken { base_unreadable },
        Snapshot::Unchanged => SessionBackup::Unchanged,
    })
}

#[cfg(test)]
mod tests {
    use adamantine_backup::index::load_index;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::persona::PersonaFile;
    use zeroize::Zeroizing;

    use super::{SessionBackup, snapshot_session};
    use crate::data_dir::set_up_passkey;

    const TAKEN: SessionBackup = SessionBackup::Taken {
        base_unreadable: false,
    };

    #[test]
    fn a_session_that_changed_nothing_since_the_newest_point_adds_none() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (opened, keys) = set_up_passkey(dir.path(), Zeroizing::new("passkey".to_owned()))
            .expect("encrypted database is created");
        let config = BackupConfig::default();
        let end_session =
            || snapshot_session(dir.path(), Some(&keys), &config).expect("the session's backup");
        let backups = dir.path().join("backups");
        let points = || {
            load_index(&backups.join("index.json"))
                .expect("the index reads")
                .entries
                .len()
        };

        assert_eq!((end_session(), points()), (TAKEN, 1));
        assert_eq!((end_session(), points()), (SessionBackup::Unchanged, 1));

        opened
            .database
            .insert_persona(&PersonaFile {
                name: "Alice".to_owned(),
                persona: "curious".to_owned(),
            })
            .expect("a persona is stored");
        assert_eq!((end_session(), points()), (TAKEN, 2));
    }
}
