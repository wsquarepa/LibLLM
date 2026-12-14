//! What every editor of the Library has in common: the head of its form, its page and footer, what a
//! form asks of the Library, and how the Library handles it whatever it edits.

use adamantine_core::macros::MacroNameError;
use adamantine_core::preset::{Diagnostic, Severity};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, EntityId, EventEmitter,
    FocusHandle, Focusable as _, FontWeight, Pixels, Point, Render, Role, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::detail::marked;
use super::turn_prompt_preview::PreviewWanted;
use super::{GAP, Kind, LibraryEvent, PADDING};
use crate::dialog_controls::{CutLine, footer_bar, labelled_button, page};
use crate::feedback_line::{Tone, beside, summed_up_line};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

pub const EDITOR_NAME_SELECTOR: &str = "library-editor-name";
pub const EDITOR_NAME_ERROR_SELECTOR: &str = "library-editor-name-error";
/// Why the last save was refused for another reason than the name.
pub const EDITOR_ERROR_SELECTOR: &str = "library-editor-error";
const EDITOR_ERROR_DETAILS_SELECTOR: &str = "library-editor-error-details";
pub const EDITOR_CANCEL_SELECTOR: &str = "library-editor-cancel";
pub const EDITOR_SAVE_SELECTOR: &str = "library-editor-save";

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
    /// Anything else, which the editor says in its footer.
    Form(String),
}

impl Refusal {
    pub(super) fn into_reason(self) -> String {
        match self {
            Self::Name(_, reason) | Self::Form(reason) => reason,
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
    page: ScrollHandle,
    _name_changes: Subscription,
}

impl DraftHead {
    /// The head of the form `E`, whose draft starts called `name`, or is titled `untitled` when
    /// that is empty. Typing in the Name field clears what the last refusal said.
    pub(super) fn new<E: LibraryEditor>(
        name: &str,
        untitled: &'static str,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<E>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(placeholder);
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

    pub(super) fn input(&self) -> &Entity<InputState> {
        &self.name
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// Says why the draft was refused in place of what the refusal before said.
    pub(super) fn refuse(&mut self, refusal: Refusal) {
        self.clear();
        match refusal {
            Refusal::Name(wrong, reason) => self.name_error = Some((wrong, reason.into())),
            Refusal::Form(reason) => self.error = Some(reason.into()),
        }
    }

    /// Forgets why the last save was refused, as the draft it was about changed.
    pub(super) fn clear(&mut self) {
        self.name_error = None;
        self.error = None;
    }

    /// The Name field under `label`, with why the name was refused beside that.
    pub(super) fn name_field(&self, label: Div, cx: &App) -> Div {
        self.name_field_as(label, Input::new(&self.name), cx)
    }

    /// [`Self::name_field`] drawn as `input`, which shows [`Self::input`].
    pub(super) fn name_field_as(&self, label: Div, input: Input, cx: &App) -> Div {
        let error = self.name_error.clone().map(|(wrong, reason)| {
            summed_up_line(
                EDITOR_NAME_ERROR_SELECTOR,
                "Name",
                wrong.summary().into(),
                reason,
                Tone::Failed,
                cx,
            )
        });
        v_flex()
            .gap_1()
            .child(beside(label.child("Name"), error))
            .child(marked(EDITOR_NAME_SELECTOR, input.aria_label("Name")))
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

/// What an editor shows under the Library's header.
pub(super) struct EditorPage {
    pub(super) selector: &'static str,
    /// What [`DraftHead::form`] returns, or a [`room`].
    pub(super) body: Div,
    /// What the editor says of the draft as it is edited. It takes its height from the end of the
    /// body, so that nothing on show moves for it.
    pub(super) notice: Option<AnyElement>,
    /// A control of the form's own at the start of the footer.
    pub(super) leading: Option<AnyElement>,
}

impl EditorPage {
    /// Only a body, over the footer every editor has.
    pub(super) fn of(selector: &'static str, body: Div) -> Self {
        Self {
            selector,
            body,
            notice: None,
            leading: None,
        }
    }

    /// Draws the page over its footer: why the last save of `head`'s draft was refused, unless it
    /// was the name, then Cancel and Save, each asking the Library through [`EditorEvent`].
    pub(super) fn draw<E: LibraryEditor>(self, head: &DraftHead, cx: &Context<E>) -> Div {
        let Self {
            selector,
            body,
            notice,
            leading,
        } = self;
        let refused = head.error.clone().map(|reason| {
            CutLine::failure(
                EDITOR_ERROR_SELECTOR,
                EDITOR_ERROR_DETAILS_SELECTOR,
                "Not saved",
                reason,
            )
            .into_any_element()
        });
        let cancel = labelled_button(EDITOR_CANCEL_SELECTOR, None, "Cancel", None)
            .debug_selector(|| EDITOR_CANCEL_SELECTOR.to_owned())
            .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Cancel)))
            .into_any_element();
        let save = labelled_button(EDITOR_SAVE_SELECTOR, None, "Save", None)
            .debug_selector(|| EDITOR_SAVE_SELECTOR.to_owned())
            .primary()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Save)))
            .into_any_element();
        v_flex()
            .debug_selector(move || selector.to_owned())
            .size_full()
            .child(body)
            .children(notice.map(|notice| {
                div()
                    .flex_shrink_0()
                    .h_auto()
                    .max_h(NOTICE_MAX_HEIGHT)
                    .px(PADDING)
                    .pb(GAP)
                    .child(notice)
                    .overflow_y_scrollbar()
            }))
            .child(footer_bar(leading, refused, [cancel, save], cx))
    }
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

    /// The request that stores what the form spells for `editor`, which is this one, or why that
    /// cannot be stored.
    fn save(
        &mut self,
        editor: EditorId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal>;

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

    fn save(&self, window: &mut Window, cx: &mut App) -> Result<LibraryEvent, Refusal> {
        self.update(cx, |form, cx| form.save(EditorForm::id(self), window, cx))
    }

    fn refuse(&self, refusal: Refusal, window: &mut Window, cx: &mut App) {
        self.update(cx, |form, cx| {
            if matches!(refusal, Refusal::Name(..)) {
                form.collapse(window, cx);
                form.head().page.set_offset(Point::default());
                window.focus(&form.head().focus_handle(cx), cx);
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
            let (label, colour) = match diagnostic.severity {
                Severity::Error => ("Error", theme.danger),
                Severity::Warning => ("Warning", theme.warning),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_that_blocks_save_is_an_alert_and_a_warning_a_status() {
        assert_eq!(diagnostic_role(Severity::Error), Role::Alert);
        assert_eq!(diagnostic_role(Severity::Warning), Role::Status);
    }
}
