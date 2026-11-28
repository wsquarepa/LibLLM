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
//! | `/branch` | focuses the branch controls of the last message that has siblings |
//! | `/character` | opens the Character chip's menu |
//! | `/persona` | opens the Persona chip's menu |
//! | `/preset` | opens the Sampling preset chip's menu |
//! | `/library` | opens the Library |
//! | `/config` | opens the settings |
//! | `/sidebar` | shows or hides the sidebar |
//! | `/composer` | focuses the composer |
//! | `/passkey` | opens the change-passkey dialog |
//! | `/quit` | closes the window |
//! | everything else (`/system`, `/continue`, `/chat`, `/note`, `/worldbook`, `/export`, `/macro`, `/next`, `/regex`, `/report`) | says it is not available yet |
//!
//! `/continue` is in the last group because the chat operations cannot continue a stored reply.

use adamantine_core::commands::CommandInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewChat,
    NewChatWizard,
    Retry,
    Branch,
    Character,
    Persona,
    SamplingPreset,
    Config,
    Library,
    Sidebar,
    Composer,
    Passkey,
    Quit,
}

/// The operation behind `command`, or `None` when the app does not offer it yet.
pub fn action_for(command: &CommandInfo) -> Option<Action> {
    match command.name {
        "/clear" => Some(Action::NewChat),
        "/new" => Some(Action::NewChatWizard),
        "/retry" => Some(Action::Retry),
        "/branch" => Some(Action::Branch),
        "/character" => Some(Action::Character),
        "/persona" => Some(Action::Persona),
        "/preset" => Some(Action::SamplingPreset),
        "/library" => Some(Action::Library),
        "/config" => Some(Action::Config),
        "/sidebar" => Some(Action::Sidebar),
        "/composer" => Some(Action::Composer),
        "/passkey" => Some(Action::Passkey),
        "/quit" => Some(Action::Quit),
        _ => None,
    }
}

/// What the chat says after `command`, which has no operation, was run.
pub fn unavailable_note(command: &CommandInfo) -> String {
    format!("{} is not available yet", command.name)
}

#[cfg(test)]
mod tests {
    use adamantine_core::commands::find;

    use super::*;

    #[test]
    fn aliases_run_the_operation_of_their_command() {
        let command = find("/exit").expect("/exit is a command");
        assert_eq!(action_for(command), Some(Action::Quit));
    }

    #[test]
    fn goal_spec_commands_have_no_operation() {
        for name in [
            "/system",
            "/continue",
            "/chat",
            "/note",
            "/worldbook",
            "/export",
            "/macro",
            "/next",
            "/regex",
            "/report",
        ] {
            let command = find(name).expect("a listed command");
            assert_eq!(action_for(command), None, "{name}");
        }
    }
}
