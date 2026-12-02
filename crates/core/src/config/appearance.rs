//! Desktop appearance settings: the light/dark theme mode and the theme shown in each mode.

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

/// The names of the built-in themes, as their bundled theme files spell them.
const BUILT_IN_LIGHT_THEME: &str = "Light";
const BUILT_IN_DARK_THEME: &str = "Dark";

/// Appearance settings, nested under `[appearance]` in config.toml.
///
/// Defaults: `theme_mode` is `"system"`, `light_theme` is `"Light"` and `dark_theme` is `"Dark"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme_mode: ThemeMode,
    /// The name of the theme shown in light mode, matched case-insensitively.
    pub light_theme: String,
    /// The name of the theme shown in dark mode, matched case-insensitively.
    pub dark_theme: String,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::default(),
            light_theme: BUILT_IN_LIGHT_THEME.to_owned(),
            dark_theme: BUILT_IN_DARK_THEME.to_owned(),
        }
    }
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
                toml::to_string(&parsed).unwrap().lines().next(),
                Some(format!("theme_mode = \"{name}\"").as_str())
            );
        }
    }

    #[test]
    fn unknown_theme_mode_is_rejected() {
        let error = toml::from_str::<AppearanceConfig>("theme_mode = \"solarized\"").unwrap_err();
        assert!(error.message().contains("solarized"), "{error}");
    }
}
