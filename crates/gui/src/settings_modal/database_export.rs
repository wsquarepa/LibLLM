//! The Export database… row of the Backups group: its button, and how the last export ended
//! when it did not write a copy, which the success toast reports instead.
//!
//! [`AppView`](crate::app_view::AppView) runs the export; while it runs, the row shows
//! "Exporting…" and Cancel (see [`super::row_operation`]).

use adamantine_app::data_operation::DataOperation;
use gpui::{AnyElement, App, Context, Role, div, prelude::*};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, Disableable as _};

use super::{Row, SettingsEvent, SettingsModal};
use crate::theme::type_scale::SECONDARY_SIZE;

pub const EXPORT_DATABASE_SELECTOR: &str = "settings-export-database";
const EXPORT_RESULT_ID: &str = "settings-export-database-result";
const CANCELLED: &str = "The export was cancelled. No file was written.";

/// How an export that wrote no copy ended.
#[derive(Clone, Debug)]
pub(crate) enum ExportStopped {
    Cancelled,
    /// Why the export failed or could not start.
    Failed(String),
}

/// The Export database row's own state: how the last export ended, when it wrote no copy.
#[derive(Default)]
pub(super) struct DatabaseExportRow {
    stopped: Option<ExportStopped>,
}

impl SettingsModal {
    /// What the Export database row shows of the last export that wrote no copy: that it was
    /// cancelled, or why it failed. `None` before one has ended so, and after a new one starts.
    pub fn database_export_result(&self) -> Option<String> {
        self.database_export_stop().map(|(text, _failed)| text)
    }

    /// The text of [`Self::database_export_result`], and whether it reports a failure.
    fn database_export_stop(&self) -> Option<(String, bool)> {
        self.database_export
            .stopped
            .as_ref()
            .map(|stopped| match stopped {
                ExportStopped::Cancelled => (CANCELLED.to_owned(), false),
                ExportStopped::Failed(error) => (format!("The export failed: {error}"), true),
            })
    }

    /// An export has begun: what the row showed of the last one is cleared.
    pub(crate) fn begin_database_export(&mut self, cx: &mut Context<Self>) {
        self.database_export.stopped = None;
        cx.notify();
    }

    /// An export ended without writing a copy.
    pub(crate) fn stop_database_export(&mut self, stopped: ExportStopped, cx: &mut Context<Self>) {
        self.database_export.stopped = Some(stopped);
        cx.notify();
    }

    /// The line under the row's title: the progress of the export that runs, what it waits
    /// for, or how the last one ended without a copy.
    pub(super) fn database_export_note(&self, cx: &App) -> Option<AnyElement> {
        if let Some(progress) = self.operation_progress_element(Row::ExportDatabase, cx) {
            return Some(progress);
        }
        if let Some(running) = self.backups.running()
            && running != DataOperation::BackupIndexRead
        {
            return Some(
                div()
                    .text_size(SECONDARY_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Wait for {running} to finish."))
                    .into_any_element(),
            );
        }
        let (text, failed) = self.database_export_stop()?;
        Some(
            div()
                .id(EXPORT_RESULT_ID)
                .role(Role::Status)
                .text_size(SECONDARY_SIZE)
                .text_color(if failed {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                })
                .child(text)
                .into_any_element(),
        )
    }

    /// Export…, or Cancel while the export runs. The export needs no backup index, so only a
    /// running data operation disables it.
    pub(super) fn database_export_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.runs_from(Row::ExportDatabase) {
            return self.cancel_operation_button(cx);
        }
        div()
            .debug_selector(|| EXPORT_DATABASE_SELECTOR.to_owned())
            .child(
                Button::new(EXPORT_DATABASE_SELECTOR)
                    .label("Export…")
                    .accessibility_label(Row::ExportDatabase.title())
                    .disabled(self.backups.running().is_some())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ExportDatabase))),
            )
            .into_any_element()
    }
}
