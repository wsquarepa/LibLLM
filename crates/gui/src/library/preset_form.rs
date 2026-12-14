//! What the instruct, context and reasoning preset editors share: the draft they started from,
//! the head of the form and the turn prompt preview beside it.

use adamantine_app::preset_store::GlobalPreset;
use gpui::{App, AppContext as _, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, TextareaState};
use uuid::Uuid;

use super::LibraryEvent;
use super::editor::{DraftHead, EditorId, LibraryEditor};
use super::request::{AnyPreset, Draft, ItemId, LibraryRequest, RowItem};
use super::turn_prompt_preview::{Pace, TurnPromptPreviewPane, editor_preview};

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

    /// The preset the editor started from or last stored.
    pub(super) fn original(&self) -> &T {
        &self.original.preset
    }

    /// The request that stores `preset`, as the form spells it, for `editor` as the preset the
    /// editor started from. `draft` is the [`Draft`] of its kind.
    pub(super) fn save(
        &self,
        editor: EditorId,
        preset: T,
        draft: fn(GlobalDraft<T>) -> Draft,
    ) -> LibraryEvent {
        let id = self.original.id;
        LibraryRequest::save(editor, draft(GlobalDraft { id, preset })).into()
    }

    /// Takes `stored` for the draft the form is compared with and the next save overwrites.
    pub(super) fn continue_on(&mut self, stored: GlobalDraft<T>) {
        self.head.stored_as(stored.preset.name());
        self.original = stored;
    }

    /// Clears the refusal of the last save and previews `preset`, the changed draft.
    pub(super) fn draft_changed<E: 'static>(&mut self, preset: T, cx: &mut Context<E>) {
        self.head.clear();
        let draft = preset.into();
        self.preview
            .update(cx, |preview, cx| preview.set_draft(draft, cx));
        cx.notify();
    }

    /// Asks for the preview of the draft as it started.
    pub(super) fn opened(&self, cx: &mut App) {
        self.preview
            .update(cx, |preview, cx| preview.request(Pace::Now, cx));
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
