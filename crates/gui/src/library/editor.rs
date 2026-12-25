//! What every editor of the Library has in common: the head of its form, its page and footer, what a
//! form asks of the Library, and how the Library handles it whatever it edits.

use adamantine_core::macros::MacroNameError;
use adamantine_core::preset::{Diagnostic, Severity};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, EntityId, EventEmitter,
    FocusHandle, Focusable as _, FontWeight, Pixels, Point, Render, Role, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::detail::marked;
use super::grid::Layout;
use super::turn_prompt_preview::PreviewWanted;
use super::{GAP, Kind, LibraryEvent, PADDING};
use crate::dialog_controls::{field_label, footer_bar, labelled_button, page};
use crate::feedback_line::{FeedbackLine, Tone, beside, cut_line, summed_up_line};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

pub const EDITOR_NAME_SELECTOR: &str = "library-editor-name";
pub const EDITOR_NAME_ERROR_SELECTOR: &str = "library-editor-name-error";
/// Why the last save was refused for another reason than the name.
pub const EDITOR_ERROR_SELECTOR: &str = "library-editor-error";
pub const EDITOR_CANCEL_SELECTOR: &str = "library-editor-cancel";
pub const EDITOR_SAVE_SELECTOR: &str = "library-editor-save";
/// The one line a narrow editor keeps for what is wrong with its draft.
const EDITOR_NOTICE_SELECTOR: &str = "library-editor-notice";

/// Names the open editor that asked for a save, so that the answer reaches it and no editor opened
/// since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditorId(EntityId);

/// What is wrong with a name that was refused.
#[derive(Clone, Copy, Debug)]
pub(crate) enum BadName {
    Missing,
    Taken,
    /// A macro's name holds whitespace.
    Spaced,
}

impl BadName {
    /// What fits beside the label of a Name field that takes half of the smallest window.
    fn summary(self) -> &'static str {
        match self {
            Self::Missing => "Needs a name",
            Self::Taken => "Name already in use",
            Self::Spaced => "Cannot hold spaces",
        }
    }
}

impl From<MacroNameError> for BadName {
    fn from(error: MacroNameError) -> Self {
        match error {
            MacroNameError::Empty => Self::Missing,
            MacroNameError::Whitespace => Self::Spaced,
        }
    }
}

/// Why a draft was not stored.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// Its name was refused, which the editor says at its Name field: what is wrong in short, and
    /// the whole reason in Details.
    Name(BadName, String),
    /// Errors that the editor lists, which its footer sums up as this.
    Listed(&'static str),
    /// Anything else, which the editor says in its footer.
    Form(String),
}

impl Refusal {
    pub(super) fn into_reason(self) -> String {
        match self {
            Self::Name(_, reason) | Self::Form(reason) => reason,
            Self::Listed(summary) => summary.to_owned(),
        }
    }
}

/// What an editor's form asks of the Library.
pub(crate) enum EditorEvent {
    Save,
    Cancel,
    /// Show this theme object on the window while the theme editor is open.
    Preview(serde_json::Map<String, serde_json::Value>),
    /// Discard the theme draft and open the editor again on its file as the folder now holds it.
    Reload,
    /// Ask the user for a picture for the character or persona draft.
    ChoosePicture,
    /// Render the editor's turn prompt preview.
    TurnPrompt(PreviewWanted),
}

/// The head of an editor's form: its title, its Name field, and why its last save was refused.
pub struct DraftHead {
    title: SharedString,
    name: Entity<InputState>,
    name_error: Option<(BadName, SharedString)>,
    error: Option<SharedString>,
    /// Scrolls the page that the Name field is at the top of, in a form that scrolls.
    pub(super) page: ScrollHandle,
    _name_changes: Subscription,
}

impl DraftHead {
    /// The head of the form `E`, whose draft starts called `name`, or is titled `untitled` when
    /// that is empty. Typing in the Name field clears what the last refusal said.
    pub(super) fn new<E: LibraryEditor>(
        name: &str,
        untitled: &'static str,
        window: &mut Window,
        cx: &mut Context<E>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(name.to_owned(), window, cx);
            input
        });
        let title = if name.is_empty() { untitled } else { name };
        Self {
            title: title.to_owned().into(),
            _name_changes: cx.subscribe(&input, |editor, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.changed(cx);
                }
            }),
            name: input,
            name_error: None,
            error: None,
            page: ScrollHandle::new(),
        }
    }

    /// The name the draft started with or was last stored under, or what stands for it while it has
    /// none.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Titles the editor `name`, which its draft is now stored under, and forgets why a save before
    /// was refused. What is said of the name stays: it may be about one typed since.
    pub(super) fn stored_as(&mut self, name: &str) {
        self.title = name.to_owned().into();
        self.error = None;
    }

    /// The text the Name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// Why the last save refused the name.
    pub fn name_error(&self) -> Option<&str> {
        self.name_error.as_ref().map(|(_, reason)| reason.as_ref())
    }

    /// What the Name field says of [`Self::name_error`] beside its label.
    pub fn name_error_summary(&self) -> Option<&'static str> {
        self.name_error.as_ref().map(|(wrong, _)| wrong.summary())
    }

    /// Why the last save was refused, unless it was the name.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// Says why the draft was refused in place of what the refusal before said.
    pub(super) fn refuse(&mut self, refusal: Refusal) {
        self.clear();
        match refusal {
            Refusal::Name(wrong, reason) => self.name_error = Some((wrong, reason.into())),
            Refusal::Listed(summary) => self.error = Some(summary.into()),
            Refusal::Form(reason) => self.error = Some(reason.into()),
        }
    }

    /// Forgets that the last save was refused for `reason`, if it was, once that no longer holds.
    pub(super) fn withdraw(&mut self, reason: &str) {
        self.error.take_if(|error| error.as_ref() == reason);
    }

    /// Forgets why the last save was refused, unless that was for its name.
    pub(super) fn clear_error(&mut self) {
        self.error = None;
    }

    /// Forgets why the last save was refused, as the draft it was about changed.
    pub(super) fn clear(&mut self) {
        self.name_error = None;
        self.error = None;
    }

    /// The Name field under its label, with why the name was refused beside that.
    pub(super) fn name_field(&self) -> Div {
        let error = self.name_error.clone().map(|(wrong, reason)| {
            // That a name is missing is all there is to say of it, so nothing is behind Details.
            let reason = match wrong {
                BadName::Missing => wrong.summary().into(),
                BadName::Taken | BadName::Spaced => reason,
            };
            summed_up_line(
                EDITOR_NAME_ERROR_SELECTOR,
                "Name",
                wrong.summary().into(),
                reason,
                Tone::Failed,
            )
        });
        v_flex()
            .gap_1()
            .child(beside(field_label("Name"), error))
            .child(marked(
                EDITOR_NAME_SELECTOR,
                Input::new(&self.name).aria_label("Name"),
            ))
    }

    /// Scrolls the page of the form to its end, once it is next drawn.
    pub(super) fn scroll_to_end(&self) {
        self.page.scroll_to_bottom();
    }

    /// The form's `fields` as one page.
    pub(super) fn form(&self, fields: Div) -> Div {
        page(
            "library-editor-form",
            &self.page,
            fields.p(PADDING).gap(GAP),
        )
    }
}

/// The most an editor's notice takes from the body, which is the theme file's with its reason and
/// buttons. A longer one scrolls.
const NOTICE_MAX_HEIGHT: Pixels = px(120.);

/// What an editor shows under the Library's header: its `body`, which is what [`DraftHead::form`]
/// returns or a [`room`], over a footer that opens with `leading`, says why the last save of
/// `head`'s draft was refused, unless it was the name, and ends with Cancel and Save, each asking
/// the Library through [`EditorEvent`].
///
/// `notice` is what the editor says of the draft as it is edited. It takes its height from the end
/// of the body, so that nothing on show moves for it.
pub(super) fn editor_page<E: LibraryEditor>(
    selector: &'static str,
    head: &DraftHead,
    body: Div,
    notice: Option<AnyElement>,
    leading: Option<Button>,
    cx: &Context<E>,
) -> Div {
    let refused = head
        .error
        .clone()
        .map(|reason| cut_line(EDITOR_ERROR_SELECTOR, "Not saved", reason, Tone::Failed));
    let cancel = labelled_button(EDITOR_CANCEL_SELECTOR, None, "Cancel", None)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel)));
    let save = labelled_button(EDITOR_SAVE_SELECTOR, None, "Save", None)
        .primary()
        .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save)));
    v_flex()
        .debug_selector(move || selector.to_owned())
        .size_full()
        .child(body)
        .children(notice.map(|notice| scrolling_notice(div().px(PADDING).pb(GAP).child(notice))))
        .child(footer_bar(leading, refused, [cancel, save], cx))
}

/// `notice` in no more than [`NOTICE_MAX_HEIGHT`], beyond which it scrolls.
pub(super) fn scrolling_notice(notice: Div) -> impl IntoElement {
    notice
        .flex_shrink_0()
        .h_auto()
        .max_h(NOTICE_MAX_HEIGHT)
        .overflow_y_scrollbar()
}

/// The form of an editor the Library opens on a draft of one kind of object.
pub(crate) trait LibraryEditor: Render + EventEmitter<EditorEvent> + Sized {
    const KIND: Kind;

    /// What a save stored: the draft it was sent, under the identity it is stored by.
    type Stored;

    fn head(&self) -> &DraftHead;

    fn head_mut(&mut self) -> &mut DraftHead;

    /// Follows a change of the draft: what the last save was refused for no longer describes it.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.head_mut().clear();
        cx.notify();
    }

    /// Whether the form holds something that only a save stores: it differs from the draft it
    /// opened on or was last stored as, or waits for a picture being chosen.
    fn is_dirty(&self, cx: &App) -> bool;

    /// Whether a picture is being chosen for the draft, which no request to store it holds yet.
    fn waits_for_picture(&self) -> bool {
        false
    }

    /// The request that stores what the form spells for `editor`, which is this one, or why that
    /// cannot be stored.
    fn request(&self, editor: EditorId, cx: &App) -> Result<LibraryEvent, Refusal>;

    /// [`Self::request`] for a user who asked to save, whom a refusal leads to what it is about.
    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        self.request(editor, cx)
    }

    /// Takes `stored` for the draft the form is compared with and the next save overwrites. What
    /// the form shows stays as it is.
    fn continue_on(&mut self, stored: Self::Stored);

    /// What takes the focus as the form opens.
    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.head().focus_handle(cx)
    }

    /// Asks for what the form shows besides the draft, once the Library hears it.
    fn opened(&mut self, _: &mut Context<Self>) {}

    /// Leaves the field that fills the form for the whole of it. Returns whether one did.
    fn collapse(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }
}

/// The long-text field called `label` of the form `E`, holding `value`, and what tells the form of
/// its changes.
pub(super) fn long_text<E: LibraryEditor>(
    value: &str,
    label: impl Into<SharedString>,
    selectors: LongTextSelectors,
    window: &mut Window,
    cx: &mut Context<E>,
) -> (Entity<LongTextField>, Subscription) {
    let field = cx.new(|cx| LongTextField::new(value, label, selectors, None, window, cx));
    let changes = cx.subscribe(&field, |editor: &mut E, _, event, cx| match event {
        LongTextEvent::Changed => editor.changed(cx),
        LongTextEvent::Resized => cx.notify(),
        LongTextEvent::Blurred => {}
    });
    (field, changes)
}

/// An open editor of any kind.
pub(super) trait EditorForm {
    fn id(&self) -> EditorId;
    fn kind(&self) -> Kind;
    fn view(&self) -> AnyView;
    fn head<'a>(&self, cx: &'a App) -> &'a DraftHead;
    fn is_dirty(&self, cx: &App) -> bool;
    fn waits_for_picture(&self, cx: &App) -> bool;
    /// What [`LibraryEditor::request`] returns for this editor.
    fn request(&self, cx: &App) -> Result<LibraryEvent, Refusal>;
    /// What [`LibraryEditor::save`] returns for this editor.
    fn save(&self, window: &mut Window, cx: &mut App) -> Result<LibraryEvent, Refusal>;
    /// Says in the form why its draft was not stored, with the focus in the Name field when it was
    /// the name.
    fn refuse(&self, refusal: Refusal, window: &mut Window, cx: &mut App);
    fn collapse(&self, window: &mut Window, cx: &mut App) -> bool;
}

impl<E: LibraryEditor> EditorForm for Entity<E> {
    fn id(&self) -> EditorId {
        EditorId(self.entity_id())
    }

    fn kind(&self) -> Kind {
        E::KIND
    }

    fn view(&self) -> AnyView {
        self.clone().into()
    }

    fn head<'a>(&self, cx: &'a App) -> &'a DraftHead {
        self.read(cx).head()
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.read(cx).is_dirty(cx)
    }

    fn waits_for_picture(&self, cx: &App) -> bool {
        self.read(cx).waits_for_picture()
    }

    fn request(&self, cx: &App) -> Result<LibraryEvent, Refusal> {
        self.read(cx).request(EditorForm::id(self), cx)
    }

    fn save(&self, window: &mut Window, cx: &mut App) -> Result<LibraryEvent, Refusal> {
        self.update(cx, |form, cx| form.save(EditorForm::id(self), window, cx))
    }

    fn refuse(&self, refusal: Refusal, window: &mut Window, cx: &mut App) {
        self.update(cx, |form, cx| {
            match refusal {
                Refusal::Name(..) => {
                    form.collapse(window, cx);
                    form.head().page.set_offset(Point::default());
                    window.focus(&form.head().focus_handle(cx), cx);
                }
                // Where the Library is wide the list ends the page, and elsewhere it is in view.
                Refusal::Listed(_) if Layout::of(window, cx) == Layout::Wide => {
                    form.head().scroll_to_end();
                }
                Refusal::Listed(_) | Refusal::Form(_) => {}
            }
            form.head_mut().refuse(refusal);
            cx.notify();
        });
    }

    fn collapse(&self, window: &mut Window, cx: &mut App) -> bool {
        self.update(cx, |form, cx| form.collapse(window, cx))
    }
}

/// Why something was refused, as an alert named `selector`.
pub(super) fn editor_error(
    selector: &'static str,
    error: Option<SharedString>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let danger = cx.theme().danger;
    error.map(|error| {
        div()
            .id(selector)
            .debug_selector(move || selector.to_owned())
            .role(Role::Alert)
            .text_sm()
            .text_color(danger)
            .child(error)
    })
}

/// Names the diagnostic at `position` in the open editor's list so headless tests can find it.
pub fn editor_diagnostic_selector(position: usize) -> String {
    format!("library-editor-diagnostic-{position}")
}

/// How assistive technology announces a diagnostic line: an error that blocks Save as an alert,
/// like the form's own error line, and a warning as a status.
fn diagnostic_role(severity: Severity) -> Role {
    match severity {
        Severity::Error => Role::Alert,
        Severity::Warning => Role::Status,
    }
}

/// What is wrong with an editor's draft, one line each: an error says the draft
/// cannot be saved, a warning that it can. `None` when nothing is wrong.
pub(super) fn editor_diagnostics(diagnostics: &[Diagnostic], cx: &App) -> Option<AnyElement> {
    if diagnostics.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let lines = diagnostics
        .iter()
        .enumerate()
        .map(|(position, diagnostic)| {
            let label = severity_label(diagnostic.severity);
            let colour = match diagnostic.severity {
                Severity::Error => theme.danger,
                Severity::Warning => theme.warning,
            };
            let selector = editor_diagnostic_selector(position);
            h_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .role(diagnostic_role(diagnostic.severity))
                .gap_2()
                .text_sm()
                .text_color(colour)
                .items_start()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().flex_1().min_w_0().child(diagnostic.message.clone()))
        });
    Some(v_flex().gap_1().children(lines).into_any_element())
}

/// What one line says of `diagnostics`.
#[derive(Debug, PartialEq)]
struct SummedUp {
    title: &'static str,
    /// The first of them, errors before warnings.
    summary: String,
    /// All of them, one to a line.
    report: String,
    worst: Severity,
}

fn summed_up(diagnostics: &[Diagnostic]) -> Option<SummedUp> {
    let mut ordered: Vec<&Diagnostic> = diagnostics.iter().collect();
    ordered.sort_by_key(|diagnostic| diagnostic.severity != Severity::Error);
    let lines: Vec<String> = ordered
        .iter()
        .map(|diagnostic| {
            let label = severity_label(diagnostic.severity);
            format!("{label}: {}", diagnostic.message)
        })
        .collect();
    let worst = ordered.first()?.severity;
    Some(SummedUp {
        title: match worst {
            Severity::Error => "Errors",
            Severity::Warning => "Warnings",
        },
        summary: lines.first()?.clone(),
        report: lines.join("\n"),
        worst,
    })
}

fn severity_label(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "Error",
        Severity::Warning => "Warning",
    }
}

/// [`editor_diagnostics`] in one line, with the whole list behind Details.
pub(super) fn diagnostics_line(diagnostics: &[Diagnostic]) -> Option<FeedbackLine> {
    let said = summed_up(diagnostics)?;
    let tone = match said.worst {
        Severity::Error => Tone::Failed,
        Severity::Warning => Tone::Warning,
    };
    Some(summed_up_line(
        EDITOR_NOTICE_SELECTOR,
        said.title,
        said.summary.into(),
        said.report.into(),
        tone,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_says_an_error_before_a_warning_that_came_first_and_reports_both() {
        let said = summed_up(&[Diagnostic::warning("odd"), Diagnostic::error("broken")]);

        assert_eq!(
            said,
            Some(SummedUp {
                title: "Errors",
                summary: "Error: broken".to_owned(),
                report: "Error: broken\nWarning: odd".to_owned(),
                worst: Severity::Error,
            })
        );
        assert_eq!(summed_up(&[]), None);
    }

    #[test]
    fn an_error_that_blocks_save_is_an_alert_and_a_warning_a_status() {
        assert_eq!(diagnostic_role(Severity::Error), Role::Alert);
        assert_eq!(diagnostic_role(Severity::Warning), Role::Status);
    }
}
