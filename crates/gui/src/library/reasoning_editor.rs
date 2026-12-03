//! The reasoning preset editor's form: a name, the prefix that ends the turn prompt and the
//! suffix that closes a thinking block, with the draft's diagnostics under them.

use adamantine_core::preset::{Diagnostic, NamedPreset as _, ReasoningPreset};
use gpui::{
    App, Context, Entity, EventEmitter, Render, SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, Textarea, TextareaState};
use gpui_component::v_flex;

use super::editing::{
    EditorEvent, FooterSelectors, FormState, editor_diagnostics, editor_error, editor_footer,
};
use super::global_preset_list::GlobalDraft;
use super::preset_form::{PresetForm, text_input};
use super::turn_prompt_preview::beside_preview;

pub const REASONING_EDITOR_SELECTOR: &str = "reasoning-editor";
pub const REASONING_EDITOR_NAME_SELECTOR: &str = "reasoning-editor-name";
pub const REASONING_EDITOR_PREFIX_SELECTOR: &str = "reasoning-editor-prefix";
pub const REASONING_EDITOR_SUFFIX_SELECTOR: &str = "reasoning-editor-suffix";
pub const REASONING_EDITOR_ERROR_SELECTOR: &str = "reasoning-editor-error";
pub const REASONING_EDITOR_CANCEL_SELECTOR: &str = "reasoning-editor-cancel";
pub const REASONING_EDITOR_SAVE_SELECTOR: &str = "reasoning-editor-save";

const FOOTER_SELECTORS: FooterSelectors = FooterSelectors {
    cancel: REASONING_EDITOR_CANCEL_SELECTOR,
    save: REASONING_EDITOR_SAVE_SELECTOR,
};
pub struct ReasoningEditor {
    form: PresetForm<ReasoningPreset>,
    prefix: Entity<TextareaState>,
    suffix: Entity<TextareaState>,
    _subscriptions: [Subscription; 4],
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
        let (form, relay) = PresetForm::new(original, window, cx);
        let subscriptions = [
            cx.subscribe(form.name_input(), Self::draft_changed),
            cx.subscribe(&prefix, Self::draft_changed),
            cx.subscribe(&suffix, Self::draft_changed),
            relay,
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

    /// The name field, the refusal of the last save and the preview.
    pub fn form(&self) -> &PresetForm<ReasoningPreset> {
        &self.form
    }

    pub(super) fn form_mut(&mut self) -> &mut PresetForm<ReasoningPreset> {
        &mut self.form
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
            name: self.form.name(cx),
            prefix: self.prefix(cx),
            suffix: self.suffix(cx),
        }
    }

    /// What a save stores.
    pub(super) fn draft(&self, cx: &App) -> GlobalDraft<ReasoningPreset> {
        self.form.draft(self.preset(cx))
    }

    /// What is wrong with the prefix and suffix as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.preset(cx).diagnostics()
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.form.is_dirty(&self.preset(cx))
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
                    .overflow_y_scroll()
                    .gap_4()
                    .child(
                        v_flex().gap_1().child(div().child("Name")).child(
                            div()
                                .debug_selector(|| REASONING_EDITOR_NAME_SELECTOR.to_owned())
                                .child(Input::new(self.form.name_input()).aria_label("Name")),
                        ),
                    )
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
            .children(editor_error(
                REASONING_EDITOR_ERROR_SELECTOR,
                self.form.error().map(SharedString::new),
                cx,
            ));
        v_flex()
            .debug_selector(|| REASONING_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, self.form.preview()))
            .child(editor_footer(
                FOOTER_SELECTORS,
                None,
                FormState::Editing,
                cx,
            ))
    }
}
