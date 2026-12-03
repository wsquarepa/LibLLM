//! The context preset editor's form: a name and the story string in a long-text field, with the
//! story string's diagnostics under it, and the draft they spell. An error blocks Save; a warning
//! does not.

use adamantine_app::turn_prompt_preview::PresetDraft;
use adamantine_core::preset::{ContextPreset, Diagnostic, NamedPreset as _};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::v_flex;

use super::editing::{
    EditorEvent, FooterSelectors, FormState, editor_diagnostics, editor_error, editor_footer,
};
use super::global_preset_list::GlobalDraft;
use super::turn_prompt_preview::{TurnPromptPreviewPane, beside_preview, editor_preview};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

pub const CONTEXT_EDITOR_SELECTOR: &str = "context-editor";
pub const CONTEXT_EDITOR_NAME_SELECTOR: &str = "context-editor-name";
pub const CONTEXT_EDITOR_ERROR_SELECTOR: &str = "context-editor-error";
pub const CONTEXT_EDITOR_CANCEL_SELECTOR: &str = "context-editor-cancel";
pub const CONTEXT_EDITOR_SAVE_SELECTOR: &str = "context-editor-save";
pub const CONTEXT_EDITOR_STORY_SELECTOR: &str = "context-editor-story-string";
pub const CONTEXT_EDITOR_EXPAND_SELECTOR: &str = "context-editor-expand";

const FOOTER_SELECTORS: FooterSelectors = FooterSelectors {
    cancel: CONTEXT_EDITOR_CANCEL_SELECTOR,
    save: CONTEXT_EDITOR_SAVE_SELECTOR,
};
const STORY_SELECTORS: LongTextSelectors = LongTextSelectors {
    field: CONTEXT_EDITOR_STORY_SELECTOR,
    expand: CONTEXT_EDITOR_EXPAND_SELECTOR,
};
const NEW_PRESET_TITLE: &str = "New preset";

pub struct ContextEditor {
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: GlobalDraft<ContextPreset>,
    name: Entity<InputState>,
    story: Entity<LongTextField>,
    error: Option<SharedString>,
    preview: Entity<TurnPromptPreviewPane>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<EditorEvent> for ContextEditor {}

impl ContextEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(
        original: GlobalDraft<ContextPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        name.update(cx, |name, cx| {
            name.set_value(original.preset.name.clone(), window, cx);
        });
        let story = cx.new(|cx| {
            LongTextField::new(
                &original.preset.story_string,
                "Story string",
                STORY_SELECTORS,
                None,
                window,
                cx,
            )
        });
        let name_changed = cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                editor.draft_changed(cx);
            }
        });
        let story_changed =
            cx.subscribe(&story, |editor: &mut Self, _, event: &LongTextEvent, cx| {
                if matches!(event, LongTextEvent::Changed) {
                    editor.draft_changed(cx);
                }
                cx.notify();
            });
        let (preview, relay) =
            editor_preview(PresetDraft::Context(original.preset.clone()), window, cx);
        Self {
            original,
            name,
            story,
            error: None,
            preview,
            _subscriptions: [name_changed, story_changed, relay],
        }
    }

    /// Clears the refusal of the last save and previews the changed draft.
    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let draft = PresetDraft::Context(self.draft(cx).preset);
        self.preview
            .update(cx, |preview, cx| preview.set_draft(draft, cx));
        cx.notify();
    }

    /// The turn prompt preview beside the form.
    pub fn preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.preview
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, or that it is a new preset when it started unnamed.
    pub(super) fn title(&self) -> &str {
        if self.original.preset.name.is_empty() {
            NEW_PRESET_TITLE
        } else {
            &self.original.preset.name
        }
    }

    /// The text the name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// The text the story string field holds.
    pub fn story_string(&self, cx: &App) -> String {
        self.story.read(cx).value(cx)
    }

    /// Why the last save was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// What the form spells.
    pub(super) fn draft(&self, cx: &App) -> GlobalDraft<ContextPreset> {
        GlobalDraft {
            id: self.original.id,
            preset: ContextPreset {
                name: self.name(cx),
                story_string: self.story_string(cx),
            },
        }
    }

    /// What is wrong with the story string as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.draft(cx).preset.diagnostics()
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.draft(cx).preset != self.original.preset
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }
}

impl Render for ContextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.story.read(cx).is_expanded();
        let diagnostics = self.diagnostics(cx);
        let form = v_flex()
            .size_full()
            .gap_3()
            .when(!expanded, |form| {
                form.child(
                    v_flex().gap_1().child(div().child("Name")).child(
                        div()
                            .debug_selector(|| CONTEXT_EDITOR_NAME_SELECTOR.to_owned())
                            .child(Input::new(&self.name).aria_label("Name")),
                    ),
                )
            })
            .child(self.story.clone())
            .children(editor_diagnostics(&diagnostics, cx))
            .children(editor_error(
                CONTEXT_EDITOR_ERROR_SELECTOR,
                self.error.clone(),
                cx,
            ));
        v_flex()
            .debug_selector(|| CONTEXT_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, &self.preview))
            .when(!expanded, |editor| {
                editor.child(editor_footer(
                    FOOTER_SELECTORS,
                    None,
                    FormState::Editing,
                    cx,
                ))
            })
    }
}
