//! When the desktop app takes its hourly backup (ADR-0024).
//!
//! While the directory is unlocked the app asks [`decide_hourly_backup`] on a timer, with plain
//! values for what it knows; the decision is pure. Once one is due the app runs
//! [`take_hourly_backup`] as a backup data operation, which writes a backup point only when the
//! database's plaintext hash differs from the newest point's.

use std::path::Path;
use std::time::Duration;

use adamantine_backup::BackupError;
pub use adamantine_backup::snapshot::Snapshot;
use adamantine_backup::snapshot::create_snapshot_if_changed;
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;

use crate::data_operation::DataOperation;

/// How long after the last hourly attempt, or after unlocking, the next one is due. Fixed, not
/// configurable (ADR-0024).
pub const HOURLY_BACKUP_PERIOD: Duration = Duration::from_secs(60 * 60);

/// What the schedule weighs, as the app knows it at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HourlyBackupState {
    /// `[backup] enabled`.
    pub enabled: bool,
    /// Time since the last hourly attempt that got past the blockers, or since unlocking.
    pub since_last_attempt: Duration,
    pub reply_streaming: bool,
    pub running: Option<DataOperation>,
    /// The backup index cannot open until the user fixes it by hand, so a backup would fail.
    pub index_unavailable: bool,
}

/// Whether to take the hourly backup now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HourlyBackupDecision {
    /// Automatic backups are off.
    Off,
    NotDue,
    /// Due, but something stands in the way; the next tick asks again.
    Blocked(HourlyBackupBlocker),
    /// Run [`take_hourly_backup`].
    Due,
}

/// What keeps a due hourly backup from running now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HourlyBackupBlocker {
    IndexUnavailable,
    ReplyStreaming,
    DataOperation(DataOperation),
}

/// Decides whether the hourly backup runs now, from `state`.
pub fn decide_hourly_backup(state: &HourlyBackupState) -> HourlyBackupDecision {
    if !state.enabled {
        return HourlyBackupDecision::Off;
    }
    if state.since_last_attempt < HOURLY_BACKUP_PERIOD {
        return HourlyBackupDecision::NotDue;
    }
    let blocker = if state.index_unavailable {
        Some(HourlyBackupBlocker::IndexUnavailable)
    } else if state.reply_streaming {
        Some(HourlyBackupBlocker::ReplyStreaming)
    } else {
        state.running.map(HourlyBackupBlocker::DataOperation)
    };
    blocker.map_or(HourlyBackupDecision::Due, HourlyBackupDecision::Blocked)
}

/// Takes a backup point of `data_dir` as `config` asks, with `keys` for an encrypted directory
/// and `None` for a plaintext one, unless the database's plaintext hash matches the newest
/// point's. Errors with the snapshot's [`BackupError`].
pub fn take_hourly_backup(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<Snapshot, BackupError> {
    create_snapshot_if_changed(data_dir, keys, config)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use adamantine_backup::index::load_index;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::persona::PersonaId;
    use adamantine_storage::db::Database;

    use super::{
        HOURLY_BACKUP_PERIOD, HourlyBackupBlocker, HourlyBackupDecision, HourlyBackupState,
        Snapshot, decide_hourly_backup, take_hourly_backup,
    };
    use crate::data_dir::set_up_plaintext;
    use crate::data_operation::DataOperation;

    const IDLE_FOR_AN_HOUR: HourlyBackupState = HourlyBackupState {
        enabled: true,
        since_last_attempt: HOURLY_BACKUP_PERIOD,
        reply_streaming: false,
        running: None,
        index_unavailable: false,
    };

    #[test]
    fn an_hour_after_the_last_attempt_with_nothing_running_a_backup_is_due() {
        assert_eq!(
            decide_hourly_backup(&IDLE_FOR_AN_HOUR),
            HourlyBackupDecision::Due
        );
    }

    #[test]
    fn within_the_hour_no_backup_is_due() {
        let state = HourlyBackupState {
            since_last_attempt: Duration::from_secs(59 * 60),
            ..IDLE_FOR_AN_HOUR
        };

        assert_eq!(decide_hourly_backup(&state), HourlyBackupDecision::NotDue);
    }

    #[test]
    fn a_streaming_reply_holds_a_due_backup_back() {
        let state = HourlyBackupState {
            reply_streaming: true,
            ..IDLE_FOR_AN_HOUR
        };

        assert_eq!(
            decide_hourly_backup(&state),
            HourlyBackupDecision::Blocked(HourlyBackupBlocker::ReplyStreaming)
        );
    }

    #[test]
    fn a_running_data_operation_holds_a_due_backup_back() {
        let state = HourlyBackupState {
            running: Some(DataOperation::Restore),
            ..IDLE_FOR_AN_HOUR
        };

        assert_eq!(
            decide_hourly_backup(&state),
            HourlyBackupDecision::Blocked(HourlyBackupBlocker::DataOperation(
                DataOperation::Restore
            ))
        );
    }

    #[test]
    fn a_backup_index_that_cannot_open_holds_a_due_backup_back() {
        let state = HourlyBackupState {
            index_unavailable: true,
            ..IDLE_FOR_AN_HOUR
        };

        assert_eq!(
            decide_hourly_backup(&state),
            HourlyBackupDecision::Blocked(HourlyBackupBlocker::IndexUnavailable)
        );
    }

    #[test]
    fn with_automatic_backups_off_none_is_ever_due() {
        let state = HourlyBackupState {
            enabled: false,
            since_last_attempt: 3 * HOURLY_BACKUP_PERIOD,
            ..IDLE_FOR_AN_HOUR
        };

        assert_eq!(decide_hourly_backup(&state), HourlyBackupDecision::Off);
    }

    #[test]
    fn a_point_is_taken_only_when_the_plaintext_hash_differs_from_the_newest_points() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = set_up_plaintext(dir.path())
            .expect("plaintext database is created")
            .database;
        let config = BackupConfig::default();
        let points = || {
            load_index(&dir.path().join("backups").join("index.json"))
                .expect("the index reads")
                .entries
                .len()
        };

        let first = take_hourly_backup(dir.path(), None, &config).expect("the first backup");
        let unchanged = take_hourly_backup(dir.path(), None, &config).expect("the second backup");
        assert_eq!(
            (first, unchanged, points()),
            (Snapshot::Taken, Snapshot::Unchanged, 1)
        );

        change_the_database(&database);
        let changed = take_hourly_backup(dir.path(), None, &config).expect("the third backup");
        assert_eq!((changed, points()), (Snapshot::Taken, 2));
    }

    fn change_the_database(database: &Database) {
        database
            .insert_persona(
                &PersonaId::from_slug("alice"),
                &adamantine_core::persona::PersonaFile {
                    name: "Alice".to_owned(),
                    persona: "curious".to_owned(),
                },
            )
            .expect("a persona is stored");
    }
}
