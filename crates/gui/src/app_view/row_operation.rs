//! Long data operations started from a row of Settings › Data & security: Verify, the index
//! rebuild after it, and Export database. Each runs on the tokio runtime's blocking pool, shows
//! its progress and Cancel in the row that started it (see [`RowOperation`]), keeps running when
//! Settings closes with a spinner beside the gear, and hands its outcome back to the foreground.

use adamantine_app::data_operation::DataOperationGuard;
use adamantine_app::operation_progress::OperationProgress;
use gpui::{Context, Task, Window};

use super::AppView;
use crate::settings_modal::{Row, RowOperation};
use crate::tokio_bridge;

/// The long data operation that runs, and the task that redraws Settings as it progresses.
pub(super) struct RunningRowOperation {
    shown: RowOperation,
    _redraw: Task<()>,
}

impl AppView {
    /// Runs `work` off the foreground as the data operation `operation` holds, shown in Settings
    /// under `row` as "{label}… done of total" while it runs. Once the work ends, `finished`
    /// gets its outcome, or why the worker did not return one, with Settings open or closed,
    /// together with `operation`; it decides whether the outcome is shown in the row or as a
    /// toast, and the operation ends when it drops `operation`, so an operation waiting for the
    /// slot (the close backup) begins only after the outcome is shown. `finished` keeps
    /// `operation` for work the foreground still has to finish under it. An open Settings then
    /// reads the backup points again unless the operation was kept, since a read is not started
    /// while a data operation runs.
    ///
    /// The caller has checked that no row operation runs: one data operation runs at a time,
    /// and `operation` proves this one holds the slot.
    #[expect(
        clippy::too_many_arguments,
        reason = "the window and context come on top of what describes the operation"
    )]
    pub(super) fn run_row_operation<T: Send + 'static>(
        &mut self,
        row: Row,
        label: &'static str,
        operation: DataOperationGuard,
        work: impl FnOnce(&OperationProgress) -> T + Send + 'static,
        finished: impl FnOnce(
            &mut Self,
            anyhow::Result<T>,
            DataOperationGuard,
            &mut Window,
            &mut Context<Self>,
        ) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let progress = OperationProgress::default();
        let worker_progress = progress.clone();
        let work = tokio_bridge::spawn_blocking(cx, move || work(&worker_progress));
        let mut changes = progress.changes();
        let redraw = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this
                    .update(cx, |view, cx| view.redraw_settings(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.row_operation = Some(RunningRowOperation {
            shown: RowOperation {
                row,
                label,
                progress,
            },
            _redraw: redraw,
        });
        self.show_row_operation(cx);
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await.map_err(anyhow::Error::from);
            this.update_in(cx, |view, window, cx| {
                view.row_operation = None;
                view.show_row_operation(cx);
                finished(view, outcome, operation, window, cx);
                // A Settings opened while the operation ran left the point list unread.
                view.load_backup_points(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Hands the open Settings, if any, the row operation that runs, and shows the spinner
    /// beside the gear while one does.
    pub(super) fn show_row_operation(&self, cx: &mut Context<Self>) {
        let shown = self
            .row_operation
            .as_ref()
            .map(|running| running.shown.clone());
        let working = shown.is_some();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_working(working, cx));
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.show_operation(shown, cx));
        }
    }

    /// Asks the row operation that runs, if one does, to stop at its next step. Each one stops
    /// only where stopping leaves nothing partial behind, which is why its row offers Cancel.
    pub(super) fn cancel_row_operation(&self) {
        if let Some(running) = &self.row_operation {
            running.shown.progress.cancel();
        }
    }

    /// Redraws the open Settings, if any, for a change it reads from shared state.
    pub(super) fn redraw_settings(&self, cx: &mut Context<Self>) {
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |_, cx| cx.notify());
        }
    }
}
