//! The backup points of a data directory as the desktop app and `admc recover` show them, and
//! taking one on demand.
//!
//! [`list_backup_points`] and [`back_up_now`] open the backup index for writing, which can resolve
//! a re-key journal, migrate the index and save it (ADR-0024). The caller holds the writer lock and
//! runs each as a data operation (see [`crate::data_operation`]), so no other writer to the index
//! runs meanwhile.

use std::fmt;
use std::path::{Path, PathBuf};

use adamantine_backup::BackupError;
use adamantine_backup::crypto::{compute_kek_fingerprint, resolve_backup_key};
pub use adamantine_backup::index::KeyStatus;
use adamantine_backup::index::{
    BackupEntry, BackupIndex, BackupType, chain_root, key_status, known_plaintext_size, open_index,
};
use adamantine_backup::snapshot::create_snapshot;
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::format_size;
use chrono::{DateTime, Local, TimeZone, Utc};
use thiserror::Error;

use crate::sessions_store::age_between;

/// How many hex digits of an archived chain's key fingerprint a point shows.
const SHOWN_FINGERPRINT_DIGITS: usize = 8;

/// One backup point, with what the backup point list shows of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupPoint {
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub is_base: bool,
    /// The id of the chain's base, or of the point itself when its base is missing.
    pub chain_root: String,
    /// The size of the database the point restores to, or `None` for a point a rebuild of the
    /// index could not read.
    pub plaintext_size: Option<u64>,
    pub stored_size: u64,
    pub encrypted: bool,
    pub key_status: KeyStatus,
}

impl BackupPoint {
    /// When the point was taken, in local time, and how long ago: "2026-11-30 11:05 · 3h".
    pub fn when_label(&self) -> String {
        self.when_label_at(&Local::now())
    }

    /// [`Self::when_label`] at `now`, in the time zone of `now`.
    fn when_label_at<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> String
    where
        Tz::Offset: fmt::Display,
    {
        let created = self.created_at.with_timezone(&now.timezone());
        format!(
            "{} · {}",
            created.format("%Y-%m-%d %H:%M"),
            age_between(&created, now)
        )
    }

    /// "Base" for a point that holds the whole database, "Diff" for one that holds the changes
    /// since its base.
    pub fn kind_label(&self) -> &'static str {
        if self.is_base { "Base" } else { "Diff" }
    }

    /// The size of the point's file, as [`format_size`] writes it.
    pub fn size_label(&self) -> String {
        format_size(self.stored_size)
    }

    /// The chain's key status: "Current", "Archived (key 1a2b3c4d)", "Archived (unknown key)",
    /// "Unencrypted", or "Base missing" for an encrypted diff whose base is gone.
    pub fn key_status_label(&self) -> String {
        match &self.key_status {
            KeyStatus::Current => "Current".to_owned(),
            KeyStatus::Archived(fingerprint) => {
                let shown = fingerprint
                    .get(..SHOWN_FINGERPRINT_DIGITS)
                    .unwrap_or(fingerprint);
                format!("Archived (key {shown})")
            }
            KeyStatus::ArchivedUnknown => "Archived (unknown key)".to_owned(),
            KeyStatus::Unencrypted => "Unencrypted".to_owned(),
            KeyStatus::BaseMissing => "Base missing".to_owned(),
        }
    }

    pub fn encryption_label(&self) -> &'static str {
        if self.encrypted {
            "Encrypted"
        } else {
            "Not encrypted"
        }
    }
}

/// The backup index cannot open because an interrupted passkey change left a re-key journal that
/// matches neither the current passkey nor the one before it, so opening the index cannot finish
/// the change either way. It stays so until the user fixes it by hand, as
/// [`Self::recovery_steps`] say.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error(
    "An interrupted passkey change left a journal that matches neither the current passkey nor \
     the one before it, so the backup index cannot open."
)]
pub struct IndexUnavailable {
    /// The index as it was before the change, when an older build left a copy. Without one
    /// `index` is still that index.
    sidecar: Option<PathBuf>,
    index: PathBuf,
    journal: PathBuf,
}

impl IndexUnavailable {
    /// `error` as the index being unavailable when it reports a journal that matches neither
    /// passkey, or `error` unchanged when it reports anything else.
    pub(crate) fn from_backup_error(error: BackupError) -> Result<Self, BackupError> {
        match error {
            BackupError::RekeyJournalUnresolvable(unresolvable) => Ok(Self {
                sidecar: unresolvable.sidecar,
                index: unresolvable.index,
                journal: unresolvable.journal,
            }),
            other => Err(other),
        }
    }

    /// The manual recovery the backup crate's error names, as numbered lines.
    pub fn recovery_steps(&self) -> String {
        let journal = self.journal.display();
        match &self.sidecar {
            Some(sidecar) => format!(
                "1. Rename '{}' over '{}' to restore the backup index from before the change.\n\
                 2. Delete '{journal}' to remove the journal.",
                sidecar.display(),
                self.index.display()
            ),
            None => format!("1. Delete '{journal}' to remove the journal."),
        }
    }
}

/// Why [`list_backup_points`] could not list the points.
#[derive(Debug, Error)]
pub enum ListBackupPointsError {
    #[error(transparent)]
    IndexUnavailable(IndexUnavailable),
    /// Any other failure to open the index, such as an unreadable or damaged file.
    #[error(transparent)]
    Index(BackupError),
}

impl From<BackupError> for ListBackupPointsError {
    fn from(error: BackupError) -> Self {
        match IndexUnavailable::from_backup_error(error) {
            Ok(unavailable) => Self::IndexUnavailable(unavailable),
            Err(other) => Self::Index(other),
        }
    }
}

/// Lists the backup points of `data_dir`, newest first, with `keys` for an encrypted directory
/// and `None` for a plaintext one. A directory without backups lists none. Errors with
/// [`ListBackupPointsError::IndexUnavailable`] when a journal left by an interrupted passkey
/// change matches neither passkey, and otherwise with the [`BackupError`] of opening the index.
pub fn list_backup_points(
    data_dir: &Path,
    keys: Option<&KeySet>,
) -> Result<Vec<BackupPoint>, ListBackupPointsError> {
    let kek = resolve_backup_key(keys);
    let index = open_index(&data_dir.join("backups").join("index.json"), keys)?;
    let current = kek.map(compute_kek_fingerprint);
    let mut points = backup_points(&index, current.as_deref());
    points.sort_by_key(|point| std::cmp::Reverse(point.created_at));
    Ok(points)
}

/// Takes a backup point of `data_dir` now, whatever `config.enabled` says, then thins the
/// points as the retention settings of `config` ask. `keys` are those of an encrypted
/// directory, `None` for a plaintext one. Errors with the snapshot's [`BackupError`].
pub fn back_up_now(
    data_dir: &Path,
    keys: Option<&KeySet>,
    config: &BackupConfig,
) -> Result<(), BackupError> {
    create_snapshot(data_dir, keys, config)
}

/// The points of `index` in its order, the one they were taken in, judged against the key whose
/// fingerprint is `current`, or `None` for a plaintext directory.
pub fn backup_points(index: &BackupIndex, current: Option<&str>) -> Vec<BackupPoint> {
    index
        .entries
        .iter()
        .map(|entry| backup_point(index, entry, current))
        .collect()
}

/// `entry` of `index` as a point, judged against the key whose fingerprint is `current`.
pub(crate) fn backup_point(
    index: &BackupIndex,
    entry: &BackupEntry,
    current: Option<&str>,
) -> BackupPoint {
    let root = chain_root(index, entry);
    BackupPoint {
        id: entry.id.clone(),
        created_at: entry.created_at,
        is_base: entry.entry_type == BackupType::Base,
        chain_root: root.id.clone(),
        plaintext_size: known_plaintext_size(root, entry),
        stored_size: entry.stored_size,
        encrypted: entry.encrypted,
        key_status: key_status(root, current),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use adamantine_backup::index::{
        BackupEntry, BackupFileKind, BackupIndex, BackupType, FingerprintField, backup_filename,
    };
    use adamantine_core::config::BackupConfig;
    use chrono::{DateTime, FixedOffset, Utc};
    use zeroize::Zeroizing;

    use super::{
        BackupPoint, IndexUnavailable, KeyStatus, back_up_now, backup_points, list_backup_points,
    };
    use crate::data_dir::{set_up_passkey, set_up_plaintext};

    const AUTOMATIC_BACKUPS_OFF: BackupConfig = BackupConfig {
        enabled: false,
        keep_all_days: 7,
        keep_daily_days: 30,
        keep_weekly_days: 90,
        rebase_threshold_percent: 50,
        rebase_hard_ceiling: 10,
    };

    fn at(timestamp: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(timestamp)
            .expect("the time reads")
            .with_timezone(&Utc)
    }

    fn entry(
        id: &str,
        entry_type: BackupType,
        base_id: Option<&str>,
        created_at: &str,
        fingerprint: Option<FingerprintField>,
    ) -> BackupEntry {
        BackupEntry {
            id: id.to_owned(),
            entry_type,
            filename: backup_filename(
                id,
                &match (entry_type, base_id) {
                    (BackupType::Base, _) => BackupFileKind::Base,
                    (BackupType::Diff, Some(base_id)) => BackupFileKind::Diff {
                        base_id: base_id.to_owned(),
                    },
                    (BackupType::Diff, None) => BackupFileKind::UnnamedBaseDiff,
                },
            ),
            base_id: base_id.map(str::to_owned),
            plaintext_hash: "aa".to_owned(),
            file_hash: "bb".to_owned(),
            plaintext_size: 4096,
            stored_size: 1536,
            encrypted: fingerprint.is_some(),
            created_at: at(created_at),
            wrapped_dek: None,
            kek_fingerprint: fingerprint,
        }
    }

    #[test]
    fn back_up_now_takes_a_point_with_automatic_backups_off_and_lists_it_newest_first() {
        let dir = tempfile::tempdir().expect("temp dir");
        set_up_plaintext(dir.path()).expect("plaintext database is created");

        back_up_now(dir.path(), None, &AUTOMATIC_BACKUPS_OFF).expect("the first point is taken");
        back_up_now(dir.path(), None, &AUTOMATIC_BACKUPS_OFF).expect("the second point is taken");
        let points = list_backup_points(dir.path(), None).expect("the points are listed");

        let shown: Vec<_> = points
            .iter()
            .map(|point| {
                (
                    point.kind_label(),
                    point.encryption_label(),
                    point.key_status_label(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("Diff", "Not encrypted", "Unencrypted".to_owned()),
                ("Base", "Not encrypted", "Unencrypted".to_owned()),
            ]
        );
        assert!(points[0].created_at >= points[1].created_at);
    }

    #[test]
    fn a_point_of_the_current_passkey_is_current() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (_database, keys) = set_up_passkey(dir.path(), Zeroizing::new("passkey".to_owned()))
            .expect("encrypted database is created");

        back_up_now(dir.path(), Some(&keys), &AUTOMATIC_BACKUPS_OFF).expect("the point is taken");
        let points = list_backup_points(dir.path(), Some(&keys)).expect("the points are listed");

        assert_eq!(points.len(), 1);
        assert_eq!(points[0].encryption_label(), "Encrypted");
        assert_eq!(points[0].key_status, KeyStatus::Current);
    }

    #[test]
    fn the_recovery_steps_rename_a_copy_of_the_index_only_when_an_older_build_left_one() {
        let unavailable = |sidecar: Option<&str>| IndexUnavailable {
            sidecar: sidecar.map(PathBuf::from),
            index: "index.json".into(),
            journal: ".rekey.journal".into(),
        };

        assert_eq!(
            unavailable(Some("index.json.pre-rekey")).recovery_steps(),
            "1. Rename 'index.json.pre-rekey' over 'index.json' to restore the backup index from \
             before the change.\n2. Delete '.rekey.journal' to remove the journal."
        );
        assert_eq!(
            unavailable(None).recovery_steps(),
            "1. Delete '.rekey.journal' to remove the journal."
        );
    }

    #[test]
    fn no_backups_directory_lists_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        set_up_plaintext(dir.path()).expect("plaintext database is created");

        assert_eq!(list_backup_points(dir.path(), None).expect("listed"), []);
    }

    #[test]
    fn each_point_takes_the_key_status_of_its_chain() {
        let current = "1a2b3c4d5e6f708192a3b4c5d6e7f801";
        let earlier = "99887766554433221100ffeeddccbbaa";
        let index = BackupIndex {
            version: 3,
            entries: vec![
                entry(
                    "old",
                    BackupType::Base,
                    None,
                    "2026-11-01T10:00:00Z",
                    Some(FingerprintField::Unknown),
                ),
                entry(
                    "archived",
                    BackupType::Base,
                    None,
                    "2026-11-10T10:00:00Z",
                    Some(FingerprintField::Known(earlier.to_owned())),
                ),
                entry(
                    "archived-diff",
                    BackupType::Diff,
                    Some("archived"),
                    "2026-11-11T10:00:00Z",
                    None,
                ),
                entry(
                    "now",
                    BackupType::Base,
                    None,
                    "2026-11-20T10:00:00Z",
                    Some(FingerprintField::Known(current.to_owned())),
                ),
            ],
        };

        let shown: Vec<_> = backup_points(&index, Some(current))
            .into_iter()
            .map(|point| {
                let status = point.key_status_label();
                (point.id, status)
            })
            .collect();

        assert_eq!(
            shown,
            [
                ("old".to_owned(), "Archived (unknown key)".to_owned()),
                ("archived".to_owned(), "Archived (key 99887766)".to_owned()),
                (
                    "archived-diff".to_owned(),
                    "Archived (key 99887766)".to_owned()
                ),
                ("now".to_owned(), "Current".to_owned()),
            ]
        );
    }

    #[test]
    fn a_diff_whose_base_is_missing_says_so_unless_it_is_unencrypted() {
        let mut encrypted = entry(
            "encrypted-diff",
            BackupType::Diff,
            Some("gone"),
            "2026-11-21T10:00:00Z",
            None,
        );
        encrypted.encrypted = true;
        let plain = entry(
            "plain-diff",
            BackupType::Diff,
            Some("gone"),
            "2026-11-20T10:00:00Z",
            None,
        );
        let index = BackupIndex {
            version: 3,
            entries: vec![plain, encrypted],
        };

        let shown: Vec<_> = backup_points(&index, Some("1a2b3c4d"))
            .into_iter()
            .map(|point| (point.id.clone(), point.key_status_label()))
            .collect();

        assert_eq!(
            shown,
            [
                ("plain-diff".to_owned(), "Unencrypted".to_owned()),
                ("encrypted-diff".to_owned(), "Base missing".to_owned()),
            ]
        );
    }

    #[test]
    fn a_point_shows_its_local_time_age_and_stored_size() {
        let index = BackupIndex {
            version: 3,
            entries: vec![entry(
                "p",
                BackupType::Base,
                None,
                "2026-11-30T09:05:00Z",
                None,
            )],
        };
        let point: BackupPoint = backup_points(&index, None).remove(0);
        let two_hours_east = FixedOffset::east_opt(2 * 60 * 60).expect("a real offset");
        let now = at("2026-11-30T12:10:00Z").with_timezone(&two_hours_east);

        assert_eq!(point.when_label_at(&now), "2026-11-30 11:05 · 3h");
        assert_eq!(point.size_label(), "1.5 KB");
    }
}
