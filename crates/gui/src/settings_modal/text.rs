//! The settings typed as text, as one list: what each is, what its input holds and why a change of
//! it was refused.

use adamantine_app::settings::{NumberSetting, PromptKind, SettingChange};
use adamantine_core::config::AuthKind;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, Pixels, SharedString,
    Styled, Subscription, Window, px,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};

use super::field::Field;
use super::rows::CONTROL_HEIGHT;
use super::{Row, SUMMARY_API_URL_SELECTOR, SettingsModal, number_selector, prompt_selector};
use crate::settings::SettingsStore;

/// The height of a prompt's text area while it shows a few lines, and while it is expanded.
const COLLAPSED_HEIGHT: Pixels = px(72.);
const EXPANDED_HEIGHT: Pixels = px(240.);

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

    /// Its place in [`Self::all`].
    #[expect(clippy::expect_used, reason = "`all` lists every text setting")]
    pub(super) fn position(self) -> usize {
        Self::all()
            .position(|setting| setting == self)
            .expect("every text setting is listed")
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
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

/// A text setting with its input.
pub(super) struct TextEntry {
    pub(super) setting: TextSetting,
    input: TextInput,
    /// Whether the text area of a prompt is drawn at its full height.
    pub(super) expanded: bool,
    /// The text last put into the input from the settings. Text that differs from it, and from
    /// what the settings say, was typed since, and is not replaced.
    shown: String,
    /// Why the last change of the setting was refused, until the next write of it.
    pub(super) refusal: Option<SharedString>,
    _events: Subscription,
}

impl TextEntry {
    /// An input for `setting`, whose text is committed when the user leaves it, and by Enter where
    /// Enter adds no line.
    pub(super) fn new(
        setting: TextSetting,
        window: &mut Window,
        cx: &mut Context<SettingsModal>,
    ) -> Self {
        let (input, events) = match setting {
            TextSetting::Prompt(_) => {
                let state = cx.new(|cx| TextareaState::new(window, cx));
                let events = cx.subscribe(&state, move |view, _, event, cx| {
                    if matches!(event, InputEvent::Blur) {
                        view.commit(setting, cx);
                    }
                });
                (TextInput::Area(state), events)
            }
            TextSetting::Field(_) | TextSetting::Number(_) | TextSetting::SummaryUrl => {
                let secret = matches!(setting, TextSetting::Field(field) if field.is_secret());
                let state = cx.new(|cx| InputState::new(window, cx).masked(secret));
                let events = cx.subscribe(&state, move |view, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        view.commit(setting, cx);
                    }
                });
                (TextInput::Line(state), events)
            }
        };
        Self {
            setting,
            input,
            expanded: false,
            shown: String::new(),
            refusal: None,
            _events: events,
        }
    }

    pub(super) fn text(&self, cx: &App) -> String {
        match &self.input {
            TextInput::Line(state) => state.read(cx).value().to_string(),
            TextInput::Area(state) => state.read(cx).value().to_string(),
        }
    }

    pub(super) fn is_masked(&self, cx: &App) -> bool {
        match &self.input {
            TextInput::Line(state) => state.read(cx).presentation().is_masked(),
            TextInput::Area(_) => false,
        }
    }

    pub(super) fn set_text(&self, text: String, window: &mut Window, cx: &mut App) {
        match &self.input {
            TextInput::Line(state) => {
                state.update(cx, |state, cx| state.set_value(text, window, cx));
            }
            TextInput::Area(state) => {
                state.update(cx, |state, cx| state.set_value(text, window, cx));
            }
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
            self.set_text(saved.clone(), window, cx);
        }
        self.shown = saved;
    }

    /// The input, `read_only` when it cannot be edited, which `label` names for assistive
    /// technology.
    pub(super) fn element(&self, read_only: bool, label: &'static str) -> AnyElement {
        match &self.input {
            TextInput::Line(state) => {
                let input = Input::new(state)
                    .disabled(read_only)
                    .py_0()
                    .text_base()
                    .aria_label(label);
                Styled::h(input, CONTROL_HEIGHT).into_any_element()
            }
            TextInput::Area(state) => Textarea::new(state)
                .h(if self.expanded {
                    EXPANDED_HEIGHT
                } else {
                    COLLAPSED_HEIGHT
                })
                .disabled(read_only)
                .aria_label(label)
                .into_any_element(),
        }
    }
}
