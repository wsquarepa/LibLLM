//! The settings typed as text, as one list: what each is, what its input holds and why a change of
//! it was refused.

use adamantine_app::settings::{
    NumberSetting, PromptKind, SettingChange, SettingRefusal, SettingsWriteError,
};
use adamantine_core::config::{AuthKind, ChatWidth, ServerTemplateMatch, ThemeChoice};
use adamantine_core::preset::PresetKind;
use adamantine_core::text::sentence_case;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, Pixels, SharedString,
    Styled, Subscription, Window, px,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use uuid::Uuid;

use super::field::Field;
use super::rows::CONTROL_HEIGHT;
use super::{Row, SUMMARY_API_URL_SELECTOR, SettingsModal, number_selector, prompt_selector};
use crate::screens::credential_field;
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
        [Field::ApiUrl]
            .into_iter()
            .chain(Field::AUTH)
            .map(Self::Field)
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
        self.change(String::new()).field()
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

    /// The change that sets the setting to `text`.
    pub(super) fn change(self, text: String) -> SettingChange {
        match self {
            Self::Field(field) => field.change(text),
            Self::Number(number) => SettingChange::Number(number, text),
            Self::SummaryUrl => SettingChange::SummaryApiUrl(text),
            Self::Prompt(kind) => SettingChange::Prompt(kind, text),
        }
    }
}

/// Why a change was refused, naming the setting by the title of its row.
pub(super) fn refusal_text(refusal: &SettingRefusal) -> String {
    format!("{} {refusal}", refused_title(refusal))
}

/// The title of the row of the refused setting.
fn refused_title(refusal: &SettingRefusal) -> &'static str {
    // Only a setting typed as text is ever refused.
    setting_title(refusal.field())
}

/// The title of the row of the setting called `name`, or `name` for one that has no row.
pub(crate) fn setting_title(name: &'static str) -> &'static str {
    let typed = TextSetting::all().map(|setting| (setting.name(), setting.row()));
    let chosen = chosen_settings().map(|(change, row)| (change.field(), row));
    let mut settings = typed.chain(chosen);
    let found = settings.find(|(field, _)| *field == name);
    found.map_or(name, |(_, row)| row.title())
}

/// Each setting that is switched or picked rather than typed, as a change of it, with its row.
fn chosen_settings() -> impl Iterator<Item = (SettingChange, Row)> {
    let presets = [
        PresetKind::Instruct,
        PresetKind::Context,
        PresetKind::Reasoning,
    ];
    let presets = presets.map(|kind| {
        (
            SettingChange::DefaultPreset(kind, Uuid::nil()),
            Row::DefaultPreset(kind),
        )
    });
    [
        (SettingChange::TlsSkipVerify(false), Row::TlsSkipVerify),
        (SettingChange::AuthKind(AuthKind::None), Row::Authentication),
        (SettingChange::SendWithEnter(false), Row::SendWithEnter),
        (SettingChange::ShowThinking(false), Row::ShowThinking),
        (SettingChange::Theme(ThemeChoice::Default), Row::Theme),
        (SettingChange::ChatWidth(ChatWidth::Medium), Row::ChatWidth),
        (SettingChange::DefaultPersona(None), Row::DefaultPersona),
        (
            SettingChange::ServerTemplateMatch(ServerTemplateMatch::Ask),
            Row::ServerTemplateMatch,
        ),
        (SettingChange::BackupsEnabled(false), Row::BackupsEnabled),
        (SettingChange::FilesEnabled(false), Row::FilesEnabled),
        (
            SettingChange::CondensingEnabled(false),
            Row::CondensingEnabled,
        ),
    ]
    .into_iter()
    .chain(presets)
}

/// Why a text is not saved, as said where the row of its input is in view and where it is not.
#[derive(Clone)]
pub(super) struct Refusal {
    /// With the row's title and the typed text, for where the message stands alone.
    pub(super) full: SharedString,
    /// Without either, both of which the row shows beside it.
    pub(super) in_row: SharedString,
    /// What the row's line reads out, which does not read the title above it along.
    pub(super) spoken: SharedString,
    /// Whether the write failed as a whole, so that the same text may be saved the next time.
    pub(super) worth_retrying: bool,
}

impl Refusal {
    pub(super) fn of(refusal: &SettingRefusal) -> Self {
        let requirement = refusal.requirement();
        Self {
            full: refusal_text(refusal).into(),
            in_row: sentence_case(&requirement).into(),
            spoken: format!("{} {requirement}", refused_title(refusal)).into(),
            worth_retrying: false,
        }
    }

    /// For the text of `setting`, whose whole write failed with `error`.
    pub(super) fn of_failed_write(setting: TextSetting, error: &anyhow::Error) -> Self {
        let reason = write_failure_text(error);
        Self {
            full: unsaved_report(&unsaved_settings(&[setting.name()], error)).into(),
            in_row: format!("Not saved: {reason}").into(),
            spoken: format!("{} is not saved: {reason}", setting.row().title()).into(),
            worth_retrying: true,
        }
    }
}

/// Why a write of settings left something unsaved, naming each refused setting by its title.
pub(crate) fn write_failure_text(error: &anyhow::Error) -> String {
    match error.downcast_ref() {
        Some(SettingsWriteError::Refused(refusals)) => {
            let texts: Vec<_> = refusals.iter().map(refusal_text).collect();
            texts.join("; ")
        }
        Some(SettingsWriteError::Config(_)) | None => format!("{error:#}"),
    }
}

/// A setting that a write left unsaved, and why. It holds what was typed where the refusal quotes
/// that, so it has no `Debug`.
pub(crate) struct UnsavedSetting {
    pub(crate) name: &'static str,
    why: Unsaved,
}

enum Unsaved {
    /// Refused, with [`refusal_text`], which names the setting.
    Refused(String),
    /// The whole write failed for this reason, which names no setting.
    WriteFailed(String),
}

/// What a write of the settings called `asked` that failed with `error` left unsaved.
pub(crate) fn unsaved_settings(
    asked: &[&'static str],
    error: &anyhow::Error,
) -> Vec<UnsavedSetting> {
    match error.downcast_ref() {
        Some(SettingsWriteError::Refused(refusals)) => refusals
            .iter()
            .map(|refusal| UnsavedSetting {
                name: refusal.field(),
                why: Unsaved::Refused(refusal_text(refusal)),
            })
            .collect(),
        Some(SettingsWriteError::Config(_)) | None => asked
            .iter()
            .map(|name| UnsavedSetting {
                name,
                why: Unsaved::WriteFailed(write_failure_text(error)),
            })
            .collect(),
    }
}

/// A line for each of `settings` that names it by its title and says why it is not saved. Those
/// next to each other that failed for the same reason share one.
pub(crate) fn unsaved_report<'a>(settings: impl IntoIterator<Item = &'a UnsavedSetting>) -> String {
    let settings: Vec<_> = settings.into_iter().collect();
    let shares_a_line = |one: &&UnsavedSetting, next: &&UnsavedSetting| {
        matches!(
            (&one.why, &next.why),
            (Unsaved::WriteFailed(one), Unsaved::WriteFailed(next)) if one == next
        )
    };
    let lines = settings.chunk_by(shares_a_line).map(|alike| {
        let titles: Vec<_> = alike.iter().map(|one| setting_title(one.name)).collect();
        match &alike[0].why {
            Unsaved::Refused(text) => text.clone(),
            Unsaved::WriteFailed(reason) => format!("{}: {reason}", titles.join(", ")),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Whether a write that failed with `error` left the setting called `name`, which it was to change,
/// unsaved.
pub(crate) fn left_unsaved(name: &str, error: &anyhow::Error) -> bool {
    match error.downcast_ref() {
        Some(SettingsWriteError::Refused(refusals)) => {
            refusals.iter().any(|refusal| refusal.field() == name)
        }
        Some(SettingsWriteError::Config(_)) | None => true,
    }
}

/// Why a write that failed with `error` keeps the action of `row` from starting, or `None` when
/// it only refused settings that the action does not read.
pub(crate) fn blocking_text(error: &anyhow::Error, row: Row) -> Option<String> {
    match error.downcast_ref() {
        Some(SettingsWriteError::Refused(refusals)) => {
            let texts: Vec<_> = refusals
                .iter()
                .filter(|refusal| row.reads(refusal.field()))
                .map(refusal_text)
                .collect();
            (!texts.is_empty()).then(|| texts.join("; "))
        }
        Some(SettingsWriteError::Config(_)) | None => Some(write_failure_text(error)),
    }
}

/// Whether a write that failed with `error` left the setting called `name` unsaved and so keeps the
/// action of `row` from starting, as [`blocking_text`] says.
pub(crate) fn blocks(name: &str, error: &anyhow::Error, row: Row) -> bool {
    let reads = match error.downcast_ref() {
        Some(SettingsWriteError::Refused(_)) => row.reads(name),
        Some(SettingsWriteError::Config(_)) | None => true,
    };
    reads && left_unsaved(name, error)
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
    /// Whether the user typed into the input since its text was last committed, or set from the
    /// settings.
    pub(super) typed: bool,
    /// Why the text last committed was not saved, until text is committed again.
    pub(super) refusal: Option<Refusal>,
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
                let events = cx.subscribe(&state, move |view, _, event, cx| match event {
                    InputEvent::Change => {
                        view.entry_mut(setting).typed = true;
                        // "Reset to default" is greyed by what the area holds.
                        cx.notify();
                    }
                    InputEvent::Blur => view.commit(setting, cx),
                    InputEvent::PressEnter { .. } | InputEvent::Focus => {}
                });
                (TextInput::Area(state), events)
            }
            TextSetting::Field(_) | TextSetting::Number(_) | TextSetting::SummaryUrl => {
                let secret = matches!(setting, TextSetting::Field(field) if field.is_secret());
                let state = cx.new(|cx| InputState::new(window, cx).masked(secret));
                let events = cx.subscribe(&state, move |view, _, event, cx| match event {
                    InputEvent::Change => view.entry_mut(setting).typed = true,
                    InputEvent::PressEnter { .. } | InputEvent::Blur => view.commit(setting, cx),
                    InputEvent::Focus => {}
                });
                (TextInput::Line(state), events)
            }
        };
        Self {
            setting,
            input,
            expanded: false,
            typed: false,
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

    /// Whether the input holds text of the user's own: typed and not committed yet, or not saved.
    /// Any other input shows what the settings say.
    pub(super) fn is_unsaved(&self) -> bool {
        self.typed || self.refusal.is_some()
    }

    /// Sets the input to `saved`, what the settings say.
    pub(super) fn show(&mut self, saved: String, window: &mut Window, cx: &mut App) {
        self.typed = false;
        self.refusal = None;
        // Setting the text moves the caret, so an input that holds it already is left alone.
        if self.text(cx) != saved {
            self.set_text(saved, window, cx);
        }
    }

    /// The input, `read_only` when it cannot be edited, which `label` names for assistive
    /// technology.
    pub(super) fn element(&self, read_only: bool, label: &'static str) -> AnyElement {
        match &self.input {
            TextInput::Line(state) => {
                let input = match self.setting {
                    TextSetting::Field(field) if Field::AUTH.contains(&field) => {
                        credential_field(state)
                    }
                    _ => Input::new(state),
                };
                let input = input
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
