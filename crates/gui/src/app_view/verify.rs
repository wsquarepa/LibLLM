//! Verify and "Check with its passkey…" of Settings › Data & security.
//!
//! Both run as the Verify data operation through [`AppView::run_row_operation`], showing their
//! progress in the Verify row. "Check with its passkey…" first asks for the chain's passkey in
//! a dialog over Settings and checks it there, so a wrong passkey is reported in that form. The
//! derived keys travel with the check and are dropped, zeroized, when it ends; they are never
//! stored, remembered or written to config.

use adamantine_app::backup_verify::{
    self, ChainPasskeyError, VerifyReport, VerifyScope, archived_chain_keys,
};
use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Entity, Window, prelude::*, px};
use gpui_component::WindowExt as _;

use super::closing::CloseProgress;
use super::{AppView, feedback};
use crate::chain_passkey_dialog::{ChainPasskeyDialog, ChainPasskeyEvent};
use crate::settings_modal::Row;
use crate::tokio_bridge::{self, TokioBridgeError};

const VERIFY_PROGRESS: &str = "Checking backup points";
const CHAIN_PROGRESS: &str = "Checking the chain";
const CLOSING_NOTE: &str = "The window is closing, so the chain was not checked.";
const CHAIN_DIALOG_WIDTH: gpui::Pixels = px(420.);

/// What the worker that checks a typed passkey hands back: the operation it holds, so the
/// check that follows keeps the slot, and the keys or why the passkey was not accepted.
type CheckedPasskey = (DataOperationGuard, Result<KeySet, ChainPasskeyError>);

impl AppView {
    /// The "Check with its passkey…" form, while its dialog is open.
    pub fn chain_passkey_dialog(&self) -> Option<&Entity<ChainPasskeyDialog>> {
        self.chain_passkey_dialog.as_ref()
    }

    /// Checks every backup point as `scope` asks, off the foreground. Nothing starts while
    /// another data operation runs; the Verify row already says what it waits for.
    pub(super) fn verify_backups(
        &mut self,
        scope: VerifyScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.session.directory().cloned() else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::Verify) {
            Ok(operation) => operation,
            Err(busy) => {
                tracing::info!(running = %busy.running, result = "refused", "app_view.verify");
                return;
            }
        };
        self.begin_verify(cx);
        let keys = self.keys().cloned();
        self.run_row_operation(
            Row::Verify,
            VERIFY_PROGRESS,
            operation,
            move |progress| {
                backup_verify::verify_backups(directory.path(), keys.as_ref(), scope, progress)
            },
            |view, outcome, _operation, window, cx| {
                view.finish_verify(outcome.and_then(|checked| Ok(checked?)), window, cx);
            },
            window,
            cx,
        );
    }

    /// Asks for the passkey the chain of the backup point `point_id` was made with, in a
    /// dialog over Settings.
    pub(super) fn open_chain_passkey_dialog(
        &mut self,
        point_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.chain_passkey_dialog.is_some() {
            return;
        }
        let form = cx.new(|cx| ChainPasskeyDialog::new(point_id, window, cx));
        self._chain_passkey_subscription = Some(cx.subscribe_in(
            &form,
            window,
            |view, _, event: &ChainPasskeyEvent, window, cx| match event {
                ChainPasskeyEvent::Submit => view.submit_chain_passkey(window, cx),
                ChainPasskeyEvent::Cancel => window.close_dialog(cx),
            },
        ));
        let this = cx.weak_entity();
        let shown = form.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = shown.clone();
            let busy = shown.clone();
            let closed = this.clone();
            dialog
                .title("Check with its passkey")
                .w(CHAIN_DIALOG_WIDTH)
                .content(move |body, _, _| body.child(content.clone()))
                .on_cancel(move |_, _, cx| !busy.read(cx).is_busy())
                .on_close(move |_, _, cx| {
                    closed
                        .update(cx, |view, _| view.forget_chain_passkey_form())
                        .ok();
                })
        });
        let focus = form.read(cx).passkey_focus(cx);
        self.chain_passkey_dialog = Some(form);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Drops the "Check with its passkey…" form, once its dialog is gone. A passkey still being
    /// checked for it is then dropped when the check returns.
    pub(super) fn forget_chain_passkey_form(&mut self) {
        self.chain_passkey_dialog = None;
        self._chain_passkey_subscription = None;
    }

    /// Derives the typed passkey's keys off the foreground and checks that they open the
    /// chain, as the Verify data operation, which the chain's check then keeps.
    fn submit_chain_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), Some(directory)) = (
            self.chain_passkey_dialog.clone(),
            self.session.directory().cloned(),
        ) else {
            return;
        };
        let operation = match self.data_operations.begin(DataOperation::Verify) {
            Ok(operation) => operation,
            Err(busy) => {
                form.update(cx, |form, cx| form.fail(busy.to_string(), window, cx));
                return;
            }
        };
        let Some(passkey) = form.update(cx, |form, cx| form.take_passkey(window, cx)) else {
            return;
        };
        self.redraw_settings(cx);
        let point_id = form.read(cx).point_id().to_owned();
        let keys = self.keys().cloned();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let checked = archived_chain_keys(directory.path(), keys.as_ref(), &point_id, passkey);
            (operation, checked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |view, window, cx| {
                view.chain_passkey_checked(&form, outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Reports a passkey that was not accepted in `form`, or closes it and checks the chain
    /// with the keys. A form closed meanwhile drops the outcome, keys included, and so does a
    /// window that has begun to close, whose closing backup waits for this operation to end.
    fn chain_passkey_checked(
        &mut self,
        form: &Entity<ChainPasskeyDialog>,
        outcome: Result<CheckedPasskey, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.redraw_settings(cx);
        if self.chain_passkey_dialog.as_ref() != Some(form) {
            return;
        }
        if self.close_progress == CloseProgress::BackingUp {
            // A closing backup that fails keeps the window open, with the form usable again.
            form.update(cx, |form, cx| form.fail(CLOSING_NOTE, window, cx));
            return;
        }
        let (operation, archived) = match outcome {
            Ok((operation, Ok(archived))) => (operation, archived),
            Ok((_, Err(error))) => {
                tracing::info!(error = %error_chain(&error), "app_view.chain_passkey");
                form.update(cx, |form, cx| form.fail(error_chain(&error), window, cx));
                return;
            }
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.chain_passkey");
                form.update(cx, |form, cx| form.fail(error_chain(&error), window, cx));
                return;
            }
        };
        let point_id = form.read(cx).point_id().to_owned();
        self.forget_chain_passkey_form();
        window.close_dialog(cx);
        let Some(directory) = self.session.directory().cloned() else {
            return;
        };
        self.begin_verify(cx);
        let keys = self.keys().cloned();
        self.run_row_operation(
            Row::Verify,
            CHAIN_PROGRESS,
            operation,
            move |progress| {
                backup_verify::check_archived_chain(
                    directory.path(),
                    keys.as_ref(),
                    &point_id,
                    &archived,
                    progress,
                )
            },
            |view, outcome, _operation, window, cx| {
                view.finish_verify(outcome.and_then(|checked| Ok(checked?)), window, cx);
            },
            window,
            cx,
        );
    }

    fn begin_verify(&self, cx: &mut Context<Self>) {
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.begin_verify(cx));
        }
    }

    /// Shows how a check went: in the Verify row while Settings is open, and as a toast with
    /// Details, which shows the report the row would have, once it has closed.
    fn finish_verify(
        &mut self,
        outcome: anyhow::Result<VerifyReport>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &outcome {
            Ok(report) => tracing::info!(
                checked = report.checked,
                total = report.total,
                error_count = report.errors.len(),
                not_replayed = report.not_replayed.len(),
                cancelled = report.cancelled,
                "app_view.verify"
            ),
            Err(error) => tracing::error!(error = %error_chain(error.as_ref()), "app_view.verify"),
        }
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.finish_verify(outcome, cx));
            return;
        }
        match outcome {
            Ok(report) if !report.errors.is_empty() => feedback::failure(
                "The backup check found errors",
                report.details(),
                window,
                cx,
            ),
            Ok(report) => {
                let title = if report.cancelled {
                    "The backup check was cancelled"
                } else {
                    "The backup check finished"
                };
                feedback::success_with_details(title, report.details(), window, cx);
            }
            Err(error) => {
                feedback::failure("The backup check failed", format!("{error:#}"), window, cx)
            }
        }
    }
}
