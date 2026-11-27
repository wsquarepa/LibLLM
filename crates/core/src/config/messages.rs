//! Settings of the desktop app's message list.

use serde::{Deserialize, Serialize};

/// Message list settings, nested under `[messages]` in config.toml.
///
/// Defaults: `show_thinking` is `false`: a message's reasoning starts collapsed. When `true`, it
/// starts expanded.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessagesConfig {
    pub show_thinking: bool,
}

impl MessagesConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn thinking_is_hidden_when_the_table_is_missing_or_empty() {
        assert!(!toml::from_str::<Config>("").unwrap().messages.show_thinking);
        assert!(!toml::from_str::<MessagesConfig>("").unwrap().show_thinking);
    }

    #[test]
    fn the_switch_round_trips_and_a_default_table_is_not_written() {
        let on = toml::from_str::<Config>("[messages]\nshow_thinking = true\n").unwrap();
        assert!(on.messages.show_thinking);
        assert!(
            toml::to_string(&on)
                .unwrap()
                .contains("show_thinking = true")
        );
        assert!(
            !toml::to_string(&Config::default())
                .unwrap()
                .contains("messages")
        );
    }
}
