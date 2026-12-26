//! How the desktop command drawer presents each action.

use adamantine_core::commands::{Action, CommandInfo};
use gpui_kit_assets::IconName;

/// Whether `command` only steers a group's turns, so that the command drawer lists it only in a
/// group chat whose mode picks the speakers, which Directed does not.
pub fn group_only(command: &CommandInfo) -> bool {
    command.action == Action::Next
}

pub(crate) fn icon_for(action: Action) -> IconName {
    match action {
        Action::OpenStartScreen => IconName::Plus,
        Action::Retry => IconName::RotateCw,
        Action::Continue => IconName::StepForward,
        Action::Macro => IconName::SquareTerminal,
        Action::Next => IconName::SkipForward,
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::commands::{COMMANDS, find};
    use gpui::AssetSource as _;

    use super::*;
    use crate::assets::AppAssets;

    #[test]
    fn every_command_is_listed_with_a_bundled_icon() {
        for command in COMMANDS {
            let path = icon_for(command.action).path();
            let loaded = AppAssets.load(&path).expect("the icon is bundled");
            assert!(loaded.is_some_and(|svg| !svg.is_empty()), "{path}");
        }
    }

    #[test]
    fn every_command_runs_its_intended_action() {
        for (name, action) in [
            ("/clear", Action::OpenStartScreen),
            ("/new", Action::OpenStartScreen),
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
