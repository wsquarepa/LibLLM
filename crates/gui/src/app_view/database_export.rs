//! Export database… of Settings › Data & security (ADR-0020).
//!
//! The platform's save dialog chooses the destination, opening in the folder every export
//! shares. A destination that is the live database or one of its files is refused before
//! anything is asked. For an encrypted data directory a danger confirmation then names the
//! destination and says the copy is not encrypted; a plaintext directory's copy is no more exposed than its data,
//! so it is not asked about. The copy runs as the database export data operation through
//! [`AppView::run_row_operation`], with "Exporting…" and Cancel in its row. Success is a toast
//! naming the file; a cancel or failure shows in the row while Settings is open, and as a toast
//! once it has closed.

use std::path::{Path, PathBuf};

use adamantine_app::data_operation::DataOperation;
use adamantine_app::export_file::database_export_file_name;
use adamantine_core::text::error_chain;
use adamantine_storage::db::export::{ExportCancel, export_database, refuse_source_as_destination};
use adamantine_storage::error::DbError;
use gpui::{Context, Window};
use gpui_component::notification::NotificationType;

use super::worker::{DATABASE_CLOSED, run_blocking};
use super::{AppView, feedback};
use crate::confirm;
use crate::settings_modal::{ExportStopped, Row};

const EXPORT_PROGRESS: &str = "Exporting";
const CONFIRM_TITLE: &str = "Export database";
const CONFIRM_VERB: &str = "Export unencrypted copy";
const FAILURE_TITLE: &str = "Export database failed";
const CANCELLED_TOAST: &str = "Export database was cancelled. No file was written.";

/// What the confirmation of an encrypted directory says about exporting to `destination`.
fn consequence(destination: &Path) -> String {
    format!(
        "Write a copy of your database to {}? The copy is not encrypted: anyone who can read \
         the file can read all your data.",
        destination.display()
    )
}

impl AppView {
    /// Asks where to export the database in the platform's save dialog, suggesting a dated
    /// name. Closing the dialog does nothing.
    pub(super) fn choose_database_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen =
            cx.prompt_for_new_path(&self.export_folder(), Some(&database_export_file_name()));
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match chosen.await {
                Ok(chosen) => chosen,
                Err(error) => Err(error.into()),
            };
            this.update_in(cx, |view, window, cx| match chosen {
                Ok(Some(destination)) => view.confirm_database_export(destination, window, cx),
                Ok(None) => {}
                Err(error) => {
                    let message = format!("The save dialog did not open: {error:#}");
                    view.stop_database_export(ExportStopped::Failed(message), window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Refuses a `destination` that is the live database, checked off the foreground, then asks
    /// an encrypted directory's user to confirm a plaintext copy there, with the focus on
    /// Cancel. A plaintext directory's copy starts at once, and the run refuses the live
    /// database itself.
    fn confirm_database_export(
        &mut self,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.keys().is_none() {
            self.export_database(destination, window, cx);
            return;
        }
        let Some((source, _key)) = self.database_location() else {
            self.stop_database_export(
                ExportStopped::Failed(DATABASE_CLOSED.to_owned()),
                window,
                cx,
            );
            return;
        };
        let checked = run_blocking(cx, {
            let destination = destination.clone();
            move || refuse_source_as_destination(&source, &destination)
        });
        cx.spawn_in(window, async move |this, cx| {
            let checked = checked.await;
            this.update_in(cx, |view, window, cx| match checked {
                Ok(()) => view.ask_to_export_unencrypted(destination, window, cx),
                Err(error) => {
                    let message = format!("{error:#}");
                    view.stop_database_export(ExportStopped::Failed(message), window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks to confirm a plaintext copy of an encrypted directory's database at `destination`.
    fn ask_to_export_unencrypted(
        &mut self,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        confirm::destructive(
            CONFIRM_TITLE,
            consequence(&destination),
            CONFIRM_VERB,
            window,
            cx,
            move |window, cx| {
                let destination = destination.clone();
                this.update(cx, |view, cx| view.export_database(destination, window, cx))
                    .ok();
            },
        );
    }

    /// Begins the database export data operation and copies the database to `destination` off
    /// the foreground. The row's Cancel interrupts the copy wherever it is.
    fn export_database(
        &mut self,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source, key)) = self.database_location() else {
            self.stop_database_export(
                ExportStopped::Failed(DATABASE_CLOSED.to_owned()),
                window,
                cx,
            );
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::DatabaseExport) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::info!(
                    running = %busy.running,
                    result = "refused",
                    "app_view.export_database"
                );
                self.show_database_export_stop(ExportStopped::Failed(busy.to_string()), window, cx);
                return;
            }
        };
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.begin_database_export(cx));
        }
        let target = destination.clone();
        self.run_row_operation(
            Row::ExportDatabase,
            EXPORT_PROGRESS,
            operation,
            move |progress| {
                let cancel = ExportCancel::default();
                progress.on_cancel({
                    let cancel = cancel.clone();
                    move || cancel.cancel()
                });
                export_database(&source, key.as_ref(), &target, &cancel)
            },
            move |view, outcome, _operation, window, cx| {
                view.finish_database_export(destination, outcome, window, cx);
            },
            window,
            cx,
        );
    }

    /// Toasts the copy at `destination` and remembers its folder for the next export, or shows
    /// why there is none.
    fn finish_database_export(
        &mut self,
        destination: PathBuf,
        outcome: anyhow::Result<Result<(), DbError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Ok(())) => {
                tracing::info!(result = "exported", "app_view.export_database");
                self.exported_to(&destination);
                let message = format!("Exported the database to {}", destination.display());
                feedback::file_written(NotificationType::Success, message, destination, window, cx);
            }
            Ok(Err(DbError::ExportCancelled)) => {
                self.stop_database_export(ExportStopped::Cancelled, window, cx);
            }
            Ok(Err(error)) => {
                self.stop_database_export(ExportStopped::Failed(error_chain(&error)), window, cx);
            }
            Err(error) => {
                let message = format!("{error:#}");
                self.stop_database_export(ExportStopped::Failed(message), window, cx);
            }
        }
    }

    /// Logs an export that wrote no copy, then shows it ([`Self::show_database_export_stop`]).
    fn stop_database_export(
        &mut self,
        stopped: ExportStopped,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &stopped {
            ExportStopped::Cancelled => {
                tracing::info!(result = "cancelled", "app_view.export_database");
            }
            ExportStopped::Failed(error) => {
                tracing::error!(error = %error, "app_view.export_database");
            }
        }
        self.show_database_export_stop(stopped, window, cx);
    }

    /// Shows an export that wrote no copy in its row while Settings is open, and as a toast
    /// once it has closed: a failure sticks, with the reason under Details.
    fn show_database_export_stop(
        &mut self,
        stopped: ExportStopped,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.stop_database_export(stopped, cx));
            return;
        }
        match stopped {
            ExportStopped::Cancelled => feedback::success(CANCELLED_TOAST, window, cx),
            ExportStopped::Failed(error) => feedback::failure(FAILURE_TITLE, error, window, cx),
        }
    }
}
