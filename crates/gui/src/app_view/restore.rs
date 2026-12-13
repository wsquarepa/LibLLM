//! Restore… of Settings › Data & security (ADR-0024).
//!
//! The confirmation names the backup point and asks, for an archived chain, for the passkey it
//! was made with, which is checked off the foreground before anything changes. The restore then
//! runs as the restore data operation with the database lent to its worker (see
//! [`AppView::lend_database`]). When the lost data guard refuses, a second confirmation names
//! what would be discarded, and accepting it restores again. The archived keys are held only
//! until that question is answered; they are never stored, remembered or written to config.

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::backup_restore::{NewerDataLoss, PredatedRows, RestoreError, restore_backup};
use adamantine_app::backup_verify::{ChainPasskeyError, archived_chain_keys};
use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, Window, prelude::*, px};
use gpui_component::WindowExt as _;

use super::closing::CloseProgress;
use super::database_loan::NothingToLend;
use super::row_operation::RowReport;
use super::{AppView, Modal, feedback};
use crate::confirm;
use crate::restore_dialog::{RESTORE_TITLE, RestoreDialog, RestoreEvent};
use crate::settings_modal::Row;
use crate::tokio_bridge::{self, TokioBridgeError};

const RESTORE_PROGRESS: &str =
    "Restoring the backup point… The window takes input again when it is done.";
const STREAMING_NOTE: &str = "Wait for the reply to finish before restoring a backup point.";
const RESTORED: &str = "The backup point is restored. The replaced data is kept as a safety copy.";
const NOT_RUN: &str = "The restore did not run";
const DISCARD_TITLE: &str = "Discard newer data";
const DISCARD_VERB: &str = "Restore and discard";
const SAFETY_COPY_NOTE: &str = "Your current data is kept as a safety copy until the next restore.";
const RESTORE_DIALOG_WIDTH: gpui::Pixels = px(460.);

/// A restore the lost data guard refused, while the question about discarding is open.
pub(super) struct PendingDiscard {
    point_id: String,
    /// The keys of an archived chain, dropped once the question is answered.
    archived: Option<KeySet>,
}

/// What the worker that checks a typed passkey hands back: the operation it holds, so the
/// restore that follows keeps the slot, and the keys or why the passkey was not accepted.
type CheckedPasskey = (DataOperationGuard, Result<KeySet, ChainPasskeyError>);

/// What a restore's worker hands back: the point, the archived keys it was given, and how the
/// restore went.
type Restored = (String, Option<KeySet>, Result<(), RestoreError>);

/// The failure toast's title and the text for a restore that ended in `error`.
fn failure_notice(error: &RestoreError) -> (&'static str, String) {
    let reason = error_chain(error);
    if error.is_restored() {
        (
            "The backup was restored",
            format!("Restored with a warning: {reason}"),
        )
    } else {
        (NOT_RUN, format!("The restore failed: {reason}"))
    }
}

/// The second confirmation's text for the tables the guard counted rows in.
fn discarded_rows(predated: &[PredatedRows]) -> String {
    let counted: Vec<String> = predated
        .iter()
        .filter(|rows| rows.count > 0)
        .map(|rows| format!("{}: {}", rows.label, rows.count))
        .collect();
    format!(
        "This backup point predates data you have now, and restoring it discards that data \
         ({}). {SAFETY_COPY_NOTE}",
        counted.join(", ")
    )
}

/// The second confirmation's text when the live database could not be read to count rows.
fn unreadable_rows(labels: &[&str], reason: &str) -> String {
    format!(
        "This backup point predates the {} in your data, and the current database could not be \
         read to count them ({reason}). Restoring it discards them. {SAFETY_COPY_NOTE}",
        labels.join(", ")
    )
}

impl AppView {
    /// The restore confirmation, while it is open.
    pub fn restore_dialog(&self) -> Option<&Entity<RestoreDialog>> {
        self.restore_dialog.as_ref().map(|modal| &modal.view)
    }

    /// Why a restore cannot start now: a reply streams or another data operation runs.
    fn restore_refusal(&self, cx: &Context<Self>) -> Option<String> {
        self.loan_refusal(STREAMING_NOTE, cx)
    }

    /// Says why a restore did not start or failed, under `title`.
    fn report_restore_problem(
        &self,
        title: &'static str,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let report = RowReport::Failed { title, reason };
        self.finish_row_operation(Row::BackupPoints, report, window, cx);
    }

    /// Asks whether to restore `point`, in a dialog over Settings, or says inline why it
    /// cannot be restored now.
    pub(super) fn open_restore_dialog(
        &mut self,
        point: BackupPoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.restore_dialog.is_some() {
            return;
        }
        if let Some(note) = self.restore_refusal(cx) {
            self.report_restore_problem(NOT_RUN, note, window, cx);
            return;
        }
        let form = cx.new(|cx| RestoreDialog::new(&point, window, cx));
        let events = cx.subscribe_in(
            &form,
            window,
            |view, _, event: &RestoreEvent, window, cx| match event {
                RestoreEvent::Submit => view.submit_restore(window, cx),
                RestoreEvent::Cancel => view.close_restore_dialog(window, cx),
            },
        );
        let this = cx.weak_entity();
        let shown = form.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, _| {
            let content = shown.clone();
            let busy = shown.clone();
            let closed = this.clone();
            dialog
                .title(RESTORE_TITLE)
                .w(RESTORE_DIALOG_WIDTH)
                .close_button(false)
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .content(move |body, _, _| body.child(content.clone()))
                .on_cancel(move |_, _, cx| !busy.read(cx).is_busy())
                .on_close(move |_, _, cx| {
                    closed.update(cx, |view, _| view.restore_dialog = None).ok();
                })
        });
        feedback::asked(cx, RESTORE_TITLE, form.read(cx).consequence());
        let focus = form.read(cx).cancel_focus().clone();
        self.restore_dialog = Some(Modal {
            view: form,
            dialog,
            _events: events,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_restore_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(modal) = self.restore_dialog.take() {
            modal.close(window, cx);
        }
    }

    /// Begins the restore data operation and restores the point, after checking the typed
    /// passkey off the foreground when the point's chain is archived. A refusal or a passkey
    /// that does not open the chain is reported in the form, and nothing is restored.
    fn submit_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), Some(directory)) = (
            self.restore_dialog().cloned(),
            self.session.directory().cloned(),
        ) else {
            return;
        };
        if self.chat.read(cx).is_generating() {
            form.update(cx, |form, cx| form.fail(STREAMING_NOTE, window, cx));
            return;
        }
        let operation = match self.data_operations.begin(DataOperation::Restore) {
            Ok(operation) => operation,
            Err(busy) => {
                form.update(cx, |form, cx| form.fail(busy.to_string(), window, cx));
                return;
            }
        };
        let point_id = form.read(cx).point_id().to_owned();
        if !form.read(cx).needs_passkey() {
            self.close_restore_dialog(window, cx);
            self.start_restore(operation, point_id, None, NewerDataLoss::Refuse, window, cx);
            return;
        }
        let Some(passkey) = form.update(cx, |form, cx| form.take_passkey(window, cx)) else {
            return;
        };
        self.redraw_settings(cx);
        let keys = self.keys().cloned();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let checked = archived_chain_keys(directory.path(), keys.as_ref(), &point_id, passkey);
            (operation, checked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |view, window, cx| {
                view.restore_passkey_checked(&form, outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Reports a passkey that was not accepted in `form`, or closes it and restores with the
    /// keys. A form closed meanwhile drops the outcome, keys and operation included.
    fn restore_passkey_checked(
        &mut self,
        form: &Entity<RestoreDialog>,
        outcome: Result<CheckedPasskey, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.redraw_settings(cx);
        if self.restore_dialog() != Some(form) {
            return;
        }
        let (operation, archived) = match outcome {
            Ok((operation, Ok(archived))) => (operation, archived),
            Ok((_, Err(error))) => {
                tracing::info!(error = %error_chain(&error), "app_view.restore_passkey");
                form.update(cx, |form, cx| form.fail(error_chain(&error), window, cx));
                return;
            }
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.restore_passkey");
                form.update(cx, |form, cx| form.fail(error_chain(&error), window, cx));
                return;
            }
        };
        let point_id = form.read(cx).point_id().to_owned();
        self.close_restore_dialog(window, cx);
        self.start_restore(
            operation,
            point_id,
            Some(archived),
            NewerDataLoss::Refuse,
            window,
            cx,
        );
    }

    fn start_restore(
        &mut self,
        operation: DataOperationGuard,
        point_id: String,
        archived: Option<KeySet>,
        newer_data_loss: NewerDataLoss,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_row(Row::BackupPoints, cx);
        self.lend_database(
            operation,
            RESTORE_PROGRESS,
            move |path, keys| {
                let outcome =
                    restore_backup(path, &point_id, keys, archived.as_ref(), newer_data_loss);
                (point_id, archived, outcome)
            },
            Self::finish_restore,
            window,
            cx,
        );
    }

    /// Says how the restore went, or asks whether to discard what the guard counted.
    fn finish_restore(
        &mut self,
        restored: Result<Restored, NothingToLend>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (point_id, archived, outcome) = match restored {
            Ok(restored) => restored,
            Err(nothing) => {
                tracing::error!(error = %nothing, "app_view.restore");
                let reason = format!("The restore failed: {nothing}");
                self.report_restore_problem(NOT_RUN, reason, window, cx);
                return;
            }
        };
        let question = match outcome {
            Ok(()) => {
                tracing::info!(point_id = %point_id, result = "restored", "app_view.restore");
                let report = RowReport::Said(RESTORED.to_owned());
                self.finish_row_operation(Row::BackupPoints, report, window, cx);
                return;
            }
            Err(RestoreError::WouldDiscardNewerData { predated }) => discarded_rows(&predated),
            Err(RestoreError::LiveDataUnreadable { labels, source }) => {
                unreadable_rows(&labels, &error_chain(&source))
            }
            Err(error) => {
                tracing::error!(point_id = %point_id, error = %error_chain(&error), "app_view.restore");
                let (title, message) = failure_notice(&error);
                self.report_restore_problem(title, message, window, cx);
                return;
            }
        };
        tracing::info!(point_id = %point_id, result = "would_discard", "app_view.restore");
        if self.close_progress == CloseProgress::BackingUp {
            // The window is closing; the archived keys drop with the outcome.
            return;
        }
        self.pending_discard = Some(PendingDiscard { point_id, archived });
        let accepted = cx.weak_entity();
        let cancelled = accepted.clone();
        confirm::destructive_or_cancelled(
            DISCARD_TITLE,
            question,
            DISCARD_VERB,
            window,
            cx,
            move |window, cx| {
                accepted
                    .update(cx, |view, cx| view.restore_discarding(window, cx))
                    .ok();
            },
            move |_, cx| {
                cancelled
                    .update(cx, |view, _| view.pending_discard = None)
                    .ok();
            },
        );
    }

    /// Restores the point the guard refused, discarding the newer data it counted.
    fn restore_discarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PendingDiscard { point_id, archived }) = self.pending_discard.take() else {
            return;
        };
        if let Some(note) = self.restore_refusal(cx) {
            self.report_restore_problem(NOT_RUN, note, window, cx);
            return;
        }
        let operation = match self.data_operations.begin(DataOperation::Restore) {
            Ok(operation) => operation,
            Err(busy) => {
                self.report_restore_problem(NOT_RUN, busy.to_string(), window, cx);
                return;
            }
        };
        self.start_restore(
            operation,
            point_id,
            archived,
            NewerDataLoss::Accept,
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use adamantine_backup::error::BackupError;

    use super::*;

    #[test]
    fn a_restore_that_is_not_yet_on_disk_is_not_said_to_have_failed() {
        let unflushed = BackupError::FlushReplacedDatabase(std::io::Error::other("no space"));

        let (title, message) = failure_notice(&unflushed.into());

        assert_eq!(title, "The backup was restored");
        assert!(
            message.starts_with("Restored with a warning: the backup was restored"),
            "{message}"
        );
    }
}
