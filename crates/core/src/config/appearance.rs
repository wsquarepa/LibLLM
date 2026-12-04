//! Desktop appearance settings: which theme the window shows.

use serde::{Deserialize, Serialize};

/// The names no custom theme may take, because a `theme` setting spelled with one means the
/// keyword of that name: [`ThemeChoice::Default`], [`ThemeChoice::Light`] or
/// [`ThemeChoice::Dark`]. The built-in themes are called Light and Dark.
pub const RESERVED_THEME_NAMES: [&str; 3] = ["Default", "Light", "Dark"];

const DEFAULT_KEYWORD: &str = "default";
const LIGHT_KEYWORD: &str = "light";
const DARK_KEYWORD: &str = "dark";

/// Why a string is no [`ThemeChoice`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ThemeChoiceError {
    #[error(
        "a theme name cannot be empty; use \"default\", \"light\", \"dark\" or a custom theme's name"
    )]
    Empty,
}

/// The name of a custom theme. Never empty, and never a [`RESERVED_THEME_NAMES`] entry in any
/// letter case, so the setting that holds it reads back as the same choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomThemeName(String);

impl CustomThemeName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The theme the desktop app shows.
///
/// In config.toml it is one string: `"default"`, `"light"`, `"dark"`, or the name of a custom
/// theme. A string that matches a keyword without regard to case is the keyword, which is why no
/// custom theme may be called Default, Light or Dark.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ThemeChoice {
    /// The built-in Light or Dark, following the operating system's light/dark preference,
    /// including live changes.
    #[default]
    Default,
    /// The built-in Light, always.
    Light,
    /// The built-in Dark, always.
    Dark,
    /// The custom theme with this name, always. Its declared mode decides whether the window
    /// renders light or dark.
    Custom(CustomThemeName),
}

impl ThemeChoice {
    /// The name of the custom theme chosen, if one is.
    pub fn custom_name(&self) -> Option<&str> {
        match self {
            Self::Custom(name) => Some(name.as_str()),
            Self::Default | Self::Light | Self::Dark => None,
        }
    }
}

impl TryFrom<String> for ThemeChoice {
    type Error = ThemeChoiceError;

    /// Reads a `theme` setting. Errors with [`ThemeChoiceError::Empty`] on an empty string.
    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.is_empty() {
            return Err(ThemeChoiceError::Empty);
        }
        Ok(match text.to_lowercase().as_str() {
            DEFAULT_KEYWORD => Self::Default,
            LIGHT_KEYWORD => Self::Light,
            DARK_KEYWORD => Self::Dark,
            _ => Self::Custom(CustomThemeName(text)),
        })
    }
}

impl From<ThemeChoice> for String {
    fn from(choice: ThemeChoice) -> Self {
        match choice {
            ThemeChoice::Default => DEFAULT_KEYWORD.to_owned(),
            ThemeChoice::Light => LIGHT_KEYWORD.to_owned(),
            ThemeChoice::Dark => DARK_KEYWORD.to_owned(),
            ThemeChoice::Custom(name) => name.0,
        }
    }
}

/// How wide the message column and the composer are, as a share of the chat pane's width.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatWidth {
    /// 40% of the chat pane.
    Thin,
    /// 60% of the chat pane.
    #[default]
    Medium,
    /// 80% of the chat pane.
    Wide,
}

impl ChatWidth {
    pub const ALL: [Self; 3] = [Self::Thin, Self::Medium, Self::Wide];

    /// The share of the chat pane's width the column takes, in percent.
    pub const fn percent(self) -> u8 {
        match self {
            Self::Thin => 40,
            Self::Medium => 60,
            Self::Wide => 80,
        }
    }
}

/// Appearance settings, nested under `[appearance]` in config.toml.
///
/// Defaults: `theme` is `"default"` and `chat_width` is `"medium"`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ThemeChoice,
    pub chat_width: ChatWidth,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<AppearanceConfig, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn theme_defaults_to_default_when_the_table_is_empty() {
        assert_eq!(parse("").unwrap().theme, ThemeChoice::Default);
    }

    #[test]
    fn theme_parses_each_keyword_and_writes_it_lowercase() {
        for (name, expected) in [
            ("default", ThemeChoice::Default),
            ("light", ThemeChoice::Light),
            ("dark", ThemeChoice::Dark),
        ] {
            let parsed = parse(&format!("theme = \"{name}\"")).unwrap();
            assert_eq!(parsed.theme, expected);
            assert_eq!(
                toml::to_string(&parsed).unwrap().lines().next(),
                Some(format!("theme = \"{name}\"").as_str())
            );
        }
    }

    #[test]
    fn a_keyword_in_any_letter_case_is_the_keyword_never_a_custom_theme() {
        for (spelling, expected) in [
            ("Light", ThemeChoice::Light),
            ("DARK", ThemeChoice::Dark),
            ("Default", ThemeChoice::Default),
        ] {
            let parsed = parse(&format!("theme = \"{spelling}\"")).unwrap();
            assert_eq!(parsed.theme, expected);
        }
    }

    #[test]
    fn any_other_name_is_a_custom_theme_that_reads_back_unchanged() {
        let parsed = parse("theme = \"Solar Paper\"").unwrap();
        assert_eq!(parsed.theme.custom_name(), Some("Solar Paper"));
        let written = toml::to_string(&parsed).unwrap();
        assert_eq!(parse(&written).unwrap(), parsed);
        assert!(written.contains("theme = \"Solar Paper\""), "{written}");
    }

    #[test]
    fn a_custom_theme_name_that_only_contains_a_keyword_stays_custom() {
        let parsed = parse("theme = \"Light Blue\"").unwrap();
        assert_eq!(parsed.theme.custom_name(), Some("Light Blue"));
    }

    #[test]
    fn an_empty_theme_is_rejected() {
        let error = parse("theme = \"\"").unwrap_err();
        assert!(error.message().contains("cannot be empty"), "{error}");
    }

    #[test]
    fn chat_width_defaults_to_medium_when_the_table_is_empty() {
        assert_eq!(parse("").unwrap().chat_width, ChatWidth::Medium);
    }

    #[test]
    fn chat_width_round_trips_each_lowercase_name_with_its_share() {
        for (name, expected, percent) in [
            ("thin", ChatWidth::Thin, 40),
            ("medium", ChatWidth::Medium, 60),
            ("wide", ChatWidth::Wide, 80),
        ] {
            let parsed = parse(&format!("chat_width = \"{name}\"")).unwrap();
            assert_eq!(parsed.chat_width, expected);
            assert_eq!(expected.percent(), percent);
            let written = toml::to_string(&parsed).unwrap();
            assert!(
                written.contains(&format!("chat_width = \"{name}\"")),
                "{written}"
            );
        }
    }

    #[test]
    fn an_unknown_chat_width_is_rejected() {
        let error = parse("chat_width = \"huge\"").unwrap_err();
        assert!(error.message().contains("huge"), "{error}");
    }

    #[test]
    fn the_reserved_names_are_the_keywords() {
        for name in RESERVED_THEME_NAMES {
            let choice = ThemeChoice::try_from(name.to_owned()).unwrap();
            assert_eq!(choice.custom_name(), None, "{name}");
        }
    }
}
