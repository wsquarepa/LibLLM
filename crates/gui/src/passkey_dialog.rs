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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyDialogEvent {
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
            cx.subscribe_in(input, window, |dialog, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    dialog.submit_requested(cx);
                }
            })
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

    fn submit_requested(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(PasskeyDialogEvent::Submit);
        }
    }

    /// Validates the entries. On success hands over the current and the new passkey, clears the
    /// fields and enters the busy state. On a problem shows it, keeps what was typed and
    /// returns `None`.
    pub fn take_entries(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Zeroizing<String>, Zeroizing<String>)> {
        let current = Zeroizing::new(self.current.read(cx).text().to_string());
        let new = Zeroizing::new(self.new.read(cx).text().to_string());
        let confirmation = Zeroizing::new(self.confirmation.read(cx).text().to_string());
        let problem = if current.is_empty() {
            Some((CURRENT_PROMPT, &self.current))
        } else {
            check_new_passkey(&new, &confirmation).err().map(|problem| {
                (
                    problem.message(),
                    problem.field(&self.new, &self.confirmation),
                )
            })
        };
        if let Some((message, field)) = problem {
            self.error = Some(message.into());
            field.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
            return None;
        }
        drop(confirmation);
        take_text(&self.confirmation, window, cx);
        self.busy = true;
        self.error = None;
        cx.notify();
        Some((
            take_text(&self.current, window, cx),
            take_text(&self.new, window, cx),
        ))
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
        let error = kept_line(self.error.clone().map(|message| {
            feedback_line(
                format!("{PASSKEY_DIALOG_ERROR_SELECTOR}-line"),
                "Change passkey",
                message,
                Tone::Failed,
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
            .child(error)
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
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(cx.listener(|dialog, _, _, cx| {
                                    dialog.submit_requested(cx);
                                })),
                        ),
                    ),
            )
    }
}
