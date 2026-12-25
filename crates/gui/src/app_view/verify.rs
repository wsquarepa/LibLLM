//! "Check backups" and "Check with its passkey…" of Settings › Data & security.
//!
//! Both run as the Verify data operation through [`AppView::run_row_operation`], showing their
//! progress in the "Check backups" row. "Check with its passkey…" first asks for the chain's passkey and
//! checks it (see [`AppView::check_passkey`]), so a wrong passkey is reported in the question. The
//! derived keys travel with the check and are dropped, zeroized, when it ends.

use adamantine_app::backup_verify::{self, VerifyReport, VerifyScope};
use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};
use gpui_component::notification::NotificationType as Level;

use super::AppView;
use super::closing::CloseProgress;
use super::row_operation::{Place, RowReport};
use crate::confirm::{self, Reported, Weight};
use crate::settings_modal::Row;

const VERIFY_PROGRESS: &str = "Checking backup points";
const CHAIN_PROGRESS: &str = "Checking the backup";
const CLOSING_NOTE: &str = "The window is closing, so the backup was not checked.";
const CHAIN_QUESTION: &str = "This backup was made under an earlier passkey. The passkey is used \
                              for this check only and is not kept.";

impl AppView {
    /// Checks every backup point as `scope` asks, off the foreground. Nothing starts while
    /// another data operation runs; the "Check backups" row already says what it waits for.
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
        let keys = self.keys().cloned();
        self.run_row_operation(
            Row::Verify,
            VERIFY_PROGRESS,
            operation,
            move |progress| {
                backup_verify::verify_backups(directory.path(), keys.as_ref(), scope, progress)
            },
            |view, outcome, _operation, window, cx| {
                view.finish_verify(outcome, window, cx);
            },
            window,
            cx,
        );
    }

    /// Asks for the passkey the chain of the backup point `point_id` was made with, over
    /// Settings, and checks the chain with it.
    pub(super) fn ask_to_check_chain(
        &self,
        point_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        confirm::with_passkey(
            "Check with its passkey",
            CHAIN_QUESTION,
            "Check",
            Weight::Harmless,
            window,
            cx,
            move |question, window, cx| {
                this.update(cx, |view, cx| {
                    view.check_chain_passkey(question, point_id.clone(), window, cx);
                })
                .ok();
            },
        );
    }

    /// Checks the typed passkey as the Verify data operation, which the chain's check then keeps.
    /// A window that has begun to close checks no chain, since its closing backup waits for this
    /// operation to end.
    fn check_chain_passkey(
        &mut self,
        question: Reported,
        point_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operation = match self.data_operations.begin(DataOperation::Verify) {
            Ok(operation) => operation,
            Err(busy) => {
                question.refuse(busy.to_string(), window, cx);
                return;
            }
        };
        self.check_passkey(
            question.clone(),
            point_id.clone(),
            operation,
            move |view, operation, archived, window, cx| {
                if view.close_progress == CloseProgress::BackingUp {
                    // A closing backup that fails keeps the window open, with the question usable
                    // again.
                    question.refuse(CLOSING_NOTE, window, cx);
                    return;
                }
                question.finish(window, cx);
                view.check_chain(operation, point_id, archived, window, cx);
            },
            window,
            cx,
        );
    }

    fn check_chain(
        &mut self,
        operation: DataOperationGuard,
        point_id: String,
        archived: KeySet,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = self.session.directory().cloned() else {
            return;
        };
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
                view.finish_verify(outcome, window, cx);
            },
            window,
            cx,
        );
    }

    /// Says how a check went, with the report under Details.
    fn finish_verify(
        &mut self,
        outcome: anyhow::Result<VerifyReport>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &outcome {
            Ok(report) => {
                tracing::info!(
                    checked = report.checked,
                    total = report.total,
                    error_count = report.errors.len(),
                    not_replayed = report.not_replayed.len(),
                    cancelled = report.cancelled,
                    "app_view.verify"
                );
                // The report on screen leaves out the hashes and causes, so the log keeps them.
                for finding in &report.errors {
                    tracing::warn!(
                        error = %error_chain(&finding.problem),
                        "app_view.verify_problem"
                    );
                }
            }
            Err(error) => tracing::error!(error = %error_chain(error.as_ref()), "app_view.verify"),
        }
        let report = match outcome {
            Ok(report) if !report.errors.is_empty() => RowReport::Reported {
                level: Level::Error,
                title: "The backup check found errors",
                report: report.details(),
            },
            Ok(report) => RowReport::Reported {
                level: if report.not_replayed.is_empty() {
                    Level::Success
                } else {
                    Level::Warning
                },
                title: if report.cancelled {
                    "The backup check was cancelled"
                } else {
                    "The backup check finished"
                },
                report: report.details(),
            },
            Err(error) => RowReport::Failed {
                title: "The backup check failed",
                reason: format!("{error:#}"),
            },
        };
        self.finish_row_operation(Place::Row(Row::Verify), report, window, cx);
    }
}
