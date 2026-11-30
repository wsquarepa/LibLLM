//! Back up now and the backup point list of Settings › Data & security.

use adamantine_app::backup_points;
use adamantine_app::data_operation::{DataOperation, DataOperations};
use gpui::{Context, Window};

use super::{AppView, feedback};

impl AppView {
    /// The app's data operation state: which data operation runs, if any.
    pub fn data_operations(&self) -> &DataOperations {
        &self.data_operations
    }

    /// Reads the backup points for the open Settings off the foreground thread. Reading opens
    /// the backup index for writing, which must not race a data operation, so it is left for
    /// the operation to ask again once it ends.
    pub(super) fn load_backup_points(&mut self, cx: &mut Context<Self>) {
        let (Some(modal), Some(directory)) =
            (self.settings_modal.clone(), self.session.directory.clone())
        else {
            return;
        };
        if let Some(running) = self.data_operations.running() {
            tracing::debug!(running = %running, result = "deferred", "app_view.backup_points");
            return;
        }
        let keys = self.session.keys.clone();
        let work = cx.background_executor().spawn(async move {
            backup_points::list_backup_points(directory.path(), keys.as_ref())
        });
        cx.spawn(async move |_, cx| {
            let points = work.await.map_err(|error| {
                tracing::error!(error = %error, "app_view.backup_points");
                error.to_string()
            });
            modal.update(cx, |modal, cx| modal.show_backup_points(points, cx));
        })
        .detach();
    }

    /// Takes a backup point now, whether or not automatic backups are on, with the retention
    /// settings `config.toml` holds now. It runs as the backup data operation, so nothing starts
    /// while another data operation runs; the Back up now row already says what it waits for.
    pub(super) fn back_up_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(directory) = self.session.directory.clone() else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::Backup) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::info!(running = %busy.running, result = "refused", "app_view.back_up_now");
                return;
            }
        };
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                drop(operation);
                self.finish_back_up_now(Err(error.to_string()), window, cx);
                return;
            }
        };
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.begin_backup(cx));
        }
        let keys = self.session.keys.clone();
        let work = cx.background_executor().spawn(async move {
            let outcome = backup_points::back_up_now(directory.path(), keys.as_ref(), &backup);
            // The operation ends with the work, whether or not anything waits for its outcome.
            drop(operation);
            outcome.map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |view, window, cx| {
                view.finish_back_up_now(outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows how Back up now went: in its row while Settings is open, which also lists the new
    /// point, and as a toast once Settings has closed.
    fn finish_back_up_now(
        &mut self,
        outcome: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &outcome {
            Ok(()) => tracing::info!(result = "ok", "app_view.back_up_now"),
            Err(error) => tracing::error!(error = %error, "app_view.back_up_now"),
        }
        match self.settings_modal.clone() {
            Some(modal) => {
                modal.update(cx, |modal, cx| modal.finish_backup(outcome, cx));
                self.load_backup_points(cx);
            }
            None => match outcome {
                Ok(()) => feedback::success("A backup point was taken.", window, cx),
                Err(error) => feedback::failure("Back up now failed", error, window, cx),
            },
        }
    }
}
