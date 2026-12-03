//! The reasoning preset editor's form: a name, the prefix that ends the turn prompt and the
//! suffix that closes a thinking block, with the draft's diagnostics under them.

use adamantine_app::turn_prompt_preview::PresetDraft;
use adamantine_core::preset::{Diagnostic, NamedPreset as _, ReasoningPreset};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::v_flex;

use super::editing::{
    EditorEvent, FooterSelectors, FormState, editor_diagnostics, editor_error, editor_footer,
};
use super::global_preset_list::GlobalDraft;
use super::turn_prompt_preview::{TurnPromptPreviewPane, beside_preview, editor_preview};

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
const NEW_PRESET_TITLE: &str = "New preset";
const FIELD_LINES: (usize, usize) = (1, 4);

pub struct ReasoningEditor {
    /// The draft as it started, which the form is compared with to tell whether it changed.
    original: GlobalDraft<ReasoningPreset>,
    name: Entity<InputState>,
    prefix: Entity<TextareaState>,
    suffix: Entity<TextareaState>,
    error: Option<SharedString>,
    preview: Entity<TurnPromptPreviewPane>,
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
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        name.update(cx, |name, cx| {
            name.set_value(original.preset.name.clone(), window, cx);
        });
        let prefix = Self::text_input(&original.preset.prefix, window, cx);
        let suffix = Self::text_input(&original.preset.suffix, window, cx);
        let (preview, relay) =
            editor_preview(PresetDraft::Reasoning(original.preset.clone()), window, cx);
        let subscriptions = [
            cx.subscribe(&name, Self::draft_changed),
            cx.subscribe(&prefix, Self::draft_changed),
            cx.subscribe(&suffix, Self::draft_changed),
            relay,
        ];
        Self {
            original,
            name,
            prefix,
            suffix,
            error: None,
            preview,
            _subscriptions: subscriptions,
        }
    }

    /// Clears the refusal of the last save and previews the changed draft.
    fn draft_changed<E>(&mut self, _: Entity<E>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            self.error = None;
            let draft = PresetDraft::Reasoning(self.draft(cx).preset);
            self.preview
                .update(cx, |preview, cx| preview.set_draft(draft, cx));
            cx.notify();
        }
    }

    /// The turn prompt preview beside the form.
    pub fn preview(&self) -> &Entity<TurnPromptPreviewPane> {
        &self.preview
    }

    fn text_input(
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let (min, max) = FIELD_LINES;
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(min, max));
        input.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx);
        });
        input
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

    /// The text the prefix field holds.
    pub fn prefix(&self, cx: &App) -> String {
        self.prefix.read(cx).value().to_string()
    }

    /// The text the suffix field holds.
    pub fn suffix(&self, cx: &App) -> String {
        self.suffix.read(cx).value().to_string()
    }

    /// Why the last save was refused.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// What the form spells.
    pub(super) fn draft(&self, cx: &App) -> GlobalDraft<ReasoningPreset> {
        GlobalDraft {
            id: self.original.id,
            preset: ReasoningPreset {
                name: self.name(cx),
                prefix: self.prefix(cx),
                suffix: self.suffix(cx),
            },
        }
    }

    /// What is wrong with the prefix and suffix as typed.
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
                                .child(Input::new(&self.name).aria_label("Name")),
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
                self.error.clone(),
                cx,
            ));
        v_flex()
            .debug_selector(|| REASONING_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(beside_preview(form, &self.preview))
            .child(editor_footer(
                FOOTER_SELECTORS,
                None,
                FormState::Editing,
                cx,
            ))
    }
}
