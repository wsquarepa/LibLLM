//! The Verify row of the Backups group: the Full check option and Verify. The result of the
//! last check, which "Check with its passkey…" on an archived point shows here too, is the
//! row's result (see [`super::row_operation`]).
//!
//! [`AppView`](crate::app_view::AppView) runs the check; while it runs, the row shows its
//! progress and Cancel (see [`super::row_operation`]).

use adamantine_app::backup_verify::VerifyScope;
use gpui::{AnyElement, Context, div, prelude::*};
use gpui_component::button::Button;
use gpui_component::checkbox::Checkbox;
use gpui_component::{Disableable as _, h_flex};

use super::row_operation::action_button;
use super::{Row, SettingsEvent, SettingsModal};

pub const VERIFY_SELECTOR: &str = "settings-verify";
pub const FULL_CHECK_SELECTOR: &str = "settings-full-check";

/// The Verify row's own state: whether the next check is a full one.
#[derive(Default)]
pub(super) struct VerifyRow {
    full: bool,
}

impl SettingsModal {
    /// The Full check option and Verify, or Cancel while the check runs.
    pub(super) fn verify_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.runs_from(Row::Verify);
        let button = if running {
            self.cancel_operation_button(cx)
        } else {
            let full = self.verify.full;
            action_button(
                VERIFY_SELECTOR,
                Button::new(VERIFY_SELECTOR)
                    .label("Verify")
                    .accessibility_label(Row::Verify.title())
                    .disabled(self.backups.actions_blocked())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SettingsEvent::Verify(if full {
                            VerifyScope::Full
                        } else {
                            VerifyScope::Files
                        }));
                    })),
            )
        };
        h_flex()
            .gap_3()
            .child(
                div()
                    .debug_selector(|| FULL_CHECK_SELECTOR.to_owned())
                    .child(
                        Checkbox::new(FULL_CHECK_SELECTOR)
                            .label("Full check")
                            .checked(self.verify.full)
                            .disabled(running)
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.verify.full = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .child(button)
            .into_any_element()
    }
}
