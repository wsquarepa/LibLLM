//! What the command drawer lists while the composer holds a command name being typed, or the
//! partial name of a Macro after `/macro `.

use adamantine_core::commands::{self, CommandInfo};
use adamantine_core::macros::Macro;
use adamantine_core::text::folded_name;

/// The command the Macro list is entered through.
pub const MACRO_COMMAND: &str = "/macro";

/// One row of the Macro list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacroEntry {
    Stored {
        name: String,
        /// The first line of the template.
        first_line: String,
    },
    /// Offered alone when there are no Macros.
    New,
}

/// What the drawer lists: the matching commands or the matching Macros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entries {
    Commands(Vec<&'static CommandInfo>),
    Macros(Vec<MacroEntry>),
}

/// The commands or the Macros that match what is typed, with one of them selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestions {
    entries: Entries,
    selected: usize,
}

/// How the selected suggestion is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptKey {
    /// The key that sends: it runs a Macro whose name is typed in full.
    Submit,
    /// Tab, or a click on a row of the Macro list: it fills a Macro's name even when typed in full.
    Fill,
}

/// What accepting the selected suggestion does with the composer text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Acceptance {
    /// The text already names the selected command: submit it.
    Run,
    /// Replace the text with this one.
    Fill(String),
    /// Open Library > Macros at a new draft.
    NewMacro,
}

/// The partial Macro name in `text` when it is `/macro ` or one of its aliases followed by text
/// with no whitespace in it, which may be empty. `None` for any other text.
pub fn macro_name_prefix(text: &str) -> Option<&str> {
    let command = commands::find(MACRO_COMMAND)?;
    let partial = std::iter::once(command.name)
        .chain(command.aliases.iter().copied())
        .find_map(|name| text.strip_prefix(name)?.strip_prefix(' '))?;
    (!partial.contains(char::is_whitespace)).then_some(partial)
}

impl Suggestions {
    /// The commands that match what follows the slash in `text`: those with a name or alias that
    /// starts with it, then those whose description contains it, ignoring case. `None` when `text` is not a command name being typed (it does not start with one
    /// slash, already has arguments, or matches nothing).
    pub fn for_text(text: &str) -> Option<Self> {
        let stem = text.strip_prefix('/')?;
        if stem.starts_with('/') || text.contains(char::is_whitespace) {
            return None;
        }
        let items = commands::matching_commands(stem);
        (!items.is_empty()).then_some(Self {
            entries: Entries::Commands(items),
            selected: 0,
        })
    }

    /// These suggestions without the commands `listed` refuses, or `None` when that leaves none.
    /// The selection goes back to the first command. Macros are kept as they are.
    pub fn keeping(self, listed: impl Fn(&CommandInfo) -> bool) -> Option<Self> {
        let entries = match self.entries {
            Entries::Commands(items) => {
                let kept: Vec<_> = items
                    .into_iter()
                    .filter(|command| listed(command))
                    .collect();
                if kept.is_empty() {
                    return None;
                }
                Entries::Commands(kept)
            }
            macros @ Entries::Macros(_) => {
                return Some(Self {
                    entries: macros,
                    ..self
                });
            }
        };
        Some(Self {
            entries,
            selected: 0,
        })
    }

    /// The Macros of `stored`, which is sorted by name, whose names start with the partial name
    /// in `text` (see [`macro_name_prefix`]), ignoring case, in that order. With no Macros at all
    /// the one entry is [`MacroEntry::New`]. `None` when `text` has no partial name or none
    /// matches.
    pub fn for_macros(text: &str, stored: &[Macro]) -> Option<Self> {
        let prefix = folded_name(macro_name_prefix(text)?);
        let entries = if stored.is_empty() {
            vec![MacroEntry::New]
        } else {
            stored
                .iter()
                .filter(|listed| folded_name(&listed.name).starts_with(&prefix))
                .map(|listed| MacroEntry::Stored {
                    name: listed.name.clone(),
                    first_line: listed
                        .template
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                })
                .collect()
        };
        (!entries.is_empty()).then_some(Self {
            entries: Entries::Macros(entries),
            selected: 0,
        })
    }

    pub fn entries(&self) -> &Entries {
        &self.entries
    }

    /// The commands listed, in the order shown. Empty when Macros are listed.
    pub fn commands(&self) -> &[&'static CommandInfo] {
        match &self.entries {
            Entries::Commands(items) => items,
            Entries::Macros(_) => &[],
        }
    }

    /// The Macros listed, in the order shown. Empty when commands are listed.
    pub fn macros(&self) -> &[MacroEntry] {
        match &self.entries {
            Entries::Commands(_) => &[],
            Entries::Macros(entries) => entries,
        }
    }

    fn len(&self) -> usize {
        match &self.entries {
            Entries::Commands(items) => items.len(),
            Entries::Macros(entries) => entries.len(),
        }
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// The selected command, or `None` when Macros are listed.
    pub fn selected_command(&self) -> Option<&'static CommandInfo> {
        self.commands().get(self.selected).copied()
    }

    /// Moves the selection by `delta`, wrapping around the ends.
    pub fn move_selection(&mut self, delta: isize) {
        self.selected = wrapped_index(self.selected, delta, self.len());
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.len() - 1);
    }

    /// What accepting the selected suggestion with `key` does when the composer holds `text`.
    ///
    /// A command that `text` already names runs. A Macro whose name equals the partial name in
    /// `text`, ignoring case, runs on [`AcceptKey::Submit`], which submits `text` as typed. Any
    /// other Macro is filled in as `/macro <name> `, and so is every Macro on
    /// [`AcceptKey::Fill`].
    pub fn accept(&self, text: &str, key: AcceptKey) -> Acceptance {
        match &self.entries {
            Entries::Commands(items) => {
                let command = items[self.selected];
                if command.name == text || command.aliases.contains(&text) {
                    Acceptance::Run
                } else {
                    Acceptance::Fill(command.name.to_owned())
                }
            }
            Entries::Macros(entries) => match &entries[self.selected] {
                MacroEntry::Stored { name, .. } => {
                    let typed_in_full = macro_name_prefix(text)
                        .is_some_and(|prefix| folded_name(prefix) == folded_name(name));
                    if typed_in_full && key == AcceptKey::Submit {
                        Acceptance::Run
                    } else {
                        Acceptance::Fill(format!("{MACRO_COMMAND} {name} "))
                    }
                }
                MacroEntry::New => Acceptance::NewMacro,
            },
        }
    }
}

/// The index `delta` rows from `selected` in a drawer listing `len` rows, wrapping around the
/// ends. 0 when the drawer lists nothing.
pub(crate) fn wrapped_index(selected: usize, delta: isize, len: usize) -> usize {
    let count = isize::try_from(len).unwrap_or(isize::MAX);
    if count == 0 {
        return 0;
    }
    let moved = (isize::try_from(selected).unwrap_or(0) + delta).rem_euclid(count);
    usize::try_from(moved).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_selection_wraps_around_both_ends_and_an_empty_list_stays_at_zero() {
        assert_eq!(wrapped_index(0, -1, 3), 2);
        assert_eq!(wrapped_index(2, 1, 3), 0);
        assert_eq!(wrapped_index(1, 1, 3), 2);
        assert_eq!(wrapped_index(0, 1, 0), 0);
    }

    fn names(suggestions: &Suggestions) -> Vec<&'static str> {
        suggestions.commands().iter().map(|c| c.name).collect()
    }

    fn stored(name: &str, template: &str) -> Macro {
        Macro {
            name: name.to_owned(),
            template: template.to_owned(),
        }
    }

    fn macro_names(suggestions: &Suggestions) -> Vec<&str> {
        suggestions
            .macros()
            .iter()
            .map(|entry| match entry {
                MacroEntry::Stored { name, .. } => name.as_str(),
                MacroEntry::New => "New macro...",
            })
            .collect()
    }

    #[test]
    fn a_lone_slash_suggests_every_command() {
        let suggestions = Suggestions::for_text("/").expect("suggestions");
        assert_eq!(suggestions.commands().len(), commands::COMMANDS.len());
    }

    #[test]
    fn a_prefix_of_a_name_or_an_alias_narrows_the_list() {
        assert_eq!(
            names(&Suggestions::for_text("/ret").unwrap()).first(),
            Some(&"/retry")
        );
        assert_eq!(
            names(&Suggestions::for_text("/con").unwrap()).first(),
            Some(&"/continue"),
            "/cont is an alias of /continue"
        );
    }

    #[test]
    fn keeping_drops_the_commands_refused_and_nothing_when_none_is_left() {
        let all = Suggestions::for_text("/").expect("suggestions");
        let kept = all
            .keeping(|command| command.name != "/next")
            .expect("some are kept");
        assert_eq!(kept.commands().len(), commands::COMMANDS.len() - 1);
        assert!(!names(&kept).contains(&"/next"));

        let next = Suggestions::for_text("/nex").expect("/next matches");
        assert_eq!(next.keeping(|command| command.name != "/next"), None);
    }

    #[test]
    fn a_word_from_a_description_finds_its_command_in_any_case() {
        let named = names(&Suggestions::for_text("/EMPTY").unwrap());
        assert_eq!(named, ["/clear"], "only /clear says \"empty\"");
    }

    #[test]
    fn text_that_is_not_a_command_name_being_typed_suggests_nothing() {
        assert_eq!(Suggestions::for_text("hello"), None);
        assert_eq!(Suggestions::for_text("/zzz"), None);
        assert_eq!(Suggestions::for_text("/clear now"), None);
        assert_eq!(Suggestions::for_text("//clear"), None);
        assert_eq!(Suggestions::for_text(""), None);
    }

    #[test]
    fn the_selection_wraps_in_both_directions() {
        let mut suggestions = Suggestions::for_text("/c").unwrap();
        let last = suggestions.commands().last().unwrap().name;
        suggestions.move_selection(-1);
        assert_eq!(suggestions.selected_command().unwrap().name, last);
        suggestions.move_selection(1);
        assert_eq!(suggestions.selected_command().unwrap().name, "/continue");
    }

    #[test]
    fn accepting_fills_a_partial_name_and_runs_a_complete_one() {
        let suggestions = Suggestions::for_text("/co").unwrap();
        assert_eq!(
            suggestions.accept("/co", AcceptKey::Submit),
            Acceptance::Fill("/continue".to_owned())
        );
        assert_eq!(
            suggestions.accept("/cont", AcceptKey::Submit),
            Acceptance::Run,
            "an alias of the selected command is complete"
        );
        assert_eq!(
            suggestions.accept("/continue", AcceptKey::Submit),
            Acceptance::Run
        );
    }

    #[test]
    fn a_partial_name_after_macro_or_its_alias_is_the_macro_prefix() {
        assert_eq!(macro_name_prefix("/macro "), Some(""));
        assert_eq!(macro_name_prefix("/m "), Some(""));
        assert_eq!(macro_name_prefix("/macro gr"), Some("gr"));
        assert_eq!(macro_name_prefix("/m GR"), Some("GR"));
    }

    #[test]
    fn text_that_is_not_a_macro_name_being_typed_has_no_macro_prefix() {
        for text in [
            "",
            "/macro",
            "/m",
            "/macro\tgr",
            "/macro greet ",
            "/macro greet Ada",
            "/macro  greet",
            "/mac gr",
            "macro gr",
            "//macro gr",
            "/clear gr",
        ] {
            assert_eq!(macro_name_prefix(text), None, "{text:?}");
        }
    }

    #[test]
    fn macros_whose_names_start_with_the_prefix_are_listed_in_order_ignoring_case() {
        let library = [
            stored("Greet", "Hello {{1}}\nsecond line"),
            stored("grumble", "Ugh"),
            stored("summary", "Sum"),
        ];
        let all = Suggestions::for_macros("/macro ", &library).expect("suggestions");
        assert_eq!(macro_names(&all), ["Greet", "grumble", "summary"]);
        let filtered = Suggestions::for_macros("/m GR", &library).expect("suggestions");
        assert_eq!(macro_names(&filtered), ["Greet", "grumble"]);
        assert_eq!(
            filtered.macros()[0],
            MacroEntry::Stored {
                name: "Greet".to_owned(),
                first_line: "Hello {{1}}".to_owned()
            },
            "a row shows the first line of the template"
        );
        assert_eq!(Suggestions::for_macros("/m x", &library), None);
        assert_eq!(Suggestions::for_macros("/macro greet ", &library), None);
    }

    #[test]
    fn without_macros_the_list_offers_a_new_one_whatever_is_typed() {
        for text in ["/macro ", "/m anything"] {
            let suggestions = Suggestions::for_macros(text, &[]).expect("suggestions");
            assert_eq!(suggestions.macros(), [MacroEntry::New]);
            assert_eq!(
                suggestions.accept(text, AcceptKey::Submit),
                Acceptance::NewMacro
            );
        }
    }

    #[test]
    fn accepting_a_partial_macro_name_fills_it_for_arguments() {
        let library = [stored("greet", "Hello"), stored("grumble", "Ugh")];
        let mut suggestions = Suggestions::for_macros("/m gr", &library).expect("suggestions");
        assert_eq!(
            suggestions.accept("/m gr", AcceptKey::Submit),
            Acceptance::Fill("/macro greet ".to_owned())
        );
        suggestions.move_selection(1);
        assert_eq!(
            suggestions.accept("/m gr", AcceptKey::Submit),
            Acceptance::Fill("/macro grumble ".to_owned())
        );
    }

    #[test]
    fn enter_on_a_macro_typed_in_full_runs_it_and_tab_still_fills_it() {
        let library = [stored("Greet", "Hello"), stored("greeting", "Hi")];
        let suggestions = Suggestions::for_macros("/macro GREET", &library).expect("suggestions");
        assert_eq!(suggestions.macros().len(), 2);
        assert_eq!(
            suggestions.accept("/macro GREET", AcceptKey::Submit),
            Acceptance::Run,
            "the highlighted Macro is named in full, in another case"
        );
        assert_eq!(
            suggestions.accept("/macro GREET", AcceptKey::Fill),
            Acceptance::Fill("/macro Greet ".to_owned())
        );
    }

    #[test]
    fn enter_on_a_partial_macro_name_fills_it() {
        let library = [stored("Greet", "Hello")];
        let suggestions = Suggestions::for_macros("/m gre", &library).expect("suggestions");
        assert_eq!(
            suggestions.accept("/m gre", AcceptKey::Submit),
            Acceptance::Fill("/macro Greet ".to_owned())
        );
    }
}
