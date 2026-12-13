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

use super::AppView;
use super::row_operation::{Place, RowReport};
use super::work::{DATABASE_CLOSED, run_blocking};
use crate::confirm;
use crate::settings_modal::Row;

const EXPORT_PROGRESS: &str = "Exporting";
const CONFIRM_TITLE: &str = "Export database";
const CONFIRM_VERB: &str = "Export unencrypted copy";
const FAILURE_TITLE: &str = "Export database failed";
const CANCELLED: &str = "The export was cancelled. No file was written.";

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
                    view.fail_database_export(message, window, cx);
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
            self.fail_database_export(DATABASE_CLOSED.to_owned(), window, cx);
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
                Err(error) => view.fail_database_export(format!("{error:#}"), window, cx),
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
            self.fail_database_export(DATABASE_CLOSED.to_owned(), window, cx);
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
                self.finish_row_operation(
                    Place::Row(Row::ExportDatabase),
                    RowReport::Failed {
                        title: FAILURE_TITLE,
                        reason: busy.to_string(),
                    },
                    window,
                    cx,
                );
                return;
            }
        };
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

    /// Says where the copy at `destination` is and remembers its folder for the next export, or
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
                let report = RowReport::Written {
                    message,
                    path: destination,
                };
                self.finish_row_operation(Place::Row(Row::ExportDatabase), report, window, cx);
            }
            Ok(Err(DbError::ExportCancelled)) => {
                tracing::info!(result = "cancelled", "app_view.export_database");
                let report = RowReport::Said(CANCELLED.to_owned());
                self.finish_row_operation(Place::Row(Row::ExportDatabase), report, window, cx);
            }
            Ok(Err(error)) => self.fail_database_export(error_chain(&error), window, cx),
            Err(error) => self.fail_database_export(format!("{error:#}"), window, cx),
        }
    }

    /// Logs and says why an export wrote no copy.
    fn fail_database_export(
        &mut self,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::error!(error = %reason, "app_view.export_database");
        let report = RowReport::Failed {
            title: FAILURE_TITLE,
            reason,
        };
        self.finish_row_operation(Place::Row(Row::ExportDatabase), report, window, cx);
    }
}
