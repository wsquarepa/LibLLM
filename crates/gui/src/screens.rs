//! The screens shown before the three-pane layout: first-run set-up, unlock, and start-up errors.
//!
//! A screen owns its inputs and what it displays, and reports what the user asked for as a
//! [`ScreenEvent`]. [`AppView`](crate::app_view::AppView) owns the data directory and does the
//! work, then tells the screen how it went.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use zeroize::Zeroizing;

pub const UNLOCK_SELECTOR: &str = "unlock-screen";
pub const UNLOCK_ERROR_SELECTOR: &str = "unlock-error";
pub const FIRST_RUN_SELECTOR: &str = "first-run-screen";
pub const FIRST_RUN_ERROR_SELECTOR: &str = "first-run-error";
pub const ERROR_SELECTOR: &str = "error-screen";

pub const WRONG_PASSKEY_MESSAGE: &str = "Wrong passkey";
pub const PLAINTEXT_WARNING: &str =
    "Your chats are stored unencrypted; anyone with access to this device can read them.";

const FORM_WIDTH: gpui::Pixels = px(380.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenEvent {
    /// The unlock screen's passkey was submitted.
    Unlock,
    /// The first-run screen's passkey form was submitted.
    SetPasskey,
    /// The first-run screen chose to go without encryption.
    UsePlaintext,
    Retry,
}

/// Why two passkey entries cannot be accepted as a new passkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PasskeyProblem {
    Empty,
    Mismatch,
}

impl PasskeyProblem {
    fn message(self) -> &'static str {
        match self {
            Self::Empty => "Enter a passkey",
            Self::Mismatch => "The passkeys do not match",
        }
    }
}

fn check_new_passkey(passkey: &str, confirmation: &str) -> Result<(), PasskeyProblem> {
    if passkey.is_empty() {
        Err(PasskeyProblem::Empty)
    } else if passkey != confirmation {
        Err(PasskeyProblem::Mismatch)
    } else {
        Ok(())
    }
}

fn passkey_input(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<impl Sized + 'static>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder(placeholder)
    })
}

/// Moves the typed passkey out of `input` into a zeroizing string and clears the field.
fn take_text(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Zeroizing<String> {
    let text = Zeroizing::new(input.read(cx).text().to_string());
    input.update(cx, |state, cx| state.set_value("", window, cx));
    text
}

fn error_line(message: Option<&SharedString>, selector: &'static str, cx: &gpui::App) -> gpui::Div {
    let line = div().debug_selector(|| selector.to_owned()).min_h(px(20.));
    match message {
        Some(message) => line.text_color(cx.theme().danger).child(message.clone()),
        None => line,
    }
}

fn centred_form(selector: &'static str, cx: &gpui::App) -> gpui::Div {
    v_flex()
        .debug_selector(|| selector.to_owned())
        .size_full()
        .items_center()
        .justify_center()
        .bg(cx.theme().background)
        .text_color(cx.theme().foreground)
}

pub struct UnlockScreen {
    passkey: Entity<InputState>,
    error: Option<SharedString>,
    busy: bool,
}

impl EventEmitter<ScreenEvent> for UnlockScreen {}

impl UnlockScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let passkey = passkey_input("Passkey", window, cx);
        cx.subscribe_in(&passkey, window, |screen, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                screen.submit_requested(cx);
            }
        })
        .detach();
        passkey.update(cx, |state, cx| state.focus(window, cx));
        Self {
            passkey,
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

    pub fn passkey_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.passkey.read(cx).focus_handle(cx)
    }

    fn submit_requested(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ScreenEvent::Unlock);
        }
    }

    /// Shows the screen as busy while a passkey is obtained without the user typing it.
    pub fn begin_automatic_unlock(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
    }

    /// Hands over the typed passkey, clears the field and enters the busy state.
    pub fn take_passkey(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Zeroizing<String> {
        self.busy = true;
        self.error = None;
        cx.notify();
        take_text(&self.passkey, window, cx)
    }

    /// Leaves the busy state with `message` shown, and puts the cursor back in the field.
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

impl Render for UnlockScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        centred_form(UNLOCK_SELECTOR, cx).child(
            v_flex()
                .w(FORM_WIDTH)
                .gap_3()
                .child(
                    div()
                        .text_xl()
                        .font_semibold()
                        .child("Unlock Adamantine Chat"),
                )
                .child(Input::new(&self.passkey))
                .child(error_line(self.error.as_ref(), UNLOCK_ERROR_SELECTOR, cx))
                .child(
                    Button::new("unlock")
                        .primary()
                        .label(if self.busy { "Unlocking..." } else { "Unlock" })
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|screen, _, _, cx| screen.submit_requested(cx))),
                ),
        )
    }
}

pub struct FirstRunScreen {
    passkey: Entity<InputState>,
    confirmation: Entity<InputState>,
    error: Option<SharedString>,
    busy: bool,
}

impl EventEmitter<ScreenEvent> for FirstRunScreen {}

impl FirstRunScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let passkey = passkey_input("Passkey", window, cx);
        let confirmation = passkey_input("Confirm passkey", window, cx);
        for input in [&passkey, &confirmation] {
            cx.subscribe_in(input, window, |screen, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    screen.set_passkey_requested(cx);
                }
            })
            .detach();
        }
        passkey.update(cx, |state, cx| state.focus(window, cx));
        Self {
            passkey,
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

    pub fn passkey_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.passkey.read(cx).focus_handle(cx)
    }

    pub fn confirmation_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.confirmation.read(cx).focus_handle(cx)
    }

    fn set_passkey_requested(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ScreenEvent::SetPasskey);
        }
    }

    fn use_plaintext_requested(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ScreenEvent::UsePlaintext);
        }
    }

    /// Validates the two entries. On success hands over the passkey, clears both fields and
    /// enters the busy state. On a problem shows it, keeps what was typed and returns `None`.
    pub fn take_new_passkey(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Zeroizing<String>> {
        let passkey = Zeroizing::new(self.passkey.read(cx).text().to_string());
        let confirmation = Zeroizing::new(self.confirmation.read(cx).text().to_string());
        if let Err(problem) = check_new_passkey(&passkey, &confirmation) {
            self.error = Some(problem.message().into());
            let field = match problem {
                PasskeyProblem::Empty => &self.passkey,
                PasskeyProblem::Mismatch => &self.confirmation,
            };
            field.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
            return None;
        }
        drop(confirmation);
        take_text(&self.confirmation, window, cx);
        self.busy = true;
        self.error = None;
        cx.notify();
        Some(take_text(&self.passkey, window, cx))
    }

    /// Enters the busy state for a plaintext set-up.
    pub fn begin_plaintext(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
    }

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

impl Render for FirstRunScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        centred_form(FIRST_RUN_SELECTOR, cx).child(
            v_flex()
                .w(FORM_WIDTH)
                .gap_3()
                .child(
                    div()
                        .text_xl()
                        .font_semibold()
                        .child("Welcome to Adamantine Chat"),
                )
                .child(
                    "Set a passkey to encrypt your chats. It cannot be recovered if you forget it.",
                )
                .child(Input::new(&self.passkey))
                .child(Input::new(&self.confirmation))
                .child(error_line(
                    self.error.as_ref(),
                    FIRST_RUN_ERROR_SELECTOR,
                    cx,
                ))
                .child(
                    Button::new("set-passkey")
                        .primary()
                        .label("Set a passkey")
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|screen, _, _, cx| screen.set_passkey_requested(cx))),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            Button::new("use-plaintext")
                                .label("Use without encryption")
                                .disabled(self.busy)
                                .on_click(cx.listener(|screen, _, _, cx| {
                                    screen.use_plaintext_requested(cx)
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(PLAINTEXT_WARNING),
                        ),
                ),
        )
    }
}

pub struct ErrorScreen {
    message: SharedString,
    can_retry: bool,
}

impl EventEmitter<ScreenEvent> for ErrorScreen {}

impl ErrorScreen {
    pub fn new(message: impl Into<SharedString>, can_retry: bool) -> Self {
        Self {
            message: message.into(),
            can_retry,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn can_retry(&self) -> bool {
        self.can_retry
    }
}

impl Render for ErrorScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut buttons = h_flex().gap_2();
        if self.can_retry {
            buttons = buttons.child(
                Button::new("retry")
                    .primary()
                    .label("Retry")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ScreenEvent::Retry))),
            );
        }
        buttons = buttons.child(
            Button::new("quit")
                .label("Quit")
                .on_click(|_, _, cx| cx.quit()),
        );
        centred_form(ERROR_SELECTOR, cx).child(
            v_flex()
                .w(FORM_WIDTH)
                .gap_3()
                .child(
                    div()
                        .text_xl()
                        .font_semibold()
                        .child("Adamantine Chat cannot start"),
                )
                .child(self.message.clone())
                .child(buttons),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{PasskeyProblem, check_new_passkey};

    #[test]
    fn a_new_passkey_must_be_non_empty_and_confirmed() {
        assert_eq!(check_new_passkey("", ""), Err(PasskeyProblem::Empty));
        assert_eq!(check_new_passkey("a", "b"), Err(PasskeyProblem::Mismatch));
        assert_eq!(check_new_passkey("a", ""), Err(PasskeyProblem::Mismatch));
        assert_eq!(check_new_passkey("a", "a"), Ok(()));
    }
}
