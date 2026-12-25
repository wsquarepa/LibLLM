//! The connection in effect, and edits of `config.toml`.
//!
//! [`resolve_connection`] takes each connection setting from its command-line flag, else from its
//! environment variable, else from the config. [`apply_changes`] edits a config and
//! [`write_settings`] the file. Both refuse a setting the environment sets, which
//! [`Environment::variable_for`] names.

use std::fmt;
use std::path::Path;

use adamantine_config::ConfigError;
use adamantine_core::config::{
    Auth, AuthKind, ChatWidth, Config, GroupChatConfig, ServerTemplateMatch, ThemeChoice,
};
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::PresetKind;
use adamantine_protocol::client::{ApiClient, validate_header_name};
use thiserror::Error;
use uuid::Uuid;

const SUMMARY_API_URL_FIELD: &str = "summarization.api_url";
pub const API_URL_ENV: &str = "ADAMANTINE_API_URL";
const AUTH_BASIC_PASSWORD_ENV: &str = "ADAMANTINE_AUTH_BASIC_PASSWORD";
pub(crate) const AUTH_BEARER_TOKEN_ENV: &str = "ADAMANTINE_AUTH_BEARER_TOKEN";
pub(crate) const AUTH_HEADER_VALUE_ENV: &str = "ADAMANTINE_AUTH_HEADER_VALUE";
const AUTH_QUERY_VALUE_ENV: &str = "ADAMANTINE_AUTH_QUERY_VALUE";
/// Names another releases API for the desktop app's update check. Empty counts as unset.
pub const UPDATE_API_BASE_ENV: &str = "ADAMANTINE_UPDATE_API_BASE";

/// A setting that an environment variable can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvironmentSetting {
    ApiUrl,
    BasicPassword,
    BearerToken,
    HeaderValue,
    QueryValue,
}

/// The environment variables for settings and update authentication, read once from the caller's
/// chosen source.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Environment {
    api_url: Option<String>,
    basic_password: Option<String>,
    bearer_token: Option<String>,
    header_value: Option<String>,
    query_value: Option<String>,
    github_token: Option<String>,
    update_api_base: Option<String>,
    fallback_api_url: Option<String>,
}

impl Environment {
    /// Reads each variable through `lookup`, which returns `None` for an unset one.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            api_url: lookup(API_URL_ENV),
            basic_password: lookup(AUTH_BASIC_PASSWORD_ENV),
            bearer_token: lookup(AUTH_BEARER_TOKEN_ENV),
            header_value: lookup(AUTH_HEADER_VALUE_ENV),
            query_value: lookup(AUTH_QUERY_VALUE_ENV),
            update_api_base: lookup(UPDATE_API_BASE_ENV).filter(|base| !base.is_empty()),
            github_token: github_token_from_lookup(lookup),
            fallback_api_url: None,
        }
    }

    /// Replaces the server address used where no flag, variable or config sets one, so a test
    /// never reaches a server that happens to run at the usual address. No variable sets it, and
    /// the setting stays editable.
    pub fn with_fallback_api_url(self, url: String) -> Self {
        Self {
            fallback_api_url: Some(url),
            ..self
        }
    }

    pub fn from_process() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// The variable that sets `setting`, or `None` when it is unset. A setting with one cannot
    /// be edited.
    pub fn variable_for(&self, setting: EnvironmentSetting) -> Option<&'static str> {
        let (value, variable) = match setting {
            EnvironmentSetting::ApiUrl => (&self.api_url, API_URL_ENV),
            EnvironmentSetting::BasicPassword => (&self.basic_password, AUTH_BASIC_PASSWORD_ENV),
            EnvironmentSetting::BearerToken => (&self.bearer_token, AUTH_BEARER_TOKEN_ENV),
            EnvironmentSetting::HeaderValue => (&self.header_value, AUTH_HEADER_VALUE_ENV),
            EnvironmentSetting::QueryValue => (&self.query_value, AUTH_QUERY_VALUE_ENV),
        };
        value.is_some().then_some(variable)
    }

    pub fn github_token(&self) -> Option<&str> {
        self.github_token.as_deref()
    }

    pub fn update_api_base(&self) -> Option<&str> {
        self.update_api_base.as_deref()
    }
}

/// Resolves optional GitHub authentication from the caller's environment lookup.
fn github_token_from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    lookup("GITHUB_TOKEN")
        .or_else(|| lookup("GH_TOKEN"))
        .filter(|token| !token.is_empty())
}

/// The connection settings given on the command line. No flag takes a secret, since the process
/// list would show it.
#[derive(Clone, Default)]
pub struct ConnectionFlags {
    pub api_url: Option<String>,
    pub tls_skip_verify: bool,
    pub auth_type: Option<AuthKind>,
    pub auth_basic_username: Option<String>,
    pub auth_header_name: Option<String>,
    pub auth_query_name: Option<String>,
}

/// The connection settings in effect, which requests are sent with. It has no `Debug`, since the
/// URL can hold a password.
#[derive(Clone, PartialEq)]
pub struct Connection {
    pub api_url: String,
    pub tls_skip_verify: bool,
    pub auth: Auth,
}

impl Connection {
    pub fn build_client(&self) -> ApiClient {
        ApiClient::new(&self.api_url, self.tls_skip_verify, self.auth.clone())
    }
}

fn override_with(field: &mut String, value: &Option<String>) {
    if let Some(value) = value {
        field.clone_from(value);
    }
}

/// Takes each setting from `flags`, else from `env`, else from `config`. A flag that switches the
/// authentication mode leaves the config's credentials out, so the new mode's fields are empty
/// where neither a flag nor the environment sets them.
pub fn resolve_connection(
    config: &Config,
    env: &Environment,
    flags: &ConnectionFlags,
) -> Connection {
    let kind = flags.auth_type.unwrap_or(config.auth.kind());
    let mut auth = config.auth.clone().in_mode(kind);
    match &mut auth {
        Auth::None => {}
        Auth::Basic { username, password } => {
            override_with(username, &flags.auth_basic_username);
            override_with(password, &env.basic_password);
        }
        Auth::Bearer { token } => override_with(token, &env.bearer_token),
        Auth::Header { name, value } => {
            override_with(name, &flags.auth_header_name);
            override_with(value, &env.header_value);
        }
        Auth::Query { name, value } => {
            override_with(name, &flags.auth_query_name);
            override_with(value, &env.query_value);
        }
    }
    Connection {
        api_url: flags
            .api_url
            .as_deref()
            .or(env.api_url.as_deref())
            .or(config.api_url.as_deref())
            .or(env.fallback_api_url.as_deref())
            .unwrap_or(config.api_url())
            .to_owned(),
        tls_skip_verify: flags.tls_skip_verify || config.tls_skip_verify,
        auth,
    }
}

/// A whole number of the config, typed as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberSetting {
    KeepAllDays,
    KeepDailyDays,
    KeepWeeklyDays,
    RebaseThresholdPercent,
    RebaseHardCeiling,
    PerFileBytes,
    PerMessageBytes,
    ContextSize,
    TriggerPercent,
    KeptMessages,
    MaxConsecutiveReplies,
}

/// One row of the table of numbers.
struct NumberRow {
    field: &'static str,
    min: usize,
    /// The largest value accepted, if it is smaller than what the config can hold.
    max: Option<usize>,
    get: fn(&Config) -> usize,
    /// `None` when the config cannot hold the value.
    set: fn(&mut Config, usize) -> Option<()>,
}

/// The file limits are stored in bytes, shown and typed in KB, a part of a KB rounded up.
const BYTES_PER_KB: usize = 1024;

/// Sets the limit `bytes` to `kb`. One that is shown as `kb` already stays as it is, with the part
/// of a KB that is not shown.
fn store_kb(bytes: &mut usize, kb: usize) -> Option<()> {
    if bytes.div_ceil(BYTES_PER_KB) != kb {
        *bytes = kb.checked_mul(BYTES_PER_KB)?;
    }
    Some(())
}

fn store<T: TryFrom<usize>>(slot: &mut T, value: usize) -> Option<()> {
    *slot = value.try_into().ok()?;
    Some(())
}

impl NumberSetting {
    /// Every number, in the order of the variants.
    pub const ALL: [Self; 11] = [
        Self::KeepAllDays,
        Self::KeepDailyDays,
        Self::KeepWeeklyDays,
        Self::RebaseThresholdPercent,
        Self::RebaseHardCeiling,
        Self::PerFileBytes,
        Self::PerMessageBytes,
        Self::ContextSize,
        Self::TriggerPercent,
        Self::KeptMessages,
        Self::MaxConsecutiveReplies,
    ];

    fn row(self) -> NumberRow {
        match self {
            Self::KeepAllDays => NumberRow {
                field: "backup.keep_all_days",
                min: 0,
                max: None,
                get: |config| config.backup.keep_all_days as usize,
                set: |config, value| store(&mut config.backup.keep_all_days, value),
            },
            Self::KeepDailyDays => NumberRow {
                field: "backup.keep_daily_days",
                min: 0,
                max: None,
                get: |config| config.backup.keep_daily_days as usize,
                set: |config, value| store(&mut config.backup.keep_daily_days, value),
            },
            Self::KeepWeeklyDays => NumberRow {
                field: "backup.keep_weekly_days",
                min: 0,
                max: None,
                get: |config| config.backup.keep_weekly_days as usize,
                set: |config, value| store(&mut config.backup.keep_weekly_days, value),
            },
            Self::RebaseThresholdPercent => NumberRow {
                field: "backup.rebase_threshold_percent",
                min: 0,
                max: None,
                get: |config| config.backup.rebase_threshold_percent as usize,
                set: |config, value| store(&mut config.backup.rebase_threshold_percent, value),
            },
            Self::RebaseHardCeiling => NumberRow {
                field: "backup.rebase_hard_ceiling",
                min: 0,
                max: None,
                get: |config| config.backup.rebase_hard_ceiling as usize,
                set: |config, value| store(&mut config.backup.rebase_hard_ceiling, value),
            },
            Self::PerFileBytes => NumberRow {
                field: "files.per_file_bytes",
                min: 1,
                max: None,
                get: |config| config.files.per_file_bytes.div_ceil(BYTES_PER_KB),
                set: |config, value| store_kb(&mut config.files.per_file_bytes, value),
            },
            Self::PerMessageBytes => NumberRow {
                field: "files.per_message_bytes",
                min: 1,
                max: None,
                get: |config| config.files.per_message_bytes.div_ceil(BYTES_PER_KB),
                set: |config, value| store_kb(&mut config.files.per_message_bytes, value),
            },
            Self::ContextSize => NumberRow {
                field: "summarization.context_size",
                min: 1,
                max: None,
                get: |config| config.summarization.context_size,
                set: |config, value| store(&mut config.summarization.context_size, value),
            },
            Self::TriggerPercent => NumberRow {
                field: "summarization.trigger_percent",
                min: 1,
                max: Some(100),
                get: |config| config.summarization.trigger_percent.into(),
                set: |config, value| store(&mut config.summarization.trigger_percent, value),
            },
            Self::KeptMessages => NumberRow {
                field: "summarization.keep_last",
                min: 1,
                max: None,
                get: |config| config.summarization.keep_last,
                set: |config, value| store(&mut config.summarization.keep_last, value),
            },
            Self::MaxConsecutiveReplies => NumberRow {
                field: "group_chat.max_consecutive_turns",
                min: 1,
                max: Some(GroupChatConfig::MAX_CONSECUTIVE_TURNS_LIMIT as usize),
                get: |config| config.group_chat.effective_max_consecutive_turns() as usize,
                set: |config, value| store(&mut config.group_chat.max_consecutive_turns, value),
            },
        }
    }

    /// The setting's name in `config.toml` and in error messages.
    pub fn field(self) -> &'static str {
        self.row().field
    }

    /// The values the setting accepts, as in "1 to 100" or "at least 1".
    pub fn range(self) -> NumberRange {
        let NumberRow { min, max, .. } = self.row();
        NumberRange { min, max }
    }

    /// The value in effect as Settings shows it: the consecutive replies cap as the turn chain
    /// clamps it, the file limits in KB, every other number as stored.
    pub fn value(self, config: &Config) -> usize {
        (self.row().get)(config)
    }

    /// Sets the number `text` reads as, ignoring surrounding spaces. Errors with
    /// [`SettingRefusal::OutOfRange`] when it is not a whole number the setting accepts.
    fn set(self, config: &mut Config, text: &str) -> Result<(), SettingRefusal> {
        let NumberRow { field, set, .. } = self.row();
        let range @ NumberRange { min, max } = self.range();
        let text = text.trim();
        text.parse()
            .ok()
            .filter(|value| (min..=max.unwrap_or(usize::MAX)).contains(value))
            .and_then(|value| set(config, value))
            .ok_or_else(|| SettingRefusal::OutOfRange {
                field,
                range,
                text: text.to_owned(),
            })
    }
}

/// The whole numbers a setting accepts, both bounds included. `max` is `None` where only what
/// the config can hold bounds it. Displays as "1 to 100" or "at least 1".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberRange {
    pub min: usize,
    pub max: Option<usize>,
}

impl NumberRange {
    /// What a refused text must be instead, in words that follow the setting's name.
    fn requirement(self) -> String {
        let Self { min, max } = self;
        match max {
            Some(max) => format!("must be a whole number from {min} to {max}"),
            None => format!("must be a whole number of {min} or more"),
        }
    }
}

impl fmt::Display for NumberRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { min, max } = self;
        match max {
            Some(max) => write!(f, "{min} to {max}"),
            None => write!(f, "at least {min}"),
        }
    }
}

/// A prompt template of the config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// `[files] summary_prompt`, which summarizes one attached file.
    File,
    /// `[summarization] prompt`, which condenses the conversation.
    Conversation,
    /// `[group_chat] nudge_prompt`, sent before each group reply. Blank sends none.
    SpeakerNudge,
}

impl PromptKind {
    /// Every prompt, in the order of the variants.
    pub const ALL: [PromptKind; 3] = [
        PromptKind::File,
        PromptKind::Conversation,
        PromptKind::SpeakerNudge,
    ];

    /// The setting's name in `config.toml` and in error messages.
    pub fn field(self) -> &'static str {
        match self {
            Self::File => "files.summary_prompt",
            Self::Conversation => "summarization.prompt",
            Self::SpeakerNudge => "group_chat.nudge_prompt",
        }
    }

    pub fn value(self, config: &Config) -> &str {
        match self {
            Self::File => &config.files.summary_prompt,
            Self::Conversation => &config.summarization.prompt,
            Self::SpeakerNudge => &config.group_chat.nudge_prompt,
        }
    }

    /// What "Reset to default" restores.
    pub fn default_text(self) -> String {
        self.value(&Config::default()).to_owned()
    }

    fn slot(self, config: &mut Config) -> &mut String {
        match self {
            Self::File => &mut config.files.summary_prompt,
            Self::Conversation => &mut config.summarization.prompt,
            Self::SpeakerNudge => &mut config.group_chat.nudge_prompt,
        }
    }
}

/// One edit to a file-backed setting. A change to an auth field applies to the auth mode the file
/// is in; switch the mode first with [`SettingChange::AuthKind`], which starts the new mode with
/// empty fields. It has no `Debug`, since it can hold a password or token.
#[derive(Clone, PartialEq)]
pub enum SettingChange {
    /// An empty URL goes back to the default.
    ApiUrl(String),
    TlsSkipVerify(bool),
    AuthKind(AuthKind),
    BasicUsername(String),
    BasicPassword(String),
    BearerToken(String),
    HeaderName(String),
    HeaderValue(String),
    QueryName(String),
    QueryValue(String),
    SendWithEnter(bool),
    /// Whether a message's reasoning starts expanded.
    ShowThinking(bool),
    Theme(ThemeChoice),
    /// How much of the chat pane the message column and the composer take.
    ChatWidth(ChatWidth),
    /// The preset of a kind that sessions use, stored by identity.
    DefaultPreset(PresetKind, Uuid),
    /// The persona new sessions start with, or none.
    DefaultPersona(Option<PersonaId>),
    /// How far the app acts on a server template that matches another instruct preset.
    ServerTemplateMatch(ServerTemplateMatch),
    /// Whether backups are taken automatically.
    BackupsEnabled(bool),
    /// A number as typed, surrounding spaces ignored.
    Number(NumberSetting, String),
    /// Whether files can be attached.
    FilesEnabled(bool),
    /// Whether long conversations are condensed.
    CondensingEnabled(bool),
    /// Where summaries are requested; empty means the main URL.
    SummaryApiUrl(String),
    /// A prompt template. A summary prompt must not be blank; a blank speaker nudge sends none.
    Prompt(PromptKind, String),
}

impl SettingChange {
    /// The setting's name in error messages.
    pub fn field(&self) -> &'static str {
        match self {
            Self::ApiUrl(_) => "api_url",
            Self::TlsSkipVerify(_) => "tls_skip_verify",
            Self::AuthKind(_) => "auth.type",
            Self::BasicUsername(_) => "auth.basic_username",
            Self::BasicPassword(_) => "auth.basic_password",
            Self::BearerToken(_) => "auth.bearer_token",
            Self::HeaderName(_) => "auth.header_name",
            Self::HeaderValue(_) => "auth.header_value",
            Self::QueryName(_) => "auth.query_name",
            Self::QueryValue(_) => "auth.query_value",
            Self::SendWithEnter(_) => "composer.send_with_enter",
            Self::ShowThinking(_) => "messages.show_thinking",
            Self::Theme(_) => "appearance.theme",
            Self::ChatWidth(_) => "appearance.chat_width",
            Self::DefaultPreset(kind, _) => kind.setting(),
            Self::DefaultPersona(_) => "default_persona",
            Self::ServerTemplateMatch(_) => "server_template_match",
            Self::BackupsEnabled(_) => "backup.enabled",
            Self::Number(number, _) => number.field(),
            Self::FilesEnabled(_) => "files.enabled",
            Self::CondensingEnabled(_) => "summarization.enabled",
            Self::SummaryApiUrl(_) => SUMMARY_API_URL_FIELD,
            Self::Prompt(kind, _) => kind.field(),
        }
    }

    /// The setting it edits, if an environment variable can set that. No other edit is ever
    /// refused as overridden.
    fn environment_setting(&self) -> Option<EnvironmentSetting> {
        match self {
            Self::ApiUrl(_) => Some(EnvironmentSetting::ApiUrl),
            Self::BasicPassword(_) => Some(EnvironmentSetting::BasicPassword),
            Self::BearerToken(_) => Some(EnvironmentSetting::BearerToken),
            Self::HeaderValue(_) => Some(EnvironmentSetting::HeaderValue),
            Self::QueryValue(_) => Some(EnvironmentSetting::QueryValue),
            _ => None,
        }
    }
}

/// Why one change was not made, in words that follow the setting's name, such as "must start with
/// http:// or https://". The name is the reader's: [`SettingRefusal::field`] in a log, the title
/// the setting has on screen in the app.
#[derive(Debug, Error)]
pub enum SettingRefusal {
    #[error("cannot be changed here, because {variable} sets it")]
    Overridden {
        field: &'static str,
        variable: &'static str,
    },
    #[error("does not apply to the saved authentication mode ({file_mode}); choose its mode first")]
    AuthModeMismatch {
        field: &'static str,
        file_mode: AuthKind,
    },
    #[error("{reason}")]
    Invalid { field: &'static str, reason: String },
    /// The text typed for a number is not a whole number in its range.
    #[error("{}, not {text:?}", range.requirement())]
    OutOfRange {
        field: &'static str,
        range: NumberRange,
        text: String,
    },
}

impl SettingRefusal {
    /// The name of the setting that was not changed, as [`SettingChange::field`] gives it.
    pub fn field(&self) -> &'static str {
        match self {
            Self::Overridden { field, .. }
            | Self::AuthModeMismatch { field, .. }
            | Self::Invalid { field, .. }
            | Self::OutOfRange { field, .. } => field,
        }
    }

    /// Why the change was not made without what was typed, for where the typed text stands
    /// beside the message.
    pub fn requirement(&self) -> String {
        match self {
            Self::OutOfRange { range, .. } => range.requirement(),
            Self::Overridden { .. } | Self::AuthModeMismatch { .. } | Self::Invalid { .. } => {
                self.to_string()
            }
        }
    }
}

#[derive(Debug, Error)]
pub enum SettingsWriteError {
    /// The changes not made, in order. The others are saved.
    #[error("{}", joined(.0))]
    Refused(Vec<SettingRefusal>),
    /// Nothing is saved.
    #[error(transparent)]
    Config(#[from] ConfigError),
}

fn joined(refusals: &[SettingRefusal]) -> String {
    let refusals = refusals.iter();
    let named: Vec<_> = refusals
        .map(|refusal| format!("{} {refusal}", refusal.field()))
        .collect();
    named.join("; ")
}

fn checked_api_url(field: &'static str, raw: &str) -> Result<Option<String>, SettingRefusal> {
    let url = raw.trim();
    if url.is_empty() {
        return Ok(None);
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(Some(url.to_owned()))
    } else {
        Err(SettingRefusal::Invalid {
            field,
            reason: "must start with http:// or https://".to_owned(),
        })
    }
}

fn checked_prompt(kind: PromptKind, text: String) -> Result<String, SettingRefusal> {
    let required = match kind {
        PromptKind::File | PromptKind::Conversation => true,
        PromptKind::SpeakerNudge => false,
    };
    if required && text.trim().is_empty() {
        return Err(SettingRefusal::Invalid {
            field: kind.field(),
            reason: "cannot be empty; use Reset to default to restore it".to_owned(),
        });
    }
    Ok(text)
}

fn set_auth_field(auth: &mut Auth, change: SettingChange) -> Result<(), SettingRefusal> {
    let file_mode = auth.kind();
    let field = change.field();
    match (auth, change) {
        (Auth::Basic { username, .. }, SettingChange::BasicUsername(v)) => *username = v,
        (Auth::Basic { password, .. }, SettingChange::BasicPassword(v)) => *password = v,
        (Auth::Bearer { token }, SettingChange::BearerToken(v)) => *token = v,
        (Auth::Header { name, .. }, SettingChange::HeaderName(v)) => {
            // An empty name is an entry in progress; the request refuses it until it is filled.
            if !v.is_empty() {
                validate_header_name(&v).map_err(|_| SettingRefusal::Invalid {
                    field,
                    reason: "must be a name that HTTP allows, such as X-Api-Key".to_owned(),
                })?;
            }
            *name = v;
        }
        (Auth::Header { value, .. }, SettingChange::HeaderValue(v)) => *value = v,
        (Auth::Query { name, .. }, SettingChange::QueryName(v)) => *name = v,
        (Auth::Query { value, .. }, SettingChange::QueryValue(v)) => *value = v,
        _ => return Err(SettingRefusal::AuthModeMismatch { field, file_mode }),
    }
    Ok(())
}

/// Makes `change` in `cfg`, which is left as it is when the change targets a value that `env` sets
/// or is invalid.
fn apply_change(
    cfg: &mut Config,
    env: &Environment,
    change: SettingChange,
) -> Result<(), SettingRefusal> {
    if let Some(variable) = change
        .environment_setting()
        .and_then(|setting| env.variable_for(setting))
    {
        return Err(SettingRefusal::Overridden {
            field: change.field(),
            variable,
        });
    }
    match change {
        SettingChange::ApiUrl(url) => cfg.api_url = checked_api_url("api_url", &url)?,
        SettingChange::TlsSkipVerify(skip) => cfg.tls_skip_verify = skip,
        SettingChange::AuthKind(kind) => cfg.auth = std::mem::take(&mut cfg.auth).in_mode(kind),
        SettingChange::SendWithEnter(send) => cfg.composer.send_with_enter = send,
        SettingChange::ShowThinking(show) => cfg.messages.show_thinking = show,
        SettingChange::Theme(choice) => cfg.appearance.theme = choice,
        SettingChange::ChatWidth(width) => cfg.appearance.chat_width = width,
        SettingChange::DefaultPreset(kind, id) => {
            let choice = Some(id.to_string());
            match kind {
                PresetKind::Instruct => cfg.instruct_preset = choice,
                PresetKind::Context => cfg.template_preset = choice,
                PresetKind::Reasoning => cfg.reasoning_preset = choice,
            }
        }
        SettingChange::DefaultPersona(persona) => cfg.default_persona = persona,
        SettingChange::ServerTemplateMatch(mode) => cfg.server_template_match = mode,
        SettingChange::BackupsEnabled(enabled) => cfg.backup.enabled = enabled,
        SettingChange::Number(number, text) => number.set(cfg, &text)?,
        SettingChange::FilesEnabled(enabled) => cfg.files.enabled = enabled,
        SettingChange::CondensingEnabled(enabled) => cfg.summarization.enabled = enabled,
        SettingChange::SummaryApiUrl(url) => {
            cfg.summarization.api_url = checked_api_url(SUMMARY_API_URL_FIELD, &url)?;
        }
        SettingChange::Prompt(kind, text) => *kind.slot(cfg) = checked_prompt(kind, text)?,
        auth_field => set_auth_field(&mut cfg.auth, auth_field)?,
    }
    Ok(())
}

/// Makes each of `changes` in `config`, in order, and returns why the others were left out. Each
/// stands alone: one that targets a value `env` sets, or whose value is invalid, does not keep the
/// others from being made.
pub fn apply_changes(
    config: &mut Config,
    env: &Environment,
    changes: &[SettingChange],
) -> Vec<SettingRefusal> {
    changes
        .iter()
        .filter_map(|change| apply_change(config, env, change.clone()).err())
        .collect()
}

/// Loads the config at `config_path`, makes `changes` as [`apply_changes`] does and saves it
/// atomically. Nothing is written when none is made, or when the file does not parse (saving would
/// replace the user's file with defaults).
pub fn write_settings(
    config_path: &Path,
    env: &Environment,
    changes: &[SettingChange],
) -> Result<(), SettingsWriteError> {
    let mut config = adamantine_config::edit_at(config_path)?;
    let refusals = apply_changes(&mut config, env, changes);
    if refusals.len() < changes.len() {
        config.save()?;
    }
    if refusals.is_empty() {
        Ok(())
    } else {
        Err(SettingsWriteError::Refused(refusals))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated_data_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        adamantine_config::set_data_dir(dir.path().to_path_buf()).ok();
        dir
    }

    fn environment(pairs: &[(&str, &str)]) -> Environment {
        Environment::from_lookup(|name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    fn bearer_config() -> Config {
        Config {
            api_url: Some("http://file.test/v1".to_owned()),
            auth: Auth::Bearer {
                token: "file-token".to_owned(),
            },
            ..Config::default()
        }
    }

    type SetFlag = fn(&mut ConnectionFlags);

    /// Resolves one setting under each combination of the places that can set it. Each place is
    /// what it sets the setting to and how; `mode` is the authentication the config starts with.
    struct Precedence<'a> {
        setting: &'a str,
        flag: Option<(&'a str, SetFlag)>,
        variable: Option<&'a str>,
        config: (&'a str, &'a dyn Fn(&mut Config)),
        unset: &'a str,
        mode: Auth,
        read: &'a dyn Fn(Connection) -> String,
    }

    impl Precedence<'_> {
        fn check(self) {
            for sources in 0..8 {
                let [by_flag, by_env, by_config] = [4, 2, 1].map(|source| sources & source != 0);
                let mut expected = self.unset;
                let mut config = Config {
                    auth: self.mode.clone(),
                    ..Config::default()
                };
                let mut env = Environment::default();
                let mut flags = ConnectionFlags::default();
                if by_config {
                    (self.config.1)(&mut config);
                    expected = self.config.0;
                }
                if let Some(variable) = self.variable.filter(|_| by_env) {
                    env = environment(&[(variable, "environment")]);
                    expected = "environment";
                }
                if let Some((value, set)) = self.flag.filter(|_| by_flag) {
                    set(&mut flags);
                    expected = value;
                }

                assert_eq!(
                    (self.read)(resolve_connection(&config, &env, &flags)),
                    expected,
                    "{}: flag {by_flag}, environment {by_env}, config {by_config}",
                    self.setting
                );
            }
        }
    }

    fn auth_text<'a>(auth: &'a mut Auth, setting: &str) -> &'a mut String {
        match (auth, setting) {
            (Auth::Basic { username, .. }, "username") => username,
            (Auth::Basic { password, .. }, "password") => password,
            (Auth::Bearer { token }, "token") => token,
            (Auth::Header { name, .. } | Auth::Query { name, .. }, "name") => name,
            (Auth::Header { value, .. } | Auth::Query { value, .. }, "value") => value,
            (auth, _) => panic!("{} has no {setting}", auth.kind()),
        }
    }

    #[test]
    fn each_setting_is_taken_from_the_flag_then_the_environment_then_the_config() {
        Precedence {
            setting: "api_url",
            flag: Some(("flag", |flags| flags.api_url = Some("flag".to_owned()))),
            variable: Some("ADAMANTINE_API_URL"),
            config: ("config", &|cfg| cfg.api_url = Some("config".to_owned())),
            unset: "http://localhost:5001/v1",
            mode: Auth::None,
            read: &|connection| connection.api_url,
        }
        .check();
        Precedence {
            setting: "tls_skip_verify",
            flag: Some(("true", |flags| flags.tls_skip_verify = true)),
            variable: None,
            config: ("true", &|cfg| cfg.tls_skip_verify = true),
            unset: "false",
            mode: Auth::None,
            read: &|connection| connection.tls_skip_verify.to_string(),
        }
        .check();
        Precedence {
            setting: "auth type",
            flag: Some(("Header", |flags| flags.auth_type = Some(AuthKind::Header))),
            variable: None,
            config: ("Bearer", &|cfg| cfg.auth = bearer_config().auth),
            unset: "None",
            mode: Auth::None,
            read: &|connection| connection.auth.kind().to_string(),
        }
        .check();

        let empty = String::new;
        let basic = Auth::Basic {
            username: empty(),
            password: empty(),
        };
        let bearer = Auth::Bearer { token: empty() };
        let header = Auth::Header {
            name: empty(),
            value: empty(),
        };
        let query = Auth::Query {
            name: empty(),
            value: empty(),
        };
        // A secret has no flag, which would show it in the process list.
        let texts: [(&Auth, &str, Option<SetFlag>, Option<&str>); 7] = [
            (
                &basic,
                "username",
                Some(|flags| flags.auth_basic_username = Some("flag".to_owned())),
                None,
            ),
            (
                &basic,
                "password",
                None,
                Some("ADAMANTINE_AUTH_BASIC_PASSWORD"),
            ),
            (&bearer, "token", None, Some("ADAMANTINE_AUTH_BEARER_TOKEN")),
            (
                &header,
                "name",
                Some(|flags| flags.auth_header_name = Some("flag".to_owned())),
                None,
            ),
            (&header, "value", None, Some("ADAMANTINE_AUTH_HEADER_VALUE")),
            (
                &query,
                "name",
                Some(|flags| flags.auth_query_name = Some("flag".to_owned())),
                None,
            ),
            (&query, "value", None, Some("ADAMANTINE_AUTH_QUERY_VALUE")),
        ];
        for (mode, setting, flag, variable) in texts {
            Precedence {
                setting: &format!("{} {setting}", mode.kind()),
                flag: flag.map(|set| ("flag", set)),
                variable,
                config: ("config", &|cfg| {
                    *auth_text(&mut cfg.auth, setting) = "config".to_owned();
                }),
                unset: "",
                mode: mode.clone(),
                read: &|mut connection| auth_text(&mut connection.auth, setting).clone(),
            }
            .check();
        }
    }

    #[test]
    fn an_empty_variable_is_a_value_that_replaces_the_saved_one() {
        let env = environment(&[("ADAMANTINE_AUTH_BEARER_TOKEN", "")]);

        let connection = resolve_connection(&bearer_config(), &env, &ConnectionFlags::default());

        assert_eq!(
            connection.auth,
            Auth::Bearer {
                token: String::new()
            }
        );
        assert_eq!(
            env.variable_for(EnvironmentSetting::BearerToken),
            Some("ADAMANTINE_AUTH_BEARER_TOKEN")
        );
    }

    #[test]
    fn a_flag_for_another_mode_leaves_the_saved_credentials_out() {
        let env = environment(&[("ADAMANTINE_AUTH_HEADER_VALUE", "environment")]);
        let resolve = |kind, env: &Environment| {
            let flags = ConnectionFlags {
                auth_type: Some(kind),
                auth_basic_username: Some("ann".to_owned()),
                ..ConnectionFlags::default()
            };
            resolve_connection(&bearer_config(), env, &flags).auth
        };

        assert_eq!(resolve(AuthKind::None, &env), Auth::None);
        assert_eq!(
            resolve(AuthKind::Basic, &env),
            Auth::Basic {
                username: "ann".to_owned(),
                password: String::new()
            }
        );
        assert_eq!(
            resolve(AuthKind::Header, &env),
            Auth::Header {
                name: String::new(),
                value: "environment".to_owned()
            }
        );
        assert_eq!(resolve(AuthKind::Bearer, &env), bearer_config().auth);
    }

    #[test]
    fn file_sourced_changes_are_saved_and_leave_other_sections_alone() {
        let _dir = isolated_data_dir();
        let mut cfg = bearer_config();
        cfg.window.sidebar_collapsed = true;
        let me = PersonaId::generate();
        cfg.default_persona = Some(me.clone());
        adamantine_config::save(&cfg).unwrap();

        write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &[
                SettingChange::ApiUrl("https://saved.test/v1".to_owned()),
                SettingChange::TlsSkipVerify(true),
                SettingChange::BearerToken("new-token".to_owned()),
            ],
        )
        .unwrap();

        let saved = adamantine_config::load().unwrap();
        assert_eq!(saved.api_url.as_deref(), Some("https://saved.test/v1"));
        assert!(saved.tls_skip_verify);
        assert_eq!(
            saved.auth,
            Auth::Bearer {
                token: "new-token".to_owned()
            }
        );
        assert!(saved.window.sidebar_collapsed);
        assert_eq!(saved.default_persona, Some(me));
    }

    #[test]
    fn changing_the_auth_mode_starts_the_new_mode_with_empty_fields() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &[
                SettingChange::AuthKind(AuthKind::Basic),
                SettingChange::BasicUsername("ann".to_owned()),
            ],
        )
        .unwrap();

        assert_eq!(
            adamantine_config::load().unwrap().auth,
            Auth::Basic {
                username: "ann".to_owned(),
                password: String::new()
            }
        );
    }

    #[test]
    fn a_refused_change_does_not_keep_the_others_from_being_saved() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        let error = write_settings(
            &adamantine_config::config_path(),
            &environment(&[("ADAMANTINE_API_URL", "http://env.test/v1")]),
            &[
                SettingChange::ApiUrl("http://typed.test/v1".to_owned()),
                SettingChange::BasicUsername("ann".to_owned()),
                SettingChange::BearerToken("new-token".to_owned()),
                SettingChange::Number(NumberSetting::KeptMessages, "many".to_owned()),
            ],
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "api_url cannot be changed here, because ADAMANTINE_API_URL sets it; \
             auth.basic_username does not apply to the saved authentication mode (Bearer); choose \
             its mode first; summarization.keep_last must be a whole number of 1 or more, not \
             \"many\""
        );
        let saved = adamantine_config::load().unwrap();
        assert_eq!(saved.api_url, bearer_config().api_url);
        assert_eq!(
            saved.auth,
            Auth::Bearer {
                token: "new-token".to_owned()
            }
        );
    }

    #[test]
    fn a_value_the_environment_sets_is_refused_by_name_and_kept_in_the_file() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();
        let before = std::fs::read_to_string(adamantine_config::config_path()).unwrap();
        let typed = || "http://typed.test/v1".to_owned();
        for (change, setting, variable) in [
            (
                SettingChange::ApiUrl(typed()),
                EnvironmentSetting::ApiUrl,
                "ADAMANTINE_API_URL",
            ),
            (
                SettingChange::BasicPassword(typed()),
                EnvironmentSetting::BasicPassword,
                "ADAMANTINE_AUTH_BASIC_PASSWORD",
            ),
            (
                SettingChange::BearerToken(typed()),
                EnvironmentSetting::BearerToken,
                "ADAMANTINE_AUTH_BEARER_TOKEN",
            ),
            (
                SettingChange::HeaderValue(typed()),
                EnvironmentSetting::HeaderValue,
                "ADAMANTINE_AUTH_HEADER_VALUE",
            ),
            (
                SettingChange::QueryValue(typed()),
                EnvironmentSetting::QueryValue,
                "ADAMANTINE_AUTH_QUERY_VALUE",
            ),
        ] {
            let env = environment(&[(variable, "environment")]);
            assert_eq!(env.variable_for(setting), Some(variable));
            assert_eq!(Environment::default().variable_for(setting), None);
            let refusal = format!(
                "{} cannot be changed here, because {variable} sets it",
                change.field()
            );

            let error =
                write_settings(&adamantine_config::config_path(), &env, &[change]).unwrap_err();

            assert_eq!(error.to_string(), refusal);
            assert_eq!(
                std::fs::read_to_string(adamantine_config::config_path()).unwrap(),
                before
            );
        }
    }

    #[test]
    fn the_switches_and_the_choices_are_saved_beside_any_override() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();
        let env = environment(&[("ADAMANTINE_API_URL", "http://env.test/v1")]);
        let instruct = Uuid::new_v4();
        let context = Uuid::new_v4();
        let reasoning = Uuid::new_v4();

        write_settings(
            &adamantine_config::config_path(),
            &env,
            &[
                SettingChange::SendWithEnter(false),
                SettingChange::ShowThinking(true),
                SettingChange::Theme(ThemeChoice::Dark),
                SettingChange::ChatWidth(ChatWidth::Wide),
                SettingChange::BackupsEnabled(false),
                SettingChange::FilesEnabled(false),
                SettingChange::CondensingEnabled(false),
                SettingChange::DefaultPreset(PresetKind::Instruct, instruct),
                SettingChange::DefaultPreset(PresetKind::Context, context),
                SettingChange::DefaultPreset(PresetKind::Reasoning, reasoning),
                SettingChange::ServerTemplateMatch(ServerTemplateMatch::Never),
            ],
        )
        .unwrap();

        let saved = adamantine_config::load().unwrap();
        assert_eq!(saved.server_template_match, ServerTemplateMatch::Never);
        assert!(!saved.composer.send_with_enter);
        assert!(saved.messages.show_thinking);
        assert_eq!(saved.appearance.theme, ThemeChoice::Dark);
        assert_eq!(saved.appearance.chat_width, ChatWidth::Wide);
        assert!(!saved.backup.enabled);
        assert!(!saved.files.enabled);
        assert!(!saved.summarization.enabled);
        assert_eq!(saved.instruct_preset, Some(instruct.to_string()));
        assert_eq!(saved.template_preset, Some(context.to_string()));
        assert_eq!(saved.reasoning_preset, Some(reasoning.to_string()));
        assert_eq!(saved.api_url.as_deref(), Some("http://file.test/v1"));
    }

    #[test]
    fn the_default_persona_is_saved_as_its_uuid_and_cleared_with_none() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();
        let me = PersonaId::generate();
        let write = |persona| {
            write_settings(
                &adamantine_config::config_path(),
                &Environment::default(),
                &[SettingChange::DefaultPersona(persona)],
            )
            .unwrap();
            adamantine_config::load().unwrap().default_persona
        };

        assert_eq!(write(Some(me.clone())), Some(me));
        assert_eq!(write(None), None);
    }

    #[test]
    fn a_url_without_a_scheme_is_refused_by_its_field_without_being_quoted() {
        let _dir = isolated_data_dir();
        let write = |change| {
            write_settings(
                &adamantine_config::config_path(),
                &Environment::default(),
                &[change],
            )
            .unwrap_err()
            .to_string()
        };

        let url = || "ann:hunter2@localhost:5001".to_owned();
        assert_eq!(
            write(SettingChange::ApiUrl(url())),
            "api_url must start with http:// or https://"
        );
        assert_eq!(
            write(SettingChange::SummaryApiUrl(url())),
            "summarization.api_url must start with http:// or https://"
        );
        assert!(!adamantine_config::config_path().exists());
    }

    #[test]
    fn each_number_is_kept_under_its_own_key_within_its_bounds() {
        const FROM_0: &str = "must be a whole number of 0 or more";
        const FROM_1: &str = "must be a whole number of 1 or more";
        let key = |config: &Config, number: NumberSetting| {
            serde_json::to_value(config)
                .unwrap()
                .pointer(&format!("/{}", number.field().replace('.', "/")))
                .unwrap()
                .to_string()
        };
        for (number, smallest, largest, over, reason) in [
            (
                NumberSetting::KeepAllDays,
                "0",
                "4294967295",
                "4294967296",
                FROM_0,
            ),
            (
                NumberSetting::KeepDailyDays,
                "0",
                "4294967295",
                "4294967296",
                FROM_0,
            ),
            (
                NumberSetting::KeepWeeklyDays,
                "0",
                "4294967295",
                "4294967296",
                FROM_0,
            ),
            (
                NumberSetting::RebaseThresholdPercent,
                "0",
                "4294967295",
                "4294967296",
                FROM_0,
            ),
            (
                NumberSetting::RebaseHardCeiling,
                "0",
                "4294967295",
                "4294967296",
                FROM_0,
            ),
            (NumberSetting::PerFileBytes, "1", "8388608", "0", FROM_1),
            (NumberSetting::PerMessageBytes, "1", "8388608", "0", FROM_1),
            (NumberSetting::ContextSize, "1", "8388608", "0", FROM_1),
            (
                NumberSetting::TriggerPercent,
                "1",
                "100",
                "101",
                "must be a whole number from 1 to 100",
            ),
            (NumberSetting::KeptMessages, "1", "8388608", "0", FROM_1),
            (
                NumberSetting::MaxConsecutiveReplies,
                "1",
                "50",
                "51",
                "must be a whole number from 1 to 50",
            ),
        ] {
            let apply = |text: &str| {
                let mut config = Config::default();
                let change = SettingChange::Number(number, text.to_owned());
                apply_change(&mut config, &Environment::default(), change).map(|()| config)
            };
            for text in [smallest, largest] {
                let saved = apply(&format!(" {text} ")).unwrap();
                assert_eq!(number.value(&saved).to_string(), text, "{number:?}");
                let stored = match number {
                    NumberSetting::PerFileBytes | NumberSetting::PerMessageBytes => {
                        (text.parse::<usize>().unwrap() * 1024).to_string()
                    }
                    _ => text.to_owned(),
                };
                assert_eq!(key(&saved, number), stored, "{number:?}");
            }
            for text in [over, "-1", "2.5", "many", ""] {
                let refusal = apply(text).map(drop).unwrap_err();
                assert_eq!(refusal.to_string(), format!("{reason}, not {text:?}"));
                assert_eq!(refusal.requirement(), reason);
            }
        }
    }

    #[test]
    fn a_file_limit_typed_as_it_is_shown_keeps_its_bytes() {
        for number in [NumberSetting::PerFileBytes, NumberSetting::PerMessageBytes] {
            let mut config = Config::default();
            config.files.per_file_bytes = 50_000;
            config.files.per_message_bytes = 50_000;

            let change = SettingChange::Number(number, "49".to_owned());
            apply_change(&mut config, &Environment::default(), change).unwrap();

            let limits = (config.files.per_file_bytes, config.files.per_message_bytes);
            assert_eq!(limits, (50_000, 50_000), "{number:?}");
        }
    }

    #[test]
    fn a_hand_edited_consecutive_replies_cap_shows_as_the_cap_in_effect() {
        let mut config = Config::default();
        for (stored, shown) in [(0, 1), (12, 12), (99, 50)] {
            config.group_chat.max_consecutive_turns = stored;
            assert_eq!(
                NumberSetting::MaxConsecutiveReplies.value(&config),
                shown,
                "{stored}"
            );
        }
    }

    #[test]
    fn an_empty_url_goes_back_to_the_default() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &[SettingChange::ApiUrl("  ".to_owned())],
        )
        .unwrap();

        assert_eq!(adamantine_config::load().unwrap().api_url, None);
    }

    #[test]
    fn a_config_file_that_does_not_parse_blocks_the_write_and_is_kept() {
        let _dir = isolated_data_dir();
        std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n").unwrap();

        let error = write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &[SettingChange::TlsSkipVerify(true)],
        )
        .unwrap_err();

        assert!(matches!(error, SettingsWriteError::Config(_)), "{error}");
        assert_eq!(
            std::fs::read_to_string(adamantine_config::config_path()).unwrap(),
            "tls_skip_verify = nope\n"
        );
    }

    #[test]
    fn an_invalid_header_name_is_refused_and_an_empty_one_is_kept_as_in_progress() {
        let _dir = isolated_data_dir();
        let cfg = Config {
            auth: Auth::Header {
                name: String::new(),
                value: String::new(),
            },
            ..Config::default()
        };
        adamantine_config::save(&cfg).unwrap();
        let before = std::fs::read_to_string(adamantine_config::config_path()).unwrap();
        let write = |name: &str| {
            write_settings(
                &adamantine_config::config_path(),
                &Environment::default(),
                &[SettingChange::HeaderName(name.to_owned())],
            )
        };

        let error = write("bad name").unwrap_err();

        assert!(
            error.to_string().starts_with("auth.header_name must be "),
            "{error}"
        );
        assert_eq!(
            std::fs::read_to_string(adamantine_config::config_path()).unwrap(),
            before
        );
        write("X-Api-Key").unwrap();
        write("").unwrap();
    }

    #[test]
    fn the_connection_builds_a_client_from_the_effective_values() {
        let env = environment(&[("ADAMANTINE_API_URL", "http://env.test/v1/")]);
        let connection = resolve_connection(&Config::default(), &env, &ConnectionFlags::default());

        assert_eq!(
            connection.build_client().shown_models_url(),
            "http://env.test/v1/models"
        );
    }
}
