//! Questions asked in a modal before stored data or a draft is thrown away. Focus starts on
//! Cancel, Escape answers Cancel, and Enter activates nothing but the focused button.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Render, Role, SharedString, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};

use crate::app_view::feedback;
use crate::keyboard::CONFIRMATION_CONTEXT;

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
    /// The work could not start for this reason, and may be confirmed again.
    Refused(SharedString),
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
        self.stop(message.into(), Stage::Failed, window, cx);
    }

    /// Shows why the work could not start under the question, leaving Cancel and the danger
    /// button to answer it again. Cancel takes the focus.
    pub fn refuse(&self, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        self.stop(message.into(), Stage::Refused, window, cx);
    }

    /// Moves a question whose work is under way to the `stage` that says `message`, and gives
    /// Cancel or Close the focus.
    fn stop(
        &self,
        message: SharedString,
        stage: fn(SharedString) -> Stage,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.update(cx, |question, cx| {
            if question.stage == Stage::Working {
                feedback::asked_and_failed(cx, question.title, &message);
                question.stage = stage(message);
                window.focus(&question.cancel_focus, cx);
                cx.notify();
            }
        });
    }
}

impl ReportedQuestion {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Asking | Stage::Refused(_)) {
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
        let failed = matches!(self.stage, Stage::Failed(_));
        let failure = match &self.stage {
            Stage::Failed(message) | Stage::Refused(message) => Some(message.clone()),
            Stage::Asking | Stage::Working | Stage::Closed => None,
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

fn ask(
    title: &'static str,
    body: SharedString,
    cancel: Answer,
    others: Vec<Answer>,
    window: &mut Window,
    cx: &mut App,
) {
    feedback::asked(cx, title, &body);
    let escaped = cancel.chosen.clone();
    let answers: Rc<Vec<(Answer, FocusHandle)>> = Rc::new(
        std::iter::once(cancel)
            .chain(others)
            .map(|answer| (answer, cx.focus_handle().tab_stop(true)))
            .collect(),
    );
    let cancel_focus = answers[0].1.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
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
        .gap_4()
        .child(
            div()
                .debug_selector(|| CONFIRM_BODY_SELECTOR.to_owned())
                .child(body),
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use gpui_component::Root;

    use super::*;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    fn click(visual: &mut VisualTestContext, selector: &'static str) {
        let bounds = visual.debug_bounds(selector).expect("the button is drawn");
        visual.simulate_click(bounds.center(), Modifiers::none());
        visual.run_until_parked();
    }

    #[gpui::test]
    fn a_refused_confirmation_says_why_and_can_be_confirmed_again(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let window = cx.add_window(|window, cx| {
            let blank = cx.new(|_| Blank);
            Root::new(blank, window, cx)
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let confirmations = Rc::new(Cell::new(0));
        let counted = confirmations.clone();
        visual.update(|window, cx| {
            destructive_reported(
                "Delete thing",
                "Delete the thing?",
                "Delete",
                window,
                cx,
                move |reported, window, cx| {
                    counted.set(counted.get() + 1);
                    if counted.get() == 1 {
                        reported.refuse("Something else is under way.", window, cx);
                    } else {
                        reported.finish(window, cx);
                    }
                },
            );
        });
        visual.run_until_parked();

        click(visual, CONFIRM_ACCEPT_SELECTOR);

        assert_eq!(confirmations.get(), 1);
        assert!(visual.debug_bounds(CONFIRM_ERROR_SELECTOR).is_some());
        assert!(visual.debug_bounds(CONFIRM_CANCEL_SELECTOR).is_some());

        click(visual, CONFIRM_ACCEPT_SELECTOR);

        assert_eq!(confirmations.get(), 2);
        assert!(visual.debug_bounds(CONFIRM_ACCEPT_SELECTOR).is_none());
    }
}
