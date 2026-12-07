//! What the mention drawer lists while the composer holds a mention being typed: an `@` at the
//! start of a line or after whitespace, then the start of a character's name, up to the caret.

use std::ops::Range;

use adamantine_core::character::CharacterId;
use adamantine_core::text::folded_name;

/// What typing `@`, in the composer, can mention.
const MENTION_SIGN: char = '@';

/// A character the drawer offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub name: String,
    /// The cast member that choosing this inserts a mention chip for, in a group. `None` in a
    /// one-character chat, where choosing it inserts the plain name.
    pub speaker: Option<CharacterId>,
}

/// The characters whose names start with the mention being typed, with one of them selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionSuggestions {
    typed: Range<usize>,
    mentions: Vec<Mention>,
    selected: usize,
}

/// The byte range of the mention typed in `text` before `cursor`, a byte offset: from its `@`,
/// which starts a line or follows whitespace, to the caret. `None` when the caret's line holds
/// no such `@` before it.
fn typed_mention(text: &str, cursor: usize) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line = &before[line_start..];
    let at = line.rfind(MENTION_SIGN)?;
    let starts_a_word = line[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    starts_a_word.then_some(line_start + at..cursor)
}

impl MentionSuggestions {
    /// The characters of `offered`, in that order, whose names start with what follows the `@`
    /// being typed before `cursor` in `text`, ignoring case. `None` when no mention is being typed
    /// there or no name matches.
    pub fn for_text(text: &str, cursor: usize, offered: &[Mention]) -> Option<Self> {
        let typed = typed_mention(text, cursor)?;
        let prefix = folded_name(&text[typed.start + MENTION_SIGN.len_utf8()..typed.end]);
        let mentions: Vec<Mention> = offered
            .iter()
            .filter(|mention| folded_name(&mention.name).starts_with(&prefix))
            .cloned()
            .collect();
        (!mentions.is_empty()).then_some(Self {
            typed,
            mentions,
            selected: 0,
        })
    }

    /// The byte range of the `@` and what follows it, which choosing a mention replaces.
    pub fn typed(&self) -> Range<usize> {
        self.typed.clone()
    }

    /// The characters listed, in the order shown.
    pub fn mentions(&self) -> &[Mention] {
        &self.mentions
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Moves the selection by `delta`, wrapping around the ends.
    pub fn move_selection(&mut self, delta: isize) {
        let count = isize::try_from(self.mentions.len()).unwrap_or(isize::MAX);
        let moved = (isize::try_from(self.selected).unwrap_or(0) + delta).rem_euclid(count);
        self.selected = usize::try_from(moved).unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(names: &[&str]) -> Vec<Mention> {
        names
            .iter()
            .map(|name| Mention {
                name: (*name).to_owned(),
                speaker: None,
            })
            .collect()
    }

    fn listed(text: &str, cursor: usize, names: &[&str]) -> Option<Vec<String>> {
        MentionSuggestions::for_text(text, cursor, &offered(names)).map(|suggestions| {
            suggestions
                .mentions()
                .iter()
                .map(|mention| mention.name.clone())
                .collect()
        })
    }

    const CAST: &[&str] = &["Ada Lovelace", "Bob Builder", "Alan Turing"];

    #[test]
    fn a_lone_at_lists_every_character_in_order() {
        assert_eq!(
            listed("@", 1, CAST),
            Some(vec![
                "Ada Lovelace".to_owned(),
                "Bob Builder".to_owned(),
                "Alan Turing".to_owned()
            ])
        );
    }

    #[test]
    fn the_start_of_a_name_narrows_the_list_ignoring_case_and_may_hold_spaces() {
        assert_eq!(
            listed("@a", 2, CAST),
            Some(vec!["Ada Lovelace".to_owned(), "Alan Turing".to_owned()])
        );
        assert_eq!(
            listed("@ADA L", 6, CAST),
            Some(vec!["Ada Lovelace".to_owned()])
        );
    }

    #[test]
    fn a_mention_starts_a_line_or_follows_whitespace() {
        let text = "Hello @b";
        assert_eq!(
            listed(text, text.len(), CAST),
            Some(vec!["Bob Builder".to_owned()])
        );
        let text = "first line\n@b";
        assert!(listed(text, text.len(), CAST).is_some());
        let text = "mail me at someone@b";
        assert_eq!(listed(text, text.len(), CAST), None);
    }

    #[test]
    fn only_the_text_before_the_caret_counts() {
        assert_eq!(listed("@bob and more", 2, CAST).map(|l| l.len()), Some(1));
        assert_eq!(listed("x @bob", 1, CAST), None);
    }

    #[test]
    fn nothing_is_listed_once_no_name_matches_or_without_an_at() {
        assert_eq!(listed("@zed", 4, CAST), None);
        assert_eq!(listed("@ada, how are you", 17, CAST), None);
        assert_eq!(listed("hello", 5, CAST), None);
        assert_eq!(listed("@", 1, &[]), None);
    }

    #[test]
    fn the_typed_range_runs_from_the_at_to_the_caret() {
        let text = "Hi @Bo";
        let suggestions =
            MentionSuggestions::for_text(text, text.len(), &offered(CAST)).expect("Bob matches");
        assert_eq!(suggestions.typed(), 3..6);
    }

    #[test]
    fn the_selection_wraps_around_the_ends() {
        let mut suggestions =
            MentionSuggestions::for_text("@", 1, &offered(CAST)).expect("all match");
        suggestions.move_selection(-1);
        assert_eq!(suggestions.selected_index(), 2);
        suggestions.move_selection(1);
        assert_eq!(suggestions.selected_index(), 0);
    }
}
