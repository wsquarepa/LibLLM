//! The context preset editor's form: a name and the story string in a long-text field, with the
//! story string's diagnostics under it, and the draft they spell. An error blocks Save; a warning
//! does not.

use adamantine_core::preset::{ContextPreset, Diagnostic, NamedPreset as _};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Render, SharedString, Subscription,
    Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent};
use gpui_component::v_flex;

use super::editing::{
    EditorEvent, FooterSelectors, FormState, editor_diagnostics, editor_error, editor_footer,
};
use super::global_preset_list::GlobalDraft;
use super::preset_form::PresetForm;
use super::turn_prompt_preview::beside_preview;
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
const STORY_SELECTORS: LongTextSelectors = LongTextSelectors::new(
    CONTEXT_EDITOR_STORY_SELECTOR,
    CONTEXT_EDITOR_EXPAND_SELECTOR,
);
pub struct ContextEditor {
    form: PresetForm<ContextPreset>,
    story: Entity<LongTextField>,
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
        let (form, relay) = PresetForm::new(original, window, cx);
        let name_changed = cx.subscribe(
            form.name_input(),
            |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.draft_changed(cx);
                }
            },
        );
        let story_changed =
            cx.subscribe(&story, |editor: &mut Self, _, event: &LongTextEvent, cx| {
                if matches!(event, LongTextEvent::Changed) {
                    editor.draft_changed(cx);
                }
                cx.notify();
            });
        Self {
            form,
            story,
            _subscriptions: [name_changed, story_changed, relay],
        }
    }

    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        let preset = self.preset(cx);
        self.form.draft_changed(preset, cx);
    }

    /// The name field, the refusal of the last save and the preview.
    pub fn form(&self) -> &PresetForm<ContextPreset> {
        &self.form
    }

    pub(super) fn form_mut(&mut self) -> &mut PresetForm<ContextPreset> {
        &mut self.form
    }

    /// The text the story string field holds.
    pub fn story_string(&self, cx: &App) -> String {
        self.story.read(cx).value(cx)
    }

    /// The preset the form spells.
    fn preset(&self, cx: &App) -> ContextPreset {
        ContextPreset {
            name: self.form.name(cx),
            story_string: self.story_string(cx),
        }
    }

    /// What a save stores.
    pub(super) fn draft(&self, cx: &App) -> GlobalDraft<ContextPreset> {
        self.form.draft(self.preset(cx))
    }

    /// What is wrong with the story string as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.preset(cx).diagnostics()
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.form.is_dirty(&self.preset(cx))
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
                            .child(Input::new(self.form.name_input()).aria_label("Name")),
                    ),
                )
            })
            .child(self.story.clone())
            .children(editor_diagnostics(&diagnostics, cx))
            .children(editor_error(
                CONTEXT_EDITOR_ERROR_SELECTOR,
                self.form.error().map(SharedString::new),
                cx,
            ));
        v_flex()
            .debug_selector(|| CONTEXT_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, self.form.preview()))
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
