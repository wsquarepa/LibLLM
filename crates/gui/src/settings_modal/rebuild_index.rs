//! The Rebuild index row of the Backups group: its button. The result of the last rebuild is
//! the row's result (see [`super::row_operation`]).
//!
//! [`AppView`](crate::app_view::AppView) runs the rebuild; while it runs, the row shows its
//! progress and Cancel (see [`super::row_operation`]).

use gpui::{AnyElement, Context};
use gpui_component::Disableable as _;
use gpui_component::button::Button;

use super::row_operation::action_button;
use super::{Row, SettingsEvent, SettingsModal};

pub const REBUILD_INDEX_SELECTOR: &str = "settings-rebuild-index";

impl SettingsModal {
    /// Rebuild index, or Cancel while the rebuild runs.
    pub(super) fn rebuild_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.runs_from(Row::RebuildIndex) {
            return self.cancel_operation_button(cx);
        }
        action_button(
            REBUILD_INDEX_SELECTOR,
            Button::new(REBUILD_INDEX_SELECTOR)
                .label("Rebuild")
                .accessibility_label(Row::RebuildIndex.title())
                .disabled(self.backups.actions_blocked())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::RebuildIndex))),
        )
    }
}
