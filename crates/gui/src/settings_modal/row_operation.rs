//! A long data operation shown in the row of Data & security that started it: its progress
//! in place of the row's description and a Cancel button in place of the row's own (ADR-0012,
//! progress).
//!
//! [`AppView`](crate::app_view::AppView) runs the operation and hands each Settings it opens
//! meanwhile the same [`RowOperation`], so a Settings closed and opened again shows it too.
//! Verify, Rebuild index and Export database use it.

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

    /// The progress of the operation that runs from `row`, if one does.
    pub(super) fn operation_status(&self, row: Row) -> Option<RowStatus> {
        self.operation
            .as_ref()
            .filter(|operation| operation.row == row)
            .map(|operation| RowStatus::quiet(operation.progress_line()))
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
