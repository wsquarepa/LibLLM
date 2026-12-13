//! The Verify row of the Backups group: the Full check option and Verify. The result of the
//! last check, which "Check with its passkey…" on an archived point shows here too, is the
//! row's result (see [`super::row_operation`]).
//!
//! [`AppView`](crate::app_view::AppView) runs the check; while it runs, the row shows its
//! progress and Cancel (see [`super::row_operation`]).

use adamantine_app::backup_verify::VerifyScope;
use gpui::{AnyElement, Context, div, prelude::*};
use gpui_component::checkbox::Checkbox;
use gpui_component::{Disableable as _, h_flex};

use super::{Row, SettingsEvent, SettingsModal};

pub const VERIFY_SELECTOR: &str = "settings-verify";
pub const FULL_CHECK_SELECTOR: &str = "settings-full-check";

impl SettingsModal {
    /// The Full check option and Verify, or Cancel while the check runs.
    pub(super) fn verify_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.runs_from(Row::Verify);
        let scope = if self.full_check {
            VerifyScope::Full
        } else {
            VerifyScope::Files
        };
        let button = self.operation_button(
            Row::Verify,
            VERIFY_SELECTOR,
            "Verify",
            self.backups.actions_blocked(),
            SettingsEvent::Verify(scope),
            cx,
        );
        h_flex()
            .gap_3()
            .child(
                div()
                    .debug_selector(|| FULL_CHECK_SELECTOR.to_owned())
                    .child(
                        Checkbox::new(FULL_CHECK_SELECTOR)
                            .label("Full check")
                            .checked(self.full_check)
                            .disabled(running)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.full_check = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .child(button)
            .into_any_element()
    }
}
