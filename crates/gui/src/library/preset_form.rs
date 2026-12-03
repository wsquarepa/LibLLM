//! What the instruct, context and reasoning preset editors share: the draft they started from,
//! the name field, the refusal of the last save and the turn prompt preview beside the form.

use adamantine_app::preset_store::GlobalPreset;
use adamantine_app::turn_prompt_preview::PresetDraft;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, SharedString,
    Subscription, Window,
};
use gpui_component::input::{InputState, TextareaState};

use super::editing::EditorEvent;
use super::global_preset_list::GlobalDraft;
use super::turn_prompt_preview::{TurnPromptPreviewPane, editor_preview};

const NEW_PRESET_TITLE: &str = "New preset";
/// The lines a preset's text field shows at least and grows to.
const FIELD_LINES: (usize, usize) = (1, 4);

pub struct PresetForm<T> {
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: GlobalDraft<T>,
    name: Entity<InputState>,
    error: Option<SharedString>,
    preview: Entity<TurnPromptPreviewPane>,
}

impl<T> PresetForm<T> {
    /// Why the last save was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The turn prompt preview beside the form.
    pub fn preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.preview
    }

    /// The text the name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }
}

impl<T: GlobalPreset + Into<PresetDraft>> PresetForm<T> {
    /// The shared part of an editor of kind `T` that starts as `original`, with the subscription
    /// that relays its preview's requests as the editor's events.
    pub(super) fn new<E: EventEmitter<EditorEvent>>(
        original: GlobalDraft<T>,
        window: &mut Window,
        cx: &mut Context<E>,
    ) -> (Self, Subscription) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        name.update(cx, |name, cx| {
            name.set_value(original.preset.name().to_owned(), window, cx);
        });
        let (preview, relay) = editor_preview(original.preset.clone().into(), window, cx);
        let form = Self {
            original,
            name,
            error: None,
            preview,
        };
        (form, relay)
    }

    /// The preset the editor started from.
    pub(super) fn original(&self) -> &T {
        &self.original.preset
    }

    pub(super) fn name_input(&self) -> &Entity<InputState> {
        &self.name
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, or that it is a new preset when it started unnamed.
    pub(super) fn title(&self) -> &str {
        match self.original.preset.name() {
            "" => NEW_PRESET_TITLE,
            name => name,
        }
    }

    /// `preset`, as the form spells it, saved as the preset the editor started from.
    pub(super) fn draft(&self, preset: T) -> GlobalDraft<T> {
        GlobalDraft {
            id: self.original.id,
            preset,
        }
    }

    pub(super) fn is_dirty(&self, preset: &T) -> bool {
        *preset != self.original.preset
    }

    pub(super) fn fail<E: 'static>(
        &mut self,
        message: impl Into<SharedString>,
        cx: &mut Context<E>,
    ) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Clears the refusal of the last save and previews `preset`, the changed draft.
    pub(super) fn draft_changed<E: 'static>(&mut self, preset: T, cx: &mut Context<E>) {
        self.error = None;
        let draft = preset.into();
        self.preview
            .update(cx, |preview, cx| preview.set_draft(draft, cx));
        cx.notify();
    }
}

/// A text field of a preset editor, holding `value`.
pub(super) fn text_input<E: 'static>(
    value: &str,
    window: &mut Window,
    cx: &mut Context<E>,
) -> Entity<TextareaState> {
    let (min, max) = FIELD_LINES;
    let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(min, max));
    input.update(cx, |input, cx| {
        input.set_value(value.to_owned(), window, cx);
    });
    input
}
