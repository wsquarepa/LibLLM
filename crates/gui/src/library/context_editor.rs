//! The context preset editor's form: a name and the story string in a long-text field, with the
//! story string's diagnostics under it, and the draft they spell. An error blocks Save; a warning
//! does not.

use adamantine_core::preset::{ContextPreset, Diagnostic, NamedPreset as _};
use gpui::{App, Context, Entity, EventEmitter, Render, Subscription, Window, prelude::*};
use gpui_component::v_flex;

use super::Kind;
use super::editor::{EditorEvent, editor_page, long_text};
use super::preset_form::{
    GlobalDraft, PlacedDiagnostics, PresetEditor, PresetForm, placed_diagnostics,
};
use super::request::Draft;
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
        story.update(cx, |story, _| story.use_code_font());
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let PlacedDiagnostics {
            under_fields,
            above_footer,
        } = placed_diagnostics(&self.diagnostics(cx), window, cx);
        let body = if self.story.read(cx).is_expanded() {
            self.form
                .expanded(self.story.clone(), under_fields, window, cx)
        } else {
            let fields = v_flex()
                .child(self.form.head.name_field())
                .child(self.story.clone())
                .children(under_fields);
            self.form.page(fields, window, cx)
        };
        editor_page(
            CONTEXT_EDITOR_SELECTOR,
            &self.form.head,
            body,
            above_footer,
            None,
            cx,
        )
    }
}
