//! The form of "Check with its passkey…": one masked field for the passkey an archived chain
//! was made with.
//!
//! The form owns its input and reports a [`ChainPasskeyEvent`];
//! [`AppView`](crate::app_view::AppView) shows it in a dialog over Settings, checks the passkey
//! and tells the form how it went. The typed passkey leaves the field when it is taken, so the
//! form never holds it while it is checked.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, h_flex, v_flex};
use zeroize::Zeroizing;

use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::keyboard::CONFIRMATION_CONTEXT;
use crate::screens::{passkey_input, take_text};

pub const CHAIN_PASSKEY_DIALOG_SELECTOR: &str = "chain-passkey-dialog";
pub const CHAIN_PASSKEY_ERROR_SELECTOR: &str = "chain-passkey-error";
pub const CHAIN_PASSKEY_CHECK_SELECTOR: &str = "chain-passkey-check";
pub const CHAIN_PASSKEY_CANCEL_SELECTOR: &str = "chain-passkey-cancel";

const EMPTY_PROMPT: &str = "Enter the passkey this chain was made with.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainPasskeyEvent {
    Submit,
    Cancel,
}

pub struct ChainPasskeyDialog {
    /// The backup point whose chain is checked.
    point_id: String,
    passkey: Entity<InputState>,
    error: Option<SharedString>,
    busy: bool,
}

impl EventEmitter<ChainPasskeyEvent> for ChainPasskeyDialog {}

impl ChainPasskeyDialog {
    pub fn new(point_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let passkey = passkey_input("Passkey", window, cx);
        cx.subscribe_in(&passkey, window, |dialog, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                dialog.submit_requested(cx);
            }
        })
        .detach();
        Self {
            point_id,
            passkey,
            error: None,
            busy: false,
        }
    }

    pub fn point_id(&self) -> &str {
        &self.point_id
    }

    /// Whether the passkey is being checked.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_masked(&self, cx: &App) -> bool {
        self.passkey.read(cx).presentation().is_masked()
    }

    pub fn passkey_focus(&self, cx: &App) -> FocusHandle {
        self.passkey.read(cx).focus_handle(cx)
    }

    fn submit_requested(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ChainPasskeyEvent::Submit);
        }
    }

    /// Hands over the typed passkey, clears the field and enters the busy state. An empty field
    /// is refused in the form and gives `None`.
    pub fn take_passkey(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Zeroizing<String>> {
        if self.passkey.read(cx).text().len() == 0 {
            self.error = Some(EMPTY_PROMPT.into());
            cx.notify();
            return None;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        Some(take_text(&self.passkey, window, cx))
    }

    /// Leaves the busy state and shows why the passkey was not accepted.
    pub fn fail(
        &mut self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.error = Some(message.into());
        self.passkey.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }
}

impl Render for ChainPasskeyDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = kept_line(self.error.clone().map(|message| {
            feedback_line(
                format!("{CHAIN_PASSKEY_ERROR_SELECTOR}-line"),
                "Check with its passkey",
                message,
                Tone::Failed,
                cx,
            )
        }))
        .debug_selector(|| CHAIN_PASSKEY_ERROR_SELECTOR.to_owned());
        v_flex()
            .debug_selector(|| CHAIN_PASSKEY_DIALOG_SELECTOR.to_owned())
            .key_context(CONFIRMATION_CONTEXT)
            .gap_3()
            .child(
                "This chain was made under an earlier passkey. The passkey is used for this \
                 check only and is not kept.",
            )
            .child(
                Input::new(&self.passkey)
                    .disabled(self.busy)
                    .aria_label("Passkey of the chain"),
            )
            .child(error)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        div()
                            .debug_selector(|| CHAIN_PASSKEY_CANCEL_SELECTOR.to_owned())
                            .child(
                                Button::new("chain-passkey-cancel")
                                    .label("Cancel")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ChainPasskeyEvent::Cancel);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| CHAIN_PASSKEY_CHECK_SELECTOR.to_owned())
                            .child(
                                Button::new("chain-passkey-check")
                                    .primary()
                                    .label("Check")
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
