//! The notes under the "Require OS sign-in to unlock" row: why it is locked, what can be done
//! about a missing polkit action, the install's progress, and why the last change failed.

use gpui::{AnyElement, App, Context, Role, div, prelude::*};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};

use super::{
    OS_SIGN_IN_INSTALL_SELECTOR, OS_SIGN_IN_MANUAL_STEPS_SELECTOR, OS_SIGN_IN_PROBLEM_SELECTOR,
    OS_SIGN_IN_PROGRESS_SELECTOR, OsSignInActivity, PolkitInstall, SettingsEvent, SettingsModal,
};
use crate::theme::type_scale::SECONDARY_SIZE;

/// The manual install of the polkit action in the configuration docs.
const MANUAL_STEPS_URL: &str = "https://github.com/wsquarepa/Adamantine/blob/master/docs/configuration.md#os-re-authentication";
const NOTE_GAP: gpui::Pixels = gpui::px(4.);

impl SettingsModal {
    /// The row's notes below `locked_note`, its lock reason, or none when there is nothing to
    /// say.
    pub(super) fn os_sign_in_notes(
        &self,
        locked_note: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let notes: Vec<AnyElement> = [
            locked_note,
            self.polkit_install_control(cx),
            self.polkit_install_progress(cx),
            self.os_sign_in_problem(cx),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!notes.is_empty()).then(|| {
            v_flex()
                .items_start()
                .gap(NOTE_GAP)
                .children(notes)
                .into_any_element()
        })
    }

    /// Install polkit action… while the action is missing, or the link to the manual steps when
    /// there is no `pkexec` to install it.
    fn polkit_install_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let control = match self.os_sign_in.install() {
            PolkitInstall::NotOffered => return None,
            PolkitInstall::Offered => div()
                .debug_selector(|| OS_SIGN_IN_INSTALL_SELECTOR.to_owned())
                .child(
                    Button::new(OS_SIGN_IN_INSTALL_SELECTOR)
                        .small()
                        .label("Install polkit action…")
                        .loading(self.os_sign_in.activity == OsSignInActivity::Installing)
                        .disabled(!self.os_sign_in.can_install())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::InstallPolkitAction);
                        })),
                ),
            PolkitInstall::ManualSteps => div()
                .debug_selector(|| OS_SIGN_IN_MANUAL_STEPS_SELECTOR.to_owned())
                .child(
                    Button::new(OS_SIGN_IN_MANUAL_STEPS_SELECTOR)
                        .link()
                        .label("Open the manual steps")
                        .on_click(|_, _, cx| cx.open_url(MANUAL_STEPS_URL)),
                ),
        };
        Some(control.into_any_element())
    }

    /// The progress of the install while it runs (ADR-0012, progress).
    fn polkit_install_progress(&self, cx: &App) -> Option<AnyElement> {
        (self.os_sign_in.activity == OsSignInActivity::Installing).then(|| {
            div()
                .id(OS_SIGN_IN_PROGRESS_SELECTOR)
                .debug_selector(|| OS_SIGN_IN_PROGRESS_SELECTOR.to_owned())
                .role(Role::Status)
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().muted_foreground)
                .child("Installing the polkit action…")
                .into_any_element()
        })
    }

    /// Why the last change or install was not made (ADR-0012 channel 1).
    fn os_sign_in_problem(&self, cx: &App) -> Option<AnyElement> {
        self.os_sign_in.problem.clone().map(|problem| {
            div()
                .debug_selector(|| OS_SIGN_IN_PROBLEM_SELECTOR.to_owned())
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().danger)
                .child(problem)
                .into_any_element()
        })
    }
}
