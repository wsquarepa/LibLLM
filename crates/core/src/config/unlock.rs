//! Unlock settings: whether this data directory has a remembered device.

use serde::{Deserialize, Serialize};

/// Unlock settings, nested under `[unlock]` in config.toml.
///
/// `remember_device` is true while an entry for this directory exists in the operating system's
/// credential store because the user asked for it. The credential store is only consulted while
/// it is true, so a user who never opted in is never asked about, or shown, a credential store.
/// Default: `false`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnlockConfig {
    pub remember_device: bool,
}

impl UnlockConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn remembering_is_off_when_the_table_is_missing_or_empty() {
        assert!(!toml::from_str::<Config>("").unwrap().unlock.remember_device);
        assert!(!toml::from_str::<UnlockConfig>("").unwrap().remember_device);
    }

    #[test]
    fn the_flag_round_trips_and_a_default_table_is_not_written() {
        let on = toml::from_str::<Config>("[unlock]\nremember_device = true\n").unwrap();
        assert!(on.unlock.remember_device);
        assert!(
            toml::to_string(&on)
                .unwrap()
                .contains("remember_device = true")
        );
        assert!(
            !toml::to_string(&Config::default())
                .unwrap()
                .contains("unlock")
        );
    }

    #[test]
    fn a_flag_that_is_not_a_boolean_is_rejected() {
        let error = toml::from_str::<UnlockConfig>("remember_device = \"yes\"").unwrap_err();
        assert!(error.message().contains("boolean"), "{error}");
    }
}
