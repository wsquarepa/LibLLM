//! What each slash command does in the desktop app.
//!
//! The command list itself is `adamantine_core::commands::COMMANDS`; this maps a command to the
//! app operation behind it. A command without an operation is one whose feature is not in the app
//! yet, and running it only says so.
//!
//! | command | what it does |
//! |---------|--------------|
//! | `/clear` | opens a new, empty chat |
//! | `/new` | opens the new-chat wizard |
//! | `/retry` | asks again for the last reply |
//! | `/continue` | extends the last assistant reply as a new branch in a single-character chat |
//! | `/branch` | focuses the branch controls of the last message that has siblings |
//! | `/character` | opens the Character chip's menu |
//! | `/persona` | opens the Persona chip's menu |
//! | `/preset` | opens the Sampling preset chip's menu |
//! | `/prompt` (`/system`) | opens the Prompt chip's menu |
//! | `/note` (`/an`, `/authornote`) | opens the Prompt chip's menu with the keyboard in the author's note |
//! | `/worldbook` (`/lore`, `/world`, `/lorebook`) | opens the World books chip's menu |
//! | `/library` | opens the Library |
//! | `/regex` | opens Library › Regex rules |
//! | `/config` | opens the settings |
//! | `/sidebar` | shows or hides the sidebar |
//! | `/composer` | focuses the composer |
//! | `/attach` | opens the dialog that attaches files to the draft |
//! | `/passkey` | opens the change-passkey dialog |
//! | `/quit` | closes the window |
//! | `/macro` (`/m`) | expands a stored Macro and sends the result; bare, it fills `/macro ` and lists the Macros in the command drawer |
//! | everything else (`/chat`, `/export`, `/next`, `/report`) | says it is not available yet |

use adamantine_core::commands::CommandInfo;
use gpui_kit_assets::IconName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewChat,
    NewChatWizard,
    Retry,
    Continue,
    Branch,
    Character,
    Persona,
    SamplingPreset,
    Prompt,
    Note,
    WorldBooks,
    Config,
    Library,
    RegexRules,
    Macro,
    Sidebar,
    Composer,
    Attach,
    Passkey,
    Quit,
}

/// The operation behind `command`, or `None` when the app does not offer it yet.
pub fn action_for(command: &CommandInfo) -> Option<Action> {
    match command.name {
        "/clear" => Some(Action::NewChat),
        "/new" => Some(Action::NewChatWizard),
        "/retry" => Some(Action::Retry),
        "/continue" => Some(Action::Continue),
        "/branch" => Some(Action::Branch),
        "/character" => Some(Action::Character),
        "/persona" => Some(Action::Persona),
        "/preset" => Some(Action::SamplingPreset),
        "/prompt" => Some(Action::Prompt),
        "/note" => Some(Action::Note),
        "/worldbook" => Some(Action::WorldBooks),
        "/library" => Some(Action::Library),
        "/regex" => Some(Action::RegexRules),
        "/macro" => Some(Action::Macro),
        "/config" => Some(Action::Config),
        "/sidebar" => Some(Action::Sidebar),
        "/composer" => Some(Action::Composer),
        "/attach" => Some(Action::Attach),
        "/passkey" => Some(Action::Passkey),
        "/quit" => Some(Action::Quit),
        _ => None,
    }
}

const SESSION: &str = "Session";
const SETTINGS: &str = "Settings";
const WINDOW: &str = "Window";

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
        "/new" => (IconName::Plus, SESSION),
        "/retry" => (IconName::RotateCcw, SESSION),
        "/continue" => (IconName::StepForward, SESSION),
        "/branch" => (IconName::GitBranch, SESSION),
        "/chat" => (IconName::MessageSquare, SESSION),
        "/export" => (IconName::Upload, SESSION),
        "/character" => (IconName::UserRound, "Characters"),
        "/persona" => (IconName::Users, "Personas"),
        "/preset" => (IconName::SlidersHorizontal, "Sampling presets"),
        "/prompt" => (IconName::FileText, "System prompts"),
        "/note" => (IconName::StickyNote, "Author's note"),
        "/worldbook" => (IconName::BookOpen, "World books"),
        "/macro" => (IconName::SquareTerminal, "Macros"),
        "/next" => (IconName::SkipForward, "Group chats"),
        "/regex" => (IconName::Regex, "Regex rules"),
        "/library" => (IconName::LibraryBig, "Library"),
        "/config" => (IconName::Settings, SETTINGS),
        "/passkey" => (IconName::KeyRound, SETTINGS),
        "/sidebar" => (IconName::PanelLeft, WINDOW),
        "/composer" => (IconName::TextCursorInput, WINDOW),
        "/attach" => (IconName::Paperclip, "Attachments"),
        "/quit" => (IconName::LogOut, WINDOW),
        "/report" => (IconName::Bug, "Diagnostics"),
        _ => return None,
    };
    Some(Listing { icon, category })
}

/// What the chat says after `command`, which has no operation, was run.
pub fn unavailable_note(command: &CommandInfo) -> String {
    format!("{} is not available yet", command.name)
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
    fn the_commands_the_design_draws_carry_its_icons_and_category() {
        for (name, icon) in [
            ("/worldbook", IconName::BookOpen),
            ("/persona", IconName::Users),
            ("/note", IconName::StickyNote),
            ("/prompt", IconName::FileText),
            ("/system", IconName::FileText),
        ] {
            let listing = find(name).and_then(listing_of).expect("a listed command");
            assert_eq!(listing.icon.path(), icon.path(), "{name}");
        }
        let worldbook = find("/worldbook").and_then(listing_of).expect("listed");
        assert_eq!(worldbook.category, "World books");
    }

    #[test]
    fn aliases_run_the_operation_of_their_command() {
        let command = find("/exit").expect("/exit is a command");
        assert_eq!(action_for(command), Some(Action::Quit));
    }

    #[test]
    fn a_world_book_alias_runs_the_world_books_operation() {
        for name in ["/worldbook", "/lore", "/world", "/lorebook"] {
            let command = find(name).expect("a listed command");
            assert_eq!(action_for(command), Some(Action::WorldBooks), "{name}");
        }
    }

    #[test]
    fn goal_spec_commands_have_no_operation() {
        for name in ["/chat", "/export", "/next", "/report"] {
            let command = find(name).expect("a listed command");
            assert_eq!(action_for(command), None, "{name}");
        }
    }
}
