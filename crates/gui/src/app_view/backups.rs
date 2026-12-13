//! Taking a backup off the foreground thread, Back up now, and the backup point list of
//! Settings › Data & security.

use std::path::Path;
use std::sync::Arc;

use adamantine_app::backup_points::{self, BackupPoint, ListBackupPointsError};
use adamantine_app::data_dir::OpenedDataDir;
use adamantine_app::data_operation::{DataOperation, DataOperationGuard, DataOperations};
use adamantine_core::config::BackupConfig;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Task, Window};

use super::work::Read;
use super::{AppView, feedback};

/// What a read of the backup points found.
pub(super) type PointsRead = Result<Vec<BackupPoint>, ListBackupPointsError>;

impl AppView {
    /// The app's data operation state: which data operation runs, if any.
    pub fn data_operations(&self) -> &DataOperations {
        &self.data_operations
    }

    /// Reads the backup points for the open Settings off the foreground thread. Reading opens
    /// the backup index for writing, so the read is a data operation of its own for as long as
    /// it runs. While another operation runs the read is left for that operation to ask for
    /// again once it ends. A newer read replaces the task of the one before, so an older list
    /// never overwrites a newer one.
    pub(super) fn load_backup_points(&mut self, cx: &mut Context<Self>) {
        let (Some(modal), Some(directory)) = (
            self.settings_modal().cloned(),
            self.session.directory().cloned(),
        ) else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::BackupIndexRead) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::debug!(running = %busy.running, result = "deferred", "app_view.backup_points");
                return;
            }
        };
        modal.update(cx, |_, cx| cx.notify());
        let work = self.read_backup_points(directory, operation, cx);
        self.backup_points_reading = Some(cx.spawn(async move |this, cx| {
            let (points, operation) = work.await;
            this.update(cx, |view, cx| view.finish_backup_points_read(points, cx))
                .ok();
            drop(operation);
        }));
    }

    /// Lists the backup points of `directory` with the session's keys on the background
    /// executor, as the backup index read `operation` holds. The guard comes back with the
    /// outcome, so the caller ends the operation only once it has taken the outcome in: an
    /// operation waiting for the slot then sees what the read found.
    pub(super) fn read_backup_points(
        &self,
        directory: Arc<OpenedDataDir>,
        operation: DataOperationGuard,
        cx: &Context<Self>,
    ) -> Task<(PointsRead, DataOperationGuard)> {
        let keys = self.keys().cloned();
        cx.background_executor().spawn(async move {
            let points = backup_points::list_backup_points(directory.path(), keys.as_ref());
            (points, operation)
        })
    }

    /// Takes in a read of the backup points: whether the backup index can open follows it, and
    /// the open Settings lists the points or says why they could not be read.
    pub(super) fn finish_backup_points_read(&mut self, points: PointsRead, cx: &mut Context<Self>) {
        match &points {
            Ok(_) => self.set_backup_index_unavailable(None, cx),
            Err(ListBackupPointsError::IndexUnavailable(unavailable)) => {
                tracing::warn!(error = %error_chain(unavailable), "app_view.backup_points");
                self.set_backup_index_unavailable(Some(unavailable.clone()), cx);
            }
            Err(error) => {
                tracing::error!(error = %error_chain(error), "app_view.backup_points");
                // An open that gets past the journal and fails for another reason is the newest
                // word on the index, so Settings shows that failure in place of the steps.
                self.set_backup_index_unavailable(None, cx);
            }
        }
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.show_backup_points(points, cx));
        }
    }

    /// Takes a backup point now, whether or not automatic backups are on, with the retention
    /// settings `config.toml` holds now. It runs as the backup data operation, so nothing starts
    /// while another data operation runs; the Back up now row already says what it waits for.
    pub(super) fn back_up_now(&mut self, cx: &mut Context<Self>) {
        let Some(directory) = self.session.directory().cloned() else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::Backup) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::info!(running = %busy.running, result = "refused", "app_view.back_up_now");
                return;
            }
        };
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.begin_backup(cx));
        }
        self.back_up_in_background(
            (directory, self.keys().cloned()),
            operation,
            backup_points::back_up_now,
            Self::finish_back_up_now,
            cx,
        );
    }

    /// Runs `backup` on the background executor against `directory`, with the session's keys and the
    /// `[backup]` settings `config.toml` holds once every write asked for so far is over, as the
    /// data operation `operation` holds. The operation ends as soon as `backup` returns, before
    /// `finish` runs and whether or not anything still waits for the outcome, so work that must
    /// hold the operation (the operation a guarding backup guards) belongs inside `backup`.
    /// `finish` gets the outcome on the foreground, or why `config.toml` could not be read, in
    /// which case `backup` never ran.
    ///
    /// Only for backups whose `finish` restores no session state. An operation that lends the
    /// session's database and keys to its worker (a restore, a database replace) must keep its
    /// guard until they are back on the session, as the passkey change does; ending it here would
    /// let a waiting close backup or an hourly tick begin while the session holds no keys.
    ///
    /// GPUI's background executor runs it, not tokio: tokio joins its blocking workers on
    /// shutdown, and GPUI can quit with a backup still running, so the worker keeps the writer
    /// lock for as long as it can write to the directory.
    pub(super) fn back_up_in_background<T, E>(
        &mut self,
        (directory, keys): (Arc<OpenedDataDir>, Option<KeySet>),
        operation: DataOperationGuard,
        backup: impl FnOnce(&Path, Option<&KeySet>, &BackupConfig) -> Result<T, E> + Send + 'static,
        finish: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        E: Into<anyhow::Error>,
    {
        self.after_writes(
            move |view, _, cx| {
                view.read_backup_settings(
                    move |view, settings, window, cx| {
                        let settings = match settings {
                            Ok(settings) => settings,
                            Err(error) => {
                                drop(operation);
                                finish(view, Err(error), window, cx);
                                return;
                            }
                        };
                        let work = cx.background_executor().spawn(async move {
                            let outcome = backup(directory.path(), keys.as_ref(), &settings);
                            drop(operation);
                            outcome.map_err(Into::into)
                        });
                        cx.spawn_in(window, async move |this, cx| {
                            let outcome = work.await;
                            this.update_in(cx, |view, window, cx| {
                                finish(view, outcome, window, cx)
                            })
                            .ok();
                        })
                        .detach();
                    },
                    cx,
                );
            },
            cx,
        );
    }

    /// Reads the `[backup]` settings `config.toml` holds once every write asked for so far is
    /// over, and gives them to `then`, or why they could not be read. Only for a running data
    /// operation, since a newer read replaces this one.
    pub(super) fn read_backup_settings(
        &mut self,
        then: impl FnOnce(&mut Self, anyhow::Result<BackupConfig>, &mut Window, &mut Context<Self>)
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        self.read_files(
            Read::BackupSettings,
            move || adamantine_config::load_at(&config_path).map(|config| config.backup),
            then,
            cx,
        );
    }

    /// Shows how Back up now went: in its row while Settings is open, which also lists the new
    /// point, and as a toast once Settings has closed.
    fn finish_back_up_now(
        &mut self,
        outcome: anyhow::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &outcome {
            Ok(()) => tracing::info!(result = "ok", "app_view.back_up_now"),
            Err(error) => {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.back_up_now");
            }
        }
        match self.settings_modal().cloned() {
            Some(modal) => {
                modal.update(cx, |modal, cx| modal.finish_backup(outcome, cx));
                self.load_backup_points(cx);
            }
            None => match outcome {
                Ok(()) => feedback::success("A backup point was taken.", window, cx),
                Err(error) => {
                    feedback::failure("Back up now failed", format!("{error:#}"), window, cx);
                }
            },
        }
    }
}
