//! Whether the backup index can open, and the open right after unlock that finds out
//! (ADR-0024).
//!
//! An interrupted passkey change leaves a re-key journal that the next writing open of the index
//! resolves, so the app opens the index once after unlock instead of leaving that to the closing
//! backup. A journal that matches neither passkey leaves the index unable to open: a sticky toast
//! leads to Data & security, which shows the manual steps and disables every backup action, and
//! the hourly and closing backups skip, until an open succeeds. Settings opens the index each
//! time it lists the backup points, so a fix made by hand is picked up there without a restart,
//! and the toast is withdrawn.

use adamantine_app::backup_points::{IndexUnavailable, ListBackupPointsError};
use adamantine_app::data_operation::DataOperation;
use gpui::{Context, Window};

use super::backups::PointsRead;
use super::{AppView, feedback};

impl AppView {
    /// Opens the backup index once for the directory just unlocked, off the foreground thread,
    /// as a backup index read. It waits for a data operation that runs to end rather than skip.
    pub(super) fn open_backup_index_after_unlock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operations = self.data_operations.clone();
        cx.spawn_in(window, async move |this, cx| {
            let operation = operations
                .begin_when_free(DataOperation::BackupIndexRead)
                .await;
            let started = this.update(cx, |view, cx| {
                let directory = view.session.directory().cloned()?;
                Some(view.read_backup_points(directory, operation, cx))
            });
            let Ok(Some(work)) = started else {
                return;
            };
            let (points, operation) = work.await;
            this.update_in(cx, |view, window, cx| {
                view.finish_backup_index_open(points, window, cx);
            })
            .ok();
            drop(operation);
        })
        .detach();
    }

    /// Takes in the open after unlock like any read of the backup points, and raises the sticky
    /// toast when it found the index unable to open. It runs once per unlock, so the toast is
    /// raised once.
    fn finish_backup_index_open(
        &mut self,
        points: PointsRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unavailable = matches!(points, Err(ListBackupPointsError::IndexUnavailable(_)));
        self.finish_backup_points_read(points, cx);
        if unavailable {
            feedback::backup_index_unavailable(window, cx);
        }
    }

    /// Whether the last open of the backup index found it unable to open, which every backup
    /// would fail on.
    pub(super) fn backup_index_unavailable(&self) -> bool {
        self.backup_index_unavailable.is_some()
    }

    /// Records why the backup index cannot open, or that it opened, and shows it in Settings.
    /// An open that succeeds after one that could not withdraws the sticky toast.
    pub(super) fn set_backup_index_unavailable(
        &mut self,
        unavailable: Option<IndexUnavailable>,
        cx: &mut Context<Self>,
    ) {
        if self.backup_index_unavailable == unavailable {
            return;
        }
        if unavailable.is_none() {
            feedback::withdraw_backup_index_unavailable(self.window, cx);
        }
        self.backup_index_unavailable = unavailable;
        self.publish_backup_index(cx);
        cx.notify();
    }

    /// Shows the open Settings why the backup index cannot open, if it cannot.
    pub(super) fn publish_backup_index(&self, cx: &mut Context<Self>) {
        if let Some(modal) = &self.settings_modal {
            let unavailable = self.backup_index_unavailable.clone();
            modal.update(cx, |modal, cx| {
                modal.show_backup_index_unavailable(unavailable, cx);
            });
        }
    }
}
