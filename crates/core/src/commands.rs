//! The slash commands of the chat, in one list that slash autocomplete, the command palette and
//! dispatch all read, so every frontend offers and runs the same set.

/// Static metadata for a slash command: canonical name, aliases, argument pattern, and help text.
#[derive(Debug, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub args: &'static str,
    pub description: &'static str,
}

pub const COMMANDS: &[CommandInfo] = &[
    CommandInfo {
        name: "/clear",
        aliases: &["/new"],
        args: "",
        description: "Start a new, empty chat",
    },
    CommandInfo {
        name: "/system",
        aliases: &[],
        args: "",
        description: "Select or edit system prompt",
    },
    CommandInfo {
        name: "/retry",
        aliases: &[],
        args: "",
        description: "Regenerate last response (new branch)",
    },
    CommandInfo {
        name: "/continue",
        aliases: &["/cont"],
        args: "",
        description: "Continue the last assistant response",
    },
    CommandInfo {
        name: "/branch",
        aliases: &[],
        args: "",
        description: "Browse branches at current position",
    },
    CommandInfo {
        name: "/character",
        aliases: &[],
        args: "",
        description: "Select a character",
    },
    CommandInfo {
        name: "/chat",
        aliases: &[],
        args: "",
        description: "Open chat settings (talkativeness, policy)",
    },
    CommandInfo {
        name: "/persona",
        aliases: &["/self", "/user", "/me"],
        args: "",
        description: "Manage user personas",
    },
    CommandInfo {
        name: "/preset",
        aliases: &[],
        args: "",
        description: "Select a sampling preset",
    },
    CommandInfo {
        name: "/library",
        aliases: &[],
        args: "",
        description: "Open the Library",
    },
    CommandInfo {
        name: "/note",
        aliases: &["/an", "/authornote"],
        args: "",
        description: "View or edit author's note (sticky per-session text)",
    },
    CommandInfo {
        name: "/worldbook",
        aliases: &["/lore", "/world", "/lorebook"],
        args: "",
        description: "Toggle worldbooks for this session",
    },
    CommandInfo {
        name: "/passkey",
        aliases: &["/password", "/pass", "/auth"],
        args: "",
        description: "Set or change encryption passkey",
    },
    CommandInfo {
        name: "/config",
        aliases: &[],
        args: "",
        description: "Open configuration dialog",
    },
    CommandInfo {
        name: "/export",
        aliases: &[],
        args: "[md|html|jsonl]",
        description: "Export current branch to file",
    },
    CommandInfo {
        name: "/macro",
        aliases: &["/m"],
        args: "<name> <args...>",
        description: "Run a user-defined macro",
    },
    CommandInfo {
        name: "/next",
        aliases: &[],
        args: "[name]",
        description: "Force the next assistant turn (optional speaker)",
    },
    CommandInfo {
        name: "/regex",
        aliases: &[],
        args: "",
        description: "Manage regex find/replace rules",
    },
    CommandInfo {
        name: "/report",
        aliases: &[],
        args: "",
        description: "Copy current debug log to ./debug.log",
    },
    CommandInfo {
        name: "/quit",
        aliases: &["/exit"],
        args: "",
        description: "Exit the chat",
    },
];

/// Looks a command up by its canonical name or one of its aliases, both with the leading slash.
pub fn find(name: &str) -> Option<&'static CommandInfo> {
    COMMANDS
        .iter()
        .find(|command| command.name == name || command.aliases.contains(&name))
}

/// Returns all commands whose name or aliases start with `prefix`, sorted by shortest match.
pub fn matching_commands(prefix: &str) -> Vec<&'static CommandInfo> {
    let mut matches: Vec<&'static CommandInfo> = COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(prefix) || c.aliases.iter().any(|a| a.starts_with(prefix)))
        .collect();
    matches.sort_by_key(|c| {
        std::iter::once(c.name)
            .chain(c.aliases.iter().copied())
            .filter(|n| n.starts_with(prefix))
            .map(|n| n.len())
            .min()
            .unwrap_or(usize::MAX)
    });
    matches
}

/// What a line typed into the composer is.
#[derive(Debug, PartialEq, Eq)]
pub enum Input<'a> {
    /// Text to send as a message. A line that starts with `//` is sent without its first slash,
    /// so a message can begin with a slash.
    Message(&'a str),
    /// A known command and the text after its name, trimmed.
    Command {
        command: &'static CommandInfo,
        args: &'a str,
    },
    /// A line that starts with a slash but names no command. `name` is the first word.
    Unknown { name: &'a str },
}

/// Classifies `text` as typed in the composer: a message, a command or an unknown command. Only
/// a slash in the very first position starts a command; leading whitespace makes it a message.
pub fn parse_input(text: &str) -> Input<'_> {
    if let Some(escaped) = text.strip_prefix('/').filter(|rest| rest.starts_with('/')) {
        return Input::Message(escaped);
    }
    if !text.starts_with('/') {
        return Input::Message(text);
    }
    let (name, args) = text
        .split_once(char::is_whitespace)
        .map_or((text, ""), |(name, rest)| (name, rest.trim()));
    match find(name) {
        Some(command) => Input::Command { command, args },
        None => Input::Unknown { name },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_resolves_a_name_and_its_aliases() {
        assert_eq!(find("/clear").map(|c| c.name), Some("/clear"));
        assert_eq!(find("/new").map(|c| c.name), Some("/clear"));
        assert_eq!(find("/me").map(|c| c.name), Some("/persona"));
    }

    #[test]
    fn find_knows_nothing_else() {
        assert_eq!(find("/nonexistent"), None);
        assert_eq!(find("clear"), None);
    }

    #[test]
    fn the_theme_command_is_gone() {
        assert_eq!(find("/theme"), None);
    }

    #[test]
    fn matching_commands_prefix() {
        let matches = matching_commands("/b");
        assert!(
            matches.iter().any(|c| c.name == "/branch"),
            "expected /branch to match /b prefix"
        );
    }

    #[test]
    fn matching_commands_matches_through_an_alias() {
        let matches = matching_commands("/ne");
        let names: Vec<&str> = matches.iter().map(|c| c.name).collect();
        assert_eq!(names, ["/clear", "/next"]);
    }

    #[test]
    fn matching_commands_empty_returns_all() {
        let all = matching_commands("/");
        assert_eq!(all.len(), COMMANDS.len());
    }

    #[test]
    fn matching_commands_shorter_first() {
        let matches = matching_commands("/m");
        assert!(
            matches.len() >= 2,
            "expected at least /macro and /persona (via /me)"
        );
        assert_eq!(
            matches[0].name, "/macro",
            "/macro (via /m alias) should rank before /persona (via /me)"
        );
    }

    #[test]
    fn every_command_is_named_with_a_slash_and_described() {
        for cmd in COMMANDS {
            assert!(
                cmd.name.starts_with('/'),
                "command name must start with /: {}",
                cmd.name
            );
            assert!(
                !cmd.description.is_empty(),
                "command {} must have a description",
                cmd.name
            );
            for alias in cmd.aliases {
                assert!(alias.starts_with('/'), "alias must start with /: {alias}");
            }
        }
    }

    #[test]
    fn no_name_or_alias_belongs_to_two_commands() {
        let mut names: Vec<&str> = COMMANDS
            .iter()
            .flat_map(|c| std::iter::once(c.name).chain(c.aliases.iter().copied()))
            .collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn plain_text_is_a_message() {
        assert_eq!(parse_input("hello"), Input::Message("hello"));
        assert_eq!(parse_input(" /new"), Input::Message(" /new"));
        assert_eq!(parse_input(""), Input::Message(""));
    }

    #[test]
    fn a_known_command_or_alias_is_a_command_with_its_arguments() {
        let Input::Command { command, args } = parse_input("/new") else {
            panic!("/new is a command");
        };
        assert_eq!((command.name, args), ("/clear", ""));

        let Input::Command { command, args } = parse_input("/export   md  ") else {
            panic!("/export is a command");
        };
        assert_eq!((command.name, args), ("/export", "md"));
    }

    #[test]
    fn a_slash_word_that_names_no_command_is_unknown() {
        assert_eq!(
            parse_input("/frobnicate now"),
            Input::Unknown {
                name: "/frobnicate"
            }
        );
        assert_eq!(parse_input("/"), Input::Unknown { name: "/" });
        assert_eq!(parse_input("/NEW"), Input::Unknown { name: "/NEW" });
    }

    #[test]
    fn a_double_slash_sends_the_rest_with_one_slash() {
        assert_eq!(parse_input("//new"), Input::Message("/new"));
        assert_eq!(parse_input("//"), Input::Message("/"));
        assert_eq!(parse_input("///x"), Input::Message("//x"));
    }
}
