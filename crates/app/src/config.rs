//! The connection settings in effect, from the config file and the command line.

use adamantine_protocol::client::ApiClient;

#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveConnectionConfig {
    api_url: String,
    tls_skip_verify: bool,
    auth: adamantine_core::config::Auth,
}

impl EffectiveConnectionConfig {
    pub fn from_config(
        cfg: &adamantine_core::config::Config,
        cli_overrides: &adamantine_core::config::CliOverrides,
    ) -> Self {
        Self {
            api_url: cli_overrides
                .api_url
                .as_deref()
                .unwrap_or(cfg.api_url())
                .to_owned(),
            tls_skip_verify: cli_overrides.tls_skip_verify || cfg.tls_skip_verify,
            auth: adamantine_core::config::resolve_auth(cfg, &cli_overrides.auth_overrides()),
        }
    }

    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    pub fn tls_skip_verify(&self) -> bool {
        self.tls_skip_verify
    }

    pub fn auth(&self) -> &adamantine_core::config::Auth {
        &self.auth
    }

    pub fn build_client(&self) -> ApiClient {
        ApiClient::new(&self.api_url, self.tls_skip_verify, self.auth.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::config::{CliOverrides, Config};

    #[test]
    fn effective_connection_config_resolves_auth_overrides() {
        let cfg = Config {
            api_url: Some("http://config.example/v1".to_owned()),
            auth: adamantine_core::config::Auth::Bearer {
                token: "config-token".to_owned(),
            },
            ..Config::default()
        };
        let cli_overrides = CliOverrides {
            api_url: None,
            template: None,
            tls_skip_verify: false,
            sampling: adamantine_core::sampling::SamplingOverrides::default(),
            system_prompt: None,
            persona: None,
            characters: vec![],
            chat_mode: None,
            scenario: None,
            talkativeness: std::collections::HashMap::new(),
            author_note: None,
            author_note_depth: None,
            author_note_at_top: None,
            no_summarize: false,
            auth_type: Some(adamantine_core::config::AuthKind::Header),
            auth_basic_username: None,
            auth_basic_password: None,
            auth_bearer_token: None,
            auth_header_name: Some("X-Test-Auth".to_owned()),
            auth_header_value: Some("override-value".to_owned()),
            auth_query_name: None,
            auth_query_value: None,
        };

        let connection = EffectiveConnectionConfig::from_config(&cfg, &cli_overrides);

        assert_eq!(connection.api_url, "http://config.example/v1");
        assert_eq!(
            connection.auth,
            adamantine_core::config::Auth::Header {
                name: "X-Test-Auth".to_owned(),
                value: "override-value".to_owned(),
            }
        );
    }
}
