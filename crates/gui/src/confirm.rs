//! Questions asked in a modal before stored data or a draft is thrown away. Focus starts on
//! Cancel, Escape answers Cancel, and Enter activates nothing but the focused button.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, FocusHandle, Render, SharedString, WeakEntity, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use crate::app_view::feedback;
use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::keyboard::CONFIRMATION_CONTEXT;

pub const CONFIRM_BODY_SELECTOR: &str = "confirm-body";
pub const CONFIRM_ACCEPT_SELECTOR: &str = "confirm-accept";
pub const CONFIRM_CANCEL_SELECTOR: &str = "confirm-cancel";
pub const CONFIRM_ERROR_SELECTOR: &str = "confirm-error";
pub const UNSAVED_SAVE_SELECTOR: &str = "unsaved-save";
pub const UNSAVED_DISCARD_SELECTOR: &str = "unsaved-discard";
pub const UNSAVED_CANCEL_SELECTOR: &str = "unsaved-cancel";

const WIDTH: gpui::Pixels = px(420.);
/// A longer body scrolls, so that the buttons stay in view.
const BODY_MAX_HEIGHT: gpui::Pixels = px(240.);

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
/// left. `answer` runs once, after the dialog has closed or while Escape closes it. Returns the
/// dialog it asks in, whose closing by id answers nothing.
pub fn unsaved_changes(
    subject: &str,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(UnsavedChoice, &mut Window, &mut App) + 'static,
) -> DialogId {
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
        window,
        cx,
    )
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
/// is answered with Cancel or Escape. Returns the dialog it asks in, whose closing by id answers
/// nothing.
pub fn destructive_or_cancelled(
    title: &'static str,
    consequence: impl Into<SharedString>,
    verb: &'static str,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(&mut Window, &mut App) + 'static,
    cancelled: impl Fn(&mut Window, &mut App) + 'static,
) -> DialogId {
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
        window,
        cx,
    )
}

/// Where a [`destructive_reported`] question is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    Asking,
    /// Confirmed, while its work runs. Nothing closes the dialog then.
    Working,
    /// The work failed for this reason; only Close is left.
    Failed(SharedString),
}

/// What [`destructive_reported`] runs when the user confirms.
type Reporting = Rc<dyn Fn(Reported, &mut Window, &mut App)>;

struct ReportedQuestion {
    title: &'static str,
    body: SharedString,
    verb: &'static str,
    stage: Stage,
    /// The dialog it is asked in, once that is open.
    dialog: Option<DialogId>,
    cancel_focus: FocusHandle,
    accept_focus: FocusHandle,
    confirmed: Reporting,
}

/// The confirmed question of [`destructive_reported`], which its work answers. Its dialog may be
/// closed by then, as Settings closes every other one, or lie under another.
#[derive(Clone)]
pub struct Reported {
    title: &'static str,
    /// Kept alive by its dialog alone.
    question: WeakEntity<ReportedQuestion>,
    dialog: DialogId,
}

impl Reported {
    /// Closes the question's own dialog after the work succeeded.
    pub fn finish(&self, window: &mut Window, cx: &mut App) {
        window.close_dialog_by_id(self.dialog, cx);
    }

    /// Shows why the work failed under the question, leaving only Close, which takes the focus, or
    /// in a toast when the question is closed.
    pub fn fail(&self, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let message = message.into();
        let Some(question) = self.question.upgrade() else {
            feedback::failure(self.title, message, window, cx);
            return;
        };
        question.update(cx, |question, cx| {
            feedback::asked_and_failed(cx, question.title, &message);
            question.stage = Stage::Failed(message);
            window.focus(&question.cancel_focus, cx);
            cx.notify();
        });
    }
}

impl ReportedQuestion {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Stage::Asking, Some(dialog)) = (&self.stage, self.dialog) else {
            return;
        };
        self.stage = Stage::Working;
        cx.notify();
        let reported = Reported {
            title: self.title,
            question: cx.weak_entity(),
            dialog,
        };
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
        let failed = matches!(self.stage, Stage::Failed(_));
        let failure = match &self.stage {
            Stage::Failed(message) => Some(message.clone()),
            Stage::Asking | Stage::Working => None,
        };
        let mut buttons = vec![(
            CONFIRM_CANCEL_SELECTOR,
            close(if failed { "Close" } else { "Cancel" }),
        )];
        if !failed {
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
        }
        layout(self.body.clone(), failure, buttons, cx)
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
        dialog: None,
        cancel_focus: cx.focus_handle().tab_stop(true),
        accept_focus: cx.focus_handle().tab_stop(true),
        confirmed: Rc::new(confirmed),
    });
    let cancel_focus = question.read(cx).cancel_focus.clone();
    let asked = question.downgrade();
    let opened = window.open_dialog(cx, move |dialog, _, _| {
        let working = question.clone();
        dialog
            .title(title)
            .w(WIDTH)
            .close_button(false)
            .overlay_closable(false)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, _, cx| working.read(cx).stage != Stage::Working)
            .child(question.clone())
    });
    asked
        .update(cx, |question, _| question.dialog = Some(opened))
        .ok();
    window.focus(&cancel_focus, cx);
}

fn ask(
    title: &'static str,
    body: SharedString,
    cancel: Answer,
    others: Vec<Answer>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    feedback::asked(cx, title, &body);
    let escaped = cancel.chosen.clone();
    let answers: Rc<Vec<(Answer, FocusHandle)>> = Rc::new(
        std::iter::once(cancel)
            .chain(others)
            .map(|answer| (answer, cx.focus_handle().tab_stop(true)))
            .collect(),
    );
    let cancel_focus = answers[0].1.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, cx| {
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
            .child(question(&body, &answers, cx))
    });
    window.focus(&cancel_focus, cx);
    dialog
}

fn question(
    body: &SharedString,
    answers: &[(Answer, FocusHandle)],
    cx: &App,
) -> impl IntoElement + use<> {
    let buttons = answers.iter().map(|(answer, focus)| {
        let Answer {
            label,
            selector,
            variant,
            chosen,
        } = answer.clone();
        let button = Button::new(selector)
            .with_variant(variant)
            .label(label)
            .track_focus(focus)
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                chosen(window, cx);
            });
        (selector, button)
    });
    layout(body.clone(), None, buttons, cx)
}

/// A question's body, why its work did not happen when it did not, and its buttons, each named
/// by its selector so headless tests can find it.
fn layout(
    body: SharedString,
    failure: Option<SharedString>,
    buttons: impl IntoIterator<Item = (&'static str, Button)>,
    cx: &App,
) -> gpui::Div {
    v_flex()
        .key_context(CONFIRMATION_CONTEXT)
        .child(
            div()
                .id(CONFIRM_BODY_SELECTOR)
                .debug_selector(|| CONFIRM_BODY_SELECTOR.to_owned())
                .max_h(BODY_MAX_HEIGHT)
                .overflow_y_scroll()
                .child(body),
        )
        // Stands as the space above the buttons while nothing failed.
        .child(div().py_1().child(kept_line(failure.map(|failure| {
            feedback_line(
                CONFIRM_ERROR_SELECTOR,
                "Request failed",
                failure,
                Tone::Failed,
                cx,
            )
        }))))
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
