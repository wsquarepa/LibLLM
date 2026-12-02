//! Questions asked in a modal before stored data or a draft is thrown away. Focus starts on
//! Cancel, Escape answers Cancel, and Enter activates nothing but the focused button.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Render, Role, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};

use crate::app_view::feedback;
use crate::keyboard::CONFIRMATION_CONTEXT;

pub const CONFIRM_PHRASE_SELECTOR: &str = "confirm-phrase";
pub const CONFIRM_BODY_SELECTOR: &str = "confirm-body";
pub const CONFIRM_ACCEPT_SELECTOR: &str = "confirm-accept";
pub const CONFIRM_CANCEL_SELECTOR: &str = "confirm-cancel";
pub const CONFIRM_ERROR_SELECTOR: &str = "confirm-error";
pub const UNSAVED_SAVE_SELECTOR: &str = "unsaved-save";
pub const UNSAVED_DISCARD_SELECTOR: &str = "unsaved-discard";
pub const UNSAVED_CANCEL_SELECTOR: &str = "unsaved-cancel";

const WIDTH: gpui::Pixels = px(420.);

/// The user's answer to [`unsaved_changes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

/// What choosing an answer does.
type Chosen = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
struct Answer {
    label: &'static str,
    selector: &'static str,
    variant: ButtonVariant,
    chosen: Chosen,
}

impl Answer {
    fn new(
        label: &'static str,
        selector: &'static str,
        variant: ButtonVariant,
        chosen: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label,
            selector,
            variant,
            chosen: Rc::new(chosen),
        }
    }
}

/// The unsaved-changes guard: asks what to do with the draft of `subject` that is about to be
/// left. `answer` runs once, after the dialog has closed or while Escape closes it.
pub fn unsaved_changes(
    subject: &str,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(UnsavedChoice, &mut Window, &mut App) + 'static,
) {
    let answer = Rc::new(answer);
    let choosing = |choice| {
        let answer = answer.clone();
        move |window: &mut Window, cx: &mut App| answer(choice, window, cx)
    };
    ask(
        "Unsaved changes",
        format!("\"{subject}\" has changes that are not saved.").into(),
        Answer::new(
            "Cancel",
            UNSAVED_CANCEL_SELECTOR,
            ButtonVariant::Secondary,
            choosing(UnsavedChoice::Cancel),
        ),
        vec![
            Answer::new(
                "Discard",
                UNSAVED_DISCARD_SELECTOR,
                ButtonVariant::Danger,
                choosing(UnsavedChoice::Discard),
            ),
            Answer::new(
                "Save",
                UNSAVED_SAVE_SELECTOR,
                ButtonVariant::Primary,
                choosing(UnsavedChoice::Save),
            ),
        ],
        None,
        window,
        cx,
    );
}

/// Asks before deleting stored data. `consequence` names the object and what happens, and the
/// danger button is labelled `verb`.
pub fn destructive(
    title: &'static str,
    consequence: impl Into<SharedString>,
    verb: &'static str,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(&mut Window, &mut App) + 'static,
) {
    destructive_or_cancelled(title, consequence, verb, window, cx, confirmed, |_, _| {});
}

/// [`destructive`], for a question whose Cancel has work to do too: `cancelled` runs when it
/// is answered with Cancel or Escape.
pub fn destructive_or_cancelled(
    title: &'static str,
    consequence: impl Into<SharedString>,
    verb: &'static str,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(&mut Window, &mut App) + 'static,
    cancelled: impl Fn(&mut Window, &mut App) + 'static,
) {
    ask(
        title,
        consequence.into(),
        Answer::new(
            "Cancel",
            CONFIRM_CANCEL_SELECTOR,
            ButtonVariant::Secondary,
            cancelled,
        ),
        vec![Answer::new(
            verb,
            CONFIRM_ACCEPT_SELECTOR,
            ButtonVariant::Danger,
            confirmed,
        )],
        None,
        window,
        cx,
    );
}

/// Asks for `phrase` exactly before running `confirmed`. Cancel has initial focus.
pub(crate) fn typed_destructive(
    title: &'static str,
    consequence: impl Into<SharedString>,
    verb: &'static str,
    phrase: &'static str,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(&mut Window, &mut App) + 'static,
) {
    ask(
        title,
        consequence.into(),
        Answer::new(
            "Cancel",
            CONFIRM_CANCEL_SELECTOR,
            ButtonVariant::Secondary,
            |_, _| {},
        ),
        vec![Answer::new(
            verb,
            CONFIRM_ACCEPT_SELECTOR,
            ButtonVariant::Danger,
            confirmed,
        )],
        Some(phrase),
        window,
        cx,
    );
}

/// Where a [`destructive_reported`] question is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    Asking,
    /// Confirmed, while its work runs. Nothing closes the dialog then.
    Working,
    /// The work failed for this reason; only Close is left.
    Failed(SharedString),
    Closed,
}

/// What [`destructive_reported`] runs when the user confirms.
type Reporting = Rc<dyn Fn(Reported, &mut Window, &mut App)>;

struct ReportedQuestion {
    title: &'static str,
    body: SharedString,
    verb: &'static str,
    stage: Stage,
    cancel_focus: FocusHandle,
    accept_focus: FocusHandle,
    confirmed: Reporting,
}

/// The confirmed question of [`destructive_reported`], which its work answers.
#[derive(Clone)]
pub struct Reported(Entity<ReportedQuestion>);

impl Reported {
    /// Closes the dialog after the work succeeded.
    pub fn finish(&self, window: &mut Window, cx: &mut App) {
        if self.0.read(cx).stage == Stage::Working {
            window.close_dialog(cx);
        }
    }

    /// Shows why the work failed under the question, leaving only Close, which takes the focus.
    pub fn fail(&self, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let message = message.into();
        self.0.update(cx, |question, cx| {
            if question.stage == Stage::Working {
                feedback::asked_and_failed(cx, question.title, &message);
                question.stage = Stage::Failed(message);
                window.focus(&question.cancel_focus, cx);
                cx.notify();
            }
        });
    }
}

impl ReportedQuestion {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Stage::Asking {
            return;
        }
        self.stage = Stage::Working;
        cx.notify();
        let reported = Reported(cx.entity());
        let confirmed = self.confirmed.clone();
        // The work may answer at once, which updates this question.
        window.defer(cx, move |window, cx| confirmed(reported, window, cx));
    }
}

impl Render for ReportedQuestion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let working = self.stage == Stage::Working;
        let close = |label: &'static str| {
            Button::new(CONFIRM_CANCEL_SELECTOR)
                .with_variant(ButtonVariant::Secondary)
                .label(label)
                .track_focus(&self.cancel_focus)
                .disabled(working)
                .on_click(|_, window, cx| window.close_dialog(cx))
        };
        let mut buttons = Vec::new();
        let failure = match &self.stage {
            Stage::Failed(message) => {
                buttons.push((CONFIRM_CANCEL_SELECTOR, close("Close")));
                Some(message.clone())
            }
            _ => {
                buttons.push((CONFIRM_CANCEL_SELECTOR, close("Cancel")));
                buttons.push((
                    CONFIRM_ACCEPT_SELECTOR,
                    Button::new(CONFIRM_ACCEPT_SELECTOR)
                        .with_variant(ButtonVariant::Danger)
                        .label(self.verb)
                        .track_focus(&self.accept_focus)
                        .disabled(working)
                        .on_click(cx.listener(|question, _, window, cx| {
                            question.confirm(window, cx);
                        })),
                ));
                None
            }
        };
        v_flex()
            .key_context(CONFIRMATION_CONTEXT)
            .gap_4()
            .child(
                div()
                    .debug_selector(|| CONFIRM_BODY_SELECTOR.to_owned())
                    .child(self.body.clone()),
            )
            .when_some(failure, |question, failure| {
                question.child(
                    div()
                        .id(CONFIRM_ERROR_SELECTOR)
                        .debug_selector(|| CONFIRM_ERROR_SELECTOR.to_owned())
                        .role(Role::Alert)
                        .text_color(cx.theme().danger)
                        .child(failure),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .children(buttons.into_iter().map(|(selector, button)| {
                        div()
                            .debug_selector(move || selector.to_owned())
                            .child(button)
                    })),
            )
    }
}

/// [`destructive`], for work that can fail after the user confirmed it, in a way the user must
/// see where they confirmed it. Confirming keeps the dialog open while `confirmed` works; the
/// work answers through [`Reported`], which closes the dialog or shows why it failed.
pub fn destructive_reported(
    title: &'static str,
    consequence: impl Into<SharedString>,
    verb: &'static str,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(Reported, &mut Window, &mut App) + 'static,
) {
    let body = consequence.into();
    feedback::asked(cx, title, &body);
    let question = cx.new(|cx| ReportedQuestion {
        title,
        body,
        verb,
        stage: Stage::Asking,
        cancel_focus: cx.focus_handle().tab_stop(true),
        accept_focus: cx.focus_handle().tab_stop(true),
        confirmed: Rc::new(confirmed),
    });
    let cancel_focus = question.read(cx).cancel_focus.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let working = question.clone();
        let closed = question.clone();
        dialog
            .title(title)
            .w(WIDTH)
            .close_button(false)
            .overlay_closable(false)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, _, cx| working.read(cx).stage != Stage::Working)
            .on_close(move |_, _, cx| {
                closed.update(cx, |question, _| question.stage = Stage::Closed);
            })
            .child(question.clone())
    });
    window.focus(&cancel_focus, cx);
}

struct Question {
    body: SharedString,
    answers: Vec<(Answer, FocusHandle)>,
    phrase: Option<(&'static str, Entity<InputState>)>,
    _phrase_changes: Option<Subscription>,
}

fn ask(
    title: &'static str,
    body: SharedString,
    cancel: Answer,
    others: Vec<Answer>,
    phrase: Option<&'static str>,
    window: &mut Window,
    cx: &mut App,
) {
    feedback::asked(cx, title, &body);
    let escaped = cancel.chosen.clone();
    let cancel_focus = cx.focus_handle().tab_stop(true);
    let question = cx.new(|cx| {
        let answers = std::iter::once((cancel, cancel_focus.clone()))
            .chain(
                others
                    .into_iter()
                    .map(|answer| (answer, cx.focus_handle().tab_stop(true))),
            )
            .collect();
        let phrase = phrase.map(|expected| (expected, cx.new(|cx| InputState::new(window, cx))));
        let phrase_changes = phrase
            .as_ref()
            .map(|(_, input)| cx.observe(input, |_, _, cx| cx.notify()));
        Question {
            body,
            answers,
            phrase,
            _phrase_changes: phrase_changes,
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let escaped = escaped.clone();
        dialog
            .title(title)
            .w(WIDTH)
            .close_button(false)
            .overlay_closable(false)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, window, cx| {
                escaped(window, cx);
                true
            })
            .child(question.clone())
    });
    window.focus(&cancel_focus, cx);
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phrase_matches = self
            .phrase
            .as_ref()
            .is_none_or(|(expected, input)| input.read(cx).value().as_str() == *expected);
        let buttons = self.answers.iter().map(|(answer, focus)| {
            let Answer {
                label,
                selector,
                variant,
                chosen,
            } = answer.clone();
            div().debug_selector(move || selector.to_owned()).child(
                Button::new(selector)
                    .with_variant(variant)
                    .label(label)
                    .track_focus(focus)
                    .disabled(selector == CONFIRM_ACCEPT_SELECTOR && !phrase_matches)
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        chosen(window, cx);
                    }),
            )
        });
        v_flex()
            .key_context(CONFIRMATION_CONTEXT)
            .gap_4()
            .child(
                div()
                    .debug_selector(|| CONFIRM_BODY_SELECTOR.to_owned())
                    .child(self.body.clone()),
            )
            .when_some(self.phrase.as_ref(), |question, (phrase, input)| {
                let label = format!("Type {phrase} to confirm");
                question.child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(label.clone()))
                        .child(
                            div()
                                .debug_selector(|| CONFIRM_PHRASE_SELECTOR.to_owned())
                                .child(Input::new(input).aria_label(label)),
                        ),
                )
            })
            .child(h_flex().gap_2().justify_end().children(buttons))
    }
}
