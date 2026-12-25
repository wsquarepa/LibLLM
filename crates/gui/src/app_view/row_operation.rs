//! Operations started from a row of Settings › Data & security: "Check backups", the index
//! rebuild after it, Export database, Back up now, Restore and Replace database. The long ones of
//! the first three run on the tokio runtime's blocking pool, show their progress and Cancel in
//! the row that started them (see [`RowOperation`]), keep running when Settings closes with a
//! spinner beside the gear, and hand their outcome back to the foreground. Every one says how it
//! ended through [`AppView::finish_row_operation`].

use std::path::PathBuf;

use adamantine_app::data_operation::DataOperationGuard;
use adamantine_app::operation_progress::OperationProgress;
use gpui::{Context, Task, Window};

use super::work::run_blocking;
use super::{AppView, feedback};
use crate::feedback_line::Tone;
use crate::settings_modal::{Row, RowOperation, RowResult, RowStatus};
use gpui_component::notification::NotificationType as Level;

/// How an operation of Settings ended, said in Settings while it shows the operation's row, and
/// as a toast when it does not.
pub(super) enum RowReport {
    /// One line that says it all.
    Said(String),
    /// One line that says it all, about work that was done but found something wrong.
    Warned(&'static str),
    /// A report whose first line sums it up. The toast says `title` and offers the report under
    /// Details. `level` is [`Level::Warning`] when only part of the work could be done, and
    /// [`Level::Error`] when the report is of what went wrong.
    Reported {
        level: Level,
        title: &'static str,
        report: String,
    },
    /// A file was written at `path`, which Show in folder reveals.
    Written { message: String, path: PathBuf },
    /// Nothing was done, or it went wrong: `title: reason` on one line, cut off at its end, with
    /// all of it under Details.
    Failed { title: &'static str, reason: String },
}

impl RowReport {
    /// What the place says.
    fn result(&self) -> RowResult {
        let (text, tone, file) = match self {
            Self::Said(text) => (text.clone(), Tone::Quiet, None),
            Self::Warned(text) => ((*text).to_owned(), Tone::Warning, None),
            Self::Reported { level, report, .. } => {
                let tone = match level {
                    Level::Error => Tone::Failed,
                    Level::Warning => Tone::Warning,
                    Level::Info | Level::Success => Tone::Quiet,
                };
                (report.clone(), tone, None)
            }
            Self::Written { message, path } => (message.clone(), Tone::Quiet, Some(path.clone())),
            Self::Failed { title, reason } => (format!("{title}: {reason}"), Tone::Failed, None),
        };
        RowResult {
            status: RowStatus { text, tone },
            file,
        }
    }

    fn toast(self, window: &mut Window, cx: &mut Context<AppView>) {
        match self {
            Self::Said(text) => feedback::success(text, window, cx),
            Self::Warned(text) => feedback::warning(text, window, cx),
            Self::Reported {
                level,
                title,
                report,
            } => feedback::Toast::reported(level, title, report).show(window, cx),
            Self::Written { message, path } => {
                feedback::Toast::file_written(Level::Success, message, path).show(window, cx);
            }
            Self::Failed { title, reason } => feedback::failure(title, reason, window, cx),
        }
    }
}

/// The long data operation that runs, and the task that redraws Settings as it progresses.
pub(super) struct RunningRowOperation {
    shown: RowOperation,
    _redraw: Task<()>,
}

impl AppView {
    /// Runs `work` off the foreground as the data operation `operation` holds, shown in Settings
    /// under `row` as "{label}… done of total" while it runs. Once the work ends, `finished`
    /// gets its outcome, as [`run_blocking`] gives it, with Settings open or closed,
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
    pub(super) fn run_row_operation<T: Send + 'static, E: Into<anyhow::Error> + 'static>(
        &mut self,
        row: Row,
        label: &'static str,
        operation: DataOperationGuard,
        work: impl FnOnce(&OperationProgress) -> Result<T, E> + Send + 'static,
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
        let work = run_blocking(cx, move || work(&worker_progress));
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
        self.begin_row(row, cx);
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
            let outcome = work.await;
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

    /// Clears how the last operation of `row` ended from the open Settings, if any.
    pub(super) fn begin_row(&self, row: Row, cx: &mut Context<Self>) {
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.begin_row(row, cx));
        }
    }

    /// Says how the operation of `row` ended: in Settings while it is open and shows the row,
    /// since a toast would be drawn under it, and as a toast when Settings is closed or shows
    /// another page, so that a result nobody sees is not lost.
    pub(super) fn finish_row_operation(
        &self,
        row: Row,
        report: RowReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self.settings_modal() else {
            report.toast(window, cx);
            return;
        };
        let result = report.result();
        let seen = modal.update(cx, |modal, cx| modal.show_result(row, result, cx));
        if !seen {
            report.toast(window, cx);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_with_a_warning_is_neither_quiet_nor_failed_in_its_row() {
        let tone = |level| {
            let report = RowReport::Reported {
                level,
                title: "",
                report: String::new(),
            };
            report.result().status.tone
        };

        assert!(tone(Level::Success) == Tone::Quiet);
        assert!(tone(Level::Warning) == Tone::Warning);
        assert!(tone(Level::Error) == Tone::Failed);
    }
}
