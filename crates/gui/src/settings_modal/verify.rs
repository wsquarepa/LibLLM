//! The Verify row of the Backups group: the Full check option, Verify, and the result of the
//! last check, which "Check with its passkey…" on an archived point shows here too.
//!
//! [`AppView`](crate::app_view::AppView) runs the check; while it runs, the row shows its
//! progress and Cancel (see [`super::row_operation`]).

use adamantine_app::backup_verify::{VerifyReport, VerifyScope};
use adamantine_app::data_operation::DataOperation;
use gpui::{AnyElement, App, Context, Role, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::checkbox::Checkbox;
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};

use super::{Row, SettingsEvent, SettingsModal};
use crate::theme::type_scale::SECONDARY_SIZE;

pub const VERIFY_SELECTOR: &str = "settings-verify";
pub const FULL_CHECK_SELECTOR: &str = "settings-full-check";
const VERIFY_RESULT_ID: &str = "settings-verify-result";
/// The result scrolls past this height, so a long list of errors keeps the rows below in reach.
const RESULT_MAX_HEIGHT: gpui::Pixels = px(160.);

/// The Verify row's own state.
#[derive(Default)]
pub(super) struct VerifyRow {
    full: bool,
    /// The outcome of the last check: its report, or why it could not run.
    result: Option<Result<VerifyReport, String>>,
}

impl SettingsModal {
    /// What the Verify row shows of the last check: the report's summary and then every
    /// archived chain left out and every error, one per line, or why it could not run. `None`
    /// before a check has ended.
    pub fn verify_result(&self) -> Option<String> {
        self.verify.result.as_ref().map(|result| match result {
            Ok(report) => report.details(),
            Err(error) => format!("The check failed: {error}"),
        })
    }

    /// A check has started: the result shown before is cleared.
    pub(crate) fn begin_verify(&mut self, cx: &mut Context<Self>) {
        self.verify.result = None;
        cx.notify();
    }

    /// A check has ended, with its report or why it could not run.
    pub(crate) fn finish_verify(
        &mut self,
        result: anyhow::Result<VerifyReport>,
        cx: &mut Context<Self>,
    ) {
        self.verify.result = Some(result.map_err(|error| format!("{error:#}")));
        cx.notify();
    }

    /// The line under the Verify row's title: the progress of the check that runs, what it
    /// waits for, or the result of the last one.
    pub(super) fn verify_note(&self, cx: &App) -> Option<AnyElement> {
        if let Some(progress) = self.operation_progress_element(Row::Verify, cx) {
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
        let failed = match self.verify.result.as_ref()? {
            Ok(report) => !report.errors.is_empty(),
            Err(_) => true,
        };
        let text = self.verify_result()?;
        Some(
            v_flex()
                .id(VERIFY_RESULT_ID)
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

    /// The Full check option and Verify, or Cancel while the check runs.
    pub(super) fn verify_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.runs_from(Row::Verify);
        let button = if running {
            self.cancel_operation_button(cx)
        } else {
            let full = self.verify.full;
            div()
                .debug_selector(|| VERIFY_SELECTOR.to_owned())
                .child(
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
                .into_any_element()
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
