//! What each slash command does in the desktop app.
//!
//! The command list itself is `adamantine_core::commands::COMMANDS`; this maps a command to the
//! app operation behind it.
//!
//! | command | what it does |
//! |---------|--------------|
//! | `/clear` | opens a new, empty chat |
//! | `/retry` | asks again for the last reply |
//! | `/continue` (`/cont`) | extends the last assistant reply as a new branch, in a group as the member it records |
//! | `/macro` (`/m`) | expands a stored Macro and sends the result; bare, it fills `/macro ` and lists the Macros in the command drawer |
//! | `/next` | in a group, starts a new round and runs the turn chain again from the head; listed only in a group |

use adamantine_core::commands::CommandInfo;
use gpui_kit_assets::IconName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewChat,
    Retry,
    Continue,
    Macro,
    Next,
}

/// The operation behind `command`, or `None` for a command that is not in
/// `adamantine_core::commands::COMMANDS`.
pub fn action_for(command: &CommandInfo) -> Option<Action> {
    match command.name {
        "/clear" => Some(Action::NewChat),
        "/retry" => Some(Action::Retry),
        "/continue" => Some(Action::Continue),
        "/macro" => Some(Action::Macro),
        "/next" => Some(Action::Next),
        _ => None,
    }
}

/// Whether `command` only steers a group's turns, so that the command drawer lists it only in a
/// group chat.
pub fn group_only(command: &CommandInfo) -> bool {
    action_for(command) == Some(Action::Next)
}

const SESSION: &str = "Session";

/// What a command's row in the command drawer shows beside its name and description.
pub(crate) struct Listing {
    pub(crate) icon: IconName,
    /// The part of the app the command acts on.
    pub(crate) category: &'static str,
}

/// How the command drawer lists `command`, or `None` for a command it has no listing for,
/// which no entry of `adamantine_core::commands::COMMANDS` is.
pub(crate) fn listing_of(command: &CommandInfo) -> Option<Listing> {
    let (icon, category) = match command.name {
        "/clear" => (IconName::SquarePen, SESSION),
        "/retry" => (IconName::RotateCcw, SESSION),
        "/continue" => (IconName::StepForward, SESSION),
        "/macro" => (IconName::SquareTerminal, "Macros"),
        "/next" => (IconName::SkipForward, "Group"),
        _ => return None,
    };
    Some(Listing { icon, category })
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
            let listing =
                listing_of(command).unwrap_or_else(|| panic!("{} has no listing", command.name));
            assert!(!listing.category.is_empty(), "{}", command.name);
            let path = listing.icon.path();
            let loaded = AppAssets.load(&path).expect("the icon is bundled");
            assert!(loaded.is_some_and(|svg| !svg.is_empty()), "{path}");
        }
    }

    #[test]
    fn every_command_has_an_operation() {
        for command in COMMANDS {
            assert!(action_for(command).is_some(), "{}", command.name);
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

    #[test]
    fn aliases_run_the_operation_of_their_command() {
        for (alias, action) in [("/cont", Action::Continue), ("/m", Action::Macro)] {
            let command = find(alias).expect("a listed alias");
            assert_eq!(action_for(command), Some(action), "{alias}");
        }
    }
}
