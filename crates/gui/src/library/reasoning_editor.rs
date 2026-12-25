//! The reasoning preset editor's form: a name, the prefix that ends the turn prompt and the
//! suffix that closes a thinking block, with the draft's diagnostics under them.

use adamantine_core::preset::{Diagnostic, NamedPreset as _, ReasoningPreset};
use gpui::{App, Context, Entity, EventEmitter, Render, Subscription, Window, div, prelude::*};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, v_flex};

use super::Kind;
use super::editor::{EditorEvent, editor_page};
use super::preset_form::{
    GlobalDraft, PlacedDiagnostics, PresetEditor, PresetForm, placed_diagnostics, text_input,
    value_label,
};
use super::request::Draft;
use crate::dialog_controls::field_label;

pub const REASONING_EDITOR_SELECTOR: &str = "reasoning-editor";
pub const REASONING_EDITOR_PREFIX_SELECTOR: &str = "reasoning-editor-prefix";
pub const REASONING_EDITOR_SUFFIX_SELECTOR: &str = "reasoning-editor-suffix";

pub struct ReasoningEditor {
    form: PresetForm<ReasoningPreset>,
    prefix: Entity<TextareaState>,
    suffix: Entity<TextareaState>,
    _changes: [Subscription; 2],
}

impl EventEmitter<EditorEvent> for ReasoningEditor {}

impl ReasoningEditor {
    /// A form that starts as `original` and is unchanged until the user changes it.
    pub(super) fn new(
        original: GlobalDraft<ReasoningPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (prefix, prefix_changes) = text_input(&original.preset.prefix, window, cx);
        let (suffix, suffix_changes) = text_input(&original.preset.suffix, window, cx);
        Self {
            form: PresetForm::new(original, window, cx),
            prefix,
            suffix,
            _changes: [prefix_changes, suffix_changes],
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

    /// What is wrong with the prefix and suffix as typed.
    pub fn diagnostics(&self, cx: &App) -> Vec<Diagnostic> {
        self.preset(cx).diagnostics()
    }

    fn field(
        label: &'static str,
        selector: &'static str,
        input: &Entity<TextareaState>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let value = input.read(cx).value();
        let label_line = value_label(field_label(label), selector, &value, cx);
        v_flex().gap_1().child(label_line).child(
            div().debug_selector(move || selector.to_owned()).child(
                Textarea::new(input)
                    .font_family(cx.theme().mono_font_family.clone())
                    .aria_label(label),
            ),
        )
    }
}

impl PresetEditor for ReasoningEditor {
    const KIND: Kind = Kind::ReasoningPreset;
    type Preset = ReasoningPreset;
    const DRAFT: fn(GlobalDraft<ReasoningPreset>) -> Draft = Draft::ReasoningPreset;

    fn form(&self) -> &PresetForm<ReasoningPreset> {
        &self.form
    }

    fn form_mut(&mut self) -> &mut PresetForm<ReasoningPreset> {
        &mut self.form
    }

    fn preset(&self, cx: &App) -> ReasoningPreset {
        ReasoningPreset {
            name: self.form.head.name(cx),
            prefix: self.prefix(cx),
            suffix: self.suffix(cx),
        }
    }
}

impl Render for ReasoningEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let PlacedDiagnostics {
            under_fields,
            above_footer,
        } = placed_diagnostics(&self.diagnostics(cx), window, cx);
        let fields = v_flex()
            .child(self.form.head.name_field())
            .child(Self::field(
                "Prefix",
                REASONING_EDITOR_PREFIX_SELECTOR,
                &self.prefix,
                cx,
            ))
            .child(Self::field(
                "Suffix",
                REASONING_EDITOR_SUFFIX_SELECTOR,
                &self.suffix,
                cx,
            ))
            .children(under_fields);
        let body = self.form.page(fields, window, cx);
        editor_page(
            REASONING_EDITOR_SELECTOR,
            &self.form.head,
            body,
            above_footer,
            None,
            cx,
        )
    }
}
