//! How the desktop command drawer presents each action.

use adamantine_core::commands::{Action, CommandInfo};
use gpui_kit_assets::IconName;

/// Whether `command` only steers a group's turns, so that the command drawer lists it only in a
/// group chat.
pub fn group_only(command: &CommandInfo) -> bool {
    command.action == Action::Next
}

const SESSION: &str = "Session";

/// What a command's row in the command drawer shows beside its name and description.
pub(crate) struct Listing {
    pub(crate) icon: IconName,
    /// The part of the app the command acts on.
    pub(crate) category: &'static str,
}

pub(crate) fn listing_of(action: Action) -> Listing {
    let (icon, category) = match action {
        Action::NewChat => (IconName::SquarePen, SESSION),
        Action::Retry => (IconName::RotateCcw, SESSION),
        Action::Continue => (IconName::StepForward, SESSION),
        Action::Macro => (IconName::SquareTerminal, "Macros"),
        Action::Next => (IconName::SkipForward, "Group"),
    };
    Listing { icon, category }
}

#[cfg(test)]
mod tests {
    use adamantine_core::commands::{COMMANDS, find};
    use gpui::AssetSource as _;

    use super::*;
    use crate::assets::AppAssets;

    #[test]
    fn every_command_is_listed_with_a_category_and_a_bundled_icon() {
        for command in COMMANDS {
            let listing = listing_of(command.action);
            assert!(!listing.category.is_empty(), "{}", command.name);
            let path = listing.icon.path();
            let loaded = AppAssets.load(&path).expect("the icon is bundled");
            assert!(loaded.is_some_and(|svg| !svg.is_empty()), "{path}");
        }
    }

    #[test]
    fn every_command_runs_its_intended_action() {
        for (name, action) in [
            ("/clear", Action::NewChat),
            ("/retry", Action::Retry),
            ("/continue", Action::Continue),
            ("/cont", Action::Continue),
            ("/macro", Action::Macro),
            ("/m", Action::Macro),
            ("/next", Action::Next),
        ] {
            assert_eq!(
                find(name).map(|command| command.action),
                Some(action),
                "{name}"
            );
        }
    }

    #[test]
    fn only_next_is_for_groups_alone() {
        let group_only: Vec<&str> = COMMANDS
            .iter()
            .filter(|command| group_only(command))
            .map(|command| command.name)
            .collect();
        assert_eq!(group_only, ["/next"]);
    }
}
