//! How far the desktop app acts on its own when the server's chat template matches an instruct
//! preset other than the one in use.

use serde::{Deserialize, Serialize};

/// The `server_template_match` key of config.toml: `"ask"` (the default when absent),
/// `"always"` or `"never"`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerTemplateMatch {
    /// Offer every match in a docked banner.
    #[default]
    Ask,
    /// Switch to a confident match on its own; ask about a best guess or no match.
    Always,
    /// Never ask the server for its chat template.
    Never,
}

impl ServerTemplateMatch {
    pub const ALL: [Self; 3] = [Self::Ask, Self::Always, Self::Never];

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn an_absent_key_asks() {
        let config = toml::from_str::<Config>("").unwrap();
        assert_eq!(config.server_template_match, ServerTemplateMatch::Ask);
    }

    #[test]
    fn each_value_round_trips_and_the_default_is_not_written() {
        for (text, expected) in [
            ("ask", ServerTemplateMatch::Ask),
            ("always", ServerTemplateMatch::Always),
            ("never", ServerTemplateMatch::Never),
        ] {
            let line = format!("server_template_match = \"{text}\"");
            let config = toml::from_str::<Config>(&line).unwrap();
            assert_eq!(config.server_template_match, expected);
            let written = toml::to_string(&config).unwrap();
            assert_eq!(
                written.contains(&line),
                expected != ServerTemplateMatch::Ask,
                "{written}"
            );
        }
    }

    #[test]
    fn an_unknown_value_is_refused() {
        let error = toml::from_str::<Config>("server_template_match = \"sometimes\"")
            .map(drop)
            .unwrap_err();
        assert!(error.message().contains("sometimes"), "{error}");
    }
}
