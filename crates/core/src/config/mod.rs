//! Application configuration types: [`Config`], authentication, section defaults, desktop
//! appearance and window settings, and CLI flag overrides that shadow config fields.

mod appearance;
mod auth;
mod composer;
mod messages;
mod overrides;
mod sections;
mod server_template_match;
mod unlock;
mod window;

pub use appearance::{
    AppearanceConfig, ChatWidth, CustomThemeName, RESERVED_THEME_NAMES, ThemeChoice,
    ThemeChoiceError,
};
pub use auth::{Auth, AuthKind, AuthOverrides, resolve_auth};
pub use composer::ComposerConfig;
pub use messages::MessagesConfig;
pub use overrides::CliOverrides;
pub use sections::{
    BackupConfig, FilesConfig, GroupChatConfig, MAX_SUMMARIZATION_CONTEXT_SIZE, SummarizationConfig,
};
pub use server_template_match::ServerTemplateMatch;
pub use unlock::UnlockConfig;
pub use window::WindowConfig;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::identity::migrated_id;
use crate::persona::{PERSONA_KIND, PersonaId};
use crate::sampling::SamplingOverrides;

/// Top-level application configuration, serialized as `config.toml` in the data directory.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    pub api_url: Option<String>,
    /// The UUID of the context preset for new sessions; unset means Default. Like the other two
    /// preset choices, it holds a name only until the config rewrite after the preset import has
    /// succeeded. As a fallback for a rewrite that failed, resolving a choice at run time still
    /// accepts a name in any case, and the legacy aliases, until the rewrite succeeds.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub template_preset: Option<String>,
    /// The UUID of the instruct preset; unset means Mistral V3-Tekken.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub instruct_preset: Option<String>,
    /// The UUID of the reasoning preset; unset means Off.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reasoning_preset: Option<String>,
    #[serde(default, skip_serializing_if = "ServerTemplateMatch::is_default")]
    pub server_template_match: ServerTemplateMatch,
    /// Legacy sampling settings awaiting import into the database. Until a writer imports them,
    /// they also apply to runs that cannot read the Default sampling preset.
    #[serde(default, skip_serializing_if = "SamplingOverrides::is_empty")]
    pub sampling: SamplingOverrides,
    /// The UUIDs of the global World books, which apply to every session. A 3.x name stays here
    /// only until the config rewrite after the World book migration succeeds; each entry is
    /// resolved among the stored books by [`crate::worldinfo::configured_worldbook_id`].
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub worldbooks: Vec<String>,
    /// The 3.x `[[regex]]` table, read only by the migration that imports it into the database
    /// and by the config rewrite after it, which removes it. Never written.
    #[serde(default, skip_serializing)]
    pub regex: Vec<crate::regex_rules::RegexRule>,
    #[serde(default)]
    pub tls_skip_verify: bool,
    /// The persona new sessions start with. A 4.0 slug stays here only until the config rewrite
    /// after the Persona migration succeeds; until then it reads as the UUID that migration gave
    /// the persona, so it resolves as the rewritten UUID will.
    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        deserialize_with = "persona_reference"
    )]
    pub default_persona: Option<PersonaId>,
    /// The 3.x `[macros]` table, name to template, read only by the migration that imports it
    /// into the database and by the config rewrite after it, which removes it. Never written.
    #[serde(default, skip_serializing)]
    pub macros: HashMap<String, String>,
    #[serde(default)]
    pub backup: BackupConfig,
    #[serde(default)]
    pub summarization: SummarizationConfig,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub files: FilesConfig,
    #[serde(default)]
    pub group_chat: GroupChatConfig,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub window: WindowConfig,
    #[serde(default, skip_serializing_if = "UnlockConfig::is_default")]
    pub unlock: UnlockConfig,
    #[serde(default, skip_serializing_if = "ComposerConfig::is_default")]
    pub composer: ComposerConfig,
    #[serde(default, skip_serializing_if = "MessagesConfig::is_default")]
    pub messages: MessagesConfig,
}

/// Reads a configured persona: its UUID, or a 4.0 slug as the UUID the Persona migration derives
/// from it (ADR-0018).
fn persona_reference<'de, D>(deserializer: D) -> Result<Option<PersonaId>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let stored = Option::<String>::deserialize(deserializer)?;
    Ok(stored.map(|stored| {
        PersonaId::from_uuid(
            uuid::Uuid::parse_str(&stored).unwrap_or_else(|_| migrated_id(PERSONA_KIND, &stored)),
        )
    }))
}

const DEFAULT_API_URL: &str = "http://localhost:5001/v1";

impl Config {
    pub fn api_url(&self) -> &str {
        self.api_url.as_deref().unwrap_or(DEFAULT_API_URL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_persona_reads_as_its_uuid_and_a_4_0_slug_as_the_uuid_its_migration_gives() {
        let read = |value: &str| {
            toml::from_str::<Config>(&format!("default_persona = {value:?}"))
                .unwrap()
                .default_persona
                .map(|id| id.to_string())
        };

        assert_eq!(
            read("9b5f2a8e-0f40-4b4e-9e57-1f1d2a3c4b5d").as_deref(),
            Some("9b5f2a8e-0f40-4b4e-9e57-1f1d2a3c4b5d")
        );
        // UUIDv5 of the application namespace and "persona:charles".
        assert_eq!(
            read("charles").as_deref(),
            Some("86e96f1f-b3a5-516e-a143-a804a939a200")
        );
    }

    #[test]
    fn api_url_defaults_when_empty() {
        let cfg = Config::default();
        assert_eq!(cfg.api_url(), "http://localhost:5001/v1");
    }

    #[test]
    fn api_url_returns_custom_when_set() {
        let cfg = Config {
            api_url: Some("http://example.com/v1".to_string()),
            ..Config::default()
        };
        assert_eq!(cfg.api_url(), "http://example.com/v1");
    }
}
