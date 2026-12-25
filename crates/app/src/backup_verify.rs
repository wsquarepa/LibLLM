//! Verify and "Check with its passkey…" of Settings › Data & security.
//!
//! Both open the backup index for writing, as listing the points does, and read every point
//! they check, so the caller holds the writer lock and runs each as a data operation (see
//! [`crate::data_operation`]). They run one point at a time and stop before the next point
//! once cancelled, reporting through an [`OperationProgress`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use adamantine_backup::BackupError;
use adamantine_backup::crypto::{compute_kek_fingerprint, resolve_backup_key};
use adamantine_backup::index::{BackupEntry, BackupIndex, BackupType, chain_root, open_index};
use adamantine_backup::restore::ChainReplayer;
use adamantine_backup::verify::{
    VerifyError, check_point_file, check_point_replay, key_opens_chain, points_lost_with,
};
use adamantine_core::crypto::CryptoError;
use adamantine_core::text::error_chain;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::backup_points::{BackupPoint, backup_point, listed_when_label, newest_first};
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

/// A problem a check found, and the backup point it is about.
#[derive(Debug)]
pub struct VerifyFinding {
    /// When the point was taken, as the backup point list shows it.
    pub taken: String,
    /// The name of the point's file.
    pub filename: String,
    /// What is wrong, with the hashes that the report may leave out.
    pub problem: VerifyProblem,
    /// The points lost with this one's file, as [`points_lost_with`] says them.
    also_lost: String,
}

impl VerifyFinding {
    /// `The backup point from 2026-12-24 19:23 is damaged: <file>`: what the finding means for
    /// the point, with how many later points need its file when that is what is lost. A point that
    /// cannot be restored names the remedy where it is Rebuild index or another passkey, and has
    /// the whole cause on a second line. A damaged one leaves out the hashes, which the log of
    /// [`Self::problem`] keeps.
    fn report_lines(&self) -> String {
        let line = |state: &str| {
            format!(
                "The backup point from {} {state}{}: {}",
                self.taken, self.also_lost, self.filename
            )
        };
        let unrestorable = match &self.problem {
            VerifyProblem::Point(
                VerifyError::FileHashMismatch { .. } | VerifyError::PlaintextHashMismatch { .. },
            ) => return line("is damaged"),
            VerifyProblem::Point(VerifyError::MissingFile { .. }) => {
                return line("is missing its file");
            }
            // The point is in the index, so this is about the base it needs.
            VerifyProblem::Chain(_) => "cannot be restored unless Rebuild index repairs it",
            VerifyProblem::Point(VerifyError::Passkey(_)) => {
                "cannot be restored without the passkey it was made with"
            }
            VerifyProblem::Point(VerifyError::HashFile { .. } | VerifyError::Replay { .. }) => {
                "cannot be restored"
            }
        };
        format!("{}\n  {}", line(unrestorable), error_chain(&self.problem))
    }
}

/// A chain that only an earlier passkey opens.
#[derive(Debug)]
pub struct ArchivedChain {
    /// Its full backup.
    pub root: BackupPoint,
    /// When that was taken, as the backup point list shows it.
    pub taken: String,
}

/// What a check found.
#[derive(Debug)]
pub struct VerifyReport {
    /// How many backup points were checked.
    pub checked: usize,
    /// How many backup points the check was for.
    pub total: usize,
    /// Every problem found.
    pub errors: Vec<VerifyFinding>,
    /// Every archived chain a Full check left out.
    pub not_replayed: Vec<ArchivedChain>,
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

    /// The summary, then every archived chain left out ("Backup from 2026-11-30 11:05,
    /// Earlier passkey (1a2b3c4d): not checked in full, which needs the passkey it was made
    /// with") and every error (`The backup point from 2026-11-30 11:05 is damaged: <file>`), one
    /// per line. The error of a point that cannot be restored has its cause on the line below,
    /// indented.
    pub fn details(&self) -> String {
        std::iter::once(self.summary())
            .chain(
                self.not_replayed
                    .iter()
                    .map(|ArchivedChain { root, taken }| {
                        format!(
                            "Backup from {taken}, {}: {NOT_REPLAYED}",
                            root.key_status_label()
                        )
                    }),
            )
            .chain(self.errors.iter().map(VerifyFinding::report_lines))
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
        let taken = TakenLabels::of(&index);
        report.not_replayed = index
            .entries
            .iter()
            .filter(|entry| std::ptr::eq(chain_root(&index, entry), *entry) && archived(entry))
            .map(|root| ArchivedChain {
                root: backup_point(&index, root, current.as_deref()),
                taken: taken.of_entry(root),
            })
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

/// When each point of one index was taken, as the backup point list shows it, by the point's id.
struct TakenLabels(HashMap<String, String>);

impl TakenLabels {
    fn of(index: &BackupIndex) -> Self {
        let listed = newest_first(index, None);
        let labels = listed
            .iter()
            .enumerate()
            .map(|(position, point)| (point.id.clone(), listed_when_label(&listed, position)));
        Self(labels.collect())
    }

    /// Panics when `entry` is not of the index these are of.
    fn of_entry(&self, entry: &BackupEntry) -> String {
        self.0[&entry.id].clone()
    }
}

/// `points` of `index` one chain after another, in the order of each chain's first point, with the
/// full backup of a chain before the points that need it. A damaged one is then known before those
/// points are checked, and [`ChainReplayer`], which keeps one, opens each once.
fn chain_by_chain<'a>(index: &'a BackupIndex, points: &[&'a BackupEntry]) -> Vec<&'a BackupEntry> {
    let root = |entry: &'a BackupEntry| chain_root(index, entry).id.as_str();
    let mut first_points: HashMap<&str, usize> = HashMap::new();
    for (position, entry) in points.iter().enumerate() {
        first_points.entry(root(entry)).or_insert(position);
    }
    let mut ordered = points.to_vec();
    ordered.sort_by_key(|entry| {
        let is_diff = entry.entry_type == BackupType::Diff;
        (first_points[root(entry)], is_diff)
    });
    ordered
}

/// Checks `points` of `index` in the order of [`chain_by_chain`]: each file, then, when `replay`
/// gives a key for the point (`Some(None)` for an unencrypted chain), the point. One that needs a
/// file found damaged is not replayed and has no error of its own, because that file's error counts
/// it. Stops before the next point once `progress` is cancelled, the first included, so a point
/// that has begun is always finished.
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
    let taken = TakenLabels::of(index);
    let finding = |entry: &BackupEntry, problem: VerifyProblem| VerifyFinding {
        taken: taken.of_entry(entry),
        filename: entry.filename.clone(),
        problem,
        also_lost: String::new(),
    };
    let mut damaged: HashSet<&str> = HashSet::new();
    let mut replayer = ChainReplayer::new(backups_dir);
    progress.report(0, total);
    for entry in chain_by_chain(index, points) {
        if progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
        if let Err(problem) = check_point_file(backups_dir, entry) {
            damaged.insert(&entry.id);
            report.errors.push(VerifyFinding {
                also_lost: points_lost_with(index, entry),
                ..finding(entry, problem.into())
            });
        }
        if let Some(kek) = replay(entry) {
            match index.point(&entry.id) {
                Err(error) => report.errors.push(finding(entry, error.into())),
                Ok(point)
                    if point
                        .entries()
                        .any(|needed| damaged.contains(needed.id.as_str())) => {}
                Ok(point) => {
                    if let Err(problem) = check_point_replay(&mut replayer, point, kek) {
                        report.errors.push(finding(entry, problem.into()));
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

    use adamantine_backup::index::{BackupEntry, BackupIndex, BackupType, load_index, save_index};
    use adamantine_core::config::BackupConfig;
    use zeroize::Zeroizing;

    use adamantine_backup::index::KeyStatus;
    use adamantine_backup::verify::VerifyError;

    use super::{
        ArchivedChain, ChainPasskeyError, VerifyFinding, VerifyProblem, VerifyScope,
        archived_chain_keys, chain_by_chain, check_archived_chain, verify_backups,
    };
    use crate::backup_points::{back_up_now, list_backup_points, listed_when_label};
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
    fn points_are_checked_one_chain_after_another_with_each_full_backup_first() {
        let dir = tempfile::tempdir().expect("temp dir");
        current_and_archived_chain(dir.path());
        let index = load_index(&dir.path().join("backups/index.json")).expect("index reads");
        let [archived_base, archived_diff, current_base] = index.entries.as_slice() else {
            panic!("two archived points and a current one: {:?}", index.entries);
        };

        let ordered = chain_by_chain(&index, &[archived_diff, current_base, archived_base]);

        let ids = |entries: &[&BackupEntry]| -> Vec<String> {
            entries.iter().map(|entry| entry.id.clone()).collect()
        };
        assert_eq!(
            ids(&ordered),
            ids(&[archived_base, archived_diff, current_base])
        );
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
        let [finding] = report.errors.as_slice() else {
            panic!("one finding: {:?}", report.errors);
        };
        assert!(
            matches!(
                &finding.problem,
                VerifyProblem::Point(VerifyError::FileHashMismatch { id, .. })
                    if *id == index.entries[1].id
            ),
            "{finding:?}"
        );
        assert_eq!(
            report.details(),
            format!(
                "Checked 2 backup points. Found 1 error.\n\
                 The backup point from {} is damaged: {}",
                listed_label(dir.path(), None, &index.entries[1].id),
                index.entries[1].filename
            )
        );
    }

    /// When the point `id` was taken, as the backup point list shows it.
    fn listed_label(dir: &Path, keys: Option<&KeySet>, id: &str) -> String {
        let listed = list_backup_points(dir, keys).expect("the points are listed");
        let position = listed
            .iter()
            .position(|point| point.id == id)
            .expect("the point is listed");
        listed_when_label(&listed, position)
    }

    #[test]
    fn a_missing_file_and_a_missing_base_are_named_by_date_and_file() {
        let dir = plaintext_points(2);
        let index_path = dir.path().join("backups/index.json");
        let mut index = load_index(&index_path).expect("index reads");
        std::fs::remove_file(dir.path().join("backups").join(&index.entries[0].filename))
            .expect("a file is removed");
        index.entries[1].entry_type = BackupType::Diff;
        index.entries[1].base_id = Some("gone".to_owned());
        save_index(&index_path, &index).expect("index saved");

        let report = verify_backups(
            dir.path(),
            None,
            VerifyScope::Full,
            &OperationProgress::default(),
        )
        .expect("verified");

        let line = |at: usize, state: &str| {
            format!(
                "The backup point from {} {state}: {}",
                listed_label(dir.path(), None, &index.entries[at].id),
                index.entries[at].filename
            )
        };
        let cause = format!(
            "  the full backup gone that {} needs is not in the backup index; rebuild the index",
            index.entries[1].id
        );
        let details = report.details();
        let lines: Vec<&str> = details.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                line(0, "is missing its file"),
                line(1, "cannot be restored unless Rebuild index repairs it"),
                cause
            ]
        );
    }

    /// Makes the points of `dir` after the first need it, as points of changes do, and gives the
    /// index with the first moved to `place`.
    fn dependent_points(dir: &Path, place: usize) -> BackupIndex {
        let path = dir.join("backups/index.json");
        let mut index = load_index(&path).expect("index reads");
        let base = index.entries.remove(0);
        for entry in &mut index.entries {
            entry.entry_type = BackupType::Diff;
            entry.base_id = Some(base.id.clone());
        }
        index.entries.insert(place, base);
        save_index(&path, &index).expect("index saved");
        index
    }

    #[test]
    fn a_lost_full_backup_says_how_many_points_need_it_as_one_error() {
        for scope in [VerifyScope::Files, VerifyScope::Full] {
            for (count, place, lost) in [
                (2, 0, ", and 1 later point that needs it cannot be restored"),
                (4, 0, ", and 3 later points that need it cannot be restored"),
                // The index need not list a full backup before the points that need it.
                (4, 3, ", and 3 later points that need it cannot be restored"),
            ] {
                let dir = plaintext_points(count);
                let index = dependent_points(dir.path(), place);
                let base = &index.entries[place];
                let file = dir.path().join("backups").join(&base.filename);
                let line = |state: &str| {
                    format!(
                        "Checked {count} backup points. Found 1 error.\n\
                         The backup point from {} {state}{lost}: {}",
                        listed_label(dir.path(), None, &base.id),
                        base.filename
                    )
                };
                let details = || {
                    let progress = OperationProgress::default();
                    verify_backups(dir.path(), None, scope, &progress)
                        .expect("verified")
                        .details()
                };

                std::fs::write(&file, b"damaged").expect("damaged");
                assert_eq!(details(), line("is damaged"), "{scope:?}");
                std::fs::remove_file(&file).expect("the file is removed");
                assert_eq!(details(), line("is missing its file"), "{scope:?}");
            }
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_keeps_its_cause_in_the_report() {
        let dir = plaintext_points(1);
        let index = load_index(&dir.path().join("backups/index.json")).expect("index reads");
        let file = dir.path().join("backups").join(&index.entries[0].filename);
        std::fs::remove_file(&file).expect("the file is removed");
        // A directory in its place exists and cannot be read.
        std::fs::create_dir(&file).expect("a directory takes its place");

        let report = verify_backups(
            dir.path(),
            None,
            VerifyScope::Files,
            &OperationProgress::default(),
        )
        .expect("verified");

        let details = report.details();
        let lines: Vec<&str> = details.lines().skip(1).collect();
        let [line, cause] = lines.as_slice() else {
            panic!("a line and its cause: {details}");
        };
        assert!(line.contains(" cannot be restored: "), "{line}");
        assert!(cause.contains("could not be read: "), "{cause}");
        assert!(cause.contains(&file.display().to_string()), "{cause}");
    }

    #[test]
    fn a_chain_of_another_passkey_is_said_to_need_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (keys, diff) = current_and_archived_chain(dir.path());

        let report = check_archived_chain(
            dir.path(),
            Some(&keys),
            &diff,
            &keys,
            &OperationProgress::default(),
        )
        .expect("checked");

        let details = report.details();
        let lines: Vec<&str> = details.lines().skip(1).collect();
        assert_eq!(lines.len(), 4, "{details}");
        for pair in lines.chunks(2) {
            assert!(
                pair[0].contains(" cannot be restored without the passkey it was made with: "),
                "{details}"
            );
            assert!(
                pair[1].starts_with("  the passkey given is not the one backup "),
                "{details}"
            );
        }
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
                [VerifyFinding {
                    problem: VerifyProblem::Point(VerifyError::PlaintextHashMismatch { id, .. }),
                    ..
                }] if *id == index.entries[2].id
            ),
            "{:?}",
            full.errors
        );
        assert!(
            matches!(
                full.not_replayed.as_slice(),
                [ArchivedChain { root, .. }] if root.id == index.entries[0].id
                    && matches!(root.key_status, KeyStatus::Archived(_))
            ),
            "{:?}",
            full.not_replayed
        );
        let details = full.details();
        let archived_line = details.lines().nth(1).expect("a line about the chain");
        let taken = listed_label(dir.path(), Some(&keys), &index.entries[0].id);
        assert!(
            archived_line.starts_with(&format!("Backup from {taken}, Earlier passkey"))
                && archived_line.ends_with(super::NOT_REPLAYED),
            "{archived_line}"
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
