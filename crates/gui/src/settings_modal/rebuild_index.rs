//! The Rebuild index row of the Backups group: its button and the result of the last rebuild.
//!
//! [`AppView`](crate::app_view::AppView) runs the rebuild; while it runs, the row shows its
//! progress and Cancel (see [`super::row_operation`]).

use adamantine_app::backup_rebuild::RebuildReport;
use adamantine_app::data_operation::DataOperation;
use gpui::{AnyElement, App, Context, Role, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme as _, Disableable as _, v_flex};

use super::{Row, SettingsEvent, SettingsModal};
use crate::theme::type_scale::SECONDARY_SIZE;

pub const REBUILD_INDEX_SELECTOR: &str = "settings-rebuild-index";
const REBUILD_RESULT_ID: &str = "settings-rebuild-result";
/// The result scrolls past this height, so a long list of warnings keeps the rows below in
/// reach.
const RESULT_MAX_HEIGHT: gpui::Pixels = px(160.);

/// The Rebuild index row's own state: the outcome of the last rebuild, its report or why it
/// could not run.
#[derive(Default)]
pub(super) struct RebuildRow {
    result: Option<Result<RebuildReport, String>>,
}

impl SettingsModal {
    /// What the Rebuild index row shows of the last rebuild: the report's summary, where the
    /// old index was copied and every file that could not be used, one per line, or why it
    /// could not run. `None` before a rebuild has ended.
    pub fn rebuild_result(&self) -> Option<String> {
        self.rebuild.result.as_ref().map(|result| match result {
            Ok(report) => report.details(),
            Err(error) => format!("The rebuild failed: {error}"),
        })
    }

    /// A rebuild has started: the result shown before is cleared.
    pub(crate) fn begin_rebuild(&mut self, cx: &mut Context<Self>) {
        self.rebuild.result = None;
        cx.notify();
    }

    /// A rebuild has ended, with its report or why it could not run.
    pub(crate) fn finish_rebuild(
        &mut self,
        result: anyhow::Result<RebuildReport>,
        cx: &mut Context<Self>,
    ) {
        self.rebuild.result = Some(result.map_err(|error| format!("{error:#}")));
        cx.notify();
    }

    /// The line under the Rebuild index row's title: the progress of the rebuild that runs,
    /// what it waits for, or the result of the last one.
    pub(super) fn rebuild_note(&self, cx: &App) -> Option<AnyElement> {
        if let Some(progress) = self.operation_progress_element(Row::RebuildIndex, cx) {
            return Some(progress);
        }
        if let Some(running) = self.backups.running()
            && !matches!(
                running,
                DataOperation::BackupIndexRead | DataOperation::RebuildIndex
            )
        {
            return Some(
                div()
                    .text_size(SECONDARY_SIZE)
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Wait for {running} to finish."))
                    .into_any_element(),
            );
        }
        let failed = self.rebuild.result.as_ref()?.is_err();
        let text = self.rebuild_result()?;
        Some(
            v_flex()
                .id(REBUILD_RESULT_ID)
                .role(Role::Status)
                .max_h(RESULT_MAX_HEIGHT)
                .overflow_y_scroll()
                .text_size(SECONDARY_SIZE)
                .text_color(if failed {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                })
                .children(text.lines().map(|line| div().child(line.to_owned())))
                .into_any_element(),
        )
    }

    /// Rebuild index, or Cancel while the rebuild runs.
    pub(super) fn rebuild_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.runs_from(Row::RebuildIndex) {
            return self.cancel_operation_button(cx);
        }
        div()
            .debug_selector(|| REBUILD_INDEX_SELECTOR.to_owned())
            .child(
                Button::new(REBUILD_INDEX_SELECTOR)
                    .label("Rebuild")
                    .accessibility_label(Row::RebuildIndex.title())
                    .disabled(self.backups.actions_blocked())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::RebuildIndex))),
            )
            .into_any_element()
    }
}
