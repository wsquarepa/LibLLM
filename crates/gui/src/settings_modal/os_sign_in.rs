//! What the "Require OS sign-in to unlock" row says in place of its description: the install's
//! progress, why the last change failed and why the switch is locked, with what can be done
//! about a missing polkit action.

use gpui::{AnyElement, Context, div, prelude::*};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _};

use super::rows::RowStatus;
use super::{
    OS_SIGN_IN_INSTALL_SELECTOR, OS_SIGN_IN_MANUAL_STEPS_SELECTOR, OsSignInActivity, PolkitInstall,
    SettingsEvent, SettingsModal,
};
use crate::feedback_line::Tone;

/// The manual install of the polkit action in the configuration docs.
const MANUAL_STEPS_URL: &str = "https://github.com/wsquarepa/Adamantine/blob/master/docs/configuration.md#os-re-authentication";
/// The progress of the install while it runs (ADR-0012, progress).
const INSTALLING: &str = "Installing the polkit action…";

impl SettingsModal {
    /// The install's progress or why the last change was not made (ADR-0012 channel 1), then why
    /// the switch is locked, or `None` when there is nothing to say.
    pub(super) fn os_sign_in_status(&self) -> Option<RowStatus> {
        let shown = &self.os_sign_in;
        let (said, tone) = if shown.activity == OsSignInActivity::Installing {
            (Some(INSTALLING), Tone::Quiet)
        } else if let Some(problem) = &shown.problem {
            (Some(problem.as_str()), Tone::Failed)
        } else {
            (None, Tone::Long)
        };
        let reason = shown.lock.as_ref().map(|lock| lock.reason.as_str());
        let lines: Vec<&str> = said.into_iter().chain(reason).collect();
        (!lines.is_empty()).then(|| RowStatus {
            text: lines.join("\n"),
            tone,
        })
    }

    /// Install polkit action… while the action is missing, or the link to the manual steps when
    /// there is no `pkexec` to install it.
    pub(super) fn polkit_install_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (selector, button) = match self.os_sign_in.install() {
            PolkitInstall::NotOffered => return None,
            PolkitInstall::Offered => (
                OS_SIGN_IN_INSTALL_SELECTOR,
                Button::new(OS_SIGN_IN_INSTALL_SELECTOR)
                    .label("Install polkit action…")
                    .loading(self.os_sign_in.activity == OsSignInActivity::Installing)
                    .disabled(!self.os_sign_in.can_install())
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(SettingsEvent::InstallPolkitAction);
                    })),
            ),
            PolkitInstall::ManualSteps => (
                OS_SIGN_IN_MANUAL_STEPS_SELECTOR,
                Button::new(OS_SIGN_IN_MANUAL_STEPS_SELECTOR)
                    .label("Open the manual steps")
                    .on_click(|_, _, cx| cx.open_url(MANUAL_STEPS_URL)),
            ),
        };
        Some(
            div()
                .debug_selector(move || selector.to_owned())
                .flex_shrink_0()
                .child(button.link().xsmall())
                .into_any_element(),
        )
    }
}
