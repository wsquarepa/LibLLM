//! What the instruct, context and reasoning preset editors share: the draft they started from,
//! the head of the form and the turn prompt preview beside it.

use adamantine_app::preset_store::GlobalPreset;
use adamantine_core::preset::{Diagnostic, NamedPreset as _};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, Render, Subscription,
    Window, div, prelude::*,
};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::{ActiveTheme as _, v_flex};
use uuid::Uuid;

use super::editor::{
    DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, diagnostics_line, editor_diagnostics,
    scrolling_notice,
};
use super::grid::Layout;
use super::request::{AnyPreset, Draft, ItemId, LibraryRequest, RowItem};
use super::turn_prompt_preview::{Pace, TurnPromptPreviewPane, editor_preview};
use super::{GAP, Kind, LibraryEvent, PADDING};
use crate::dialog_controls::room;
use crate::feedback_line::{beside, kept_line};

const NEW_PRESET_TITLE: &str = "New preset";
/// The lines a preset's text field shows at least and grows to.
const FIELD_LINES: (usize, usize) = (1, 4);

/// What a save stores. `id` is `None` for a preset that does not exist yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GlobalDraft<T> {
    pub(crate) id: Option<Uuid>,
    pub(crate) preset: T,
}

impl<T: GlobalPreset> GlobalDraft<T> {
    /// The stored preset the draft is of.
    pub(super) fn item(&self) -> Option<ItemId> {
        Some(ItemId::Row(RowItem::GlobalPreset(T::KIND, self.id?)))
    }
}

pub struct PresetForm<T> {
    /// The draft as it started or was last stored, which the form is compared with to tell whether
    /// it changed.
    original: GlobalDraft<T>,
    pub(super) head: DraftHead,
    preview: Entity<TurnPromptPreviewPane>,
    _relay: Subscription,
}

impl<T> PresetForm<T> {
    /// The turn prompt preview beside the form.
    pub fn preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.preview
    }
}

impl<T: GlobalPreset + Into<AnyPreset>> PresetForm<T> {
    /// The shared part of the editor `E` of kind `T` that starts as `original`. The requests of
    /// its preview are relayed as the editor's events.
    pub(super) fn new<E: LibraryEditor>(
        original: GlobalDraft<T>,
        window: &mut Window,
        cx: &mut Context<E>,
    ) -> Self {
        let head = DraftHead::new(original.preset.name(), NEW_PRESET_TITLE, window, cx);
        let (preview, relay) = editor_preview(original.preset.clone().into(), window, cx);
        Self {
            original,
            head,
            preview,
            _relay: relay,
        }
    }
}

/// An editor of one kind of preset: a [`PresetForm`] and the fields of its own that spell the rest
/// of the preset.
pub(crate) trait PresetEditor: Render + EventEmitter<EditorEvent> + Sized {
    const KIND: Kind;
    type Preset: GlobalPreset + Into<AnyPreset>;
    /// The [`Draft`] of its kind.
    const DRAFT: fn(GlobalDraft<Self::Preset>) -> Draft;

    fn form(&self) -> &PresetForm<Self::Preset>;

    fn form_mut(&mut self) -> &mut PresetForm<Self::Preset>;

    /// The preset the form spells.
    fn preset(&self, cx: &App) -> Self::Preset;

    /// As [`LibraryEditor::collapse`].
    fn collapse(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }
}

impl<E: PresetEditor> LibraryEditor for E {
    const KIND: Kind = <E as PresetEditor>::KIND;

    type Stored = GlobalDraft<E::Preset>;

    fn head(&self) -> &DraftHead {
        &self.form().head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.form_mut().head
    }

    /// Previews the changed draft too.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.head_mut().clear();
        let draft = self.preset(cx).into();
        self.form()
            .preview
            .update(cx, |preview, cx| preview.set_draft(draft, cx));
        cx.notify();
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.preset(cx) != self.form().original.preset
    }

    fn request(&self, editor: EditorId, cx: &App) -> Result<LibraryEvent, Refusal> {
        let id = self.form().original.id;
        let preset = self.preset(cx);
        Ok(LibraryRequest::save(editor, E::DRAFT(GlobalDraft { id, preset })).into())
    }

    fn continue_on(&mut self, stored: GlobalDraft<E::Preset>) {
        let form = self.form_mut();
        form.head.stored_as(stored.preset.name());
        form.original = stored;
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.form()
            .preview
            .update(cx, |preview, cx| preview.request(Pace::Now, cx));
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        PresetEditor::collapse(self, window, cx)
    }
}

impl<T> PresetForm<T> {
    /// The form's `fields` beside the preview, or over it in one page where the Library is narrow.
    pub(super) fn page(&self, fields: Div, window: &Window, cx: &App) -> Div {
        match Layout::of(window, cx) {
            Layout::Wide => self.beside_preview(self.head.form(fields)),
            Layout::Narrow => self.head.form(fields.child(self.preview.clone())),
        }
    }

    /// The one `field` that fills the form, over `under`, beside the preview where the Library is
    /// wide.
    pub(super) fn expanded(
        &self,
        field: impl IntoElement,
        under: Option<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> Div {
        let field = room()
            .p(PADDING)
            .gap(GAP)
            .child(field)
            .children(under.map(|under| scrolling_notice(div().child(under))));
        match Layout::of(window, cx) {
            Layout::Wide => self.beside_preview(field),
            Layout::Narrow => field,
        }
    }

    fn beside_preview(&self, form: Div) -> Div {
        let column = || v_flex().flex_1().min_w_0().h_full();
        room()
            .flex_row()
            .child(column().child(form))
            .child(column().py(PADDING).pr(PADDING).child(self.preview.clone()))
    }
}

/// Where an editor shows what is wrong with its draft.
pub(super) struct PlacedDiagnostics {
    /// The list, under the form's fields, where the Library is wide. The preview beside it then
    /// keeps its height.
    pub(super) under_fields: Option<AnyElement>,
    /// One line above the footer where the Library is narrow, kept whether or not there is
    /// something to say, so that a diagnostic that comes or goes moves nothing.
    pub(super) above_footer: Option<AnyElement>,
}

pub(super) fn placed_diagnostics(
    diagnostics: &[Diagnostic],
    window: &Window,
    cx: &App,
) -> PlacedDiagnostics {
    match Layout::of(window, cx) {
        Layout::Wide => PlacedDiagnostics {
            under_fields: editor_diagnostics(diagnostics, cx),
            above_footer: None,
        },
        Layout::Narrow => PlacedDiagnostics {
            under_fields: None,
            above_footer: Some(kept_line(diagnostics_line(diagnostics)).into_any_element()),
        },
    }
}

/// What is said beside the label of a value that holds nothing to see, such as "2 line breaks",
/// or `None` for an empty value and one with something to see.
fn unseen_value(value: &str) -> Option<String> {
    let (mut breaks, mut tabs, mut spaces) = (0, 0, 0);
    for character in value.replace("\r\n", "\n").chars() {
        match character {
            '\n' | '\r' => breaks += 1,
            '\t' => tabs += 1,
            other if other.is_whitespace() => spaces += 1,
            _ => return None,
        }
    }
    let counted: Vec<String> = [(breaks, "line break"), (tabs, "tab"), (spaces, "space")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, noun)| match count {
            1 => format!("1 {noun}"),
            _ => format!("{count} {noun}s"),
        })
        .collect();
    (!counted.is_empty()).then(|| counted.join(", "))
}

/// Names what is said beside the field named `field` while its value shows as an empty box.
pub fn blank_note_selector(field: &str) -> String {
    format!("{field}-blank")
}

/// `label` over the field named `selector` that holds `value`, saying beside it what a value holds
/// that shows as an empty box.
pub(super) fn value_label(label: Div, selector: &str, value: &str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let selector = blank_note_selector(selector);
    let unseen = unseen_value(value).map(|unseen| {
        div()
            .debug_selector(move || selector)
            .truncate()
            .text_sm()
            .text_color(muted)
            .child(unseen)
    });
    beside(label, unseen)
}

/// A text field of the preset editor `E`, holding `value`, and what tells the editor of its changes.
pub(super) fn text_input<E: LibraryEditor>(
    value: &str,
    window: &mut Window,
    cx: &mut Context<E>,
) -> (Entity<TextareaState>, Subscription) {
    let (min, max) = FIELD_LINES;
    let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(min, max));
    input.update(cx, |input, cx| {
        input.set_value(value.to_owned(), window, cx);
    });
    let changes = cx.subscribe(&input, |editor: &mut E, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            editor.changed(cx);
        }
    });
    (input, changes)
}

#[cfg(test)]
mod tests {
    use super::unseen_value;

    #[test]
    fn a_value_that_shows_nothing_is_counted_and_one_that_shows_something_or_is_empty_is_not() {
        let said = |value| unseen_value(value);

        assert_eq!(said("\n\n").as_deref(), Some("2 line breaks"));
        assert_eq!(said(" ").as_deref(), Some("1 space"));
        assert_eq!(
            said("\r\n\t  ").as_deref(),
            Some("1 line break, 1 tab, 2 spaces")
        );
        assert_eq!(said(""), None);
        assert_eq!(said("### Input:\n"), None);
    }
}
