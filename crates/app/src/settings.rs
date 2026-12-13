//! Effective connection settings, with their sources.
//!
//! A setting's value can come from `config.toml`, from an environment variable or from a
//! command-line flag, in that order of increasing precedence. [`effective_settings`] resolves
//! them with the same rules as the CLI (it builds on [`EffectiveConnectionConfig`]) and keeps
//! each value's [`Source`], so a view can show a forced value read-only and say why.
//! [`write_settings`] edits only the file, and refuses a value that something else overrides.

use std::path::Path;

use adamantine_config::ConfigError;
use adamantine_core::config::{
    Auth, AuthKind, AuthOverrides, BackupConfig, CliOverrides, Config, FilesConfig,
    GroupChatConfig, ServerTemplateMatch, SummarizationConfig, resolve_auth,
};
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::{ApiClient, validate_header_name};
use thiserror::Error;
use uuid::Uuid;

use adamantine_core::preset::PresetKind;

const SUMMARY_API_URL_FIELD: &str = "summarization.api_url";
pub const API_URL_ENV: &str = "ADAMANTINE_API_URL";
pub const AUTH_BASIC_PASSWORD_ENV: &str = "ADAMANTINE_AUTH_BASIC_PASSWORD";
pub const AUTH_BEARER_TOKEN_ENV: &str = "ADAMANTINE_AUTH_BEARER_TOKEN";
pub const AUTH_HEADER_VALUE_ENV: &str = "ADAMANTINE_AUTH_HEADER_VALUE";
pub const AUTH_QUERY_VALUE_ENV: &str = "ADAMANTINE_AUTH_QUERY_VALUE";
/// Names another releases API for the desktop app's update check. Empty counts as unset.
pub const UPDATE_API_BASE_ENV: &str = "ADAMANTINE_UPDATE_API_BASE";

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
        }
    }

    pub fn from_process() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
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

/// Where a setting's current value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    File,
    Environment(&'static str),
    CommandLine(&'static str),
}

impl Source {
    /// Why the value cannot be edited, or `None` when it is editable.
    pub fn describe(&self) -> Option<String> {
        match self {
            Source::File => None,
            Source::Environment(name) | Source::CommandLine(name) => Some(format!("Set by {name}")),
        }
    }

    pub fn is_file(&self) -> bool {
        matches!(self, Source::File)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sourced<T> {
    pub value: T,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthSettings {
    pub kind: Sourced<AuthKind>,
    pub basic_username: Sourced<String>,
    pub basic_password: Sourced<String>,
    pub bearer_token: Sourced<String>,
    pub header_name: Sourced<String>,
    pub header_value: Sourced<String>,
    pub query_name: Sourced<String>,
    pub query_value: Sourced<String>,
}

/// The connection settings used to build the API client.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveConnectionConfig {
    api_url: String,
    tls_skip_verify: bool,
    auth: Auth,
}

impl EffectiveConnectionConfig {
    fn from_config(cfg: &Config, cli_overrides: &CliOverrides) -> Self {
        Self {
            api_url: cli_overrides
                .api_url
                .as_deref()
                .unwrap_or(cfg.api_url())
                .to_owned(),
            tls_skip_verify: cli_overrides.tls_skip_verify || cfg.tls_skip_verify,
            auth: resolve_auth(cfg, &cli_overrides.auth_overrides()),
        }
    }

    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    pub fn tls_skip_verify(&self) -> bool {
        self.tls_skip_verify
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    pub fn build_client(&self) -> ApiClient {
        ApiClient::new(&self.api_url, self.tls_skip_verify, self.auth.clone())
    }
}

/// Every connection setting the app sends requests with, and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveSettings {
    pub api_url: Sourced<String>,
    pub tls_skip_verify: Sourced<bool>,
    pub auth: AuthSettings,
    connection: EffectiveConnectionConfig,
    saved_secret: bool,
}

impl EffectiveSettings {
    /// What a request client is built from.
    pub fn connection(&self) -> &EffectiveConnectionConfig {
        &self.connection
    }

    /// Whether `config.toml` holds a non-empty password, token or secret value. Switching the
    /// authentication mode deletes it, so a caller confirms with the user first.
    pub fn holds_saved_secret(&self) -> bool {
        self.saved_secret
    }
}

fn has_saved_secret(auth: &Auth) -> bool {
    match auth {
        Auth::None => false,
        Auth::Basic {
            password: secret, ..
        }
        | Auth::Bearer { token: secret }
        | Auth::Header { value: secret, .. }
        | Auth::Query { value: secret, .. } => !secret.is_empty(),
    }
}

fn flag_source(is_set: bool, flag: &'static str) -> Source {
    if is_set {
        Source::CommandLine(flag)
    } else {
        Source::File
    }
}

/// A secret has no flag (it would show in the process list), so the CLI feeds it into
/// [`CliOverrides`] from the same variable the caller passes as `env`.
fn secret_source(
    from_cli: &Option<String>,
    from_env: &Option<String>,
    variable: &'static str,
) -> Source {
    if from_cli.is_some() || from_env.is_some() {
        Source::Environment(variable)
    } else {
        Source::File
    }
}

fn api_url_source(cli: &CliOverrides, env: &Environment) -> Source {
    if cli.api_url.is_some() {
        Source::CommandLine("--api-url")
    } else if env.api_url.is_some() {
        Source::Environment(API_URL_ENV)
    } else {
        Source::File
    }
}

fn sourced<T>(value: T, source: Source) -> Sourced<T> {
    Sourced { value, source }
}

/// The overrides the connection is resolved with: flags first, then the environment.
fn merged_overrides(cli: &CliOverrides, env: &Environment) -> CliOverrides {
    CliOverrides {
        api_url: cli.api_url.clone().or_else(|| env.api_url.clone()),
        tls_skip_verify: cli.tls_skip_verify,
        sampling: cli.sampling.clone(),
        auth_type: cli.auth_type,
        auth_basic_username: cli.auth_basic_username.clone(),
        auth_basic_password: cli
            .auth_basic_password
            .clone()
            .or_else(|| env.basic_password.clone()),
        auth_bearer_token: cli
            .auth_bearer_token
            .clone()
            .or_else(|| env.bearer_token.clone()),
        auth_header_name: cli.auth_header_name.clone(),
        auth_header_value: cli
            .auth_header_value
            .clone()
            .or_else(|| env.header_value.clone()),
        auth_query_name: cli.auth_query_name.clone(),
        auth_query_value: cli
            .auth_query_value
            .clone()
            .or_else(|| env.query_value.clone()),
        ..CliOverrides::default()
    }
}

fn auth_settings(
    connection: &EffectiveConnectionConfig,
    cli: &CliOverrides,
    env: &Environment,
) -> AuthSettings {
    let auth = connection.auth();
    AuthSettings {
        kind: sourced(
            auth.kind(),
            flag_source(cli.auth_type.is_some(), "--auth-type"),
        ),
        basic_username: sourced(
            auth.basic_username(),
            flag_source(cli.auth_basic_username.is_some(), "--auth-basic-username"),
        ),
        basic_password: sourced(
            auth.basic_password(),
            secret_source(
                &cli.auth_basic_password,
                &env.basic_password,
                AUTH_BASIC_PASSWORD_ENV,
            ),
        ),
        bearer_token: sourced(
            auth.bearer_token(),
            secret_source(
                &cli.auth_bearer_token,
                &env.bearer_token,
                AUTH_BEARER_TOKEN_ENV,
            ),
        ),
        header_name: sourced(
            auth.header_name(),
            flag_source(cli.auth_header_name.is_some(), "--auth-header-name"),
        ),
        header_value: sourced(
            auth.header_value(),
            secret_source(
                &cli.auth_header_value,
                &env.header_value,
                AUTH_HEADER_VALUE_ENV,
            ),
        ),
        query_name: sourced(
            auth.query_name(),
            flag_source(cli.auth_query_name.is_some(), "--auth-query-name"),
        ),
        query_value: sourced(
            auth.query_value(),
            secret_source(
                &cli.auth_query_value,
                &env.query_value,
                AUTH_QUERY_VALUE_ENV,
            ),
        ),
    }
}

/// Resolves the settings from the loaded `file` config, the `env` and the command line.
/// `cli` is treated as flag values; a caller with no flags (the desktop app) passes the default.
pub fn effective_settings(
    file: &Config,
    env: &Environment,
    cli: &CliOverrides,
) -> EffectiveSettings {
    let connection = EffectiveConnectionConfig::from_config(file, &merged_overrides(cli, env));
    EffectiveSettings {
        api_url: sourced(connection.api_url().to_owned(), api_url_source(cli, env)),
        tls_skip_verify: sourced(
            connection.tls_skip_verify(),
            flag_source(cli.tls_skip_verify, "--tls-skip-verify"),
        ),
        auth: auth_settings(&connection, cli, env),
        connection,
        saved_secret: has_saved_secret(&file.auth),
    }
}

/// Loads `config.toml` and resolves the settings from it.
pub fn load_effective_settings(
    env: &Environment,
    cli: &CliOverrides,
) -> Result<EffectiveSettings, ConfigError> {
    Ok(effective_settings(&adamantine_config::load()?, env, cli))
}

/// A number of `[backup]`: how long backup points are kept, and when a new base is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetentionNumber {
    KeepAllDays,
    KeepDailyDays,
    KeepWeeklyDays,
    RebaseThresholdPercent,
    RebaseHardCeiling,
}

impl RetentionNumber {
    /// Every number, in the order Settings lists them.
    pub const ALL: [RetentionNumber; 5] = [
        RetentionNumber::KeepAllDays,
        RetentionNumber::KeepDailyDays,
        RetentionNumber::KeepWeeklyDays,
        RetentionNumber::RebaseThresholdPercent,
        RetentionNumber::RebaseHardCeiling,
    ];

    /// The setting's name in `config.toml` and in error messages.
    pub fn field(self) -> &'static str {
        match self {
            Self::KeepAllDays => "backup.keep_all_days",
            Self::KeepDailyDays => "backup.keep_daily_days",
            Self::KeepWeeklyDays => "backup.keep_weekly_days",
            Self::RebaseThresholdPercent => "backup.rebase_threshold_percent",
            Self::RebaseHardCeiling => "backup.rebase_hard_ceiling",
        }
    }

    pub fn value(self, backup: &BackupConfig) -> u32 {
        match self {
            Self::KeepAllDays => backup.keep_all_days,
            Self::KeepDailyDays => backup.keep_daily_days,
            Self::KeepWeeklyDays => backup.keep_weekly_days,
            Self::RebaseThresholdPercent => backup.rebase_threshold_percent,
            Self::RebaseHardCeiling => backup.rebase_hard_ceiling,
        }
    }

    fn slot(self, backup: &mut BackupConfig) -> &mut u32 {
        match self {
            Self::KeepAllDays => &mut backup.keep_all_days,
            Self::KeepDailyDays => &mut backup.keep_daily_days,
            Self::KeepWeeklyDays => &mut backup.keep_weekly_days,
            Self::RebaseThresholdPercent => &mut backup.rebase_threshold_percent,
            Self::RebaseHardCeiling => &mut backup.rebase_hard_ceiling,
        }
    }
}

/// A whole-number limit of `[files]`, `[summarization]` or `[group_chat]`, typed as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitNumber {
    PerFileBytes,
    PerMessageBytes,
    ContextSize,
    TriggerPercent,
    KeptMessages,
    MaxConsecutiveReplies,
}

impl LimitNumber {
    /// Every limit, in the order of the variants.
    pub const ALL: [LimitNumber; 6] = [
        LimitNumber::PerFileBytes,
        LimitNumber::PerMessageBytes,
        LimitNumber::ContextSize,
        LimitNumber::TriggerPercent,
        LimitNumber::KeptMessages,
        LimitNumber::MaxConsecutiveReplies,
    ];

    /// The setting's name in `config.toml` and in error messages.
    pub fn field(self) -> &'static str {
        match self {
            Self::PerFileBytes => "files.per_file_bytes",
            Self::PerMessageBytes => "files.per_message_bytes",
            Self::ContextSize => "summarization.context_size",
            Self::TriggerPercent => "summarization.trigger_percent",
            Self::KeptMessages => "summarization.keep_last",
            Self::MaxConsecutiveReplies => "group_chat.max_consecutive_turns",
        }
    }

    /// The value in effect: the consecutive replies cap as the turn chain clamps it, every other
    /// limit as stored.
    pub fn value(self, config: &Config) -> usize {
        match self {
            Self::PerFileBytes => config.files.per_file_bytes,
            Self::PerMessageBytes => config.files.per_message_bytes,
            Self::ContextSize => config.summarization.context_size,
            Self::TriggerPercent => usize::from(config.summarization.trigger_percent),
            Self::KeptMessages => config.summarization.keep_last,
            Self::MaxConsecutiveReplies => config
                .group_chat
                .max_consecutive_turns
                .clamp(1, GroupChatConfig::MAX_CONSECUTIVE_TURNS_LIMIT)
                as usize,
        }
    }

    /// The largest value the setting accepts. Every limit's smallest is 1.
    fn max(self) -> usize {
        match self {
            Self::TriggerPercent => 100,
            Self::MaxConsecutiveReplies => GroupChatConfig::MAX_CONSECUTIVE_TURNS_LIMIT as usize,
            _ => usize::MAX,
        }
    }

    fn set(self, config: &mut Config, value: usize) -> Result<(), SettingsWriteError> {
        match self {
            Self::PerFileBytes => config.files.per_file_bytes = value,
            Self::PerMessageBytes => config.files.per_message_bytes = value,
            Self::ContextSize => config.summarization.context_size = value,
            Self::TriggerPercent => {
                config.summarization.trigger_percent =
                    u8::try_from(value).map_err(|_| SettingsWriteError::Invalid {
                        field: self.field(),
                        reason: format!("{value} does not fit a percentage"),
                    })?;
            }
            Self::KeptMessages => config.summarization.keep_last = value,
            Self::MaxConsecutiveReplies => {
                config.group_chat.max_consecutive_turns =
                    u32::try_from(value).map_err(|_| SettingsWriteError::Invalid {
                        field: self.field(),
                        reason: format!("{value} does not fit a reply count"),
                    })?;
            }
        }
        Ok(())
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
        match self {
            Self::File => FilesConfig::default().summary_prompt,
            Self::Conversation => SummarizationConfig::default().prompt,
            Self::SpeakerNudge => GroupChatConfig::default().nudge_prompt,
        }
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
    /// Nothing outside the file sets this, so it is never refused as overridden.
    SendWithEnter(bool),
    /// Whether a message's reasoning starts expanded. Nothing outside the file sets it, so it
    /// is never refused as overridden.
    ShowThinking(bool),
    /// The preset of a kind that sessions use, stored by identity. Nothing outside the file sets
    /// it, so it is never refused as overridden.
    DefaultPreset(PresetKind, Uuid),
    /// The persona new sessions start with, or none. Nothing outside the file sets it, so it is
    /// never refused as overridden.
    DefaultPersona(Option<PersonaId>),
    /// How far the app acts on a server template that matches another instruct preset. Nothing
    /// outside the file sets it, so it is never refused as overridden.
    ServerTemplateMatch(ServerTemplateMatch),
    /// Whether backups are taken automatically. Nothing outside the file sets it, so it is never
    /// refused as overridden.
    BackupsEnabled(bool),
    /// A retention number as typed: a whole number of 0 or more, surrounding spaces ignored.
    /// Nothing outside the file sets it, so it is never refused as overridden.
    Retention(RetentionNumber, String),
    /// Whether files can be attached. Nothing outside the file sets it, so it is never refused as
    /// overridden.
    FilesEnabled(bool),
    /// Whether long conversations are condensed. Nothing outside the file sets it, so it is
    /// never refused as overridden.
    CondensingEnabled(bool),
    /// Where summaries are requested; empty means the main URL. Nothing outside the file sets
    /// it, so it is never refused as overridden.
    SummaryApiUrl(String),
    /// A limit as typed: a whole number of 1 or more, at most 100 for the trigger and at most
    /// 50 for the consecutive replies, surrounding spaces ignored. Nothing outside the file sets
    /// it, so it is never refused as overridden.
    Limit(LimitNumber, String),
    /// A prompt template. A summary prompt must not be blank; a blank speaker nudge sends none.
    /// Nothing outside the file sets it, so it is never refused as overridden.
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
            Self::DefaultPreset(kind, _) => kind.setting(),
            Self::DefaultPersona(_) => "default_persona",
            Self::ServerTemplateMatch(_) => "server_template_match",
            Self::BackupsEnabled(_) => "backup.enabled",
            Self::Retention(number, _) => number.field(),
            Self::FilesEnabled(_) => "files.enabled",
            Self::CondensingEnabled(_) => "summarization.enabled",
            Self::SummaryApiUrl(_) => SUMMARY_API_URL_FIELD,
            Self::Limit(number, _) => number.field(),
            Self::Prompt(kind, _) => kind.field(),
        }
    }

    fn current_source(&self, settings: &EffectiveSettings) -> Source {
        match self {
            Self::ApiUrl(_) => settings.api_url.source,
            Self::TlsSkipVerify(_) => settings.tls_skip_verify.source,
            Self::AuthKind(_) => settings.auth.kind.source,
            Self::BasicUsername(_) => settings.auth.basic_username.source,
            Self::BasicPassword(_) => settings.auth.basic_password.source,
            Self::BearerToken(_) => settings.auth.bearer_token.source,
            Self::HeaderName(_) => settings.auth.header_name.source,
            Self::HeaderValue(_) => settings.auth.header_value.source,
            Self::QueryName(_) => settings.auth.query_name.source,
            Self::QueryValue(_) => settings.auth.query_value.source,
            Self::SendWithEnter(_)
            | Self::ShowThinking(_)
            | Self::DefaultPreset(..)
            | Self::DefaultPersona(_)
            | Self::ServerTemplateMatch(_)
            | Self::BackupsEnabled(_)
            | Self::Retention(..)
            | Self::FilesEnabled(_)
            | Self::CondensingEnabled(_)
            | Self::SummaryApiUrl(_)
            | Self::Limit(..)
            | Self::Prompt(..) => Source::File,
        }
    }
}

#[derive(Debug, Error)]
pub enum SettingsWriteError {
    #[error("{field} is not editable here: {}", .origin.describe().unwrap_or_default())]
    Overridden { field: &'static str, origin: Source },
    #[error(
        "{field} does not apply to the saved authentication mode ({file_mode}); choose its mode first"
    )]
    AuthModeMismatch {
        field: &'static str,
        file_mode: AuthKind,
    },
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },
    #[error(transparent)]
    Config(#[from] ConfigError),
}

fn checked_api_url(field: &'static str, raw: &str) -> Result<Option<String>, SettingsWriteError> {
    let url = raw.trim();
    if url.is_empty() {
        return Ok(None);
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(Some(url.to_owned()))
    } else {
        Err(SettingsWriteError::Invalid {
            field,
            reason: format!("{url:?} must start with http:// or https://"),
        })
    }
}

fn checked_retention(number: RetentionNumber, text: &str) -> Result<u32, SettingsWriteError> {
    let text = text.trim();
    text.parse().map_err(|_| SettingsWriteError::Invalid {
        field: number.field(),
        reason: format!("{text:?} is not a whole number of 0 or more"),
    })
}

fn checked_limit(number: LimitNumber, text: &str) -> Result<usize, SettingsWriteError> {
    let text = text.trim();
    let max = number.max();
    text.parse()
        .ok()
        .filter(|value| (1..=max).contains(value))
        .ok_or_else(|| SettingsWriteError::Invalid {
            field: number.field(),
            reason: match max {
                usize::MAX => format!("{text:?} is not a whole number of 1 or more"),
                max => format!("{text:?} is not a whole number from 1 to {max}"),
            },
        })
}

fn checked_prompt(kind: PromptKind, text: String) -> Result<String, SettingsWriteError> {
    let required = match kind {
        PromptKind::File | PromptKind::Conversation => true,
        PromptKind::SpeakerNudge => false,
    };
    if required && text.trim().is_empty() {
        return Err(SettingsWriteError::Invalid {
            field: kind.field(),
            reason: "the prompt cannot be empty; use Reset to default to restore it".to_owned(),
        });
    }
    Ok(text)
}

fn set_auth_field(auth: &mut Auth, change: SettingChange) -> Result<(), SettingsWriteError> {
    let file_mode = auth.kind();
    let field = change.field();
    match (auth, change) {
        (Auth::Basic { username, .. }, SettingChange::BasicUsername(v)) => *username = v,
        (Auth::Basic { password, .. }, SettingChange::BasicPassword(v)) => *password = v,
        (Auth::Bearer { token }, SettingChange::BearerToken(v)) => *token = v,
        (Auth::Header { name, .. }, SettingChange::HeaderName(v)) => {
            // An empty name is an entry in progress; the request refuses it until it is filled.
            if !v.is_empty() {
                validate_header_name(&v).map_err(|error| SettingsWriteError::Invalid {
                    field,
                    reason: error_chain(&error),
                })?;
            }
            *name = v;
        }
        (Auth::Header { value, .. }, SettingChange::HeaderValue(v)) => *value = v,
        (Auth::Query { name, .. }, SettingChange::QueryName(v)) => *name = v,
        (Auth::Query { value, .. }, SettingChange::QueryValue(v)) => *value = v,
        _ => return Err(SettingsWriteError::AuthModeMismatch { field, file_mode }),
    }
    Ok(())
}

fn apply_change(cfg: &mut Config, change: SettingChange) -> Result<(), SettingsWriteError> {
    match change {
        SettingChange::ApiUrl(url) => cfg.api_url = checked_api_url("api_url", &url)?,
        SettingChange::TlsSkipVerify(skip) => cfg.tls_skip_verify = skip,
        SettingChange::AuthKind(kind) => {
            let switched = AuthOverrides {
                auth_type: Some(kind),
                ..AuthOverrides::default()
            };
            cfg.auth = resolve_auth(cfg, &switched);
        }
        SettingChange::SendWithEnter(send) => cfg.composer.send_with_enter = send,
        SettingChange::ShowThinking(show) => cfg.messages.show_thinking = show,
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
        SettingChange::Retention(number, text) => {
            *number.slot(&mut cfg.backup) = checked_retention(number, &text)?;
        }
        SettingChange::FilesEnabled(enabled) => cfg.files.enabled = enabled,
        SettingChange::CondensingEnabled(enabled) => cfg.summarization.enabled = enabled,
        SettingChange::SummaryApiUrl(url) => {
            cfg.summarization.api_url = checked_api_url(SUMMARY_API_URL_FIELD, &url)?;
        }
        SettingChange::Limit(number, text) => {
            number.set(cfg, checked_limit(number, &text)?)?;
        }
        SettingChange::Prompt(kind, text) => *kind.slot(cfg) = checked_prompt(kind, text)?,
        auth_field => set_auth_field(&mut cfg.auth, auth_field)?,
    }
    Ok(())
}

/// Applies `changes` to `file` in order. Fails without a result when any change targets a value
/// that `settings` reports as overridden or is invalid, so a batch is all or nothing.
pub fn apply_changes(
    mut file: Config,
    settings: &EffectiveSettings,
    changes: &[SettingChange],
) -> Result<Config, SettingsWriteError> {
    for change in changes {
        let source = change.current_source(settings);
        if !source.is_file() {
            return Err(SettingsWriteError::Overridden {
                field: change.field(),
                origin: source,
            });
        }
        apply_change(&mut file, change.clone())?;
    }
    Ok(file)
}

/// Loads the config at `config_path`, applies `changes` and saves it atomically. Nothing is
/// written when the file does not parse (saving would replace the user's file with defaults),
/// when a change targets an overridden value, or when a value is invalid.
pub fn write_settings(
    config_path: &Path,
    env: &Environment,
    cli: &CliOverrides,
    changes: &[SettingChange],
) -> Result<(), SettingsWriteError> {
    let mut config = adamantine_config::edit_at(config_path)?;
    let settings = effective_settings(&config, env, cli);
    *config = apply_changes(config.clone(), &settings, changes)?;
    config.save()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::{Auth, AuthKind, CliOverrides, Config, ServerTemplateMatch};
    use adamantine_core::persona::PersonaId;
    use uuid::Uuid;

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

    type Flags = CliOverrides;

    /// Resolves one setting under each combination of the places that can set it. Each place is
    /// what it sets the setting to and how; `mode` is the authentication the config starts with.
    struct Precedence<'a> {
        setting: &'a str,
        flag: Option<(&'a str, fn(&mut Flags))>,
        variable: Option<&'a str>,
        config: (&'a str, &'a dyn Fn(&mut Config)),
        unset: &'a str,
        mode: Auth,
        read: &'a dyn Fn(EffectiveConnectionConfig) -> String,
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
                let mut flags = Flags::default();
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

                let connection = effective_settings(&config, &env, &flags)
                    .connection()
                    .clone();

                assert_eq!(
                    (self.read)(connection),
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
            read: &|connection| connection.api_url().to_owned(),
        }
        .check();
        Precedence {
            setting: "tls_skip_verify",
            flag: Some(("true", |flags| flags.tls_skip_verify = true)),
            variable: None,
            config: ("true", &|cfg| cfg.tls_skip_verify = true),
            unset: "false",
            mode: Auth::None,
            read: &|connection| connection.tls_skip_verify().to_string(),
        }
        .check();
        Precedence {
            setting: "auth type",
            flag: Some(("Header", |flags| flags.auth_type = Some(AuthKind::Header))),
            variable: None,
            config: ("Bearer", &|cfg| cfg.auth = bearer_config().auth),
            unset: "None",
            mode: Auth::None,
            read: &|connection| connection.auth().kind().to_string(),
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
        let texts: [(&Auth, &str, Option<fn(&mut Flags)>, Option<&str>); 7] = [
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
                read: &|connection| auth_text(&mut connection.auth().clone(), setting).clone(),
            }
            .check();
        }
    }

    #[test]
    fn a_flag_for_another_mode_leaves_the_saved_credentials_out() {
        let env = environment(&[("ADAMANTINE_AUTH_HEADER_VALUE", "environment")]);
        let resolve = |kind, env: &Environment| {
            let flags = CliOverrides {
                auth_type: Some(kind),
                auth_basic_username: Some("ann".to_owned()),
                ..CliOverrides::default()
            };
            effective_settings(&bearer_config(), env, &flags)
                .connection()
                .auth()
                .clone()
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
    fn values_without_overrides_come_from_the_file() {
        let settings = effective_settings(
            &bearer_config(),
            &Environment::default(),
            &CliOverrides::default(),
        );

        assert_eq!(settings.api_url.value, "http://file.test/v1");
        assert_eq!(settings.api_url.source, Source::File);
        assert_eq!(settings.auth.kind.value, AuthKind::Bearer);
        assert_eq!(settings.auth.kind.source, Source::File);
        assert_eq!(settings.auth.bearer_token.value, "file-token");
        assert_eq!(settings.auth.bearer_token.source, Source::File);
        assert!(!settings.tls_skip_verify.value);
        assert_eq!(settings.tls_skip_verify.source, Source::File);
    }

    #[test]
    fn the_environment_overrides_the_url_and_secrets_and_names_the_variable() {
        let env = environment(&[
            ("ADAMANTINE_API_URL", "http://env.test/v1"),
            ("ADAMANTINE_AUTH_BEARER_TOKEN", "env-token"),
        ]);

        let settings = effective_settings(&bearer_config(), &env, &CliOverrides::default());

        assert_eq!(settings.api_url.value, "http://env.test/v1");
        assert_eq!(
            settings.api_url.source,
            Source::Environment("ADAMANTINE_API_URL")
        );
        assert_eq!(settings.auth.bearer_token.value, "env-token");
        assert_eq!(
            settings.auth.bearer_token.source,
            Source::Environment("ADAMANTINE_AUTH_BEARER_TOKEN")
        );
        assert_eq!(settings.auth.kind.source, Source::File);
        assert_eq!(
            settings.connection().auth(),
            &Auth::Bearer {
                token: "env-token".to_owned()
            }
        );
    }

    #[test]
    fn command_line_flags_win_over_the_environment_and_name_the_flag() {
        let env = environment(&[("ADAMANTINE_API_URL", "http://env.test/v1")]);
        let cli = CliOverrides {
            api_url: Some("http://flag.test/v1".to_owned()),
            tls_skip_verify: true,
            auth_type: Some(AuthKind::Header),
            auth_header_name: Some("X-Key".to_owned()),
            auth_header_value: Some("flag-value".to_owned()),
            ..CliOverrides::default()
        };

        let settings = effective_settings(&bearer_config(), &env, &cli);

        assert_eq!(settings.api_url.value, "http://flag.test/v1");
        assert_eq!(settings.api_url.source, Source::CommandLine("--api-url"));
        assert!(settings.tls_skip_verify.value);
        assert_eq!(
            settings.tls_skip_verify.source,
            Source::CommandLine("--tls-skip-verify")
        );
        assert_eq!(settings.auth.kind.value, AuthKind::Header);
        assert_eq!(
            settings.auth.kind.source,
            Source::CommandLine("--auth-type")
        );
        assert_eq!(settings.auth.header_name.value, "X-Key");
        assert_eq!(
            settings.auth.header_name.source,
            Source::CommandLine("--auth-header-name")
        );
        assert_eq!(
            settings.connection().auth(),
            &Auth::Header {
                name: "X-Key".to_owned(),
                value: "flag-value".to_owned(),
            }
        );
    }

    #[test]
    fn an_overridden_source_describes_itself_for_the_user() {
        assert_eq!(Source::File.describe(), None);
        assert_eq!(
            Source::Environment("ADAMANTINE_API_URL")
                .describe()
                .as_deref(),
            Some("Set by ADAMANTINE_API_URL")
        );
        assert_eq!(
            Source::CommandLine("--api-url").describe().as_deref(),
            Some("Set by --api-url")
        );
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
            &CliOverrides::default(),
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
            &CliOverrides::default(),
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
    fn a_field_of_another_auth_mode_is_refused() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        let error = write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &CliOverrides::default(),
            &[SettingChange::BasicUsername("ann".to_owned())],
        )
        .unwrap_err();

        assert!(
            matches!(
                error,
                SettingsWriteError::AuthModeMismatch {
                    field: "auth.basic_username",
                    file_mode: AuthKind::Bearer
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn a_value_forced_by_the_environment_is_refused_and_nothing_is_written() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();
        let before = std::fs::read_to_string(adamantine_config::config_path()).unwrap();
        let env = environment(&[("ADAMANTINE_API_URL", "http://env.test/v1")]);

        let error = write_settings(
            &adamantine_config::config_path(),
            &env,
            &CliOverrides::default(),
            &[
                SettingChange::TlsSkipVerify(true),
                SettingChange::ApiUrl("http://typed.test/v1".to_owned()),
            ],
        )
        .unwrap_err();

        assert!(
            matches!(
                &error,
                SettingsWriteError::Overridden {
                    field: "api_url",
                    origin: Source::Environment("ADAMANTINE_API_URL")
                }
            ),
            "{error}"
        );
        assert!(error.to_string().contains("ADAMANTINE_API_URL"), "{error}");
        assert_eq!(
            std::fs::read_to_string(adamantine_config::config_path()).unwrap(),
            before
        );
    }

    #[test]
    fn the_general_switches_and_the_default_presets_are_saved_beside_any_override() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();
        let env = environment(&[("ADAMANTINE_API_URL", "http://env.test/v1")]);
        let instruct = Uuid::new_v4();
        let context = Uuid::new_v4();
        let reasoning = Uuid::new_v4();

        write_settings(
            &adamantine_config::config_path(),
            &env,
            &CliOverrides::default(),
            &[
                SettingChange::SendWithEnter(false),
                SettingChange::ShowThinking(true),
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
                &CliOverrides::default(),
                &[SettingChange::DefaultPersona(persona)],
            )
            .unwrap();
            adamantine_config::load().unwrap().default_persona
        };

        assert_eq!(write(Some(me.clone())), Some(me));
        assert_eq!(write(None), None);
    }

    #[test]
    fn invalid_values_are_refused_with_the_field_named() {
        let _dir = isolated_data_dir();
        let write = |change| {
            write_settings(
                &adamantine_config::config_path(),
                &Environment::default(),
                &CliOverrides::default(),
                &[change],
            )
            .unwrap_err()
            .to_string()
        };

        assert!(write(SettingChange::ApiUrl("localhost:5001".to_owned())).contains("api_url"));
        assert!(!adamantine_config::config_path().exists());
    }

    #[test]
    fn the_backup_switch_and_retention_numbers_are_saved_and_leave_the_rest_alone() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &CliOverrides::default(),
            &[
                SettingChange::BackupsEnabled(false),
                SettingChange::Retention(RetentionNumber::KeepAllDays, " 3 ".to_owned()),
                SettingChange::Retention(RetentionNumber::KeepDailyDays, "14".to_owned()),
                SettingChange::Retention(RetentionNumber::KeepWeeklyDays, "60".to_owned()),
                SettingChange::Retention(RetentionNumber::RebaseThresholdPercent, "25".to_owned()),
                SettingChange::Retention(RetentionNumber::RebaseHardCeiling, "0".to_owned()),
            ],
        )
        .unwrap();

        let saved = adamantine_config::load().unwrap();
        assert_eq!(
            saved.backup,
            adamantine_core::config::BackupConfig {
                enabled: false,
                keep_all_days: 3,
                keep_daily_days: 14,
                keep_weekly_days: 60,
                rebase_threshold_percent: 25,
                rebase_hard_ceiling: 0,
            }
        );
        assert_eq!(saved.api_url.as_deref(), Some("http://file.test/v1"));
    }

    #[test]
    fn limits_accept_their_bounds_and_refuse_zero_negatives_and_the_trigger_over_100() {
        let settings = effective_settings(
            &Config::default(),
            &Environment::default(),
            &CliOverrides::default(),
        );
        let apply = |number, text: &str| {
            apply_changes(
                Config::default(),
                &settings,
                &[SettingChange::Limit(number, text.to_owned())],
            )
        };

        let saved = apply(LimitNumber::TriggerPercent, " 100 ").unwrap();
        assert_eq!(saved.summarization.trigger_percent, 100);
        assert_eq!(
            apply(LimitNumber::TriggerPercent, "1")
                .unwrap()
                .summarization
                .trigger_percent,
            1
        );
        for (number, text) in [
            (LimitNumber::TriggerPercent, "0"),
            (LimitNumber::TriggerPercent, "101"),
            (LimitNumber::TriggerPercent, "256"),
            (LimitNumber::KeptMessages, "0"),
            (LimitNumber::ContextSize, "-4"),
            (LimitNumber::PerFileBytes, "0"),
            (LimitNumber::PerMessageBytes, "1.5"),
            (LimitNumber::PerMessageBytes, ""),
        ] {
            let refused = apply(number, text).unwrap_err().to_string();
            assert!(refused.contains(number.field()), "{text:?}: {refused}");
        }
    }

    #[test]
    fn a_hand_edited_consecutive_replies_cap_shows_as_the_cap_in_effect() {
        let mut config = Config::default();
        for (stored, shown) in [(0, 1), (12, 12), (99, 50)] {
            config.group_chat.max_consecutive_turns = stored;
            assert_eq!(
                LimitNumber::MaxConsecutiveReplies.value(&config),
                shown,
                "{stored}"
            );
        }
    }

    #[test]
    fn a_retention_number_that_is_not_a_whole_number_is_refused_with_its_key() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        for text in ["seven", "-1", "2.5", ""] {
            let refused = write_settings(
                &adamantine_config::config_path(),
                &Environment::default(),
                &CliOverrides::default(),
                &[SettingChange::Retention(
                    RetentionNumber::KeepWeeklyDays,
                    text.to_owned(),
                )],
            )
            .unwrap_err()
            .to_string();

            assert!(refused.contains("backup.keep_weekly_days"), "{refused}");
        }
        assert_eq!(
            adamantine_config::load().unwrap().backup.keep_weekly_days,
            90
        );
    }

    #[test]
    fn an_empty_url_goes_back_to_the_default() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        write_settings(
            &adamantine_config::config_path(),
            &Environment::default(),
            &CliOverrides::default(),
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
            &CliOverrides::default(),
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
    fn a_saved_secret_is_reported_only_when_the_file_holds_one() {
        let with = |auth: Auth| {
            let cfg = Config {
                auth,
                ..Config::default()
            };
            effective_settings(&cfg, &Environment::default(), &CliOverrides::default())
                .holds_saved_secret()
        };

        assert!(with(Auth::Bearer {
            token: "t".to_owned()
        }));
        assert!(with(Auth::Basic {
            username: String::new(),
            password: "p".to_owned()
        }));
        assert!(!with(Auth::Bearer {
            token: String::new()
        }));
        assert!(!with(Auth::Basic {
            username: "ann".to_owned(),
            password: String::new()
        }));
        assert!(!with(Auth::None));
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
                &CliOverrides::default(),
                &[SettingChange::HeaderName(name.to_owned())],
            )
        };

        let error = write("bad name").unwrap_err();

        assert!(
            matches!(
                &error,
                SettingsWriteError::Invalid {
                    field: "auth.header_name",
                    ..
                }
            ),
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
        let settings = effective_settings(&Config::default(), &env, &CliOverrides::default());

        assert_eq!(
            settings.connection().build_client().base_url(),
            "http://env.test/v1"
        );
    }
}
