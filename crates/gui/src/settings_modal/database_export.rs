//! The Export database… row of the Backups group: its button. How the last export ended is the
//! row's result (see [`super::row_operation`]).
//!
//! [`AppView`](crate::app_view::AppView) runs the export; while it runs, the row shows
//! "Exporting…" and Cancel (see [`super::row_operation`]).

use gpui::{AnyElement, Context};
use gpui_component::Disableable as _;
use gpui_component::button::Button;

use super::row_operation::action_button;
use super::{Row, SettingsEvent, SettingsModal};

pub const EXPORT_DATABASE_SELECTOR: &str = "settings-export-database";

impl SettingsModal {
    /// Export…, or Cancel while the export runs. The export needs no backup index, so only a
    /// running data operation disables it.
    pub(super) fn database_export_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.runs_from(Row::ExportDatabase) {
            return self.cancel_operation_button(cx);
        }
        action_button(
            EXPORT_DATABASE_SELECTOR,
            Button::new(EXPORT_DATABASE_SELECTOR)
                .label("Export…")
                .accessibility_label(Row::ExportDatabase.title())
                .disabled(self.backups.running().is_some())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ExportDatabase))),
        )
    }
}
