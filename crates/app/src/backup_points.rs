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
    /// When the point was taken, in local time, to the minute: "2026-11-30 11:05".
    pub fn when_label(&self) -> String {
        self.when_label_at(&Local)
    }

    /// [`Self::when_label`] in the time zone `tz`.
    fn when_label_at<Tz: TimeZone>(&self, tz: &Tz) -> String
    where
        Tz::Offset: fmt::Display,
    {
        let created = self.created_at.with_timezone(tz);
        created.format("%Y-%m-%d %H:%M").to_string()
    }

    /// How long ago the point was taken: "now", "5m", "3h" or "2d". `None` once that is more than
    /// a week, from when on the date alone says it.
    pub fn age_label(&self) -> Option<String> {
        self.age_label_at(&Local::now())
    }

    /// [`Self::age_label`] at `now`, counting days in the time zone of `now`.
    fn age_label_at<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> Option<String> {
        age_between(&self.created_at.with_timezone(&now.timezone()), now)
    }

    /// "Full" for a point that holds the whole database, "Changes" for one that holds what
    /// changed since its base.
    pub fn kind_label(&self) -> &'static str {
        if self.is_base { "Full" } else { "Changes" }
    }

    /// The size of the point's file, as [`format_size`] writes it.
    pub fn size_label(&self) -> String {
        format_size(self.stored_size)
    }

    /// How the point is stored and how large its file is, then the fingerprint of an earlier
    /// passkey when it is known: "Stored as changes, 12 KB. Earlier passkey (1a2b3c4d)".
    pub fn storage_label(&self) -> String {
        let how = if self.is_base {
            "Stored in full"
        } else {
            "Stored as changes"
        };
        let stored = format!("{how}, {}", self.size_label());
        match &self.key_status {
            KeyStatus::Archived(_) => format!("{stored}. {}", self.key_status_label()),
            KeyStatus::Current
            | KeyStatus::ArchivedUnknown
            | KeyStatus::Unencrypted
            | KeyStatus::BaseMissing => stored,
        }
    }

    /// The part of [`Self::key_status_label`] that sets the point apart in a directory that is
    /// `encrypted` or not, or `None` when it is as the directory's points normally are.
    pub fn exception_label(&self, encrypted: bool) -> Option<&'static str> {
        match self.key_status {
            KeyStatus::Current => None,
            KeyStatus::Archived(_) | KeyStatus::ArchivedUnknown => Some("Earlier passkey"),
            KeyStatus::Unencrypted => encrypted.then_some("Not encrypted"),
            KeyStatus::BaseMissing => Some("Full backup missing"),
        }
    }

    /// What opens the point: "Current passkey", "Earlier passkey (1a2b3c4d)" with the start of
    /// the key's fingerprint, "Earlier passkey" when the fingerprint is not known, "Not
    /// encrypted", or "Full backup missing" for an encrypted diff whose base is gone.
    pub fn key_status_label(&self) -> String {
        match &self.key_status {
            KeyStatus::Current => "Current passkey".to_owned(),
            KeyStatus::Archived(fingerprint) => {
                let shown = fingerprint
                    .get(..SHOWN_FINGERPRINT_DIGITS)
                    .unwrap_or(fingerprint);
                format!("Earlier passkey ({shown})")
            }
            KeyStatus::ArchivedUnknown => "Earlier passkey".to_owned(),
            KeyStatus::Unencrypted => "Not encrypted".to_owned(),
            KeyStatus::BaseMissing => "Full backup missing".to_owned(),
        }
    }
}

/// When the point at `position` of `points`, which are newest first as [`list_backup_points`]
/// gives them, was taken, in local time: as [`BackupPoint::when_label`] says it, or with the
/// seconds when another point was taken in the same minute, so that a list tells them apart.
///
/// Panics when `position` is past the end of `points`.
pub fn listed_when_label(points: &[BackupPoint], position: usize) -> String {
    listed_when_label_at(points, position, &Local)
}

/// [`listed_when_label`] in the time zone `tz`.
fn listed_when_label_at<Tz: TimeZone>(points: &[BackupPoint], position: usize, tz: &Tz) -> String
where
    Tz::Offset: fmt::Display,
{
    let point = &points[position];
    // Time zones are whole minutes apart from UTC, so the minute is the same in each.
    let minute = |point: &BackupPoint| point.created_at.timestamp().div_euclid(60);
    let neighbours = [position.checked_sub(1), position.checked_add(1)];
    let shares_its_minute = neighbours
        .into_iter()
        .flatten()
        .filter_map(|position| points.get(position))
        .any(|other| minute(other) == minute(point));
    if shares_its_minute {
        let created = point.created_at.with_timezone(tz);
        created.format("%Y-%m-%d %H:%M:%S").to_string()
    } else {
        point.when_label_at(tz)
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
    Ok(newest_first(&index, current.as_deref()))
}

/// [`backup_points`] of `index`, newest first, the order the desktop app lists them in.
pub(crate) fn newest_first(index: &BackupIndex, current: Option<&str>) -> Vec<BackupPoint> {
    let mut points = backup_points(index, current);
    points.sort_by_key(|point| std::cmp::Reverse(point.created_at));
    points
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
        listed_when_label_at,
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
            .map(|point| (point.kind_label(), point.key_status_label()))
            .collect();
        assert_eq!(
            shown,
            [
                ("Changes", "Not encrypted".to_owned()),
                ("Full", "Not encrypted".to_owned()),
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
        assert!(points[0].encrypted);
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
            unusable: Vec::new(),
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
                ("old".to_owned(), "Earlier passkey".to_owned()),
                (
                    "archived".to_owned(),
                    "Earlier passkey (99887766)".to_owned()
                ),
                (
                    "archived-diff".to_owned(),
                    "Earlier passkey (99887766)".to_owned()
                ),
                ("now".to_owned(), "Current passkey".to_owned()),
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
            unusable: Vec::new(),
            entries: vec![plain, encrypted],
        };

        let shown: Vec<_> = backup_points(&index, Some("1a2b3c4d"))
            .into_iter()
            .map(|point| (point.id.clone(), point.key_status_label()))
            .collect();

        assert_eq!(
            shown,
            [
                ("plain-diff".to_owned(), "Not encrypted".to_owned()),
                (
                    "encrypted-diff".to_owned(),
                    "Full backup missing".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_point_shows_its_local_time_age_and_stored_size() {
        let index = BackupIndex {
            version: 3,
            unusable: Vec::new(),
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

        assert_eq!(point.when_label_at(&now.timezone()), "2026-11-30 11:05");
        assert_eq!(point.age_label_at(&now).as_deref(), Some("3h"));
        let weeks_later = now + chrono::Duration::days(20);
        assert_eq!(
            point.age_label_at(&weeks_later),
            None,
            "the date is not said twice"
        );
        assert_eq!(point.storage_label(), "Stored in full, 1.5 KB");
    }

    #[test]
    fn points_taken_in_the_same_minute_are_told_apart_by_their_seconds() {
        let base = |id, taken| entry(id, BackupType::Base, None, taken, None);
        let index = BackupIndex {
            version: 3,
            unusable: Vec::new(),
            entries: vec![
                base("second", "2026-11-30T09:05:42Z"),
                base("first", "2026-11-30T09:05:07Z"),
                base("alone", "2026-11-30T09:04:59Z"),
            ],
        };
        let points = backup_points(&index, None);
        let utc = FixedOffset::east_opt(0).expect("a real offset");

        let labels: Vec<_> = (0..points.len())
            .map(|position| listed_when_label_at(&points, position, &utc))
            .collect();

        assert_eq!(
            labels,
            [
                "2026-11-30 09:05:42",
                "2026-11-30 09:05:07",
                "2026-11-30 09:04"
            ]
        );
    }
}
