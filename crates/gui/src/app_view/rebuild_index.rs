//! Rebuild index of Settings › Data & security.
//!
//! The rebuild runs as the Rebuild index data operation through
//! [`AppView::run_row_operation`], showing its progress in its row. A rebuild that finds fewer
//! points than the index lists asks first, in a danger confirmation over the window, and holds
//! the operation until it is answered, so nothing changes the index in between. Closing the
//! window cancels a rebuild that has not reached its save and answers an open confirmation with
//! Cancel; once the index is being saved, the close waits for the save.

use std::path::Path;

use adamantine_app::backup_rebuild::{self, Rebuild, RebuildEnd, RebuildReport, RebuiltIndex};
use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_app::operation_progress::OperationProgress;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};
use gpui_component::WindowExt as _;

use super::closing::CloseBackup;
use super::{AppView, feedback};
use crate::confirm;
use crate::settings_modal::Row;
use crate::tokio_bridge;

const REBUILD_PROGRESS: &str = "Rebuilding the index";
const SMALLER_TITLE: &str = "Replace the backup index";
const SMALLER_VERB: &str = "Replace index";

/// What the rebuild's worker hands back.
enum Rebuilt {
    /// The rebuild ended: saved, cancelled, or failed. The operation has ended with it.
    Ended(Result<RebuildReport, String>),
    /// The rebuild found fewer points than the index lists, so saving it waits for an answer,
    /// under the operation it still holds.
    Smaller(RebuiltIndex, DataOperationGuard),
}

/// A smaller rebuilt index waiting for an answer, with the operation it holds.
pub(super) struct PendingRebuild {
    rebuilt: RebuiltIndex,
    operation: DataOperationGuard,
}

impl AppView {
    /// Rebuilds the backup index from the backup files, off the foreground. Nothing starts
    /// while another data operation runs; the Rebuild index row already says what it waits for.
    pub(super) fn rebuild_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(directory) = self.session.directory().cloned() else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::RebuildIndex) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::info!(running = %busy.running, result = "refused", "app_view.rebuild_index");
                return;
            }
        };
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.begin_rebuild(cx));
        }
        let keys = self.keys().cloned();
        self.run_row_operation(
            Row::RebuildIndex,
            REBUILD_PROGRESS,
            operation,
            move |progress, operation| {
                rebuild(directory.path(), keys.as_ref(), progress, operation)
            },
            |view, outcome, window, cx| match outcome {
                Ok(Rebuilt::Smaller(rebuilt, operation)) => {
                    view.ask_to_save_smaller(rebuilt, operation, window, cx);
                }
                Ok(Rebuilt::Ended(ended)) => view.finish_rebuild(ended, window, cx),
                Err(error) => view.finish_rebuild(Err(error), window, cx),
            },
            window,
            cx,
        );
    }

    /// Asks whether to save a rebuilt index with fewer points than the index lists, naming
    /// both counts, with the focus on Cancel. A window that has begun to close keeps the old
    /// index without asking, as a close does to a question already open.
    fn ask_to_save_smaller(
        &mut self,
        rebuilt: RebuiltIndex,
        operation: DataOperationGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_backup == CloseBackup::Running {
            let report = rebuilt.keep_old();
            drop(operation);
            self.finish_rebuild(Ok(report), window, cx);
            return;
        }
        let body = format!(
            "The rebuild found fewer backup points than the index lists: {} instead of {}. \
             Replacing the index drops the others from the backup point list; the old index \
             stays copied aside.",
            rebuilt.points(),
            rebuilt.previous_points().unwrap_or_default()
        );
        self.pending_rebuild = Some(PendingRebuild { rebuilt, operation });
        let confirmed = cx.weak_entity();
        let cancelled = confirmed.clone();
        confirm::destructive_or_cancelled(
            SMALLER_TITLE,
            body,
            SMALLER_VERB,
            window,
            cx,
            move |window, cx| {
                confirmed
                    .update(cx, |view, cx| view.save_smaller(window, cx))
                    .ok();
            },
            move |window, cx| {
                cancelled
                    .update(cx, |view, cx| view.keep_old_index(window, cx))
                    .ok();
            },
        );
    }

    /// Saves the smaller rebuilt index the user confirmed, off the foreground, under the
    /// operation it holds.
    fn save_smaller(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PendingRebuild { rebuilt, operation }) = self.pending_rebuild.take() else {
            return;
        };
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let saved = rebuilt.save().map_err(|error| error_chain(&error));
            drop(operation);
            saved
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work
                .await
                .map_err(|error| error_chain(&error))
                .and_then(|saved| saved);
            this.update_in(cx, |view, window, cx| {
                view.load_backup_points(cx);
                view.finish_rebuild(outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Drops the smaller rebuilt index waiting for an answer, if any, keeping the old one, and
    /// ends the operation it held.
    fn keep_old_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PendingRebuild { rebuilt, operation }) = self.pending_rebuild.take() else {
            return;
        };
        let report = rebuilt.keep_old();
        drop(operation);
        self.load_backup_points(cx);
        self.finish_rebuild(Ok(report), window, cx);
    }

    /// A closing window answers an open "Replace the backup index" with Cancel, so the close
    /// backup does not wait on it.
    pub(super) fn keep_old_index_on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_rebuild.is_some() {
            window.close_dialog(cx);
            self.keep_old_index(window, cx);
        }
    }

    /// Shows how a rebuild went: in the Rebuild index row while Settings is open, and as a
    /// toast once it has closed, with Details whenever the report holds more than its summary.
    fn finish_rebuild(
        &mut self,
        outcome: Result<RebuildReport, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &outcome {
            Ok(report) => tracing::info!(
                end = ?report.end,
                warning_count = report.warnings.len(),
                copied_aside = report.copy.is_some(),
                "app_view.rebuild_index"
            ),
            Err(error) => tracing::error!(error = %error, "app_view.rebuild_index"),
        }
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.finish_rebuild(outcome, cx));
            return;
        }
        match outcome {
            Ok(report) => {
                let details = report.details();
                if details == report.summary() {
                    feedback::success(details, window, cx);
                } else {
                    feedback::success_with_details(toast_title(&report.end), details, window, cx);
                }
            }
            Err(error) => feedback::failure("Rebuild index failed", error, window, cx),
        }
    }
}

fn toast_title(end: &RebuildEnd) -> &'static str {
    match end {
        RebuildEnd::Saved { .. } => "The backup index was rebuilt",
        RebuildEnd::KeptOld { .. } => "The old backup index was kept",
        RebuildEnd::Cancelled => "Rebuild index was cancelled",
    }
}

/// The rebuild's work on the worker: rebuilds the index and saves it at once unless it has
/// fewer points than the index lists, in which case it hands the index back with `operation`
/// for the user to answer.
fn rebuild(
    data_dir: &Path,
    keys: Option<&KeySet>,
    progress: &OperationProgress,
    operation: DataOperationGuard,
) -> Rebuilt {
    let saved = match backup_rebuild::rebuild_backup_index(data_dir, keys, progress) {
        Ok(Rebuild::Ready(rebuilt)) if rebuilt.shrinks() => {
            return Rebuilt::Smaller(rebuilt, operation);
        }
        Ok(Rebuild::Ready(rebuilt)) => rebuilt.save().map_err(|error| error_chain(&error)),
        Ok(Rebuild::Cancelled(report)) => Ok(report),
        Err(error) => Err(error_chain(&error)),
    };
    drop(operation);
    Rebuilt::Ended(saved)
}
