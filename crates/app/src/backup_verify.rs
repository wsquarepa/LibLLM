//! Verify and "Check with its passkey…" of Settings › Data & security.
//!
//! Both open the backup index for writing, as listing the points does, and read every point
//! they check, so the caller holds the writer lock and runs each as a data operation (see
//! [`crate::data_operation`]). They run one point at a time and stop before the next point
//! once cancelled, reporting through an [`OperationProgress`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use adamantine_backup::BackupError;
use adamantine_backup::crypto::{compute_kek_fingerprint, resolve_backup_key};
use adamantine_backup::index::{BackupEntry, BackupIndex, chain_root, open_index};
use adamantine_backup::restore::ChainReplayer;
use adamantine_backup::verify::{
    VerifyError, check_point_file, check_point_replay, key_opens_chain,
};
use adamantine_core::crypto::CryptoError;
use adamantine_core::text::error_chain;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::backup_points::{BackupPoint, backup_point};
use crate::data_dir::{DataDirError, read_salt};
use crate::operation_progress::OperationProgress;
use adamantine_core::crypto::{KeySet, derive_key_set};

/// What a Full check says of an archived chain it leaves out.
const NOT_REPLAYED: &str = "not checked in full, which needs the passkey it was made with";

/// How much Verify checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyScope {
    /// That every point's file exists and matches its recorded hash.
    Files,
    /// The files, and that every chain not archived replays to each point's recorded content
    /// hash.
    Full,
}

/// One problem a check found.
#[derive(Debug, Error)]
pub enum VerifyProblem {
    /// A point's file, or the replay of its chain, is wrong.
    #[error(transparent)]
    Point(#[from] VerifyError),
    /// The index does not have the base a point needs.
    #[error(transparent)]
    Chain(#[from] BackupError),
}

/// What a check found.
#[derive(Debug)]
pub struct VerifyReport {
    /// How many backup points were checked.
    pub checked: usize,
    /// How many backup points the check was for.
    pub total: usize,
    /// Every problem found.
    pub errors: Vec<VerifyProblem>,
    /// The base point of every archived chain a Full check left out.
    pub not_replayed: Vec<BackupPoint>,
    /// Whether the check was cancelled before it checked every point.
    pub cancelled: bool,
}

impl VerifyReport {
    /// One sentence on how many points were checked and how many errors were found:
    /// "Checked 2 backup points. Found 1 error.", or "Cancelled after checking 1 of 3 backup
    /// points. No errors found."
    pub fn summary(&self) -> String {
        let checked = if self.cancelled {
            format!(
                "Cancelled after checking {} of {} backup {}.",
                self.checked,
                self.total,
                points(self.total)
            )
        } else {
            format!("Checked {} backup {}.", self.checked, points(self.checked))
        };
        let found = match self.errors.len() {
            0 => "No errors found.".to_owned(),
            1 => "Found 1 error.".to_owned(),
            count => format!("Found {count} errors."),
        };
        format!("{checked} {found}")
    }

    /// The summary, then every archived chain left out ("Backup from 2026-11-30 11:05 · 3h,
    /// Earlier passkey (1a2b3c4d): not checked in full, which needs the passkey it was made
    /// with") and every error, one per line.
    pub fn details(&self) -> String {
        std::iter::once(self.summary())
            .chain(self.not_replayed.iter().map(|root| {
                format!(
                    "Backup from {}, {}: {NOT_REPLAYED}",
                    root.when_label(),
                    root.key_status_label()
                )
            }))
            .chain(self.errors.iter().map(|error| error_chain(error)))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn points(count: usize) -> &'static str {
    if count == 1 { "point" } else { "points" }
}

/// Why "Check with its passkey…" did not accept a passkey.
#[derive(Debug, Error)]
pub enum ChainPasskeyError {
    #[error("That passkey does not open this backup.")]
    WrongPasskey,
    #[error("The backup point {id} is no longer in the backup index.")]
    UnknownPoint { id: String },
    #[error("The data directory's salt could not be read")]
    Salt(#[from] DataDirError),
    #[error("The key could not be derived from the passkey")]
    KeyDerivation(#[from] CryptoError),
    #[error(transparent)]
    Index(#[from] BackupError),
}

/// Checks every backup point of `data_dir` as `scope` asks, with `keys` for an encrypted
/// directory and `None` for a plaintext one. A Full check leaves out archived chains, listing
/// each in [`VerifyReport::not_replayed`], and asks for no passkey. Errors with the
/// [`BackupError`] of opening the index; what the check finds is in the report.
pub fn verify_backups(
    data_dir: &Path,
    keys: Option<&KeySet>,
    scope: VerifyScope,
    progress: &OperationProgress,
) -> Result<VerifyReport, BackupError> {
    let index = open_backup_index(data_dir, keys)?;
    let kek = resolve_backup_key(keys);
    let current = kek.map(compute_kek_fingerprint);
    let archived = |entry: &BackupEntry| {
        backup_point(&index, entry, current.as_deref())
            .key_status
            .is_archived()
    };
    let points: Vec<&BackupEntry> = index.entries.iter().collect();
    let mut report = check_points(&backups_dir(data_dir), &index, &points, progress, |entry| {
        (scope == VerifyScope::Full && !archived(entry)).then_some(kek)
    });
    if scope == VerifyScope::Full {
        report.not_replayed = index
            .entries
            .iter()
            .filter(|entry| std::ptr::eq(chain_root(&index, entry), *entry) && archived(entry))
            .map(|root| backup_point(&index, root, current.as_deref()))
            .collect();
    }
    Ok(report)
}

/// Derives the key set of `passkey` with `data_dir`'s salt and accepts it only if it opens the
/// chain of the backup point `point_id`, judged as [`key_opens_chain`] does. `keys` are the
/// directory's current keys, which open the index. Slow by design (Argon2): call it off the UI
/// thread. Errors with [`ChainPasskeyError::WrongPasskey`] for a passkey that does not open the
/// chain.
pub fn archived_chain_keys(
    data_dir: &Path,
    keys: Option<&KeySet>,
    point_id: &str,
    passkey: Zeroizing<String>,
) -> Result<KeySet, ChainPasskeyError> {
    let salt = read_salt(data_dir)?;
    let archived = derive_key_set(passkey, &salt)?;
    let index = open_backup_index(data_dir, keys)?;
    let point = index
        .find_entry(point_id)
        .ok_or_else(|| ChainPasskeyError::UnknownPoint {
            id: point_id.to_owned(),
        })?;
    if key_opens_chain(
        &backups_dir(data_dir),
        chain_root(&index, point),
        archived.backup_key(),
    ) {
        Ok(archived)
    } else {
        Err(ChainPasskeyError::WrongPasskey)
    }
}

/// Checks the files of the chain of the backup point `point_id` and replays it under
/// `archived`, the keys from [`archived_chain_keys`]. `keys` are the directory's current keys,
/// which open the index. Errors with the [`BackupError`] of opening the index, or
/// [`BackupError::UnknownPoint`] when the point is gone.
pub fn check_archived_chain(
    data_dir: &Path,
    keys: Option<&KeySet>,
    point_id: &str,
    archived: &KeySet,
    progress: &OperationProgress,
) -> Result<VerifyReport, BackupError> {
    let index = open_backup_index(data_dir, keys)?;
    let point = index
        .find_entry(point_id)
        .ok_or_else(|| BackupError::UnknownPoint {
            id: point_id.to_owned(),
        })?;
    let root = chain_root(&index, point);
    let chain: Vec<&BackupEntry> = index
        .entries
        .iter()
        .filter(|entry| std::ptr::eq(chain_root(&index, entry), root))
        .collect();
    let kek = Some(archived.backup_key());
    Ok(check_points(
        &backups_dir(data_dir),
        &index,
        &chain,
        progress,
        |_| Some(kek),
    ))
}

fn backups_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

fn open_backup_index(data_dir: &Path, keys: Option<&KeySet>) -> Result<BackupIndex, BackupError> {
    open_index(&backups_dir(data_dir).join("index.json"), keys)
}

/// Checks `points` of `index` in order: each file, then, when `replay` gives a key for the
/// point (`Some(None)` for an unencrypted chain), the point. One that needs a file already found
/// damaged is not replayed, because that file's error says why. Stops before the
/// next point once `progress` is cancelled, the first included, so a point that has begun is
/// always finished.
fn check_points<'k>(
    backups_dir: &Path,
    index: &BackupIndex,
    points: &[&BackupEntry],
    progress: &OperationProgress,
    replay: impl Fn(&BackupEntry) -> Option<Option<&'k [u8; 32]>>,
) -> VerifyReport {
    let total = points.len();
    let mut report = VerifyReport {
        checked: 0,
        total,
        errors: Vec::new(),
        not_replayed: Vec::new(),
        cancelled: false,
    };
    let mut damaged: HashSet<&str> = HashSet::new();
    let mut replayer = ChainReplayer::new(backups_dir);
    progress.report(0, total);
    for entry in points {
        if progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
        if let Err(problem) = check_point_file(backups_dir, entry) {
            damaged.insert(&entry.id);
            report.errors.push(problem.into());
        }
        if let Some(kek) = replay(entry) {
            match index.point(&entry.id) {
                Err(error) => report.errors.push(error.into()),
                Ok(point)
                    if point
                        .entries()
                        .any(|needed| damaged.contains(needed.id.as_str())) => {}
                Ok(point) => {
                    if let Err(problem) = check_point_replay(&mut replayer, point, kek) {
                        report.errors.push(problem.into());
                    }
                }
            }
        }
        report.checked += 1;
        progress.report(report.checked, total);
    }
    report
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use adamantine_backup::index::{load_index, save_index};
    use adamantine_core::config::BackupConfig;
    use zeroize::Zeroizing;

    use adamantine_backup::verify::VerifyError;

    use super::{
        ChainPasskeyError, VerifyProblem, VerifyScope, archived_chain_keys, check_archived_chain,
        verify_backups,
    };
    use crate::backup_points::KeyStatus;
    use crate::backup_points::back_up_now;
    use crate::data_dir::{read_salt, set_up_passkey, set_up_plaintext};
    use crate::operation_progress::{OperationProgress, Progress};
    use adamantine_core::crypto::{KeySet, derive_key_set};

    const AUTOMATIC_BACKUPS_OFF: BackupConfig = BackupConfig {
        enabled: false,
        keep_all_days: 7,
        keep_daily_days: 30,
        keep_weekly_days: 90,
        rebase_threshold_percent: 50,
        rebase_hard_ceiling: 10,
    };
    const ARCHIVED_PASSKEY: &str = "the passkey before this one";

    fn plaintext_points(count: usize) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        set_up_plaintext(dir.path()).expect("plaintext database is created");
        for _ in 0..count {
            back_up_now(dir.path(), None, &AUTOMATIC_BACKUPS_OFF).expect("a point is taken");
        }
        dir
    }

    /// An encrypted directory with one point under its passkey and an archived chain of two
    /// points under [`ARCHIVED_PASSKEY`], made with the directory's salt as a passkey change
    /// leaves it. Returns the current keys and the id of the archived chain's diff.
    fn current_and_archived_chain(dir: &Path) -> (KeySet, String) {
        let (_database, keys) = set_up_passkey(dir, Zeroizing::new("current".to_owned()))
            .expect("encrypted database is created");
        back_up_now(dir, Some(&keys), &AUTOMATIC_BACKUPS_OFF).expect("a current point");

        let earlier = tempfile::tempdir().expect("temp dir");
        let salt = read_salt(dir).expect("the salt reads");
        let archived = derive_key_set(Zeroizing::new(ARCHIVED_PASSKEY.to_owned()), &salt)
            .expect("the archived keys derive");
        let connection =
            rusqlite::Connection::open(earlier.path().join("data.db")).expect("database opens");
        connection
            .execute_batch(&archived.db_key().key_pragma())
            .expect("keyed");
        connection
            .execute_batch("CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('archived');")
            .expect("written");
        back_up_now(earlier.path(), Some(&archived), &AUTOMATIC_BACKUPS_OFF).expect("a base");
        connection
            .execute_batch("INSERT INTO t VALUES ('more');")
            .expect("written");
        drop(connection);
        back_up_now(earlier.path(), Some(&archived), &AUTOMATIC_BACKUPS_OFF).expect("a diff");

        let backups = dir.join("backups");
        let earlier_index =
            load_index(&earlier.path().join("backups/index.json")).expect("index reads");
        for entry in &earlier_index.entries {
            std::fs::copy(
                earlier.path().join("backups").join(&entry.filename),
                backups.join(&entry.filename),
            )
            .expect("the file is copied");
        }
        let mut index = load_index(&backups.join("index.json")).expect("index reads");
        // Ahead of the current point, so the next backup keeps extending the current chain.
        index
            .entries
            .splice(0..0, earlier_index.entries.iter().cloned());
        save_index(&backups.join("index.json"), &index).expect("index saved");
        (keys, earlier_index.entries[1].id.clone())
    }

    #[test]
    fn verify_checks_every_point_and_reports_progress() {
        let dir = plaintext_points(2);
        let progress = OperationProgress::default();

        let report =
            verify_backups(dir.path(), None, VerifyScope::Files, &progress).expect("verified");

        assert_eq!((report.checked, report.total), (2, 2));
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(!report.cancelled);
        assert_eq!(progress.progress(), Progress { done: 2, total: 2 });
        assert_eq!(
            report.summary(),
            "Checked 2 backup points. No errors found."
        );
    }

    #[test]
    fn verify_lists_a_damaged_point() {
        let dir = plaintext_points(2);
        let index = load_index(&dir.path().join("backups/index.json")).expect("index reads");
        std::fs::write(
            dir.path().join("backups").join(&index.entries[1].filename),
            b"damaged",
        )
        .expect("damaged");

        let report = verify_backups(
            dir.path(),
            None,
            VerifyScope::Files,
            &OperationProgress::default(),
        )
        .expect("verified");

        assert_eq!(report.checked, 2);
        assert!(
            matches!(
                report.errors.as_slice(),
                [VerifyProblem::Point(VerifyError::FileHashMismatch { id, .. })]
                    if *id == index.entries[1].id
            ),
            "{:?}",
            report.errors
        );
        assert_eq!(report.summary(), "Checked 2 backup points. Found 1 error.");
    }

    #[test]
    fn a_full_check_replays_current_chains_and_reports_archived_ones_as_not_replayed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (keys, _) = current_and_archived_chain(dir.path());
        // A damaged replay would show only in a full check: the current point's content hash
        // is wrong while its file is intact.
        let index_path = dir.path().join("backups/index.json");
        let mut index = load_index(&index_path).expect("index reads");
        index.entries[2].plaintext_hash = "0".repeat(64);
        save_index(&index_path, &index).expect("index saved");

        let files = verify_backups(
            dir.path(),
            Some(&keys),
            VerifyScope::Files,
            &OperationProgress::default(),
        )
        .expect("verified");
        let full = verify_backups(
            dir.path(),
            Some(&keys),
            VerifyScope::Full,
            &OperationProgress::default(),
        )
        .expect("verified");

        assert_eq!(files.checked, 3);
        assert!(files.errors.is_empty(), "{:?}", files.errors);
        assert!(files.not_replayed.is_empty());
        assert_eq!(full.checked, 3);
        assert!(
            matches!(
                full.errors.as_slice(),
                [VerifyProblem::Point(VerifyError::PlaintextHashMismatch { id, .. })]
                    if *id == index.entries[2].id
            ),
            "{:?}",
            full.errors
        );
        assert!(
            matches!(
                full.not_replayed.as_slice(),
                [root] if root.id == index.entries[0].id
                    && matches!(root.key_status, KeyStatus::Archived(_))
            ),
            "{:?}",
            full.not_replayed
        );
        let archived_line = full.details().lines().nth(1).map(str::to_owned);
        assert!(
            archived_line.as_deref().is_some_and(
                |line| line.starts_with("Backup from ") && line.ends_with(super::NOT_REPLAYED)
            ),
            "{archived_line:?}"
        );
    }

    #[test]
    fn a_wrong_passkey_does_not_open_an_archived_chain() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (keys, diff) = current_and_archived_chain(dir.path());

        let refused = archived_chain_keys(
            dir.path(),
            Some(&keys),
            &diff,
            Zeroizing::new("not it".to_owned()),
        );

        assert!(matches!(refused, Err(ChainPasskeyError::WrongPasskey)));
    }

    #[test]
    fn the_archived_passkey_replays_only_its_chain() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (keys, diff) = current_and_archived_chain(dir.path());
        let archived = archived_chain_keys(
            dir.path(),
            Some(&keys),
            &diff,
            Zeroizing::new(ARCHIVED_PASSKEY.to_owned()),
        )
        .expect("the passkey opens the chain");

        let report = check_archived_chain(
            dir.path(),
            Some(&keys),
            &diff,
            &archived,
            &OperationProgress::default(),
        )
        .expect("checked");

        assert_eq!((report.checked, report.total), (2, 2));
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(report.not_replayed.is_empty());
    }

    #[test]
    fn a_verify_cancelled_before_it_begins_checks_no_point_and_says_so() {
        let dir = plaintext_points(3);
        let progress = OperationProgress::default();
        progress.cancel();

        let report =
            verify_backups(dir.path(), None, VerifyScope::Full, &progress).expect("verified");

        assert!(report.cancelled);
        assert_eq!((report.checked, report.total), (0, 3));
        assert_eq!(progress.progress(), Progress { done: 0, total: 3 });
        assert_eq!(
            report.summary(),
            "Cancelled after checking 0 of 3 backup points. No errors found."
        );
    }
}
