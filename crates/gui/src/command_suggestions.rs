//! The slash commands listed on the composer card while a command name is being typed.

use adamantine_core::commands::{self, CommandInfo};

/// The commands that match what is typed, with one of them selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestions {
    items: Vec<&'static CommandInfo>,
    selected: usize,
}

/// What accepting the selected suggestion does with the composer text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acceptance {
    /// The text already names the selected command: submit it.
    Run,
    /// Replace the text with this command name.
    Fill(&'static str),
}

impl Suggestions {
    /// The commands matching what follows the slash in `text`: those with a name or alias that
    /// starts with it, then those whose description contains it, ignoring case. `None` when
    /// `text` is not a command name being typed (it does not start with one slash, already has
    /// arguments, or matches nothing).
    pub fn for_text(text: &str) -> Option<Self> {
        let stem = text.strip_prefix('/')?;
        if stem.starts_with('/') || text.contains(char::is_whitespace) {
            return None;
        }
        let items = commands::matching_commands(stem);
        (!items.is_empty()).then_some(Self { items, selected: 0 })
    }

    pub fn items(&self) -> &[&'static CommandInfo] {
        &self.items
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected(&self) -> &'static CommandInfo {
        self.items[self.selected]
    }

    /// Moves the selection by `delta`, wrapping around the ends.
    pub fn move_selection(&mut self, delta: isize) {
        let count = isize::try_from(self.items.len()).unwrap_or(isize::MAX);
        let moved = (isize::try_from(self.selected).unwrap_or(0) + delta).rem_euclid(count);
        self.selected = usize::try_from(moved).unwrap_or(0);
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.items.len() - 1);
    }

    /// What accepting the selected suggestion does when the composer holds `text`.
    pub fn accept(&self, text: &str) -> Acceptance {
        let command = self.selected();
        if command.name == text || command.aliases.contains(&text) {
            Acceptance::Run
        } else {
            Acceptance::Fill(command.name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(suggestions: &Suggestions) -> Vec<&'static str> {
        suggestions.items().iter().map(|c| c.name).collect()
    }

    #[test]
    fn a_lone_slash_suggests_every_command() {
        let suggestions = Suggestions::for_text("/").expect("suggestions");
        assert_eq!(suggestions.items().len(), commands::COMMANDS.len());
    }

    #[test]
    fn a_prefix_of_a_name_or_an_alias_narrows_the_list() {
        assert_eq!(
            names(&Suggestions::for_text("/b").unwrap()).first(),
            Some(&"/branch")
        );
        assert_eq!(
            names(&Suggestions::for_text("/lor").unwrap()).first(),
            Some(&"/worldbook"),
            "/lore is an alias of /worldbook"
        );
    }

    #[test]
    fn a_word_from_a_description_finds_its_command_in_any_case() {
        let named = names(&Suggestions::for_text("/SAMPLING").unwrap());
        assert_eq!(named, ["/preset"], "only /preset says \"sampling\"");
    }

    #[test]
    fn text_that_is_not_a_command_name_being_typed_suggests_nothing() {
        assert_eq!(Suggestions::for_text("hello"), None);
        assert_eq!(Suggestions::for_text("/zzz"), None);
        assert_eq!(Suggestions::for_text("/new now"), None);
        assert_eq!(Suggestions::for_text("//new"), None);
        assert_eq!(Suggestions::for_text(""), None);
    }

    #[test]
    fn the_selection_wraps_in_both_directions() {
        let mut suggestions = Suggestions::for_text("/ne").unwrap();
        let last = suggestions.items().last().unwrap().name;
        suggestions.move_selection(-1);
        assert_eq!(suggestions.selected().name, last);
        suggestions.move_selection(1);
        assert_eq!(suggestions.selected().name, "/new");
    }

    #[test]
    fn accepting_fills_a_partial_name_and_runs_a_complete_one() {
        let mut suggestions = Suggestions::for_text("/ex").unwrap();
        assert_eq!(suggestions.accept("/ex"), Acceptance::Fill("/quit"));
        assert_eq!(
            suggestions.accept("/exit"),
            Acceptance::Run,
            "an alias of the selected command is complete"
        );
        suggestions.move_selection(1);
        assert_eq!(suggestions.accept("/exit"), Acceptance::Fill("/export"));
        assert_eq!(suggestions.accept("/export"), Acceptance::Run);
    }
}
