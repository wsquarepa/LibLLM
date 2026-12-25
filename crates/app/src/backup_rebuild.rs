//! Rebuild index of Settings › Data & security.
//!
//! `admc recover rebuild-index` runs it too. The rebuild reconstructs the backup index from the
//! backup files on disk. It saves only an index it finished, copying the old one aside first; one
//! that may lose points (see [`RebuiltIndex::needs_confirming`]) is first handed back to be
//! confirmed. The caller holds the writer lock throughout, the confirmation included, so nothing
//! changes the index between the rebuild and its save. The desktop app runs it all as the Rebuild
//! index data operation (see [`crate::data_operation`]).

use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use adamantine_backup::BackupError;
use adamantine_backup::index::{BackupIndex, generate_backup_id, load_index, save_index};
use adamantine_backup::snapshot::{RebuiltFiles, SkippedFile, rebuild_index_stepwise};
use adamantine_core::crypto::{CryptoError, KeySet, write_atomic};
use adamantine_core::text::error_chain;
use thiserror::Error;

use crate::data_dir::SALT_FILE;
use crate::operation_progress::OperationProgress;

/// Why a rebuild could not run.
#[derive(Debug, Error)]
pub enum RebuildError {
    #[error("The backup index {path} could not be read to keep a copy of it")]
    ReadOldIndex { path: PathBuf, source: io::Error },
    #[error("The backup index could not be copied aside to {path}")]
    CopyAside { path: PathBuf, source: CryptoError },
    /// The rebuild would lose points, but only because encrypted backups cannot be opened without
    /// the `.salt` that is missing.
    #[error(
        "{salt} is missing, and no encrypted backup opens without it, so the backup index was not \
         replaced. If that file is lost for good, so are the encrypted backups: move them out of \
         {backups}, then rebuild the index again. Otherwise put {salt} back from a copy of the \
         data directory, then try again"
    )]
    SaltMissing { salt: PathBuf, backups: PathBuf },
    #[error(transparent)]
    Backup(#[from] BackupError),
}

/// How a rebuild ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebuildEnd {
    /// The rebuilt index, of this many points, replaced the old one.
    Saved { points: usize },
    /// The rebuilt index needed confirming and was not saved. `previous` is how many points the
    /// old one held, when it could be read.
    KeptOld {
        points: usize,
        previous: Option<usize>,
    },
    /// The rebuild was cancelled before it finished, so nothing was saved.
    Cancelled,
}

/// What a rebuild did.
#[derive(Debug)]
pub struct RebuildReport {
    pub end: RebuildEnd,
    /// Every backup file the rebuild could not use.
    pub warnings: Vec<SkippedFile>,
    /// Where the old index was copied, when there was one.
    pub copy: Option<PathBuf>,
    /// Why the old index could not be read, so its points were not counted.
    pub unreadable: Option<BackupError>,
}

impl RebuildReport {
    /// One sentence on how the rebuild ended: "Rebuilt the index with 3 backup points. 1 file
    /// could not be used.", "Kept the old index of 3 backup points; the rebuild found 1." or
    /// "The index rebuild was cancelled. The index was not changed."
    pub fn summary(&self) -> String {
        match self.end {
            RebuildEnd::Saved { points } => {
                let rebuilt = format!("Rebuilt the index with {}.", backup_points(points));
                match self.warnings.len() {
                    0 => rebuilt,
                    1 => format!("{rebuilt} 1 file could not be used."),
                    count => format!("{rebuilt} {count} files could not be used."),
                }
            }
            RebuildEnd::KeptOld { points, previous } => format!(
                "Kept the old index{}; the rebuild found {points}.",
                previous
                    .map(|previous| format!(" of {}", backup_points(previous)))
                    .unwrap_or_default()
            ),
            RebuildEnd::Cancelled => {
                "The index rebuild was cancelled. The index was not changed.".to_owned()
            }
        }
    }

    /// The summary, then where the old index was copied, why it could not be read, and every
    /// file that could not be used as [`SkippedFile::listed`] names it, one per line.
    pub fn details(&self) -> String {
        std::iter::once(self.summary())
            .chain(
                self.copy
                    .iter()
                    .map(|copy| format!("The old index was copied to {}.", copy.display())),
            )
            .chain(self.unreadable.iter().map(|why| {
                format!(
                    "The old index could not be read, so its points were not counted: {}",
                    error_chain(why)
                )
            }))
            .chain(self.warnings.iter().map(SkippedFile::listed))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn backup_points(count: usize) -> String {
    if count == 1 {
        "1 backup point".to_owned()
    } else {
        format!("{count} backup points")
    }
}

/// A rebuilt index that has not been saved.
#[derive(Debug)]
pub struct RebuiltIndex {
    index: BackupIndex,
    index_path: PathBuf,
    warnings: Vec<SkippedFile>,
    /// The old index, when there was one. A passkey change that was pending is settled in it, so
    /// that a copy of it can be put back.
    old: Option<Vec<u8>>,
    /// How many points the old index held, or why it could not be read.
    previous: Result<usize, BackupError>,
}

impl RebuiltIndex {
    /// How many backup points the rebuild found.
    pub fn points(&self) -> usize {
        self.index.entries.len()
    }

    /// How many backup points the old index held, when it could be read.
    pub fn previous_points(&self) -> Option<usize> {
        self.previous.as_ref().ok().copied()
    }

    /// Whether saving it may lose points, so that it needs to be confirmed first: the rebuild
    /// found fewer than the old index held, or it could use none of the backup files, where an
    /// old index that cannot be read may have held some. Without such a save a directory whose
    /// index cannot be read and whose backup files are all damaged could never take a backup again.
    pub fn needs_confirming(&self) -> bool {
        self.loses_known_points() || (self.points() == 0 && !self.warnings.is_empty())
    }

    /// Whether the rebuild found fewer points than the old index is known to have held.
    pub fn loses_known_points(&self) -> bool {
        self.previous_points()
            .is_some_and(|previous| self.points() < previous)
    }

    /// Why the old index could not be read, when it could not.
    pub fn unreadable(&self) -> Option<&BackupError> {
        self.previous.as_ref().err()
    }

    /// Every backup file the rebuild could not use.
    pub fn warnings(&self) -> &[SkippedFile] {
        &self.warnings
    }

    /// Copies the old index aside to a file beside it, named with the time, and returns where that
    /// is, or `None` when there was no index. No rebuild replaces the copy another took, which may
    /// hold the only keys of old chains. Errors with [`RebuildError::CopyAside`].
    pub fn copy_old(&self) -> Result<Option<PathBuf>, RebuildError> {
        let Some(bytes) = &self.old else {
            return Ok(None);
        };
        let path = free_copy_path(&self.index_path);
        match write_atomic(&path, bytes) {
            Ok(()) => Ok(Some(path)),
            Err(source) => Err(RebuildError::CopyAside { path, source }),
        }
    }

    /// Copies the old index aside as [`Self::copy_old`] does, then saves the rebuilt index in its
    /// place. Errors as the copy does, or with the [`BackupError`] of writing the index; either
    /// leaves the old index in place.
    pub fn save(self) -> Result<RebuildReport, RebuildError> {
        let copy = self.copy_old()?;
        save_index(&self.index_path, &self.index)?;
        let end = RebuildEnd::Saved {
            points: self.points(),
        };
        Ok(self.report(end, copy))
    }

    /// Drops the rebuilt index and keeps the old one.
    pub fn keep_old(self) -> RebuildReport {
        let end = RebuildEnd::KeptOld {
            points: self.points(),
            previous: self.previous_points(),
        };
        self.report(end, None)
    }

    fn report(self, end: RebuildEnd, copy: Option<PathBuf>) -> RebuildReport {
        RebuildReport {
            end,
            warnings: self.warnings,
            copy,
            unreadable: self.previous.err(),
        }
    }
}

/// Where the next copy of `index_path` goes. Two rebuilds in one millisecond would get the same
/// name, so it waits for one that is free, which stays free under the writer lock.
fn free_copy_path(index_path: &Path) -> PathBuf {
    loop {
        let path = index_path.with_file_name(format!("index.json.{}.bak", generate_backup_id()));
        if !path.exists() {
            return path;
        }
    }
}

/// What [`rebuild_backup_index`] produced.
#[derive(Debug)]
pub enum Rebuild {
    /// The rebuild finished; the index is ready to be saved.
    Ready(RebuiltIndex),
    /// The rebuild was cancelled; nothing was saved.
    Cancelled(RebuildReport),
}

/// Reconstructs the backup index of `data_dir` from the backup files, with `keys` for an encrypted
/// directory and `None` for a plaintext one, reporting each file through `progress`. Stops between
/// files once `progress` is cancelled, and also when it is cancelled after the last file, so
/// nothing is saved after a cancel. Saves neither the rebuilt index nor the copy of the old one,
/// which is left to [`RebuiltIndex::save`]. It writes only to settle an interrupted passkey change
/// first.
///
/// An old index that cannot be parsed, the case a rebuild is for, is still copied aside when
/// the rebuild saves; its points are then not counted. Errors with [`RebuildError`] when the old
/// index cannot be read, the backup files cannot be listed, or the rebuild would need confirming
/// while encrypted backups are out of reach for want of the `.salt`.
pub fn rebuild_backup_index(
    data_dir: &Path,
    keys: Option<&KeySet>,
    progress: &OperationProgress,
) -> Result<Rebuild, RebuildError> {
    let backups_dir = data_dir.join("backups");
    let index_path = backups_dir.join("index.json");
    let rebuilt = rebuild_index_stepwise(&backups_dir, keys, |done, total| {
        progress.report(done, total);
        if progress.is_cancelled() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    let old = read_old_index(&index_path)?;
    let previous = load_index(&index_path)
        .map(|index| index.entries.len())
        .inspect_err(|error| {
            tracing::warn!(error = %error_chain(&error), "app.rebuild_index.old_index_unreadable");
        });
    let RebuiltFiles {
        index,
        warnings,
        salt_missing,
    } = match rebuilt {
        ControlFlow::Continue(files) => files,
        ControlFlow::Break(()) => {
            return Ok(Rebuild::Cancelled(RebuildReport {
                end: RebuildEnd::Cancelled,
                warnings: Vec::new(),
                copy: None,
                unreadable: previous.err(),
            }));
        }
    };
    let rebuilt = RebuiltIndex {
        index,
        index_path,
        warnings,
        old,
        previous,
    };
    if salt_missing && rebuilt.needs_confirming() {
        return Err(RebuildError::SaltMissing {
            salt: data_dir.join(SALT_FILE),
            backups: backups_dir,
        });
    }
    Ok(Rebuild::Ready(rebuilt))
}

/// The bytes of `index_path`, or `None` when there is no index.
fn read_old_index(index_path: &Path) -> Result<Option<Vec<u8>>, RebuildError> {
    match std::fs::read(index_path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(RebuildError::ReadOldIndex {
            path: index_path.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use adamantine_backup::crypto::compute_kek_fingerprint;
    use adamantine_backup::format::decode_base_blob;
    use adamantine_backup::index::{FingerprintField, load_index};
    use adamantine_backup::rekey::prepare_rekey;
    use adamantine_core::config::BackupConfig;
    use adamantine_core::crypto::derive_key_set;
    use zeroize::Zeroizing;

    use super::{Rebuild, RebuildEnd, rebuild_backup_index};
    use crate::backup_points::back_up_now;
    use crate::data_dir::{read_salt, set_up_passkey, set_up_plaintext};
    use crate::operation_progress::{OperationProgress, Progress};

    const AUTOMATIC_BACKUPS_OFF: BackupConfig = BackupConfig {
        enabled: false,
        keep_all_days: 7,
        keep_daily_days: 30,
        keep_weekly_days: 90,
        rebase_threshold_percent: 50,
        rebase_hard_ceiling: 10,
    };

    fn plaintext_points(count: usize) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        set_up_plaintext(dir.path()).expect("plaintext database is created");
        for _ in 0..count {
            back_up_now(dir.path(), None, &AUTOMATIC_BACKUPS_OFF).expect("a point is taken");
        }
        dir
    }

    fn index_bytes(dir: &Path) -> Vec<u8> {
        std::fs::read(dir.join("backups/index.json")).expect("the index reads")
    }

    fn rebuilt(dir: &Path, progress: &OperationProgress) -> super::RebuiltIndex {
        match rebuild_backup_index(dir, None, progress).expect("the rebuild runs") {
            Rebuild::Ready(rebuilt) => rebuilt,
            Rebuild::Cancelled(report) => panic!("not cancelled: {report:?}"),
        }
    }

    #[test]
    fn a_rebuild_copies_the_old_index_aside_and_saves_what_it_found() {
        let dir = plaintext_points(2);
        let old = index_bytes(dir.path());
        let progress = OperationProgress::default();

        let rebuilt = rebuilt(dir.path(), &progress);
        assert_eq!(progress.progress(), Progress { done: 2, total: 2 });
        assert_eq!((rebuilt.points(), rebuilt.previous_points()), (2, Some(2)));
        assert!(!rebuilt.needs_confirming());
        let report = rebuilt.save().expect("saved");

        assert_eq!(report.end, RebuildEnd::Saved { points: 2 });
        let copy = report.copy.clone().expect("there was an index");
        assert_eq!(std::fs::read(&copy).expect("the copy reads"), old);
        assert_eq!(
            load_index(&dir.path().join("backups/index.json"))
                .expect("the index reads")
                .entries
                .len(),
            2
        );
        assert_eq!(
            report.details(),
            format!(
                "Rebuilt the index with 2 backup points.\nThe old index was copied to {}.",
                copy.display()
            )
        );
    }

    #[test]
    fn the_copy_of_the_old_index_has_an_interrupted_passkey_change_settled_in_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut opened, old_keys) = set_up_passkey(dir.path(), Zeroizing::new("old".to_owned()))
            .expect("encrypted database is created");
        back_up_now(dir.path(), Some(&old_keys), &AUTOMATIC_BACKUPS_OFF).expect("a point is taken");
        let salt = read_salt(dir.path()).expect("the salt reads");
        let new_keys =
            derive_key_set(Zeroizing::new("new".to_owned()), &salt).expect("the keys derive");
        prepare_rekey(dir.path(), &old_keys, &new_keys).expect("the headers are re-wrapped");
        opened
            .database
            .rekey(old_keys.db_key(), new_keys.db_key())
            .expect("the database is rekeyed");

        let Rebuild::Ready(rebuilt) =
            rebuild_backup_index(dir.path(), Some(&new_keys), &OperationProgress::default())
                .expect("the rebuild runs")
        else {
            panic!("nothing cancelled the rebuild");
        };
        let copy = rebuilt
            .copy_old()
            .expect("copied")
            .expect("there was an index");

        let copied = load_index(&copy).expect("the copy reads");
        assert_eq!(
            copied.entries[0].kek_fingerprint,
            Some(FingerprintField::Known(compute_kek_fingerprint(
                new_keys.backup_key()
            )))
        );
    }

    #[test]
    fn a_confirmed_rebuild_that_can_use_no_file_lets_backups_go_on() {
        for (encrypted, readable) in [(false, true), (false, false), (true, true), (true, false)] {
            let case = format!("encrypted {encrypted}, old index readable {readable}");
            let dir = tempfile::tempdir().expect("temp dir");
            let keys = encrypted.then(|| {
                set_up_passkey(dir.path(), Zeroizing::new("passkey".to_owned()))
                    .expect("encrypted database is created")
                    .1
            });
            if !encrypted {
                set_up_plaintext(dir.path()).expect("plaintext database is created");
            }
            let back_up = || back_up_now(dir.path(), keys.as_ref(), &AUTOMATIC_BACKUPS_OFF);
            back_up().expect("a point is taken");
            let index = dir.path().join("backups/index.json");
            let name = load_index(&index).expect("the index loads").entries[0]
                .filename
                .clone();
            let file = dir.path().join("backups").join(&name);
            std::fs::write(&file, b"damaged").expect("the base is damaged");
            if !readable {
                std::fs::write(&index, b"damaged").expect("the index is damaged");
            }
            let old = index_bytes(dir.path());
            if !readable {
                back_up().expect_err(&case);
            }

            let Rebuild::Ready(rebuilt) =
                rebuild_backup_index(dir.path(), keys.as_ref(), &OperationProgress::default())
                    .expect("the rebuild runs")
            else {
                panic!("nothing cancelled the rebuild");
            };
            assert!(rebuilt.needs_confirming(), "{case}");
            assert!(
                rebuilt.warnings()[0]
                    .to_string()
                    .starts_with(&format!("skipping {name}: ")),
                "{case}"
            );
            let copy = rebuilt.save().expect("saved").copy;

            back_up().unwrap_or_else(|error| panic!("{case}: {error:?}"));
            let points = load_index(&index).expect("the index loads").entries.len();
            assert_eq!(points, 1, "{case}");
            let copied = std::fs::read(copy.expect("there was an index")).expect("it reads");
            assert_eq!(copied, old, "{case}");
            let kept = std::fs::read(&file).expect("the damaged file is still there");
            assert_eq!(kept, b"damaged", "{case}");
        }
    }

    #[test]
    fn without_the_salt_a_rebuild_offers_no_empty_index_and_names_both_ways_on() {
        for (readable, with_header) in [(true, true), (false, true), (true, false)] {
            let case = format!("old index readable {readable}, header {with_header}");
            let dir = tempfile::tempdir().expect("temp dir");
            let (opened, keys) = set_up_passkey(dir.path(), Zeroizing::new("passkey".to_owned()))
                .expect("encrypted database is created");
            back_up_now(dir.path(), Some(&keys), &AUTOMATIC_BACKUPS_OFF).expect("a point is taken");
            drop(opened);
            let backups = dir.path().join("backups");
            let index = backups.join("index.json");
            let name = load_index(&index).expect("the index loads").entries[0]
                .filename
                .clone();
            let file = backups.join(&name);
            if !with_header {
                let stored = std::fs::read(&file).expect("the base reads");
                let (_, payload) = decode_base_blob(&stored).expect("it has a header");
                std::fs::write(&file, payload).expect("the header is taken off");
            }
            if !readable {
                std::fs::write(&index, b"damaged").expect("the index is damaged");
            }
            let old = index_bytes(dir.path());
            for lost in ["data.db", ".salt"] {
                std::fs::remove_file(dir.path().join(lost)).expect("it is lost");
            }
            // Beside the backups it would be refused.
            let aside = dir.path().join("aside");
            std::fs::rename(&backups, &aside).expect("the backups are moved out");
            set_up_plaintext(dir.path()).expect("the desktop app starts over as plaintext");
            std::fs::rename(&aside, &backups).expect("the backups are put back");

            let refusal = rebuild_backup_index(dir.path(), None, &OperationProgress::default())
                .expect_err(&case)
                .to_string();

            let salt = dir.path().join(".salt");
            assert!(
                refusal.contains(&format!("move them out of {}", backups.display()))
                    && refusal.contains(&format!("put {} back", salt.display())),
                "{case}: {refusal}"
            );
            assert_eq!(index_bytes(dir.path()), old, "{case}");

            std::fs::rename(&file, dir.path().join(&name)).expect("the file is moved out");
            rebuilt(dir.path(), &OperationProgress::default())
                .save()
                .expect("saved");
            back_up_now(dir.path(), None, &AUTOMATIC_BACKUPS_OFF).expect(&case);
        }
    }

    #[test]
    fn two_rebuilds_leave_both_copies_of_the_old_index() {
        let dir = plaintext_points(1);
        let index = dir.path().join("backups/index.json");

        let copies = [&b"damaged once"[..], b"damaged twice"].map(|damaged| {
            std::fs::write(&index, damaged).expect("the index is damaged");
            let rebuilt = rebuilt(dir.path(), &OperationProgress::default());
            assert_eq!(rebuilt.previous_points(), None, "it is not counted");
            assert!(!rebuilt.needs_confirming());
            let report = rebuilt.save().expect("saved");
            let details = report.details();
            assert!(
                details.contains("The old index could not be read, so its points were not counted"),
                "{details}"
            );
            report.copy.expect("there was an index")
        });

        let copied = copies.map(|copy| std::fs::read(copy).expect("the copy reads"));
        assert_eq!(copied, [&b"damaged once"[..], b"damaged twice"]);
    }

    #[test]
    fn fewer_points_than_the_old_index_need_confirming_and_keeping_the_old_saves_nothing() {
        let dir = plaintext_points(3);
        let index = load_index(&dir.path().join("backups/index.json")).expect("index reads");
        std::fs::remove_file(dir.path().join("backups").join(&index.entries[2].filename))
            .expect("a point's file is removed");
        let old = index_bytes(dir.path());

        let rebuilt = rebuilt(dir.path(), &OperationProgress::default());
        assert!(rebuilt.needs_confirming());
        let report = rebuilt.keep_old();

        assert_eq!(
            report.end,
            RebuildEnd::KeptOld {
                points: 2,
                previous: Some(3)
            }
        );
        assert_eq!(
            report.summary(),
            "Kept the old index of 3 backup points; the rebuild found 2."
        );
        assert_eq!(report.copy, None);
        assert_eq!(index_bytes(dir.path()), old);
    }

    #[test]
    fn a_cancelled_rebuild_saves_nothing_and_says_so() {
        let dir = plaintext_points(2);
        let old = index_bytes(dir.path());
        let progress = OperationProgress::default();
        progress.cancel();

        let Rebuild::Cancelled(report) =
            rebuild_backup_index(dir.path(), None, &progress).expect("the rebuild runs")
        else {
            panic!("the rebuild was cancelled");
        };

        assert_eq!(report.end, RebuildEnd::Cancelled);
        assert_eq!(
            report.summary(),
            "The index rebuild was cancelled. The index was not changed."
        );
        assert_eq!(report.copy, None);
        assert_eq!(index_bytes(dir.path()), old);
    }

    #[test]
    fn a_file_that_cannot_be_used_is_a_warning() {
        let dir = plaintext_points(1);
        std::fs::write(
            dir.path().join("backups/20200101T000000.000Z-base.bak"),
            b"not a backup",
        )
        .expect("a stray file is written");

        let report = rebuilt(dir.path(), &OperationProgress::default())
            .save()
            .expect("saved");

        assert_eq!(report.end, RebuildEnd::Saved { points: 1 });
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        let name = "20200101T000000.000Z-base.bak";
        let line = report.warnings[0].to_string();
        assert!(
            line.starts_with(&format!("skipping {name}: ")),
            "admc's line: {line}"
        );
        let details = report.details();
        let listed = details.lines().last().expect("the file is listed");
        assert!(
            listed.starts_with(&format!("{name}: ")),
            "the app's line: {details}"
        );
        assert!(
            report.summary().ends_with("1 file could not be used."),
            "{}",
            report.summary()
        );
    }
}
