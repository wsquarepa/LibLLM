//! What the instruct, context and reasoning preset editors share: the draft they started from,
//! the head of the form and the turn prompt preview beside it.

use adamantine_app::preset_store::GlobalPreset;
use adamantine_core::preset::NamedPreset as _;
use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, Render, Subscription, Window,
    prelude::*,
};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::v_flex;
use uuid::Uuid;

use super::editor::{DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal};
use super::grid::Layout;
use super::request::{AnyPreset, Draft, ItemId, LibraryRequest, RowItem};
use super::turn_prompt_preview::{Pace, TurnPromptPreviewPane, editor_preview};
use super::{Kind, LibraryEvent, PADDING};
use crate::dialog_controls::room;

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
        let head = DraftHead::new(
            original.preset.name(),
            NEW_PRESET_TITLE,
            "Preset name",
            window,
            cx,
        );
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

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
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

    /// The one `field` that fills the form, beside the preview where the Library is wide.
    pub(super) fn expanded(&self, field: impl IntoElement, window: &Window, cx: &App) -> Div {
        let field = room().p(PADDING).child(field);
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
