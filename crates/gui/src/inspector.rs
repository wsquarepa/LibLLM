//! The inspector's sampling form.
//!
//! Sampling is not stored per session in this codebase (`Session` carries no sampling and the
//! stored format is shared with `admc`), so these values are the `[sampling]` section of
//! `config.toml` and apply to every session, the open one included. The editor owns its inputs
//! and reports a [`SamplingEvent`]; [`AppView`](crate::app_view::AppView) writes the change and
//! calls [`SamplingEditor::show`] with the saved values.

use adamantine_app::settings::{SamplingSettings, SettingChange, Source, Sourced};
use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div,
};
use gpui_component::{ActiveTheme as _, StyledExt as _, v_flex};

use crate::form::{CommitInput, field_row};

pub const SAMPLING_SELECTOR: &str = "sampling-editor";

/// A sampling value the inspector edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplingField {
    Temperature,
    TopP,
    TopK,
    MinP,
    RepeatPenalty,
    RepeatLastN,
    MaxTokens,
}

impl SamplingField {
    const ALL: [SamplingField; 7] = [
        SamplingField::Temperature,
        SamplingField::TopP,
        SamplingField::TopK,
        SamplingField::MinP,
        SamplingField::RepeatPenalty,
        SamplingField::RepeatLastN,
        SamplingField::MaxTokens,
    ];

    pub fn selector(self) -> &'static str {
        match self {
            SamplingField::Temperature => "sampling-temperature",
            SamplingField::TopP => "sampling-top-p",
            SamplingField::TopK => "sampling-top-k",
            SamplingField::MinP => "sampling-min-p",
            SamplingField::RepeatPenalty => "sampling-repeat-penalty",
            SamplingField::RepeatLastN => "sampling-repeat-last-n",
            SamplingField::MaxTokens => "sampling-max-tokens",
        }
    }

    /// The name used in the config file and in error messages.
    fn name(self) -> &'static str {
        match self {
            SamplingField::Temperature => "temperature",
            SamplingField::TopP => "top_p",
            SamplingField::TopK => "top_k",
            SamplingField::MinP => "min_p",
            SamplingField::RepeatPenalty => "repeat_penalty",
            SamplingField::RepeatLastN => "repeat_last_n",
            SamplingField::MaxTokens => "max_tokens",
        }
    }

    fn label(self) -> &'static str {
        match self {
            SamplingField::Temperature => "Temperature",
            SamplingField::TopP => "Top P",
            SamplingField::TopK => "Top K",
            SamplingField::MinP => "Min P",
            SamplingField::RepeatPenalty => "Repeat penalty",
            SamplingField::RepeatLastN => "Repeat window (tokens)",
            SamplingField::MaxTokens => "Max tokens (-1 for unlimited)",
        }
    }

    fn saved(self, sampling: &SamplingSettings) -> (String, Source) {
        fn shown<T: ToString>(value: &Sourced<T>) -> (String, Source) {
            (value.value.to_string(), value.source)
        }
        match self {
            SamplingField::Temperature => shown(&sampling.temperature),
            SamplingField::TopP => shown(&sampling.top_p),
            SamplingField::TopK => shown(&sampling.top_k),
            SamplingField::MinP => shown(&sampling.min_p),
            SamplingField::RepeatPenalty => shown(&sampling.repeat_penalty),
            SamplingField::RepeatLastN => shown(&sampling.repeat_last_n),
            SamplingField::MaxTokens => shown(&sampling.max_tokens),
        }
    }

    /// The change that sets this value to `text`, or why `text` is not a number of its kind.
    fn change(self, text: &str) -> Result<SettingChange, String> {
        let text = text.trim();
        let name = self.name();
        let real = || {
            text.parse::<f64>()
                .map_err(|_| format!("{name}: {text:?} is not a number"))
        };
        let whole = || {
            text.parse::<i64>()
                .map_err(|_| format!("{name}: {text:?} is not a whole number"))
        };
        match self {
            SamplingField::Temperature => real().map(SettingChange::Temperature),
            SamplingField::TopP => real().map(SettingChange::TopP),
            SamplingField::TopK => whole().map(SettingChange::TopK),
            SamplingField::MinP => real().map(SettingChange::MinP),
            SamplingField::RepeatPenalty => real().map(SettingChange::RepeatPenalty),
            SamplingField::RepeatLastN => whole().map(SettingChange::RepeatLastN),
            SamplingField::MaxTokens => whole().map(SettingChange::MaxTokens),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SamplingEvent {
    Change(SettingChange),
}

struct Inputs([CommitInput; 7]);

pub struct SamplingEditor {
    inputs: Inputs,
    saved: Option<SamplingSettings>,
    error: Option<SharedString>,
}

impl EventEmitter<SamplingEvent> for SamplingEditor {}

impl SamplingEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inputs = SamplingField::ALL.map(|field| {
            CommitInput::new(
                false,
                window,
                cx,
                move |editor: &mut Self, text, window, cx| {
                    editor.commit(field, &text, window, cx);
                },
            )
        });
        Self {
            inputs: Inputs(inputs),
            saved: None,
            error: None,
        }
    }

    fn input(&self, field: SamplingField) -> &CommitInput {
        let index = SamplingField::ALL
            .iter()
            .position(|candidate| *candidate == field)
            .unwrap_or_default();
        &self.inputs.0[index]
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The text `field` currently holds.
    pub fn value(&self, field: SamplingField, cx: &gpui::App) -> String {
        self.input(field).text(cx)
    }

    /// Replaces what the editor displays with the saved values, discarding unsaved text.
    pub fn show(
        &mut self,
        sampling: SamplingSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for field in SamplingField::ALL {
            self.input(field)
                .set_text(&field.saved(&sampling).0, window, cx);
        }
        self.saved = Some(sampling);
        cx.notify();
    }

    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    /// Emits a change when `text` differs from the saved value of an editable field. Text that
    /// is not a number is refused here, and the field goes back to the saved value.
    fn commit(
        &mut self,
        field: SamplingField,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = &self.saved else {
            return;
        };
        let (current, source) = field.saved(saved);
        if source != Source::File || current == text.trim() {
            return;
        }
        match field.change(text) {
            Ok(change) => cx.emit(SamplingEvent::Change(change)),
            Err(message) => {
                self.input(field).set_text(&current, window, cx);
                self.error = Some(message.into());
                cx.notify();
            }
        }
    }
}

impl Render for SamplingEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = v_flex()
            .debug_selector(|| SAMPLING_SELECTOR.to_owned())
            .gap_2()
            .child(div().font_semibold().child("Sampling"))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Saved in the config file; applies to every chat."),
            );
        let Some(saved) = &self.saved else {
            return form;
        };
        let form = SamplingField::ALL.into_iter().fold(form, |form, field| {
            let (_, source) = field.saved(saved);
            form.child(field_row(
                field.label(),
                field.selector(),
                self.input(field),
                source.describe().map(SharedString::from),
                cx,
            ))
        });
        match &self.error {
            Some(message) => form.child(div().text_color(cx.theme().danger).child(message.clone())),
            None => form,
        }
    }
}
