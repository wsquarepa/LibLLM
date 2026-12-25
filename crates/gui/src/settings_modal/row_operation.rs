//! An operation of Data & security shown in the row that started it: its progress, what it waits
//! for, and how the last one ended, each in place of the row's description (ADR-0012,
//! progress), and for a long one a Cancel button in place of the row's own.
//!
//! [`AppView`](crate::app_view::AppView) runs the operation and hands each Settings it opens
//! meanwhile the same [`RowOperation`], so a Settings closed and opened again shows it too.
//! "Check backups", Rebuild index and Export database use it. Back up now, Restore and Replace
//! database say how they ended in the same way; a restore says it beside the backup points'
//! heading, whose list has no description to say it over.

use std::path::{Path, PathBuf};

use adamantine_app::data_operation::DataOperation;
use adamantine_app::operation_progress::OperationProgress;
use gpui::{AnyElement, Context, Pixels, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::{Disableable as _, v_flex};

use super::catalog::BACKUP_POINTS_HEADING;
use super::rows::{RowStatus, status_line};
use super::{Row, SettingsEvent, SettingsModal, settings_status_selector};
use crate::dialog_controls::scroll_to_drawn;
use crate::feedback_line::{FeedbackLine, Tone, summed_up_line};

pub const CANCEL_OPERATION_SELECTOR: &str = "settings-cancel-operation";
pub const REBUILD_INDEX_SELECTOR: &str = "settings-rebuild-index";
pub const EXPORT_DATABASE_SELECTOR: &str = "settings-export-database";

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

/// How the last operation of a row ended: what the row says, and the file it wrote, if any.
#[derive(Clone)]
pub(crate) struct RowResult {
    pub(crate) status: RowStatus,
    pub(crate) file: Option<PathBuf>,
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
        if self.not_started(row).is_some() {
            self.not_started = None;
        }
        cx.notify();
    }

    /// Shows how the operation of `row` ended, in place of the result before, and scrolls it into
    /// view. Gives whether the page shows the row, which a result that nobody sees needs a toast
    /// for.
    pub(crate) fn show_result(
        &mut self,
        row: Row,
        result: RowResult,
        cx: &mut Context<Self>,
    ) -> bool {
        self.begin_row(row, cx);
        self.results.push((row, result));
        let shown = self.passkey_form.is_none()
            && self
                .visible_rows(cx)
                .iter()
                .any(|(_, rows)| rows.contains(&row));
        self.reveal = shown.then_some(row);
        shown
    }

    /// `element`, which says how the operation of `row` ended, scrolled into view as it is drawn
    /// if that has just been said.
    pub(super) fn revealed(
        &self,
        row: Row,
        element: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        if self.reveal != Some(row) {
            return element.into_any_element();
        }
        let view = cx.entity();
        let scroll = self.scroll.clone();
        v_flex()
            .on_children_prepainted(move |drawn, window, cx| {
                if let Some(place) = drawn.first() {
                    scroll_to_drawn(&scroll, *place);
                }
                let view = view.clone();
                // Drawn again at the new position.
                window.defer(cx, move |_, cx| {
                    view.update(cx, |view, cx| {
                        view.reveal = None;
                        cx.notify();
                    });
                });
            })
            .child(element)
            .into_any_element()
    }

    /// How the last operation of `row` ended, as the row says it. `None` before one has ended.
    pub fn result_text(&self, row: Row) -> Option<&str> {
        self.result(row).map(|result| result.status.text.as_str())
    }

    /// How the last restore ended, for beside `heading` when it is the backup points'.
    pub(super) fn restore_line(&self, heading: &'static str) -> Option<FeedbackLine> {
        if heading != BACKUP_POINTS_HEADING {
            return None;
        }
        let status = self.result(Row::BackupPoints)?.status.clone();
        if !self.backups.is_narrow() {
            return Some(status_line(Row::BackupPoints, status));
        }
        // The heading leaves room for a word, where the sentence would be cut before it says how
        // the restore ended.
        let word = match status.tone {
            Tone::Failed => "Failed",
            Tone::Quiet | Tone::Warning => "Done",
        };
        let sentence = status.text.lines().next().unwrap_or_default().to_owned();
        let line = summed_up_line(
            settings_status_selector(Row::BackupPoints),
            Row::BackupPoints.title(),
            word.into(),
            status.text.into(),
            status.tone,
        );
        Some(line.spoken(Some(sentence.into())))
    }

    fn result(&self, row: Row) -> Option<&RowResult> {
        let (_, result) = self.results.iter().find(|(shown, _)| *shown == row)?;
        Some(result)
    }

    /// What `row` says in place of its description while an operation runs: its progress, or
    /// what the data operation that runs instead makes it wait for.
    fn pending_status(&self, row: Row) -> Option<RowStatus> {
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
            Row::RebuildIndex => &[DataOperation::BackupIndexRead, DataOperation::RebuildIndex],
            _ => &[DataOperation::BackupIndexRead],
        };
        running
            .filter(|running| !unmentioned.contains(running))
            .map(|running| RowStatus::quiet(running.wait_note()))
    }

    /// What `row` says in place of its description, as an operation row: while an operation
    /// runs, its progress or what it waits for, then why its own was not started or how it
    /// ended.
    pub(super) fn operation_status(&self, row: Row) -> Option<RowStatus> {
        self.pending_status(row)
            .or_else(|| self.not_started_status(row))
            .or_else(|| self.result(row).map(|result| result.status.clone()))
    }

    pub(super) fn not_started_status(&self, row: Row) -> Option<RowStatus> {
        self.not_started(row).map(RowStatus::failed)
    }

    /// The file the last operation of `row` wrote, while the row says how it ended.
    pub(super) fn result_file(&self, row: Row) -> Option<&Path> {
        if self.pending_status(row).is_some() {
            return None;
        }
        self.result(row)?.file.as_deref()
    }

    /// What `row` says in place of its description.
    pub fn status_text(&self, row: Row) -> Option<String> {
        self.operation_status(row).map(|status| status.text)
    }

    /// The button of an operation row, or Cancel while its operation runs, at the width Cancel
    /// needs so that swapping them moves no edge.
    pub(super) fn operation_button(
        &self,
        row: Row,
        selector: &'static str,
        label: &'static str,
        disabled: bool,
        event: SettingsEvent,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.runs_from(row) {
            return self.cancel_operation_button(cx);
        }
        action_button(
            selector,
            Button::new(selector)
                .label(label)
                .accessibility_label(row.title())
                .disabled(disabled)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone()))),
        )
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
