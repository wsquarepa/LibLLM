//! The slash commands of the chat, in one list that slash completion, the command drawer and
//! dispatch all read.
//!
//! A command exists to keep the user at the keyboard: it may repeat a control (`/retry`), but only
//! when it completes the whole action from the composer. A command that would only open a picker
//! or editor the user must then finish with the mouse does not belong here.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenStartScreen,
    Retry,
    Continue,
    Macro,
    Next,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CommandInfo {
    pub action: Action,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
}

pub const MACRO: CommandInfo = CommandInfo {
    action: Action::Macro,
    name: "/macro",
    aliases: &["/m"],
    description: "Run a macro",
};

/// Every command, in the order a bare slash lists them: the two that act on the last reply first.
pub const COMMANDS: &[CommandInfo] = &[
    CommandInfo {
        action: Action::Retry,
        name: "/retry",
        aliases: &[],
        description: "Retry the last reply on a new branch",
    },
    CommandInfo {
        action: Action::Continue,
        name: "/continue",
        aliases: &["/cont"],
        description: "Continue the last reply",
    },
    CommandInfo {
        action: Action::OpenStartScreen,
        name: "/clear",
        aliases: &["/new"],
        description: "Open the start screen",
    },
    MACRO,
    CommandInfo {
        action: Action::Next,
        name: "/next",
        aliases: &[],
        description: "Start a new round of replies",
    },
];

/// Looks a command up by its canonical name or one of its aliases, both with the leading slash.
pub fn find(name: &str) -> Option<&'static CommandInfo> {
    COMMANDS
        .iter()
        .find(|command| command.name == name || command.aliases.contains(&name))
}

/// The commands that match `query`, which slash completion and the command drawer both list.
///
/// A query that starts with a slash is a command name being typed: it matches the start of a name
/// or alias. Any other query matches the start of a name or alias without its slash, as the slash
/// form would, and also any part of a description, ignoring case. An empty query or a bare slash
/// matches every command, in the order of [`COMMANDS`]. Otherwise name and alias matches come
/// first, shortest matching name first, and commands matched only by their description follow in
/// the order of [`COMMANDS`].
pub fn matching_commands(query: &str) -> Vec<&'static CommandInfo> {
    let (stem, description_query) = match query.strip_prefix('/') {
        Some(stem) => (stem.to_owned(), None),
        None => {
            let lowercase = query.to_lowercase();
            (lowercase.clone(), Some(lowercase))
        }
    };
    if stem.is_empty() {
        return COMMANDS.iter().collect();
    }
    let mut matches: Vec<(usize, &'static CommandInfo)> = COMMANDS
        .iter()
        .filter_map(|command| {
            let by_description = || {
                description_query
                    .as_ref()
                    .filter(|part| command.description.to_lowercase().contains(part.as_str()))
                    .map(|_| usize::MAX)
            };
            shortest_name_starting_with(command, &stem)
                .or_else(by_description)
                .map(|rank| (rank, command))
        })
        .collect();
    matches.sort_by_key(|&(rank, _)| rank);
    matches.into_iter().map(|(_, command)| command).collect()
}

/// The length of the shortest name or alias of `command` that starts with `stem` after its slash.
fn shortest_name_starting_with(command: &CommandInfo, stem: &str) -> Option<usize> {
    std::iter::once(command.name)
        .chain(command.aliases.iter().copied())
        .filter(|name| {
            name.strip_prefix('/')
                .is_some_and(|rest| rest.starts_with(stem))
        })
        .map(str::len)
        .min()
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
        assert_eq!(find("/cont").map(|c| c.name), Some("/continue"));
        assert_eq!(find("/m").map(|c| c.name), Some("/macro"));
        assert_eq!(find("/new").map(|c| c.name), Some("/clear"));
    }

    #[test]
    fn the_list_is_the_five_commands_the_chat_runs() {
        let names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        assert_eq!(names, ["/retry", "/continue", "/clear", "/macro", "/next"]);
    }

    #[test]
    fn next_is_found_by_its_name_and_by_its_description() {
        assert_eq!(find("/next").map(|c| c.name), Some("/next"));
        assert_eq!(matched_names("/ne"), ["/clear", "/next"]);
        assert_eq!(matched_names("ROUND"), ["/next"]);
    }

    #[test]
    fn next_takes_no_argument_and_keeps_whatever_follows_it_as_arguments() {
        let Input::Command { command, args } = parse_input("/next") else {
            panic!("/next is a command");
        };
        assert_eq!((command.name, args), ("/next", ""));
        let Input::Command { command, args } = parse_input("/next Ada") else {
            panic!("/next is a command");
        };
        assert_eq!((command.name, args), ("/next", "Ada"));
    }

    #[test]
    fn find_knows_nothing_else() {
        assert_eq!(find("/nonexistent"), None);
        assert_eq!(find("clear"), None);
        for removed in ["/branch", "/character", "/persona", "/me", "/quit", "/exit"] {
            assert_eq!(find(removed), None, "{removed}");
        }
    }

    #[test]
    fn matching_commands_prefix() {
        let matches = matching_commands("/ret");
        assert!(
            matches.iter().any(|c| c.name == "/retry"),
            "expected /retry to match /ret prefix"
        );
    }

    #[test]
    fn matching_commands_matches_through_an_alias() {
        let names: Vec<&str> = matching_commands("/con").iter().map(|c| c.name).collect();
        assert_eq!(names, ["/continue"]);
    }

    #[test]
    fn matching_commands_empty_returns_all() {
        let all = matching_commands("/");
        assert_eq!(all.len(), COMMANDS.len());
    }

    /// The order of a bare slash decides the row that Enter takes first.
    #[test]
    fn a_bare_slash_lists_the_commands_in_their_own_order() {
        assert_eq!(
            matched_names("/"),
            ["/retry", "/continue", "/clear", "/macro", "/next"]
        );
    }

    #[test]
    fn matching_commands_shorter_first() {
        let matches = matching_commands("/c");
        assert_eq!(
            matches.iter().map(|c| c.name).collect::<Vec<_>>(),
            ["/continue", "/clear"],
            "/cont (the alias) is shorter than /clear, so /continue ranks first"
        );
    }

    fn matched_names(query: &str) -> Vec<&'static str> {
        matching_commands(query).iter().map(|c| c.name).collect()
    }

    #[test]
    fn a_bare_word_matches_a_name_or_an_alias_as_its_slash_form_does() {
        assert_eq!(matched_names("cont"), matched_names("/cont"));
        assert_eq!(matched_names("cont"), ["/continue"]);
        assert_eq!(matched_names("mac"), ["/macro"]);
    }

    #[test]
    fn a_bare_query_also_matches_descriptions_ignoring_case() {
        assert_eq!(matched_names("START screen"), ["/clear"]);
    }

    /// Without its alias, `/new` would list only the descriptions that say "new", `/retry` first.
    #[test]
    fn new_lists_the_command_that_opens_the_start_screen_first() {
        assert_eq!(matched_names("new").first(), Some(&"/clear"));
    }

    #[test]
    fn a_slash_query_does_not_match_descriptions() {
        assert!(matched_names("/screen").is_empty());
    }

    #[test]
    fn name_matches_rank_before_description_matches() {
        assert_eq!(
            matched_names("re"),
            ["/retry", "/continue", "/clear", "/next"]
        );
    }

    #[test]
    fn an_empty_query_lists_what_a_lone_slash_lists() {
        assert_eq!(matched_names(""), matched_names("/"));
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
        assert_eq!(parse_input(" /clear"), Input::Message(" /clear"));
        assert_eq!(parse_input(""), Input::Message(""));
    }

    #[test]
    fn a_known_command_or_alias_is_a_command_with_its_arguments() {
        let Input::Command { command, args } = parse_input("/cont") else {
            panic!("/cont is a command");
        };
        assert_eq!((command.name, args), ("/continue", ""));

        let Input::Command { command, args } = parse_input("/macro   greet  now  ") else {
            panic!("/macro is a command");
        };
        assert_eq!((command.name, args), ("/macro", "greet  now"));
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
        assert_eq!(parse_input("/CLEAR"), Input::Unknown { name: "/CLEAR" });
    }

    #[test]
    fn a_double_slash_sends_the_rest_with_one_slash() {
        assert_eq!(parse_input("//new"), Input::Message("/new"));
        assert_eq!(parse_input("//"), Input::Message("/"));
        assert_eq!(parse_input("///x"), Input::Message("//x"));
    }
}
