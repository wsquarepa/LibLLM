//! Rebuild index of Settings › Data & security.
//!
//! The rebuild reads the backup index, then reconstructs it from the backup files on disk with
//! the backup crate's rebuild, the one `admc recover rebuild-index` runs, so both reconstruct the
//! same index. It saves only an index it finished, copying the old one aside first; one with
//! fewer points than the old index is first handed back to be confirmed. The caller holds the writer lock and
//! runs it all, the confirmation included, as the Rebuild index data operation (see
//! [`crate::data_operation`]), so nothing changes the index between the rebuild and its save.

use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use adamantine_backup::BackupError;
use adamantine_backup::index::{BackupIndex, load_index, save_index};
use adamantine_backup::snapshot::rebuild_index_stepwise;
use adamantine_core::crypto::{CryptoError, KeySet, write_atomic};
use adamantine_core::text::error_chain;
use thiserror::Error;

use crate::operation_progress::OperationProgress;

/// The copy of the backup index taken before a rebuild saves, beside it in `backups/`. Each
/// saving rebuild overwrites the copy the one before took; a rebuild that saves nothing leaves
/// it alone.
pub const PRE_REBUILD_COPY: &str = "index.json.pre-rebuild.bak";

/// Why a rebuild could not run.
#[derive(Debug, Error)]
pub enum RebuildError {
    #[error("The backup index {path} could not be read to keep a copy of it")]
    ReadOldIndex { path: PathBuf, source: io::Error },
    #[error("The backup index could not be copied aside to {path}")]
    CopyAside { path: PathBuf, source: CryptoError },
    #[error(transparent)]
    Backup(#[from] BackupError),
}

/// How a rebuild ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebuildEnd {
    /// The rebuilt index, of this many points, replaced the old one.
    Saved { points: usize },
    /// The rebuilt index had fewer points than the old one and was not saved.
    KeptOld { points: usize, previous: usize },
    /// The rebuild was cancelled before it finished, so nothing was saved.
    Cancelled,
}

/// What a rebuild did.
#[derive(Debug)]
pub struct RebuildReport {
    pub end: RebuildEnd,
    /// One line for every backup file the rebuild could not use.
    pub warnings: Vec<String>,
    /// Where the old index was copied, when there was one.
    pub copy: Option<PathBuf>,
    /// Why the old index could not be read, so its points were not counted.
    pub unreadable: Option<BackupError>,
}

impl RebuildReport {
    /// One sentence on how the rebuild ended: "Rebuilt the index with 3 backup points. 1 file
    /// could not be used.", "Kept the old index of 3 backup points; the rebuild found 1." or
    /// "Rebuild index was cancelled. The index was not changed."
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
                "Kept the old index of {}; the rebuild found {points}.",
                backup_points(previous)
            ),
            RebuildEnd::Cancelled => {
                "Rebuild index was cancelled. The index was not changed.".to_owned()
            }
        }
    }

    /// The summary, then where the old index was copied, why it could not be read, and every
    /// file that could not be used, one per line.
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
            .chain(self.warnings.iter().cloned())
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
    warnings: Vec<String>,
    /// The old index as it was when the rebuild began, and where saving copies it, when there
    /// was one.
    old: Option<(Vec<u8>, PathBuf)>,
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

    /// Whether the rebuild found fewer points than the old index held, so saving it needs to
    /// be confirmed first.
    pub fn shrinks(&self) -> bool {
        self.previous_points()
            .is_some_and(|previous| self.points() < previous)
    }

    /// Copies the old index aside as [`PRE_REBUILD_COPY`], then saves the rebuilt index in its
    /// place. Errors with [`RebuildError::CopyAside`] when the copy cannot be written, or with
    /// the [`BackupError`] of writing the index; either leaves the old index in place.
    pub fn save(self) -> Result<RebuildReport, RebuildError> {
        let copy = match &self.old {
            Some((bytes, copy)) => {
                write_atomic(copy, bytes).map_err(|source| RebuildError::CopyAside {
                    path: copy.clone(),
                    source,
                })?;
                Some(copy.clone())
            }
            None => None,
        };
        save_index(&self.index_path, &self.index)?;
        let end = RebuildEnd::Saved {
            points: self.points(),
        };
        Ok(self.report(end, copy))
    }

    /// Drops the rebuilt index and keeps the old one, and the copy an earlier rebuild took.
    pub fn keep_old(self) -> RebuildReport {
        let end = RebuildEnd::KeptOld {
            points: self.points(),
            previous: self.previous_points().unwrap_or_default(),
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

/// What [`rebuild_backup_index`] produced.
#[derive(Debug)]
pub enum Rebuild {
    /// The rebuild finished; the index is ready to be saved.
    Ready(RebuiltIndex),
    /// The rebuild was cancelled; nothing was saved.
    Cancelled(RebuildReport),
}

/// Reads the backup index of `data_dir`, then reconstructs it from the backup files, with
/// `keys` for an encrypted directory and `None` for a plaintext one, reporting each file
/// through `progress`. Stops between files once `progress` is cancelled, and also when it is
/// cancelled after the last file, so nothing is saved after a cancel. Saves neither the
/// rebuilt index nor the copy of the old one, which is left to [`RebuiltIndex::save`]. It writes
/// only to settle an interrupted passkey change first.
///
/// An old index that cannot be parsed, the case a rebuild is for, is still copied aside when
/// the rebuild saves; its points are then not counted. Errors with [`RebuildError`] when the old
/// index cannot be read or the backup files cannot be listed.
pub fn rebuild_backup_index(
    data_dir: &Path,
    keys: Option<&KeySet>,
    progress: &OperationProgress,
) -> Result<Rebuild, RebuildError> {
    let backups_dir = data_dir.join("backups");
    let index_path = backups_dir.join("index.json");
    let old = read_old_index(&index_path)?.map(|bytes| (bytes, backups_dir.join(PRE_REBUILD_COPY)));
    let previous = load_index(&index_path)
        .map(|index| index.entries.len())
        .inspect_err(|error| {
            tracing::warn!(error = %error_chain(&error), "app.rebuild_index.old_index_unreadable");
        });
    let rebuilt = rebuild_index_stepwise(&backups_dir, keys, |done, total| {
        progress.report(done, total);
        if progress.is_cancelled() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    Ok(match rebuilt {
        ControlFlow::Continue((index, warnings)) => Rebuild::Ready(RebuiltIndex {
            index,
            index_path,
            warnings,
            old,
            previous,
        }),
        ControlFlow::Break(()) => Rebuild::Cancelled(RebuildReport {
            end: RebuildEnd::Cancelled,
            warnings: Vec::new(),
            copy: None,
            unreadable: previous.err(),
        }),
    })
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

    use adamantine_backup::index::load_index;
    use adamantine_core::config::BackupConfig;

    use super::{PRE_REBUILD_COPY, Rebuild, RebuildEnd, rebuild_backup_index};
    use crate::backup_points::back_up_now;
    use crate::data_dir::set_up_plaintext;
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
        assert!(!rebuilt.shrinks());
        let report = rebuilt.save().expect("saved");

        assert_eq!(report.end, RebuildEnd::Saved { points: 2 });
        let copy = dir.path().join("backups").join(PRE_REBUILD_COPY);
        assert_eq!(report.copy.as_deref(), Some(copy.as_path()));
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
    fn a_second_rebuild_overwrites_the_copy_of_the_first() {
        let dir = plaintext_points(1);
        rebuilt(dir.path(), &OperationProgress::default())
            .save()
            .expect("saved");
        std::fs::write(dir.path().join("backups/index.json"), b"damaged").expect("damaged");

        let rebuilt = rebuilt(dir.path(), &OperationProgress::default());

        assert_eq!(
            rebuilt.previous_points(),
            None,
            "a damaged index is not counted"
        );
        assert!(!rebuilt.shrinks());
        let report = rebuilt.save().expect("saved");
        let copy = dir.path().join("backups").join(PRE_REBUILD_COPY);
        assert_eq!(std::fs::read(copy).expect("the copy reads"), b"damaged");
        assert!(report.unreadable.is_some());
        assert!(
            report
                .details()
                .contains("The old index could not be read, so its points were not counted"),
            "{}",
            report.details()
        );
    }

    #[test]
    fn fewer_points_than_the_old_index_need_confirming_and_keeping_the_old_saves_nothing() {
        let dir = plaintext_points(3);
        let index = load_index(&dir.path().join("backups/index.json")).expect("index reads");
        std::fs::remove_file(dir.path().join("backups").join(&index.entries[2].filename))
            .expect("a point's file is removed");
        let old = index_bytes(dir.path());

        let rebuilt = rebuilt(dir.path(), &OperationProgress::default());
        assert!(rebuilt.shrinks());
        let report = rebuilt.keep_old();

        assert_eq!(
            report.end,
            RebuildEnd::KeptOld {
                points: 2,
                previous: 3
            }
        );
        assert_eq!(
            report.summary(),
            "Kept the old index of 3 backup points; the rebuild found 2."
        );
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
            "Rebuild index was cancelled. The index was not changed."
        );
        assert_eq!(report.copy, None);
        assert_eq!(index_bytes(dir.path()), old);
    }

    #[test]
    fn a_rebuild_that_saves_nothing_keeps_the_copy_the_last_save_took() {
        let dir = plaintext_points(3);
        rebuilt(dir.path(), &OperationProgress::default())
            .save()
            .expect("saved");
        let copy = dir.path().join("backups").join(PRE_REBUILD_COPY);
        let kept = b"the copy the last save took";
        std::fs::write(&copy, kept).expect("the copy is written");
        let index = load_index(&dir.path().join("backups/index.json")).expect("index reads");
        std::fs::remove_file(dir.path().join("backups").join(&index.entries[2].filename))
            .expect("a point's file is removed");
        let cancelled = OperationProgress::default();
        cancelled.cancel();

        let Rebuild::Cancelled(_) =
            rebuild_backup_index(dir.path(), None, &cancelled).expect("the rebuild runs")
        else {
            panic!("the rebuild was cancelled");
        };
        let report = rebuilt(dir.path(), &OperationProgress::default()).keep_old();

        assert_eq!(report.copy, None);
        assert_eq!(std::fs::read(&copy).expect("the copy reads"), kept);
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
        assert!(report.warnings[0].contains("20200101T000000.000Z-base.bak"));
        assert!(
            report.summary().ends_with("1 file could not be used."),
            "{}",
            report.summary()
        );
    }
}
