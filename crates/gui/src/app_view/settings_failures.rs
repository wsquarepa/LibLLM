//! What Settings asked for that failed once it was closed, and what the one toast about it says.

use gpui::WeakEntity;
use gpui_component::notification::Notification;

use crate::settings_modal::{Row, UnsavedSetting, unsaved_report};

/// The failures that still hold, in the order they came. Opening Settings drops them all.
#[derive(Default)]
pub(super) struct SettingsFailures {
    holding: Vec<SettingsFailure>,
    /// The toast raised about them last, which is gone once the user closed it.
    pub(super) toast: Option<WeakEntity<Notification>>,
}

pub(super) enum SettingsFailure {
    /// It holds until the setting is saved.
    Unsaved(UnsavedSetting),
    /// The action of `row` was not started, because the settings called `needs` were not saved. It
    /// holds until each of them is.
    NotStarted { row: Row, needs: Vec<&'static str> },
    /// `config.toml` could not be read, for this reason. It holds until the file is read.
    Unreadable(String),
    /// The dismissed templates could not be forgotten, for this reason. Only Settings can ask for
    /// that again.
    TemplatesKept(String),
}

impl SettingsFailure {
    fn title(&self) -> &'static str {
        match self {
            Self::Unsaved(_) => "Setting not saved",
            Self::NotStarted { .. } => "Not started",
            Self::Unreadable(_) => "Could not read the settings",
            Self::TemplatesKept(_) => "Could not forget the dismissed templates",
        }
    }

    /// The title below another one, where it is followed by which settings it is about.
    fn subtitle(&self) -> &'static str {
        match self {
            Self::Unsaved(_) => "Not saved",
            Self::NotStarted { .. } | Self::Unreadable(_) | Self::TemplatesKept(_) => self.title(),
        }
    }

    /// Whether it says all that `older` does as it is now.
    fn replaces(&self, older: &Self) -> bool {
        match (self, older) {
            (Self::Unsaved(new), Self::Unsaved(old)) => new.name == old.name,
            (Self::NotStarted { row: new, .. }, Self::NotStarted { row: old, .. }) => new == old,
            (Self::Unreadable(_), Self::Unreadable(_))
            | (Self::TemplatesKept(_), Self::TemplatesKept(_)) => true,
            _ => false,
        }
    }
}

impl SettingsFailures {
    pub(super) fn add(&mut self, failures: impl IntoIterator<Item = SettingsFailure>) {
        for failure in failures {
            self.holding.retain(|older| !failure.replaces(older));
            self.holding.push(failure);
        }
    }

    /// Drops what no longer holds, now that `config.toml` was read and holds the settings called
    /// `saved`. Returns whether there was any.
    pub(super) fn settings_saved(&mut self, saved: &[&'static str]) -> bool {
        let held = self.holding.len();
        self.holding.retain(|failure| match failure {
            SettingsFailure::Unsaved(setting) => !saved.contains(&setting.name),
            SettingsFailure::Unreadable(_) => false,
            SettingsFailure::NotStarted { .. } | SettingsFailure::TemplatesKept(_) => true,
        });
        let unsaved: Vec<_> = self.unsaved().map(|setting| setting.name).collect();
        self.holding.retain(|failure| match failure {
            SettingsFailure::NotStarted { needs, .. } => {
                needs.iter().any(|name| unsaved.contains(name))
            }
            _ => true,
        });
        self.holding.len() < held
    }

    fn unsaved(&self) -> impl Iterator<Item = &UnsavedSetting> {
        self.holding.iter().filter_map(|failure| match failure {
            SettingsFailure::Unsaved(setting) => Some(setting),
            _ => None,
        })
    }

    /// The title of the newest failure and a report of all of them, that one first, or `None`
    /// when none holds. An action not started names the settings it needs. The other settings not
    /// saved are told together, the oldest first, in the place of the newest setting not saved.
    pub(super) fn told(&self) -> Option<(&'static str, String)> {
        let is_needed = |setting: &UnsavedSetting| {
            self.holding.iter().any(|failure| {
                matches!(failure, SettingsFailure::NotStarted { needs, .. } if needs.contains(&setting.name))
            })
        };
        let mut others: Vec<_> = self.unsaved().filter(|s| !is_needed(s)).collect();
        let mut title = None;
        let mut report = String::new();
        for failure in self.holding.iter().rev() {
            let text = match failure {
                SettingsFailure::Unsaved(_) if others.is_empty() => continue,
                SettingsFailure::Unsaved(_) => unsaved_report(std::mem::take(&mut others)),
                SettingsFailure::NotStarted { row, needs } => {
                    let needed = self
                        .unsaved()
                        .filter(|setting| needs.contains(&setting.name));
                    format!("{}: {}", row.title(), unsaved_report(needed))
                }
                SettingsFailure::Unreadable(reason) | SettingsFailure::TemplatesKept(reason) => {
                    reason.clone()
                }
            };
            if title.is_none() {
                title = Some(failure.title());
                report = text;
            } else {
                report.push_str(&format!("\n\n{}: {text}", failure.subtitle()));
            }
        }
        title.map(|title| (title, report))
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::settings::{SettingRefusal, SettingsWriteError};
    use anyhow::anyhow;

    use super::*;
    use crate::settings_modal::unsaved_settings;

    const URL: &str = "api_url";
    const THEME: &str = "appearance.theme";
    const DAYS: &str = "backup.keep_all_days";

    fn add_unsaved(failures: &mut SettingsFailures, names: &[&'static str], error: &anyhow::Error) {
        let unsaved = unsaved_settings(names, error).into_iter();
        failures.add(unsaved.map(SettingsFailure::Unsaved));
    }

    fn refused(field: &'static str, reason: &str) -> anyhow::Error {
        let reason = reason.to_owned();
        SettingsWriteError::Refused(vec![SettingRefusal::Invalid { field, reason }]).into()
    }

    #[test]
    fn a_file_that_cannot_be_read_leaves_the_settings_not_saved_when_it_is_read_again() {
        let mut failures = SettingsFailures::default();
        add_unsaved(&mut failures, &[URL], &refused(URL, "is bad"));
        failures.add([SettingsFailure::Unreadable("torn".to_owned())]);
        let both = "torn\n\nNot saved: API URL is bad".to_owned();
        assert_eq!(failures.told(), Some(("Could not read the settings", both)));

        assert!(failures.settings_saved(&[]));
        let url = "API URL is bad".to_owned();
        assert_eq!(failures.told(), Some(("Setting not saved", url)));

        assert!(!failures.settings_saved(&[DAYS]));
        assert!(failures.settings_saved(&[URL]));
        assert_eq!(failures.told(), None);
    }

    #[test]
    fn a_setting_refused_again_is_told_once_with_the_last_reason() {
        let mut failures = SettingsFailures::default();
        add_unsaved(&mut failures, &[URL], &refused(URL, "is bad"));
        add_unsaved(&mut failures, &[DAYS], &refused(DAYS, "is long"));
        add_unsaved(&mut failures, &[URL], &refused(URL, "is worse"));

        let report = "Keep all (days) is long\nAPI URL is worse".to_owned();
        assert_eq!(failures.told(), Some(("Setting not saved", report)));
    }

    #[test]
    fn an_action_not_started_names_what_it_needs_until_that_is_saved() {
        let mut failures = SettingsFailures::default();
        add_unsaved(&mut failures, &[THEME], &refused(THEME, "is bad"));
        add_unsaved(&mut failures, &[URL, DAYS], &anyhow!("torn"));
        failures.add([SettingsFailure::NotStarted {
            row: Row::BackUpNow,
            needs: vec![URL, DAYS],
        }]);
        let report = "Back up now: API URL, Keep all (days): torn\n\nNot saved: Theme is bad";
        let report = report.to_owned();
        assert_eq!(failures.told(), Some(("Not started", report)));

        assert!(failures.settings_saved(&[URL, DAYS]));
        let theme = "Theme is bad".to_owned();
        assert_eq!(failures.told(), Some(("Setting not saved", theme)));
    }
}
