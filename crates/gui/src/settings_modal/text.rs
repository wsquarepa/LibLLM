//! The settings typed as text, as one list: what each is, what its input holds and why a change of
//! it was refused.

use adamantine_app::settings::{NumberSetting, PromptKind, SettingChange};
use adamantine_core::config::AuthKind;
use gpui::{AnyElement, App, Context, IntoElement as _, SharedString, Styled, Window};

use super::field::Field;
use super::prompt::PromptField;
use super::rows::CONTROL_HEIGHT;
use super::{Row, SUMMARY_API_URL_SELECTOR, number_selector, prompt_selector};
use crate::form::CommitInput;
use crate::settings::SettingsStore;

/// A setting that is typed as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextSetting {
    Field(Field),
    Number(NumberSetting),
    SummaryUrl,
    Prompt(PromptKind),
}

impl TextSetting {
    pub(super) fn all() -> impl Iterator<Item = Self> {
        Field::ALL
            .map(Self::Field)
            .into_iter()
            .chain(NumberSetting::ALL.map(Self::Number))
            .chain([Self::SummaryUrl])
            .chain(PromptKind::ALL.map(Self::Prompt))
    }

    /// The row that shows it.
    pub(super) fn row(self) -> Row {
        match self {
            Self::Field(Field::ApiUrl) => Row::ApiUrl,
            Self::Field(field) => Row::AuthField(field),
            Self::Number(number) => Row::Number(number),
            Self::SummaryUrl => Row::SummaryApiUrl,
            Self::Prompt(kind) => Row::Prompt(kind),
        }
    }

    /// The setting's name in the refusal of a change of it.
    pub(super) fn name(self) -> &'static str {
        self.edit(String::new()).field()
    }

    pub(super) fn selector(self) -> &'static str {
        match self {
            Self::Field(field) => field.selector(),
            Self::Number(number) => number_selector(number),
            Self::SummaryUrl => SUMMARY_API_URL_SELECTOR,
            Self::Prompt(kind) => prompt_selector(kind),
        }
    }

    fn is_secret(self) -> bool {
        matches!(self, Self::Field(field) if field.is_secret())
    }

    fn is_multiline(self) -> bool {
        matches!(self, Self::Prompt(_))
    }

    /// Whether the input is on offer with `kind` the authentication mode: the fields of the other
    /// modes are not.
    pub(super) fn is_offered(self, kind: AuthKind) -> bool {
        match self {
            Self::Field(field) => field == Field::ApiUrl || field.belongs_to(kind),
            Self::Number(_) | Self::SummaryUrl | Self::Prompt(_) => true,
        }
    }

    /// What `settings` say, as the input shows it.
    pub(super) fn saved(self, settings: &SettingsStore) -> String {
        let config = settings.saved();
        match self {
            Self::Field(field) => field.value(settings.connection()).to_owned(),
            Self::Number(number) => number.value(config).to_string(),
            Self::SummaryUrl => config.summarization.api_url.clone().unwrap_or_default(),
            Self::Prompt(kind) => kind.value(config).to_owned(),
        }
    }

    /// The change that sets the setting to `text`, whether or not it is what is saved.
    pub(super) fn edit(self, text: String) -> SettingChange {
        match self {
            Self::Field(field) => field.change(text),
            Self::Number(number) => SettingChange::Number(number, text),
            Self::SummaryUrl => SettingChange::SummaryApiUrl(text),
            Self::Prompt(kind) => SettingChange::Prompt(kind, text),
        }
    }

    /// The change that saves `text`, or `None` if it reads as what `settings` say or the
    /// environment sets the setting.
    pub(super) fn change(self, text: &str, settings: &SettingsStore) -> Option<SettingChange> {
        let saved = self.saved(settings);
        let (editable, unchanged) = match self {
            Self::Field(field) => (
                field.set_by(settings.environment()).is_none(),
                text == saved,
            ),
            Self::Number(_) | Self::SummaryUrl => (true, text.trim() == saved),
            Self::Prompt(_) => (true, text == saved),
        };
        (editable && !unchanged).then(|| self.edit(text.to_owned()))
    }
}

/// The input of a text setting.
enum TextInput {
    Line(CommitInput),
    Area(PromptField),
}

/// A text setting with its input.
pub(super) struct TextEntry {
    pub(super) setting: TextSetting,
    input: TextInput,
    /// The text last put into the input from the settings. Text that differs from it, and from
    /// what the settings say, was typed since, and is not replaced.
    shown: String,
    /// Why the last change of the setting was refused, until the next write of it.
    pub(super) refusal: Option<SharedString>,
}

impl TextEntry {
    /// An input for `setting` that reports the text committed to it to `on_commit`.
    pub(super) fn new<V: 'static>(
        setting: TextSetting,
        window: &mut Window,
        cx: &mut Context<V>,
        on_commit: fn(&mut V, TextSetting, String, &mut Context<V>),
    ) -> Self {
        let input = if setting.is_multiline() {
            TextInput::Area(PromptField::new(window, cx, move |view, text, _, cx| {
                on_commit(view, setting, text, cx);
            }))
        } else {
            TextInput::Line(CommitInput::new(
                setting.is_secret(),
                window,
                cx,
                move |view, text, _, cx| on_commit(view, setting, text, cx),
            ))
        };
        Self {
            setting,
            input,
            shown: String::new(),
            refusal: None,
        }
    }

    pub(super) fn text(&self, cx: &App) -> String {
        match &self.input {
            TextInput::Line(input) => input.text(cx),
            TextInput::Area(area) => area.text(cx),
        }
    }

    pub(super) fn is_masked(&self, cx: &App) -> bool {
        match &self.input {
            TextInput::Line(input) => input.is_masked(cx),
            TextInput::Area(_) => false,
        }
    }

    pub(super) fn is_expanded(&self) -> bool {
        match &self.input {
            TextInput::Line(_) => false,
            TextInput::Area(area) => area.is_expanded(),
        }
    }

    pub(super) fn toggle_expanded(&mut self) {
        if let TextInput::Area(area) = &mut self.input {
            area.toggle_expanded();
        }
    }

    pub(super) fn set_text(&self, text: &str, window: &mut Window, cx: &mut App) {
        match &self.input {
            TextInput::Line(input) => input.set_text(text, window, cx),
            TextInput::Area(area) => area.set_text(text, window, cx),
        }
    }

    /// What the input is to hold now that `settings` say what they do, or `None` to leave it as
    /// it is: the user typed text of their own since the input was last set, and not what the
    /// settings say.
    pub(super) fn follow(&self, settings: &SettingsStore, cx: &App) -> Option<String> {
        let text = self.text(cx);
        let follows = text == self.shown || self.setting.change(&text, settings).is_none();
        follows.then(|| self.setting.saved(settings))
    }

    /// Sets the input to `saved`, which [`Self::follow`] returned.
    pub(super) fn follow_to(&mut self, saved: String, window: &mut Window, cx: &mut App) {
        if self.text(cx) != saved {
            self.set_text(&saved, window, cx);
        }
        self.shown = saved;
    }

    /// The input, `read_only` when it cannot be edited, which `label` names for assistive
    /// technology.
    pub(super) fn element(&self, read_only: bool, label: &'static str) -> AnyElement {
        match &self.input {
            TextInput::Line(input) => Styled::h(
                input
                    .element(read_only)
                    .py_0()
                    .text_base()
                    .aria_label(label),
                CONTROL_HEIGHT,
            )
            .into_any_element(),
            TextInput::Area(area) => area
                .element()
                .disabled(read_only)
                .aria_label(label)
                .into_any_element(),
        }
    }
}
