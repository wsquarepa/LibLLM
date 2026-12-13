//! The settings typed as text, each with its input.

use adamantine_app::settings::{Connection, Environment, EnvironmentSetting, SettingChange};
use adamantine_core::config::{Auth, AuthKind};
use gpui::{Context, Window};

use crate::form::CommitInput;

/// A text setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ApiUrl,
    BasicUsername,
    BasicPassword,
    BearerToken,
    HeaderName,
    HeaderValue,
    QueryName,
    QueryValue,
}

impl Field {
    /// The authentication fields, in display order.
    pub const AUTH: [Field; 7] = [
        Field::BasicUsername,
        Field::BasicPassword,
        Field::BearerToken,
        Field::HeaderName,
        Field::HeaderValue,
        Field::QueryName,
        Field::QueryValue,
    ];

    pub(super) const ALL: [Field; 8] = [
        Field::ApiUrl,
        Field::BasicUsername,
        Field::BasicPassword,
        Field::BearerToken,
        Field::HeaderName,
        Field::HeaderValue,
        Field::QueryName,
        Field::QueryValue,
    ];

    pub fn selector(self) -> &'static str {
        match self {
            Field::ApiUrl => "settings-api-url",
            Field::BasicUsername => "settings-basic-username",
            Field::BasicPassword => "settings-basic-password",
            Field::BearerToken => "settings-bearer-token",
            Field::HeaderName => "settings-header-name",
            Field::HeaderValue => "settings-header-value",
            Field::QueryName => "settings-query-name",
            Field::QueryValue => "settings-query-value",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Field::ApiUrl => "API URL",
            Field::BasicUsername => "Username",
            Field::BasicPassword => "Password",
            Field::BearerToken => "Token",
            Field::HeaderName => "Header name",
            Field::HeaderValue => "Header value",
            Field::QueryName => "Parameter name",
            Field::QueryValue => "Parameter value",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Field::ApiUrl => "Where to reach your llama.cpp server",
            Field::BasicUsername => "The name to sign in with",
            Field::BasicPassword => "The password for that name",
            Field::BearerToken => "The token sent with each request",
            Field::HeaderName => "The header added to each request",
            Field::HeaderValue => "What that header contains",
            Field::QueryName => "The parameter added to each address",
            Field::QueryValue => "What that parameter contains",
        }
    }

    fn is_secret(self) -> bool {
        matches!(
            self,
            Field::BasicPassword | Field::BearerToken | Field::HeaderValue | Field::QueryValue
        )
    }

    /// What `connection` holds, or an empty text for a field of another authentication mode.
    pub(super) fn value(self, connection: &Connection) -> &str {
        match (self, &connection.auth) {
            (Field::ApiUrl, _) => &connection.api_url,
            (Field::BasicUsername, Auth::Basic { username, .. }) => username,
            (Field::BasicPassword, Auth::Basic { password, .. }) => password,
            (Field::BearerToken, Auth::Bearer { token }) => token,
            (Field::HeaderName, Auth::Header { name, .. }) => name,
            (Field::HeaderValue, Auth::Header { value, .. }) => value,
            (Field::QueryName, Auth::Query { name, .. }) => name,
            (Field::QueryValue, Auth::Query { value, .. }) => value,
            _ => "",
        }
    }

    /// The variable of `environment` that sets this field, which then cannot be edited.
    pub(super) fn set_by(self, environment: &Environment) -> Option<&'static str> {
        environment.variable_for(match self {
            Field::ApiUrl => EnvironmentSetting::ApiUrl,
            Field::BasicPassword => EnvironmentSetting::BasicPassword,
            Field::BearerToken => EnvironmentSetting::BearerToken,
            Field::HeaderValue => EnvironmentSetting::HeaderValue,
            Field::QueryValue => EnvironmentSetting::QueryValue,
            Field::BasicUsername | Field::HeaderName | Field::QueryName => return None,
        })
    }

    pub(super) fn change(self, text: String) -> SettingChange {
        match self {
            Field::ApiUrl => SettingChange::ApiUrl(text),
            Field::BasicUsername => SettingChange::BasicUsername(text),
            Field::BasicPassword => SettingChange::BasicPassword(text),
            Field::BearerToken => SettingChange::BearerToken(text),
            Field::HeaderName => SettingChange::HeaderName(text),
            Field::HeaderValue => SettingChange::HeaderValue(text),
            Field::QueryName => SettingChange::QueryName(text),
            Field::QueryValue => SettingChange::QueryValue(text),
        }
    }

    pub(super) fn belongs_to(self, kind: AuthKind) -> bool {
        matches!(
            (kind, self),
            (AuthKind::Basic, Field::BasicUsername | Field::BasicPassword)
                | (AuthKind::Bearer, Field::BearerToken)
                | (AuthKind::Header, Field::HeaderName | Field::HeaderValue)
                | (AuthKind::Query, Field::QueryName | Field::QueryValue)
        )
    }
}

/// What a field currently shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldView {
    pub value: String,
    /// Why the field cannot be edited, such as "Set by ADAMANTINE_API_URL".
    pub locked_by: Option<String>,
}

pub(super) struct Inputs([CommitInput; Field::ALL.len()]);

impl Inputs {
    /// An input per field, each reporting what is committed to it to `on_commit`.
    pub(super) fn new<V: 'static>(
        window: &mut Window,
        cx: &mut Context<V>,
        on_commit: fn(&mut V, Field, String, &mut Context<V>),
    ) -> Self {
        Self(Field::ALL.map(|field| {
            CommitInput::new(field.is_secret(), window, cx, move |view, text, _, cx| {
                on_commit(view, field, text, cx);
            })
        }))
    }

    pub(super) fn get(&self, field: Field) -> &CommitInput {
        // `Field::ALL` lists the variants in declaration order.
        &self.0[field as usize]
    }
}
