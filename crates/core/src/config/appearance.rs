//! Desktop appearance settings: the light/dark theme mode.

use serde::{Deserialize, Serialize};

/// Which light/dark theme the desktop app shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Follow the operating system's light/dark preference, including live changes.
    #[default]
    System,
    Light,
    Dark,
}

/// Appearance settings, nested under `[appearance]` in config.toml.
///
/// Defaults: `theme_mode` is `"system"`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme_mode: ThemeMode,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_mode_defaults_to_system_when_the_table_is_empty() {
        let parsed: AppearanceConfig = toml::from_str("").unwrap();
        assert_eq!(parsed.theme_mode, ThemeMode::System);
    }

    #[test]
    fn theme_mode_parses_each_lowercase_name() {
        for (name, expected) in [
            ("system", ThemeMode::System),
            ("light", ThemeMode::Light),
            ("dark", ThemeMode::Dark),
        ] {
            let parsed: AppearanceConfig =
                toml::from_str(&format!("theme_mode = \"{name}\"")).unwrap();
            assert_eq!(parsed.theme_mode, expected);
            assert_eq!(
                toml::to_string(&parsed).unwrap().trim(),
                format!("theme_mode = \"{name}\"")
            );
        }
    }

    #[test]
    fn unknown_theme_mode_is_rejected() {
        let error = toml::from_str::<AppearanceConfig>("theme_mode = \"solarized\"").unwrap_err();
        assert!(error.message().contains("solarized"), "{error}");
    }
}
