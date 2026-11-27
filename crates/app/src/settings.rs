//! Effective connection settings and the inspector’s sampling settings, with their sources.
//!
//! A setting's value can come from `config.toml`, from an environment variable or from a
//! command-line flag, in that order of increasing precedence. [`effective_settings`] resolves
//! them with the same rules as the CLI (it builds on [`EffectiveConnectionConfig`]) and keeps
//! each value's [`Source`], so a view can show a forced value read-only and say why.
//! [`write_settings`] edits only the file, and refuses a value that something else overrides.

use adamantine_config::ConfigError;
use adamantine_core::config::{Auth, AuthKind, AuthOverrides, CliOverrides, Config, resolve_auth};
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingOverrides, SamplingParams};
use adamantine_protocol::client::validate_header_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use thiserror::Error;
use uuid::Uuid;

use crate::config::EffectiveConnectionConfig;
use crate::presets::PresetKind;
use crate::sampling_presets;

pub const API_URL_ENV: &str = "ADAMANTINE_API_URL";
pub const AUTH_BASIC_PASSWORD_ENV: &str = "ADAMANTINE_AUTH_BASIC_PASSWORD";
pub const AUTH_BEARER_TOKEN_ENV: &str = "ADAMANTINE_AUTH_BEARER_TOKEN";
pub const AUTH_HEADER_VALUE_ENV: &str = "ADAMANTINE_AUTH_HEADER_VALUE";
pub const AUTH_QUERY_VALUE_ENV: &str = "ADAMANTINE_AUTH_QUERY_VALUE";

const TEMPERATURE_RANGE: (f64, f64) = (0.0, 2.0);
const TOP_K_RANGE: (i64, i64) = (1, 100);
const PROBABILITY_RANGE: (f64, f64) = (0.0, 1.0);
const REPEAT_LAST_N_RANGE: (i64, i64) = (-1, 32767);
const REPEAT_PENALTY_RANGE: (f64, f64) = (0.0, 2.0);
const MAX_TOKENS_RANGE: (i64, i64) = (-1, 32767);

/// The environment variables that shadow settings, read once so the caller decides where they
/// come from (the process, or a test's own values).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Environment {
    api_url: Option<String>,
    basic_password: Option<String>,
    bearer_token: Option<String>,
    header_value: Option<String>,
    query_value: Option<String>,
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
        }
    }

    pub fn from_process() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }
}

/// Where a setting's current value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    File,
    Preset,
    Environment(&'static str),
    CommandLine(&'static str),
}

impl Source {
    /// Why the value cannot be edited, or `None` when it is editable.
    pub fn describe(&self) -> Option<String> {
        match self {
            Source::File | Source::Preset => None,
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

#[derive(Clone, Debug, PartialEq)]
pub struct SamplingSettings {
    pub temperature: Sourced<f64>,
    pub top_k: Sourced<i64>,
    pub top_p: Sourced<f64>,
    pub min_p: Sourced<f64>,
    pub repeat_last_n: Sourced<i64>,
    pub repeat_penalty: Sourced<f64>,
    pub max_tokens: Sourced<i64>,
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

fn saved_secret(auth: &Auth) -> String {
    match auth {
        Auth::None => String::new(),
        Auth::Basic { password, .. } => password.clone(),
        Auth::Bearer { token } => token.clone(),
        Auth::Header { value, .. } | Auth::Query { value, .. } => value.clone(),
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

/// Loads the built-in Default preset for the inspector. Returns a database error if Default
/// cannot be read.
pub fn load_default_sampling(
    db: &Database,
    flags: &SamplingOverrides,
) -> Result<SamplingSettings, DbError> {
    Ok(sampling_settings(
        sampling_presets::get(db, DEFAULT_SAMPLING_PRESET_ID)?.params,
        flags,
    ))
}

fn sampling_settings(saved: SamplingParams, flags: &SamplingOverrides) -> SamplingSettings {
    let params = saved.with_overrides(flags);
    let source = |overridden, flag| {
        if overridden {
            Source::CommandLine(flag)
        } else {
            Source::Preset
        }
    };
    SamplingSettings {
        temperature: sourced(
            params.temperature,
            source(flags.temperature.is_some(), "--temperature"),
        ),
        top_k: sourced(params.top_k, source(flags.top_k.is_some(), "--top-k")),
        top_p: sourced(params.top_p, source(flags.top_p.is_some(), "--top-p")),
        min_p: sourced(params.min_p, source(flags.min_p.is_some(), "--min-p")),
        repeat_last_n: sourced(
            params.repeat_last_n,
            source(flags.repeat_last_n.is_some(), "--repeat-last-n"),
        ),
        repeat_penalty: sourced(
            params.repeat_penalty,
            source(flags.repeat_penalty.is_some(), "--repeat-penalty"),
        ),
        max_tokens: sourced(
            params.max_tokens,
            source(flags.max_tokens.is_some(), "--max-tokens"),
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
        saved_secret: !saved_secret(&file.auth).is_empty(),
    }
}

/// Loads `config.toml` and resolves the settings from it.
pub fn load_effective_settings(
    env: &Environment,
    cli: &CliOverrides,
) -> Result<EffectiveSettings, ConfigError> {
    Ok(effective_settings(&adamantine_config::load()?, env, cli))
}

/// One edit to a file-backed setting. A change to an auth field applies to the auth mode the file
/// is in; switch the mode first with [`SettingChange::AuthKind`], which starts the new mode with
/// empty fields.
#[derive(Clone, Debug, PartialEq)]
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
    /// The preset of a kind that sessions use, stored by identity. Nothing outside the file sets
    /// it, so it is never refused as overridden.
    DefaultPreset(PresetKind, Uuid),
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
            Self::DefaultPreset(kind, _) => kind.setting(),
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
            Self::SendWithEnter(_) | Self::DefaultPreset(..) => Source::File,
        }
    }
}

/// An edit to a sampling parameter in the inspector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SamplingChange {
    Temperature(f64),
    TopK(i64),
    TopP(f64),
    MinP(f64),
    RepeatLastN(i64),
    RepeatPenalty(f64),
    MaxTokens(i64),
}

impl SamplingChange {
    fn field(self) -> &'static str {
        match self {
            Self::Temperature(_) => "sampling.temperature",
            Self::TopK(_) => "sampling.top_k",
            Self::TopP(_) => "sampling.top_p",
            Self::MinP(_) => "sampling.min_p",
            Self::RepeatLastN(_) => "sampling.repeat_last_n",
            Self::RepeatPenalty(_) => "sampling.repeat_penalty",
            Self::MaxTokens(_) => "sampling.max_tokens",
        }
    }

    fn current_source(self, settings: &SamplingSettings) -> Source {
        match self {
            Self::Temperature(_) => settings.temperature.source,
            Self::TopK(_) => settings.top_k.source,
            Self::TopP(_) => settings.top_p.source,
            Self::MinP(_) => settings.min_p.source,
            Self::RepeatLastN(_) => settings.repeat_last_n.source,
            Self::RepeatPenalty(_) => settings.repeat_penalty.source,
            Self::MaxTokens(_) => settings.max_tokens.source,
        }
    }

    fn apply(self, mut params: SamplingParams) -> Result<SamplingParams, SettingsWriteError> {
        let field = self.field();
        match self {
            Self::Temperature(v) => {
                params.temperature = check_range(field, v, TEMPERATURE_RANGE)?;
            }
            Self::TopK(v) => params.top_k = check_range(field, v, TOP_K_RANGE)?,
            Self::TopP(v) => {
                params.top_p = check_range(field, v, PROBABILITY_RANGE)?;
            }
            Self::MinP(v) => {
                params.min_p = check_range(field, v, PROBABILITY_RANGE)?;
            }
            Self::RepeatLastN(v) => {
                params.repeat_last_n = check_range(field, v, REPEAT_LAST_N_RANGE)?;
            }
            Self::RepeatPenalty(v) => {
                params.repeat_penalty = check_range(field, v, REPEAT_PENALTY_RANGE)?;
            }
            Self::MaxTokens(v) => {
                params.max_tokens = check_range(field, v, MAX_TOKENS_RANGE)?;
            }
        }
        Ok(params)
    }
}

/// Changes one parameter of Default without persisting any per-run overrides. Returns an error
/// if the parameter is overridden, is out of range, or the database cannot be read or updated.
pub fn write_default_sampling(
    db: &Database,
    flags: &SamplingOverrides,
    change: SamplingChange,
) -> Result<(), SettingsWriteError> {
    let saved = sampling_presets::get(db, DEFAULT_SAMPLING_PRESET_ID)?.params;
    let origin = change.current_source(&sampling_settings(saved.clone(), flags));
    if origin != Source::Preset {
        return Err(SettingsWriteError::Overridden {
            field: change.field(),
            origin,
        });
    }
    let updated = change.apply(saved)?;
    Ok(sampling_presets::update(
        db,
        DEFAULT_SAMPLING_PRESET_ID,
        &updated,
    )?)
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
    #[error(transparent)]
    Storage(#[from] DbError),
}

fn check_range<T: PartialOrd + std::fmt::Display + Copy>(
    field: &'static str,
    value: T,
    (min, max): (T, T),
) -> Result<T, SettingsWriteError> {
    // NaN fails both comparisons, so it is refused too.
    if value >= min && value <= max {
        Ok(value)
    } else {
        Err(SettingsWriteError::Invalid {
            field,
            reason: format!("{value} is outside {min} to {max}"),
        })
    }
}

fn checked_api_url(raw: &str) -> Result<Option<String>, SettingsWriteError> {
    let url = raw.trim();
    if url.is_empty() {
        return Ok(None);
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(Some(url.to_owned()))
    } else {
        Err(SettingsWriteError::Invalid {
            field: "api_url",
            reason: format!("{url:?} must start with http:// or https://"),
        })
    }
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
                    reason: error.to_string(),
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
        SettingChange::ApiUrl(url) => cfg.api_url = checked_api_url(&url)?,
        SettingChange::TlsSkipVerify(skip) => cfg.tls_skip_verify = skip,
        SettingChange::AuthKind(kind) => {
            let switched = AuthOverrides {
                auth_type: Some(kind),
                ..AuthOverrides::default()
            };
            cfg.auth = resolve_auth(cfg, &switched);
        }
        SettingChange::SendWithEnter(send) => cfg.composer.send_with_enter = send,
        SettingChange::DefaultPreset(kind, id) => {
            let choice = Some(id.to_string());
            match kind {
                PresetKind::Instruct => cfg.instruct_preset = choice,
                PresetKind::Context => cfg.template_preset = choice,
                PresetKind::Reasoning => cfg.reasoning_preset = choice,
            }
        }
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

/// Loads `config.toml`, applies `changes` and saves it atomically. Nothing is written when the
/// file does not parse (saving would replace the user's file with defaults), when a change
/// targets an overridden value, or when a value is invalid.
pub fn write_settings(
    env: &Environment,
    cli: &CliOverrides,
    changes: &[SettingChange],
) -> Result<(), SettingsWriteError> {
    let file = adamantine_config::load()?;
    let settings = effective_settings(&file, env, cli);
    let updated = apply_changes(file, &settings, changes)?;
    adamantine_config::save(&updated)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use adamantine_core::config::{Auth, AuthKind, CliOverrides, Config};
    use adamantine_core::sampling::SamplingOverrides;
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
        cfg.default_persona = Some("me".to_owned());
        adamantine_config::save(&cfg).unwrap();

        write_settings(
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
        assert_eq!(saved.default_persona.as_deref(), Some("me"));
    }

    #[test]
    fn changing_the_auth_mode_starts_the_new_mode_with_empty_fields() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        write_settings(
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
    fn the_send_switch_and_the_default_presets_are_saved_beside_any_override() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();
        let env = environment(&[("ADAMANTINE_API_URL", "http://env.test/v1")]);
        let instruct = Uuid::new_v4();
        let context = Uuid::new_v4();
        let reasoning = Uuid::new_v4();

        write_settings(
            &env,
            &CliOverrides::default(),
            &[
                SettingChange::SendWithEnter(false),
                SettingChange::DefaultPreset(PresetKind::Instruct, instruct),
                SettingChange::DefaultPreset(PresetKind::Context, context),
                SettingChange::DefaultPreset(PresetKind::Reasoning, reasoning),
            ],
        )
        .unwrap();

        let saved = adamantine_config::load().unwrap();
        assert!(!saved.composer.send_with_enter);
        assert_eq!(saved.instruct_preset, Some(instruct.to_string()));
        assert_eq!(saved.template_preset, Some(context.to_string()));
        assert_eq!(saved.reasoning_preset, Some(reasoning.to_string()));
        assert_eq!(saved.api_url.as_deref(), Some("http://file.test/v1"));
    }

    #[test]
    fn a_sampling_value_forced_by_a_flag_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        let flags = SamplingOverrides {
            top_p: Some(0.5),
            ..SamplingOverrides::default()
        };

        let settings = load_default_sampling(&db, &flags).unwrap();
        assert_eq!(settings.top_p.value, 0.5);
        assert_eq!(settings.top_p.source, Source::CommandLine("--top-p"));
        assert_eq!(settings.top_k.source, Source::Preset);

        let error = write_default_sampling(&db, &flags, SamplingChange::TopP(0.9)).unwrap_err();
        assert!(matches!(
            error,
            SettingsWriteError::Overridden {
                field: "sampling.top_p",
                origin: Source::CommandLine("--top-p")
            }
        ));
        write_default_sampling(&db, &flags, SamplingChange::TopK(30)).unwrap();
        let saved = sampling_presets::get(&db, DEFAULT_SAMPLING_PRESET_ID)
            .unwrap()
            .params;
        assert_eq!(saved.top_p, 0.95);
        assert_eq!(saved.top_k, 30);
    }

    #[test]
    fn invalid_values_are_refused_with_the_field_named() {
        let _dir = isolated_data_dir();
        let write = |change| {
            write_settings(&Environment::default(), &CliOverrides::default(), &[change])
                .unwrap_err()
                .to_string()
        };

        assert!(write(SettingChange::ApiUrl("localhost:5001".to_owned())).contains("api_url"));
        assert!(!adamantine_config::config_path().exists());
    }

    #[test]
    fn invalid_sampling_values_are_refused_with_the_field_named() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        for (change, field) in [
            (SamplingChange::Temperature(5.0), "sampling.temperature"),
            (SamplingChange::TopP(f64::NAN), "sampling.top_p"),
            (SamplingChange::TopK(0), "sampling.top_k"),
        ] {
            assert!(matches!(
                write_default_sampling(&db, &SamplingOverrides::default(), change),
                Err(SettingsWriteError::Invalid { field: invalid, .. }) if invalid == field,
            ));
        }
        assert_eq!(
            sampling_presets::get(&db, DEFAULT_SAMPLING_PRESET_ID)
                .unwrap()
                .params,
            SamplingParams::default(),
        );
    }

    #[test]
    fn an_empty_url_goes_back_to_the_default() {
        let _dir = isolated_data_dir();
        adamantine_config::save(&bearer_config()).unwrap();

        write_settings(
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
