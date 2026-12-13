//! The change-passkey dialog's form: the current passkey, the new one and its confirmation.
//!
//! The form owns its masked inputs and reports a [`PasskeyDialogEvent`];
//! [`AppView`](crate::app_view::AppView) shows it in a dialog of its own or in place in
//! Settings, does the work and tells the form how it went.

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, h_flex, v_flex};
use zeroize::Zeroizing;

use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::screens::{check_new_passkey, passkey_input, take_text};

pub const PASSKEY_DIALOG_SELECTOR: &str = "passkey-dialog";
pub const PASSKEY_DIALOG_ERROR_SELECTOR: &str = "passkey-dialog-error";
pub const CHANGE_PASSKEY_SELECTOR: &str = "passkey-dialog-change";
pub const CANCEL_PASSKEY_SELECTOR: &str = "passkey-dialog-cancel";

const CURRENT_PROMPT: &str = "Enter your current passkey";
const CHANGING: &str = "Changing the passkey…";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyDialogEvent {
    /// The entries are valid, and the form is busy until it hears how the change went.
    Submit,
    Cancel,
}

pub struct PasskeyDialog {
    current: Entity<InputState>,
    new: Entity<InputState>,
    confirmation: Entity<InputState>,
    error: Option<SharedString>,
    busy: bool,
}

impl EventEmitter<PasskeyDialogEvent> for PasskeyDialog {}

impl PasskeyDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = passkey_input("Current passkey", window, cx);
        let new = passkey_input("New passkey", window, cx);
        let confirmation = passkey_input("Confirm new passkey", window, cx);
        for input in [&current, &new, &confirmation] {
            cx.subscribe_in(
                input,
                window,
                |dialog, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        dialog.submit(window, cx);
                    }
                },
            )
            .detach();
        }
        Self {
            current,
            new,
            confirmation,
            error: None,
            busy: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn current_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.current.read(cx).focus_handle(cx)
    }

    pub fn new_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.new.read(cx).focus_handle(cx)
    }

    pub fn confirmation_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.confirmation.read(cx).focus_handle(cx)
    }

    /// Asks for the change and enters the busy state, which lasts until [`Self::fail`] or the end
    /// of the form. A problem with what was typed is shown instead, and nothing is asked for.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let text = |input: &Entity<InputState>| Zeroizing::new(input.read(cx).text().to_string());
        let problem = if text(&self.current).is_empty() {
            Some((CURRENT_PROMPT, &self.current))
        } else {
            check_new_passkey(&text(&self.new), &text(&self.confirmation))
                .err()
                .map(|problem| {
                    (
                        problem.message(),
                        problem.field(&self.new, &self.confirmation),
                    )
                })
        };
        if let Some((message, field)) = problem {
            self.error = Some(message.into());
            field.update(cx, |state, cx| state.focus(window, cx));
        } else {
            self.busy = true;
            self.error = None;
            cx.emit(PasskeyDialogEvent::Submit);
        }
        cx.notify();
    }

    /// Hands over the current and the new passkey submitted, and clears the fields.
    pub fn take_entries(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Zeroizing<String>, Zeroizing<String>) {
        take_text(&self.confirmation, window, cx);
        (
            take_text(&self.current, window, cx),
            take_text(&self.new, window, cx),
        )
    }

    /// Leaves the busy state and shows why the change did not happen.
    pub fn fail(
        &mut self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.error = Some(message.into());
        self.current.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }
}

impl Render for PasskeyDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (said, tone) = if self.busy {
            (Some(CHANGING.into()), Tone::Quiet)
        } else {
            (self.error.clone(), Tone::Failed)
        };
        let line = kept_line(said.map(|said| {
            feedback_line(
                format!("{PASSKEY_DIALOG_ERROR_SELECTOR}-line"),
                "Change passkey",
                said,
                tone,
                cx,
            )
        }))
        .debug_selector(|| PASSKEY_DIALOG_ERROR_SELECTOR.to_owned());
        v_flex()
            .debug_selector(|| PASSKEY_DIALOG_SELECTOR.to_owned())
            .gap_3()
            .child("Changing the passkey re-encrypts your sessions and backups. It cannot be recovered if you forget it.")
            .child(Input::new(&self.current).disabled(self.busy))
            .child(Input::new(&self.new).disabled(self.busy))
            .child(Input::new(&self.confirmation).disabled(self.busy))
            .child(line)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        div().debug_selector(|| CANCEL_PASSKEY_SELECTOR.to_owned()).child(
                            Button::new("passkey-dialog-cancel")
                                .label("Cancel")
                                .disabled(self.busy)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(PasskeyDialogEvent::Cancel);
                                })),
                        ),
                    )
                    .child(
                        div().debug_selector(|| CHANGE_PASSKEY_SELECTOR.to_owned()).child(
                            Button::new("passkey-dialog-change")
                                .primary()
                                .label("Change passkey")
                                .disabled(self.busy)
                                .on_click(cx.listener(|dialog, _, window, cx| {
                                    dialog.submit(window, cx);
                                })),
                        ),
                    ),
            )
    }
}
