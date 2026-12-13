//! An operation of Data & security shown in the row that started it: its progress, what it waits
//! for, and how the last one ended, each in place of the row's description (ADR-0012,
//! progress), and for a long one a Cancel button in place of the row's own.
//!
//! [`AppView`](crate::app_view::AppView) runs the operation and hands each Settings it opens
//! meanwhile the same [`RowOperation`], so a Settings closed and opened again shows it too.
//! Verify, Rebuild index and Export database use it. Back up now and Restore say how they
//! ended in the same way.

use adamantine_app::data_operation::DataOperation;
use adamantine_app::operation_progress::OperationProgress;
use gpui::{AnyElement, Context, Pixels, div, prelude::*, px};
use gpui_component::Disableable as _;
use gpui_component::button::Button;

use super::rows::RowStatus;
use super::{Row, SettingsModal};

pub const CANCEL_OPERATION_SELECTOR: &str = "settings-cancel-operation";

/// The width of a button that gives way to Cancel, wide enough for the widest label either
/// shows, "Cancelling…".
const ACTION_WIDTH: Pixels = px(112.);

/// `button` marked with `selector` at [`ACTION_WIDTH`], so that swapping it for another in the
/// same place moves no edge.
pub(super) fn action_button(selector: &'static str, button: Button) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .w(ACTION_WIDTH)
        .child(button.w_full())
        .into_any_element()
}

/// A long data operation that runs from `row`, as "{label}… 3 of 10" over its steps, or as
/// "{label}…" until it reports a step, which an operation of one step never does.
#[derive(Clone, Debug)]
pub(crate) struct RowOperation {
    pub(crate) row: Row,
    pub(crate) label: &'static str,
    pub(crate) progress: OperationProgress,
}

impl RowOperation {
    fn progress_line(&self) -> String {
        let progress = self.progress.progress();
        if progress.total == 0 {
            return format!("{}…", self.label);
        }
        format!("{}… {} of {}", self.label, progress.done, progress.total)
    }
}

impl SettingsModal {
    /// The progress line of the operation that runs, if one does.
    pub fn operation_progress(&self) -> Option<String> {
        self.operation.as_ref().map(RowOperation::progress_line)
    }

    /// Shows `operation` as running, or none once it has ended.
    pub(crate) fn show_operation(
        &mut self,
        operation: Option<RowOperation>,
        cx: &mut Context<Self>,
    ) {
        self.operation = operation;
        cx.notify();
    }

    /// Whether the operation shown runs from `row`.
    pub(super) fn runs_from(&self, row: Row) -> bool {
        self.operation
            .as_ref()
            .is_some_and(|operation| operation.row == row)
    }

    /// An operation of `row` is about to start: how the last one ended is cleared.
    pub(crate) fn begin_row(&mut self, row: Row, cx: &mut Context<Self>) {
        self.results.retain(|(shown, _)| *shown != row);
        cx.notify();
    }

    /// Shows how the operation of `row` ended, in place of the result before.
    pub(crate) fn show_result(&mut self, row: Row, result: RowStatus, cx: &mut Context<Self>) {
        self.begin_row(row, cx);
        self.results.push((row, result));
    }

    /// How the last operation of `row` ended, as the row says it. `None` before one has ended.
    pub fn result_text(&self, row: Row) -> Option<&str> {
        self.result(row).map(|result| result.text.as_str())
    }

    pub(super) fn result(&self, row: Row) -> Option<&RowStatus> {
        let (_, result) = self.results.iter().find(|(shown, _)| *shown == row)?;
        Some(result)
    }

    /// What `row` says in place of its description, as an operation row: the progress of the
    /// operation that runs from it, what the data operation that runs instead makes it wait for,
    /// or how its last one ended.
    pub(super) fn operation_status(&self, row: Row) -> Option<RowStatus> {
        if let Some(operation) = self
            .operation
            .as_ref()
            .filter(|operation| operation.row == row)
        {
            return Some(RowStatus::quiet(operation.progress_line()));
        }
        let running = self.backups.running();
        if row == Row::BackUpNow && running == Some(DataOperation::Backup) {
            return Some(RowStatus::quiet("Taking a backup…"));
        }
        // Reading the backup index is brief, and a rebuild that asks a question still holds the
        // slot for its own row.
        let unmentioned: &[DataOperation] = match row {
            Row::BackUpNow => &[],
            Row::RebuildIndex => &[DataOperation::BackupIndexRead, DataOperation::RebuildIndex],
            _ => &[DataOperation::BackupIndexRead],
        };
        if let Some(running) = running.filter(|running| !unmentioned.contains(running)) {
            return Some(RowStatus::quiet(running.wait_note()));
        }
        self.result(row).cloned()
    }

    /// What `row` says in place of its description.
    pub fn status_text(&self, row: Row) -> Option<String> {
        self.operation_status(row).map(|status| status.text)
    }

    /// The Cancel button that takes the place of the button of the row whose operation runs.
    /// Cancelling stops the operation at its next step; its result says it was cancelled.
    pub(super) fn cancel_operation_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let cancelled = self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.progress.is_cancelled());
        action_button(
            CANCEL_OPERATION_SELECTOR,
            Button::new(CANCEL_OPERATION_SELECTOR)
                .label(if cancelled { "Cancelling…" } else { "Cancel" })
                .disabled(cancelled)
                .on_click(cx.listener(|view, _, _, cx| {
                    if let Some(operation) = &view.operation {
                        operation.progress.cancel();
                    }
                    cx.notify();
                })),
        )
    }
}
