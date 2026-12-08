//! A long data operation shown in the row of Data & security that started it: its progress
//! under the row's title and a Cancel button in place of the row's own (ADR-0012, progress).
//!
//! [`AppView`](crate::app_view::AppView) runs the operation and hands each Settings it opens
//! meanwhile the same [`RowOperation`], so a Settings closed and opened again shows it too.
//! Verify, Rebuild index and Export database use it.

use adamantine_app::operation_progress::OperationProgress;
use gpui::{AnyElement, App, Context, Role, div, prelude::*};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, Disableable as _};

use super::{Row, SettingsModal};
use crate::theme::type_scale::SECONDARY_SIZE;

pub const CANCEL_OPERATION_SELECTOR: &str = "settings-cancel-operation";
const OPERATION_PROGRESS_ID: &str = "settings-operation-progress";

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

    /// The progress line under `row`'s title while its operation runs.
    pub(super) fn operation_progress_element(&self, row: Row, cx: &App) -> Option<AnyElement> {
        let operation = self
            .operation
            .as_ref()
            .filter(|operation| operation.row == row)?;
        Some(
            div()
                .id(OPERATION_PROGRESS_ID)
                .role(Role::Status)
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child(operation.progress_line())
                .into_any_element(),
        )
    }

    /// The Cancel button that takes the place of the button of the row whose operation runs.
    /// Cancelling stops the operation at its next step; its result says it was cancelled.
    pub(super) fn cancel_operation_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let cancelled = self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.progress.is_cancelled());
        div()
            .debug_selector(|| CANCEL_OPERATION_SELECTOR.to_owned())
            .child(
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
            .into_any_element()
    }
}
