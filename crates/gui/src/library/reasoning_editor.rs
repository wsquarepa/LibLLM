//! The reasoning preset editor's form: a name, the prefix that ends the turn prompt and the
//! suffix that closes a thinking block, with the draft's diagnostics under them.

use adamantine_core::preset::{Diagnostic, NamedPreset as _, ReasoningPreset};
use gpui::{App, Context, Entity, EventEmitter, Render, Subscription, Window, div, prelude::*};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::v_flex;

use super::editor::{
    DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_diagnostics, editor_footer,
};
use super::global_preset_list::{GlobalDraft, LibraryPreset as _};
use super::preset_form::{PresetForm, text_input};
use super::turn_prompt_preview::beside_preview;
use super::{Kind, LibraryEvent};

pub const REASONING_EDITOR_SELECTOR: &str = "reasoning-editor";
pub const REASONING_EDITOR_PREFIX_SELECTOR: &str = "reasoning-editor-prefix";
pub const REASONING_EDITOR_SUFFIX_SELECTOR: &str = "reasoning-editor-suffix";

pub struct ReasoningEditor {
    form: PresetForm<ReasoningPreset>,
    prefix: Entity<TextareaState>,
    suffix: Entity<TextareaState>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<EditorEvent> for ReasoningEditor {}

impl ReasoningEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(
        original: GlobalDraft<ReasoningPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefix = text_input(&original.preset.prefix, window, cx);
        let suffix = text_input(&original.preset.suffix, window, cx);
        let form = PresetForm::new(original, window, cx);
        let subscriptions = [
            cx.subscribe(form.head.input(), Self::draft_changed),
            cx.subscribe(&prefix, Self::draft_changed),
            cx.subscribe(&suffix, Self::draft_changed),
        ];
        Self {
            form,
            prefix,
            suffix,
            _subscriptions: subscriptions,
        }
    }

    fn draft_changed<E>(&mut self, _: Entity<E>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            let preset = self.preset(cx);
            self.form.draft_changed(preset, cx);
        }
    }

    /// What the three kinds of preset editor share: the head of the form and the preview.
    pub fn form(&self) -> &PresetForm<ReasoningPreset> {
        &self.form
    }

    /// The text the prefix field holds.
    pub fn prefix(&self, cx: &App) -> String {
        self.prefix.read(cx).value().to_string()
    }

    /// The text the suffix field holds.
    pub fn suffix(&self, cx: &App) -> String {
        self.suffix.read(cx).value().to_string()
    }

    /// The preset the form spells.
    fn preset(&self, cx: &App) -> ReasoningPreset {
        ReasoningPreset {
            name: self.form.head.name(cx),
            prefix: self.prefix(cx),
            suffix: self.suffix(cx),
        }
    }

    /// What is wrong with the prefix and suffix as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.preset(cx).diagnostics()
    }

    fn field(
        label: &'static str,
        selector: &'static str,
        input: &Entity<TextareaState>,
    ) -> impl IntoElement + use<> {
        v_flex().gap_1().child(div().child(label)).child(
            div()
                .debug_selector(move || selector.to_owned())
                .child(Textarea::new(input).aria_label(label)),
        )
    }
}

impl LibraryEditor for ReasoningEditor {
    const KIND: Kind = ReasoningPreset::LIBRARY_KIND;

    type Stored = GlobalDraft<ReasoningPreset>;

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

    fn continue_on(&mut self, stored: GlobalDraft<ReasoningPreset>) {
        self.form.continue_on(stored);
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.form.opened(cx);
    }
}

impl Render for ReasoningEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let diagnostics = self.diagnostics(cx);
        let form = v_flex()
            .size_full()
            .gap_3()
            .child(
                v_flex()
                    .id("reasoning-editor-fields")
                    .flex_1()
                    .min_h_0()
                    .track_scroll(self.form.head.page())
                    .overflow_y_scroll()
                    .gap_4()
                    .child(self.form.head.name_field(div(), cx))
                    .child(Self::field(
                        "Prefix",
                        REASONING_EDITOR_PREFIX_SELECTOR,
                        &self.prefix,
                    ))
                    .child(Self::field(
                        "Suffix",
                        REASONING_EDITOR_SUFFIX_SELECTOR,
                        &self.suffix,
                    )),
            )
            .children(editor_diagnostics(&diagnostics, cx))
            .children(self.form.head.error_line(cx));
        v_flex()
            .debug_selector(|| REASONING_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, self.form.preview()))
            .child(editor_footer(None, cx))
    }
}
