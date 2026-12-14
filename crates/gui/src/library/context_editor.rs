//! The context preset editor's form: a name and the story string in a long-text field, with the
//! story string's diagnostics under it, and the draft they spell. An error blocks Save; a warning
//! does not.

use adamantine_core::preset::{ContextPreset, Diagnostic, NamedPreset as _};
use gpui::{App, Context, Entity, EventEmitter, Render, Subscription, Window, div, prelude::*};
use gpui_component::v_flex;

use super::Kind;
use super::editor::{EditorEvent, editor_diagnostics, editor_footer, long_text};
use super::preset_form::{GlobalDraft, PresetEditor, PresetForm};
use super::request::Draft;
use super::turn_prompt_preview::beside_preview;
use crate::long_text::{LongTextField, LongTextSelectors};

pub const CONTEXT_EDITOR_SELECTOR: &str = "context-editor";
pub const CONTEXT_EDITOR_STORY_SELECTOR: &str = "context-editor-story-string";
pub const CONTEXT_EDITOR_EXPAND_SELECTOR: &str = "context-editor-expand";

const STORY_SELECTORS: LongTextSelectors = LongTextSelectors::new(
    CONTEXT_EDITOR_STORY_SELECTOR,
    CONTEXT_EDITOR_EXPAND_SELECTOR,
);
pub struct ContextEditor {
    form: PresetForm<ContextPreset>,
    story: Entity<LongTextField>,
    _story_changes: Subscription,
}

impl EventEmitter<EditorEvent> for ContextEditor {}

impl ContextEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(
        original: GlobalDraft<ContextPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let story = &original.preset.story_string;
        let (story, story_changes) = long_text(story, "Story string", STORY_SELECTORS, window, cx);
        Self {
            form: PresetForm::new(original, window, cx),
            story,
            _story_changes: story_changes,
        }
    }

    /// What the three kinds of preset editor share: the head of the form and the preview.
    pub fn form(&self) -> &PresetForm<ContextPreset> {
        &self.form
    }

    /// The text the story string field holds.
    pub fn story_string(&self, cx: &App) -> String {
        self.story.read(cx).value(cx)
    }

    /// What is wrong with the story string as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.preset(cx).diagnostics()
    }
}

impl PresetEditor for ContextEditor {
    const KIND: Kind = Kind::ContextPreset;
    type Preset = ContextPreset;
    const DRAFT: fn(GlobalDraft<ContextPreset>) -> Draft = Draft::ContextPreset;

    fn form(&self) -> &PresetForm<ContextPreset> {
        &self.form
    }

    fn form_mut(&mut self) -> &mut PresetForm<ContextPreset> {
        &mut self.form
    }

    fn preset(&self, cx: &App) -> ContextPreset {
        ContextPreset {
            name: self.form.head.name(cx),
            story_string: self.story_string(cx),
        }
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.story
            .update(cx, |field, cx| field.collapse(window, cx))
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
                form.child(self.form.head.name_field(div(), cx))
            })
            .child(self.story.clone())
            .children(editor_diagnostics(&diagnostics, cx))
            .children(self.form.head.error_line(cx));
        v_flex()
            .debug_selector(|| CONTEXT_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, self.form.preview()))
            .when(!expanded, |editor| editor.child(editor_footer(None, cx)))
    }
}
