//! Questions asked in a modal before stored data or a draft is thrown away. Focus starts on
//! Cancel, Escape answers Cancel, and Enter activates nothing but the focused button.

use std::rc::Rc;

use gpui::{App, FocusHandle, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::{WindowExt as _, h_flex, v_flex};

use crate::app_view::feedback;
use crate::keyboard::CONFIRMATION_CONTEXT;

pub const CONFIRM_BODY_SELECTOR: &str = "confirm-body";
pub const CONFIRM_ACCEPT_SELECTOR: &str = "confirm-accept";
pub const CONFIRM_CANCEL_SELECTOR: &str = "confirm-cancel";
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
            .child(question(&body, &answers))
    });
    window.focus(&cancel_focus, cx);
}

fn question(body: &SharedString, answers: &[(Answer, FocusHandle)]) -> impl IntoElement + use<> {
    let buttons = answers.iter().map(|(answer, focus)| {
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
                .child(body.clone()),
        )
        .child(h_flex().gap_2().justify_end().children(buttons))
}
