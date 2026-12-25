//! The screens shown before the three-pane layout: first-run set-up, unlock, and start-up errors.
//!
//! A screen owns its inputs and what it displays, and reports what the user asked for as a
//! [`ScreenEvent`]. [`AppView`](crate::app_view::AppView) owns the data directory and does the
//! work, then tells the screen how it went.

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use zeroize::Zeroizing;

use crate::feedback_line::{Tone, kept_line, summed_up_line};

pub const UNLOCK_SELECTOR: &str = "unlock-screen";
pub const UNLOCK_ERROR_SELECTOR: &str = "unlock-error";
pub const FIRST_RUN_SELECTOR: &str = "first-run-screen";
pub const FIRST_RUN_FORM_SELECTOR: &str = "first-run-form";
pub const FIRST_RUN_ERROR_SELECTOR: &str = "first-run-error";
pub const SET_PASSKEY_SELECTOR: &str = "set-passkey";
pub const USE_PLAINTEXT_SELECTOR: &str = "use-plaintext";
pub const ERROR_SELECTOR: &str = "error-screen";
pub const ERROR_TITLE_SELECTOR: &str = "error-title";
pub const QUIT_SELECTOR: &str = "error-quit";
pub const REMEMBER_SELECTOR: &str = "remember-device";
pub const REMEMBER_NOTE_SELECTOR: &str = "remember-device-note";
pub const UNLOCK_BUTTON_SELECTOR: &str = "unlock-button";
pub const TYPE_PASSKEY_SELECTOR: &str = "type-passkey-instead";

pub const REMEMBER_LABEL: &str = "Remember on this device";
/// Where the remembered keys go and who can read them, which differs by platform.
pub const REMEMBER_NOTE: &str = if cfg!(target_os = "linux") {
    "Any program you run can read the remembered keys from the system keyring."
} else if cfg!(target_os = "macos") {
    "The keys are stored in Keychain."
} else {
    "The keys are stored in Credential Manager."
};

pub const WRONG_PASSKEY_MESSAGE: &str = "Wrong passkey";
/// What the Unlock button says while an earlier attempt, given up on, still has the database.
pub const FINISHING_EARLIER_ATTEMPT: &str = "Finishing the earlier attempt…";
const UNLOCKING: &str = "Unlocking…";
pub const PLAINTEXT_WARNING: &str = "Anyone with access to this device can read your sessions.";

const FORM_WIDTH: gpui::Pixels = px(380.);
/// Between the parts of a form.
const FORM_GAP: gpui::Pixels = px(12.);
/// Between two fields that are filled in together.
const PAIR_GAP: gpui::Pixels = px(6.);
/// Before a choice that takes the place of the form above it.
const CHOICE_GAP: gpui::Pixels = px(24.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenEvent {
    /// The unlock screen's passkey was submitted.
    Unlock,
    /// The first-run screen's passkey form was submitted.
    SetPasskey,
    /// The first-run screen chose to go without encryption.
    UsePlaintext,
    /// The unlock screen gave up waiting for a passkey source and let the user type.
    TypePasskey,
    Retry,
    /// The error screen's Quit was pressed.
    Quit,
}

/// Why two passkey entries cannot be accepted as a new passkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasskeyProblem {
    Empty,
    Mismatch,
}

impl PasskeyProblem {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Empty => "Enter a passkey",
            Self::Mismatch => "The passkeys do not match",
        }
    }

    /// The field that has to be corrected: the passkey itself when it is empty, otherwise the
    /// confirmation.
    pub(crate) fn field<'a>(
        self,
        passkey: &'a Entity<InputState>,
        confirmation: &'a Entity<InputState>,
    ) -> &'a Entity<InputState> {
        match self {
            Self::Empty => passkey,
            Self::Mismatch => confirmation,
        }
    }
}

pub(crate) fn check_new_passkey(passkey: &str, confirmation: &str) -> Result<(), PasskeyProblem> {
    if passkey.is_empty() {
        Err(PasskeyProblem::Empty)
    } else if passkey != confirmation {
        Err(PasskeyProblem::Mismatch)
    } else {
        Ok(())
    }
}

pub(crate) fn passkey_input(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder(placeholder)
    })
}

/// The field of `state` for a passkey or another credential. Text pasted into it loses its line
/// ends, which come along when it is copied from a terminal or a file and which the toolkit would
/// turn into spaces, unseen in a masked field. Every other space is kept as part of the credential.
pub(crate) fn credential_field(state: &Entity<InputState>) -> Input {
    let pasted_into = state.clone();
    Input::new(state).on_paste(move |clipboard, window, cx| {
        let Some(text) = clipboard.text().filter(|text| text.contains(['\r', '\n'])) else {
            return false;
        };
        let line = text.replace(['\r', '\n'], "");
        if !line.is_empty() {
            pasted_into.update(cx, |state, cx| state.replace(line, window, cx));
        }
        true
    })
}

/// A [`passkey_input`] of the form `T`, in which Enter does `submit`. Typing in it clears the
/// form's `error`, which was about what was typed before.
pub(crate) fn submitting_passkey_input<T: 'static>(
    placeholder: &'static str,
    submit: fn(&mut T, &mut Window, &mut Context<T>),
    error: fn(&mut T) -> &mut Option<SharedString>,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Entity<InputState> {
    let input = passkey_input(placeholder, window, cx);
    cx.subscribe_in(
        &input,
        window,
        move |form, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => submit(form, window, cx),
            InputEvent::Change => {
                *error(form) = None;
                cx.notify();
            }
            InputEvent::Focus | InputEvent::Blur => {}
        },
    )
    .detach();
    input
}

/// Moves the typed passkey out of `input` into a zeroizing string and clears the field.
pub(crate) fn take_text(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Zeroizing<String> {
    let text = Zeroizing::new(input.read(cx).text().to_string());
    input.update(cx, |state, cx| state.set_value("", window, cx));
    text
}

/// The "Remember on this device" checkbox and the note on what it stores. `toggle` flips the state.
fn remember_option(
    checked: bool,
    toggle: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &gpui::App,
) -> gpui::Div {
    v_flex()
        .gap_1()
        .child(
            div().debug_selector(|| REMEMBER_SELECTOR.to_owned()).child(
                Checkbox::new("remember-device")
                    .label(REMEMBER_LABEL)
                    .checked(checked)
                    .on_click(move |_, window, cx| toggle(window, cx)),
            ),
        )
        .child(
            div()
                .debug_selector(|| REMEMBER_NOTE_SELECTOR.to_owned())
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(REMEMBER_NOTE),
        )
}

/// The line of a passkey form named `selector`, kept for what it `said` last, whose Details are
/// titled `title`. A wrong passkey is the title of its own Details, which say only what to do
/// about it.
fn said_line(said: Option<SharedString>, title: &'static str, selector: &'static str) -> gpui::Div {
    let line = said.map(|said| {
        let (title, details) = match said.split_once('\n') {
            Some((WRONG_PASSKEY_MESSAGE, advice)) => (WRONG_PASSKEY_MESSAGE, advice.into()),
            _ => (title, said.clone()),
        };
        let summary = said.lines().next().unwrap_or_default().to_owned();
        let selector = format!("{selector}-line");
        summed_up_line(selector, title, summary.into(), details, Tone::Failed)
    });
    kept_line(line).debug_selector(|| selector.to_owned())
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
    /// What the Unlock button says while busy.
    progress: &'static str,
    /// A passkey source other than the field is being asked, so the field waits and the user can
    /// give up on the source.
    waiting_on_source: bool,
    /// Such a source was asked, so the room of the button that gives up on it stays.
    asked_source: bool,
    can_remember: bool,
    remember: bool,
}

impl EventEmitter<ScreenEvent> for UnlockScreen {}

impl UnlockScreen {
    /// `can_remember` is whether a credential store exists to offer "Remember on this device".
    pub fn new(can_remember: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let passkey = submitting_passkey_input(
            "Passkey",
            Self::submit_requested,
            |screen| &mut screen.error,
            window,
            cx,
        );
        passkey.update(cx, |state, cx| state.focus(window, cx));
        Self {
            passkey,
            error: None,
            busy: false,
            progress: UNLOCKING,
            waiting_on_source: false,
            asked_source: false,
            can_remember,
            remember: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether "Remember on this device" is checked.
    pub fn remember(&self) -> bool {
        self.can_remember && self.remember
    }

    pub fn passkey_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.passkey.read(cx).focus_handle(cx)
    }

    fn submit_requested(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ScreenEvent::Unlock);
        }
    }

    /// Shows the screen as busy while the keys are obtained without the user typing a passkey.
    pub fn begin_automatic_unlock(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.waiting_on_source = true;
        self.asked_source = true;
        self.error = None;
        cx.notify();
    }

    pub fn progress(&self) -> &'static str {
        self.progress
    }

    /// Says that an earlier attempt still has the database, until [`Self::earlier_attempt_over`].
    pub(crate) fn wait_for_earlier_attempt(&mut self, cx: &mut Context<Self>) {
        self.progress = FINISHING_EARLIER_ATTEMPT;
        cx.notify();
    }

    pub(crate) fn earlier_attempt_over(&mut self, cx: &mut Context<Self>) {
        self.progress = UNLOCKING;
        cx.notify();
    }

    /// Stops waiting for the passkey sources and lets the user type, for a source that hangs.
    fn type_passkey_instead(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = false;
        self.waiting_on_source = false;
        self.passkey.update(cx, |state, cx| state.focus(window, cx));
        cx.emit(ScreenEvent::TypePasskey);
        cx.notify();
    }

    /// Hands over the typed passkey, clears the field and enters the busy state.
    pub fn take_passkey(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Zeroizing<String> {
        self.busy = true;
        self.waiting_on_source = false;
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
        self.waiting_on_source = false;
        self.error = Some(message.into());
        self.passkey.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }
}

impl Render for UnlockScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let form = v_flex()
            .w(FORM_WIDTH)
            .gap(FORM_GAP)
            .child(
                div()
                    .text_xl()
                    .font_semibold()
                    .child("Unlock Adamantine Chat"),
            )
            .child(
                credential_field(&self.passkey)
                    .aria_label("Passkey")
                    .disabled(self.waiting_on_source),
            )
            .children(self.can_remember.then(|| {
                remember_option(
                    self.remember,
                    move |_, cx| {
                        this.update(cx, |screen, cx| {
                            screen.remember = !screen.remember;
                            cx.notify();
                        })
                        .ok();
                    },
                    cx,
                )
            }))
            .child(said_line(
                self.error.clone(),
                "Unlock",
                UNLOCK_ERROR_SELECTOR,
            ))
            .child(
                Button::new("unlock")
                    .debug_selector(|| UNLOCK_BUTTON_SELECTOR.to_owned())
                    .accessibility_label("Unlock")
                    .primary()
                    .label(if self.busy { self.progress } else { "Unlock" })
                    .loading(self.busy)
                    .disabled(self.busy)
                    .on_click(
                        cx.listener(|screen, _, window, cx| screen.submit_requested(window, cx)),
                    ),
            )
            .children(self.asked_source.then(|| {
                v_flex().h_8().children(self.waiting_on_source.then(|| {
                    Button::new("type-passkey")
                        .debug_selector(|| TYPE_PASSKEY_SELECTOR.to_owned())
                        .label("Type passkey instead")
                        .on_click(cx.listener(|screen, _, window, cx| {
                            screen.type_passkey_instead(window, cx)
                        }))
                }))
            }));
        centred_form(UNLOCK_SELECTOR, cx)
            .id("unlock-screen")
            .role(gpui::Role::Form)
            .aria_label("Unlock Adamantine Chat")
            .child(form)
    }
}

pub struct FirstRunScreen {
    passkey: Entity<InputState>,
    confirmation: Entity<InputState>,
    error: Option<SharedString>,
    busy: bool,
    can_remember: bool,
    remember: bool,
}

impl EventEmitter<ScreenEvent> for FirstRunScreen {}

impl FirstRunScreen {
    /// `can_remember` is whether a credential store exists to offer "Remember on this device".
    pub fn new(can_remember: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let [passkey, confirmation] = ["Passkey", "Confirm passkey"].map(|placeholder| {
            submitting_passkey_input(
                placeholder,
                Self::set_passkey_requested,
                |screen| &mut screen.error,
                window,
                cx,
            )
        });
        passkey.update(cx, |state, cx| state.focus(window, cx));
        Self {
            passkey,
            confirmation,
            error: None,
            busy: false,
            can_remember,
            remember: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether "Remember on this device" is checked.
    pub fn remember(&self) -> bool {
        self.can_remember && self.remember
    }

    pub fn passkey_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.passkey.read(cx).focus_handle(cx)
    }

    pub fn confirmation_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.confirmation.read(cx).focus_handle(cx)
    }

    fn set_passkey_requested(&mut self, _: &mut Window, cx: &mut Context<Self>) {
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
            let field = problem.field(&self.passkey, &self.confirmation);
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
        let this = cx.weak_entity();
        centred_form(FIRST_RUN_SELECTOR, cx)
            .id("first-run-screen")
            .role(gpui::Role::Form)
            .aria_label("Set up Adamantine Chat")
            .justify_start()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .debug_selector(|| FIRST_RUN_FORM_SELECTOR.to_owned())
                    .my_auto()
                    .flex_shrink_0()
                    .w(FORM_WIDTH)
                    .max_w_full()
                    .gap(FORM_GAP)
                    .child(
                        div()
                            .text_xl()
                            .font_semibold()
                            .child("Encrypt your sessions"),
                    )
                    .child("A lost passkey cannot be recovered.")
                    .child(
                        v_flex()
                            .gap(PAIR_GAP)
                            .child(credential_field(&self.passkey).aria_label("Passkey"))
                            .child(
                                credential_field(&self.confirmation).aria_label("Confirm passkey"),
                            ),
                    )
                    .children(self.can_remember.then(|| {
                        remember_option(
                            self.remember,
                            move |_, cx| {
                                this.update(cx, |screen, cx| {
                                    screen.remember = !screen.remember;
                                    cx.notify();
                                })
                                .ok();
                            },
                            cx,
                        )
                    }))
                    .child(said_line(
                        self.error.clone(),
                        "Set a passkey",
                        FIRST_RUN_ERROR_SELECTOR,
                    ))
                    .child(
                        Button::new(SET_PASSKEY_SELECTOR)
                            .debug_selector(|| SET_PASSKEY_SELECTOR.to_owned())
                            .primary()
                            .label("Set a passkey")
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|screen, _, window, cx| {
                                screen.set_passkey_requested(window, cx)
                            })),
                    )
                    .child(
                        v_flex()
                            .mt(CHOICE_GAP - FORM_GAP)
                            .gap_1()
                            .child(
                                Button::new(USE_PLAINTEXT_SELECTOR)
                                    .debug_selector(|| USE_PLAINTEXT_SELECTOR.to_owned())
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
                .debug_selector(|| QUIT_SELECTOR.to_owned())
                .label("Quit")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ScreenEvent::Quit))),
        );
        centred_form(ERROR_SELECTOR, cx).child(
            v_flex()
                .w(FORM_WIDTH)
                .max_h_full()
                .py_3()
                .gap_3()
                .child(
                    div()
                        .debug_selector(|| ERROR_TITLE_SELECTOR.to_owned())
                        .text_xl()
                        .font_semibold()
                        .flex_shrink_0()
                        .child("Adamantine Chat cannot start"),
                )
                .child(
                    div()
                        .id("error-message")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.message.clone()),
                )
                .child(buttons.flex_shrink_0()),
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
