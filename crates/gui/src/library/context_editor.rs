//! The context preset editor's form: a name and the story string in a long-text field, with the
//! story string's diagnostics under it, and the draft they spell. An error blocks Save; a warning
//! does not.

use adamantine_core::preset::{ContextPreset, Diagnostic, NamedPreset as _};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Render, Subscription, Window, div,
    prelude::*,
};
use gpui_component::input::InputEvent;
use gpui_component::v_flex;

use super::editor::{
    DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_diagnostics, editor_footer,
};
use super::global_preset_list::{GlobalDraft, LibraryPreset as _};
use super::preset_form::PresetForm;
use super::turn_prompt_preview::beside_preview;
use super::{Kind, LibraryEvent};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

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
    _subscriptions: [Subscription; 2],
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
        let form = PresetForm::new(original, window, cx);
        let name_changed = cx.subscribe(
            form.head.input(),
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
            _subscriptions: [name_changed, story_changed],
        }
    }

    fn draft_changed(&mut self, cx: &mut Context<Self>) {
        let preset = self.preset(cx);
        self.form.draft_changed(preset, cx);
    }

    /// What the three kinds of preset editor share: the head of the form and the preview.
    pub fn form(&self) -> &PresetForm<ContextPreset> {
        &self.form
    }

    /// The text the story string field holds.
    pub fn story_string(&self, cx: &App) -> String {
        self.story.read(cx).value(cx)
    }

    /// The preset the form spells.
    fn preset(&self, cx: &App) -> ContextPreset {
        ContextPreset {
            name: self.form.head.name(cx),
            story_string: self.story_string(cx),
        }
    }

    /// What is wrong with the story string as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.preset(cx).diagnostics()
    }
}

impl LibraryEditor for ContextEditor {
    const KIND: Kind = ContextPreset::LIBRARY_KIND;

    type Stored = GlobalDraft<ContextPreset>;

    fn head(&self) -> &DraftHead {
        &self.form.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.form.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.preset(cx) != *self.form.original()
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        Ok(self.form.save(editor, self.preset(cx)))
    }

    fn continue_on(&mut self, stored: GlobalDraft<ContextPreset>) {
        self.form.continue_on(stored);
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.form.opened(cx);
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
