//! The one dialog every question is asked in: a text, the buttons that answer it and, for a chain
//! made under an earlier passkey, a masked field for that passkey.
//!
//! Every question takes the same keys (ADR-0011). Tab and Shift+Tab move between the field and the
//! buttons. Escape answers Cancel. Enter activates the focused button, and in the passkey field it
//! presses the main button. The focus starts on Cancel when an answer destroys something, so that
//! an Enter meant for what was there before destroys nothing, and else in the passkey field if
//! there is one. While its confirmed work runs a question takes no answer, Escape included.
//!
//! A text too long for the window scrolls above the buttons, by the arrow and page keys too. The
//! room for why the work did not happen is always there, so that saying it moves nothing.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Pixels, Render,
    ScrollHandle, SharedString, WeakEntity, Window, div, point, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::dialog::{Dialog, DialogId};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, h_flex, v_flex};
use zeroize::Zeroizing;

use crate::app_view::feedback;
use crate::feedback_line::{Tone, feedback_line, kept_line};
use crate::keyboard::CONFIRMATION_CONTEXT;
use crate::open_dialogs::{close_dialog, open_dialog};
use crate::screens::{credential_field, passkey_input, take_text};

pub const CONFIRM_BODY_SELECTOR: &str = "confirm-body";
/// The whole text of the body, which moves when the body scrolls.
pub const CONFIRM_TEXT_SELECTOR: &str = "confirm-text";
pub const CONFIRM_PASSKEY_SELECTOR: &str = "confirm-passkey";
pub const CONFIRM_ACCEPT_SELECTOR: &str = "confirm-accept";
pub const CONFIRM_CANCEL_SELECTOR: &str = "confirm-cancel";
pub const CONFIRM_ERROR_SELECTOR: &str = "confirm-error";
pub const CONFIRM_PROGRESS_SELECTOR: &str = "confirm-progress";
pub const UNSAVED_SAVE_SELECTOR: &str = "unsaved-save";
pub const UNSAVED_DISCARD_SELECTOR: &str = "unsaved-discard";
pub const UNSAVED_CANCEL_SELECTOR: &str = "unsaved-cancel";

const WIDTH: Pixels = px(420.);
/// The room the dialog leaves beside its contents, which the scrollbar stands in.
const PADDING: Pixels = px(16.);

const EMPTY_PASSKEY: &str = "Enter the passkey this backup was made with.";
const CHECKING_PASSKEY: &str = "Checking the passkey…";

/// The user's answer to [`unsaved_changes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

type Closed = Rc<dyn Fn(&mut Window, &mut App)>;
type Started = Rc<dyn Fn(Reported, &mut Window, &mut App)>;

/// What choosing an answer does.
#[derive(Clone)]
enum Chosen {
    /// Closes the question and then runs this.
    Closes(Closed),
    /// Keeps the question open, taking no answer, until the work this starts answers it.
    Works(Started),
}

impl Chosen {
    fn closes(run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::Closes(Rc::new(run))
    }
}

/// One button of a question.
struct Answer {
    label: &'static str,
    selector: &'static str,
    variant: ButtonVariant,
    focus: FocusHandle,
    chosen: Chosen,
}

impl Answer {
    fn new(
        label: &'static str,
        selector: &'static str,
        variant: ButtonVariant,
        chosen: Chosen,
        cx: &mut App,
    ) -> Self {
        Self {
            label,
            selector,
            variant,
            focus: cx.focus_handle().tab_stop(true),
            chosen,
        }
    }

    fn cancel(cancelled: impl Fn(&mut Window, &mut App) + 'static, cx: &mut App) -> Self {
        Self::new(
            "Cancel",
            CONFIRM_CANCEL_SELECTOR,
            ButtonVariant::Secondary,
            Chosen::closes(cancelled),
            cx,
        )
    }

    /// The main button, which does what the question asks about.
    fn main(verb: &'static str, variant: ButtonVariant, chosen: Chosen, cx: &mut App) -> Self {
        Self::new(verb, CONFIRM_ACCEPT_SELECTOR, variant, chosen, cx)
    }
}

/// Where a question is.
enum Stage {
    /// Waiting for an answer, after `refused` if the work did not start for that reason.
    Asking { refused: Option<SharedString> },
    /// Confirmed, while its work runs. Nothing closes the dialog then.
    Working,
    /// The work failed for this reason; only Close is left.
    Failed(SharedString),
}

struct Question {
    title: &'static str,
    /// The field for the passkey an archived chain was made with, for work that needs it.
    passkey: Option<Entity<InputState>>,
    cancel: Answer,
    others: Vec<Answer>,
    stage: Stage,
    scroll: ScrollHandle,
    /// The dialog it is asked in, once that is open.
    dialog: Option<DialogId>,
}

impl Question {
    /// Starts the confirmed work, unless the passkey it needs is missing. Returns whether it did.
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(passkey) = &self.passkey
            && passkey.read(cx).text().len() == 0
        {
            // A key held since the passkey was refused must not hide why it was.
            if let Stage::Asking { refused: None } = self.stage {
                self.refuse(EMPTY_PASSKEY.into(), window, cx);
            }
            return false;
        }
        self.stage = Stage::Working;
        cx.notify();
        true
    }

    fn refuse(&mut self, reason: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        feedback::asked_and_failed(cx, self.title, &reason);
        self.stage = Stage::Asking {
            refused: Some(reason),
        };
        if let Some(passkey) = &self.passkey {
            passkey.update(cx, |passkey, cx| passkey.focus(window, cx));
        }
        cx.notify();
    }

    fn fail(&mut self, reason: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        feedback::asked_and_failed(cx, self.title, &reason);
        self.stage = Stage::Failed(reason);
        window.focus(&self.cancel.focus, cx);
        cx.notify();
    }
}

/// Answers `question` with `chosen`, unless its confirmed work runs or, for work, has failed.
fn choose(question: &Entity<Question>, chosen: &Chosen, window: &mut Window, cx: &mut App) {
    let asked = question.read(cx);
    let Some(dialog) = asked.dialog else {
        return;
    };
    match (chosen, &asked.stage) {
        (_, Stage::Working) | (Chosen::Works(_), Stage::Failed(_)) => {}
        (Chosen::Closes(run), Stage::Asking { .. } | Stage::Failed(_)) => {
            close_dialog(dialog, window, cx);
            run(window, cx);
        }
        (Chosen::Works(run), Stage::Asking { .. }) => {
            let reported = Reported {
                title: asked.title,
                question: question.downgrade(),
                dialog,
            };
            if question.update(cx, |question, cx| question.begin(window, cx)) {
                run(reported, window, cx);
            }
        }
    }
}

/// The confirmed question, which its work answers. Its dialog may be closed by then, as Settings
/// closes every other one, or lie under another.
#[derive(Clone)]
pub struct Reported {
    title: &'static str,
    /// Kept alive by its dialog alone.
    question: WeakEntity<Question>,
    dialog: DialogId,
}

impl Reported {
    pub fn is_open(&self) -> bool {
        self.question.upgrade().is_some()
    }

    /// Moves the typed passkey out of the question's field, which is empty afterwards. `None`
    /// for a question that asks for none, or that is closed.
    pub fn take_passkey(&self, window: &mut Window, cx: &mut App) -> Option<Zeroizing<String>> {
        let passkey = self.question.upgrade()?.read(cx).passkey.clone()?;
        Some(take_text(&passkey, window, cx))
    }

    /// Closes the question's own dialog after the work succeeded or went on elsewhere.
    pub fn finish(&self, window: &mut Window, cx: &mut App) {
        close_dialog(self.dialog, window, cx);
    }

    /// Shows why the work did not start and asks again, with the focus in the passkey field when
    /// there is one. Says nothing when the question is closed.
    pub fn refuse(&self, reason: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        if let Some(question) = self.question.upgrade() {
            question.update(cx, |question, cx| {
                question.refuse(reason.into(), window, cx)
            });
        }
    }

    /// Shows why the work failed under the question, leaving only Close, which takes the focus, or
    /// in a toast when the question is closed.
    pub fn fail(&self, reason: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let reason = reason.into();
        match self.question.upgrade() {
            Some(question) => {
                question.update(cx, |question, cx| question.fail(reason, window, cx));
            }
            None => feedback::failure(self.title, reason, window, cx),
        }
    }
}

/// The unsaved-changes guard: asks what to do with the draft of `subject` that is about to be
/// left. `answer` runs once, after the dialog has closed or while Escape closes it. Returns the
/// dialog it asks in.
pub fn unsaved_changes(
    subject: &str,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(UnsavedChoice, &mut Window, &mut App) + 'static,
) -> DialogId {
    let answer = Rc::new(answer);
    let choosing = |choice| {
        let answer = answer.clone();
        Chosen::closes(move |window, cx| answer(choice, window, cx))
    };
    let cancel = Answer::new(
        "Cancel",
        UNSAVED_CANCEL_SELECTOR,
        ButtonVariant::Secondary,
        choosing(UnsavedChoice::Cancel),
        cx,
    );
    let discard = Answer::new(
        "Discard",
        UNSAVED_DISCARD_SELECTOR,
        ButtonVariant::Danger,
        choosing(UnsavedChoice::Discard),
        cx,
    );
    let save = Answer::new(
        "Save",
        UNSAVED_SAVE_SELECTOR,
        ButtonVariant::Primary,
        choosing(UnsavedChoice::Save),
        cx,
    );
    let body = format!("\"{subject}\" has changes that are not saved.");
    ask(
        "Unsaved changes",
        body.into(),
        None,
        cancel,
        vec![discard, save],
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
    let cancel = Answer::cancel(cancelled, cx);
    let main = Answer::main(verb, ButtonVariant::Danger, Chosen::closes(confirmed), cx);
    let others = vec![main];
    ask(title, consequence.into(), None, cancel, others, window, cx)
}

/// [`destructive`], for work that can be refused or fail after the user confirmed it, in a way the
/// user must see where they confirmed it. Confirming keeps the dialog open while `confirmed` works;
/// the work answers through [`Reported`].
pub fn destructive_reported(
    title: &'static str,
    consequence: impl Into<SharedString>,
    verb: &'static str,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(Reported, &mut Window, &mut App) + 'static,
) {
    let cancel = Answer::cancel(|_, _| {}, cx);
    let chosen = Chosen::Works(Rc::new(confirmed));
    let others = vec![Answer::main(verb, ButtonVariant::Danger, chosen, cx)];
    ask(title, consequence.into(), None, cancel, others, window, cx);
}

/// What the main button of a question does to stored data.
#[derive(Clone, Copy)]
pub enum Weight {
    Destroys,
    Harmless,
}

/// Asks for the passkey an archived chain was made with, for work that needs it, which takes it
/// with [`Reported::take_passkey`] and answers as in [`destructive_reported`]. `confirmed` does not
/// run while the field is empty.
pub fn with_passkey(
    title: &'static str,
    body: impl Into<SharedString>,
    verb: &'static str,
    weight: Weight,
    window: &mut Window,
    cx: &mut App,
    confirmed: impl Fn(Reported, &mut Window, &mut App) + 'static,
) {
    let passkey = passkey_input("Passkey", window, cx);
    let cancel = Answer::cancel(|_, _| {}, cx);
    let variant = match weight {
        Weight::Destroys => ButtonVariant::Danger,
        Weight::Harmless => ButtonVariant::Primary,
    };
    let chosen = Chosen::Works(Rc::new(confirmed));
    let others = vec![Answer::main(verb, variant, chosen, cx)];
    ask(
        title,
        body.into(),
        Some(passkey),
        cancel,
        others,
        window,
        cx,
    );
}

/// Asks in a dialog of its own, where the last of `others` is the main button.
fn ask(
    title: &'static str,
    body: SharedString,
    passkey: Option<Entity<InputState>>,
    cancel: Answer,
    others: Vec<Answer>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    feedback::asked(cx, title, &body);
    let destroys = others
        .iter()
        .any(|answer| matches!(answer.variant, ButtonVariant::Danger));
    let focus = match &passkey {
        Some(passkey) if !destroys => passkey.read(cx).focus_handle(cx),
        _ => cancel.focus.clone(),
    };
    let scroll = ScrollHandle::new();
    let question = cx.new(|_| Question {
        title,
        passkey: passkey.clone(),
        cancel,
        others,
        stage: Stage::Asking { refused: None },
        scroll: scroll.clone(),
        dialog: None,
    });
    let asked = question.downgrade();
    if let Some(passkey) = passkey {
        let asked = asked.clone();
        window
            .subscribe(&passkey, cx, move |_, event: &InputEvent, window, cx| {
                let Some(question) = asked.upgrade() else {
                    return;
                };
                match event {
                    InputEvent::PressEnter { .. } => {
                        if let Some(main) = question.read(cx).others.last() {
                            let chosen = main.chosen.clone();
                            choose(&question, &chosen, window, cx);
                        }
                    }
                    InputEvent::Change => question.update(cx, |question, cx| {
                        if let Stage::Asking { refused } = &mut question.stage {
                            *refused = None;
                            cx.notify();
                        }
                    }),
                    InputEvent::Focus | InputEvent::Blur => {}
                }
            })
            .detach();
    }
    let dialog = open_dialog(window, cx, move |dialog, _, _| {
        let escaped = question.clone();
        frame(dialog, title, &body, &scroll)
            .on_cancel(move |_, window, cx| escape(&escaped, window, cx))
            .footer(question.clone())
    });
    asked
        .update(cx, |question, _| question.dialog = Some(dialog))
        .ok();
    window.focus(&focus, cx);
    dialog
}

/// Answers `question` with Cancel while Escape closes its dialog. Returns whether it may close.
fn escape(question: &Entity<Question>, window: &mut Window, cx: &mut App) -> bool {
    let asked = question.read(cx);
    if matches!(asked.stage, Stage::Working) {
        return false;
    }
    if let Chosen::Closes(cancelled) = asked.cancel.chosen.clone() {
        cancelled(window, cx);
    }
    true
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = |selector, text: &SharedString, tone| {
            feedback_line(selector, self.title, text.clone(), tone)
        };
        let working = matches!(self.stage, Stage::Working);
        let (said, cancel_label, others) = match &self.stage {
            Stage::Asking { refused } => (
                refused
                    .as_ref()
                    .map(|reason| line(CONFIRM_ERROR_SELECTOR, reason, Tone::Failed)),
                self.cancel.label,
                self.others.as_slice(),
            ),
            Stage::Working => (
                self.passkey.as_ref().map(|_| {
                    line(
                        CONFIRM_PROGRESS_SELECTOR,
                        &CHECKING_PASSKEY.into(),
                        Tone::Quiet,
                    )
                }),
                self.cancel.label,
                self.others.as_slice(),
            ),
            Stage::Failed(reason) => (
                Some(line(CONFIRM_ERROR_SELECTOR, reason, Tone::Failed)),
                "Close",
                [].as_slice(),
            ),
        };
        let question = cx.entity();
        let buttons = std::iter::once((&self.cancel, cancel_label))
            .chain(others.iter().map(|answer| (answer, answer.label)))
            .map(|(answer, label)| {
                let (question, chosen) = (question.clone(), answer.chosen.clone());
                let selector = answer.selector;
                let button = Button::new(selector)
                    .with_variant(answer.variant)
                    .label(label)
                    .track_focus(&answer.focus)
                    .disabled(working)
                    .on_click(move |_, window, cx| choose(&question, &chosen, window, cx));
                div()
                    .debug_selector(move || selector.to_owned())
                    .child(button)
            });
        let passkey = self.passkey.as_ref().map(|passkey| {
            div()
                .debug_selector(|| CONFIRM_PASSKEY_SELECTOR.to_owned())
                .pt_3()
                .child(
                    credential_field(passkey)
                        .disabled(!matches!(self.stage, Stage::Asking { .. }))
                        .aria_label("Passkey of the backup"),
                )
        });
        let scroll = self.scroll.clone();
        v_flex()
            .key_context(CONFIRMATION_CONTEXT)
            .on_key_down(move |pressed, window, cx| {
                scroll_by_key(&scroll, &pressed.keystroke.key, window, cx);
            })
            .children(passkey)
            // Stands as the space above the buttons while there is nothing to say.
            .child(div().py_1().child(kept_line(said)))
            .child(h_flex().gap_2().justify_end().children(buttons))
    }
}

/// `dialog` as the frame of a question, asking `body`. The dialog is never taller than the window,
/// and its footer, which holds the [`Question`], keeps its height, so a long body scrolls in what
/// is left.
fn frame(
    dialog: Dialog,
    title: &'static str,
    body: &SharedString,
    scroll: &ScrollHandle,
) -> Dialog {
    let (body, scroll) = (body.clone(), scroll.clone());
    dialog
        .title(title)
        .w(WIDTH)
        .px(PADDING)
        // The footer brings the room above its buttons, where a failure is shown.
        .gap_0()
        .close_button(false)
        .overlay_closable(false)
        .on_ok(|_, _, _| false)
        .content(move |content, _, _| {
            content.pr_0().overflow_hidden().child(
                v_flex()
                    .flex_1()
                    .overflow_hidden()
                    .debug_selector(|| CONFIRM_BODY_SELECTOR.to_owned())
                    .child(
                        div()
                            .id(CONFIRM_BODY_SELECTOR)
                            .flex_1()
                            .pr(PADDING)
                            .track_scroll(&scroll)
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .debug_selector(|| CONFIRM_TEXT_SELECTOR.to_owned())
                                    .child(body.clone()),
                            ),
                    )
                    .vertical_scrollbar(&scroll),
            )
        })
}

/// Scrolls the text of `scroll` when `key` does that. The focus is beside the text, on a button, so
/// the keys are taken there.
pub(crate) fn scroll_by_key(scroll: &ScrollHandle, key: &str, window: &mut Window, cx: &mut App) {
    let page = scroll.bounds().size.height;
    let Some(down) = scrolled_by(key, window.line_height(), page) else {
        return;
    };
    let offset = scroll.offset();
    let y = (offset.y - down).clamp(-scroll.max_offset().y, px(0.));
    scroll.set_offset(point(offset.x, y));
    window.refresh();
    cx.stop_propagation();
}

/// How far down `key` scrolls a text of which `page` is in view, or `None` when it scrolls
/// nothing. A page keeps one line of the last in view.
fn scrolled_by(key: &str, line: Pixels, page: Pixels) -> Option<Pixels> {
    match key {
        "up" => Some(-line),
        "down" => Some(line),
        "pageup" => Some(line - page),
        "pagedown" => Some(page - line),
        _ => None,
    }
}
