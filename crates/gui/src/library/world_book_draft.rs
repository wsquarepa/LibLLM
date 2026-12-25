//! What the World book editor edits, and what it says about an entry: the draft a save stores,
//! an entry's row label, the filter's match and the name a new book starts with.

use adamantine_core::text::{first_free_name, folded_name};
use adamantine_core::worldinfo::{Entry, WorldBook};
use uuid::Uuid;

pub(crate) const NEW_BOOK_NAME: &str = "New World book";
const NO_KEYS: &str = "No keys";

/// What a save stores. `id` is `None` for a book that does not exist yet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WorldBookDraft {
    pub(crate) id: Option<Uuid>,
    pub(crate) name: String,
    pub(crate) entries: Vec<Entry>,
}

impl WorldBookDraft {
    pub(crate) fn stored(id: Uuid, book: WorldBook) -> Self {
        Self {
            id: Some(id),
            name: book.name,
            entries: book.entries,
        }
    }

    /// An empty book named [`NEW_BOOK_NAME`], with a number after it when `taken` holds that
    /// name in any capitalisation.
    pub(crate) fn blank<'a>(taken: impl IntoIterator<Item = &'a str>) -> Self {
        let taken: Vec<String> = taken.into_iter().map(folded_name).collect();
        let name = first_free_name(
            NEW_BOOK_NAME.to_owned(),
            |number| format!("{NEW_BOOK_NAME} {number}"),
            |candidate| taken.contains(&folded_name(candidate)),
        );
        Self {
            id: None,
            name,
            entries: Vec::new(),
        }
    }

    pub(crate) fn book(&self) -> WorldBook {
        WorldBook {
            name: self.name.clone(),
            entries: self.entries.clone(),
        }
    }
}

/// How an entry with `title` and `keys` is named in a list: its title, else its keys, else
/// "No keys".
pub(crate) fn entry_name(title: &str, keys: &[String]) -> String {
    if !title.is_empty() {
        return title.to_owned();
    }
    let keys: Vec<&str> = keys
        .iter()
        .map(String::as_str)
        .filter(|key| !key.is_empty())
        .collect();
    if keys.is_empty() {
        NO_KEYS.to_owned()
    } else {
        keys.join(", ")
    }
}

/// What a row announces: the entry's name and place, and ", disabled" and ", never activates"
/// where they apply. `position` counts from 0.
pub(super) fn entry_label(entry: &Entry, position: usize, total: usize) -> String {
    let mut label = format!(
        "{}, entry {} of {total}",
        entry_name(&entry.title, &entry.keys),
        position + 1
    );
    if !entry.enabled {
        label.push_str(", disabled");
    }
    if entry.never_activates() {
        label.push_str(", never activates");
    }
    label
}

/// Whether the filter `query` keeps the entry: it is a substring, in any capitalisation, of the
/// title or of a key.
pub(super) fn entry_matches(entry: &Entry, query: &str) -> bool {
    let query = query.to_lowercase();
    std::iter::once(&entry.title)
        .chain(&entry.keys)
        .chain(&entry.secondary_keys)
        .any(|text| text.to_lowercase().contains(&query))
}

/// Why the entry never activates and what helps against that, as the form's hint says it, or
/// `None` when it can.
pub(super) fn never_activates_hint(entry: &Entry) -> Option<String> {
    if !entry.never_activates() {
        return None;
    }
    let keyless = entry.keys.iter().all(String::is_empty);
    let hint = match (keyless, entry.depth == 0) {
        (true, true) => {
            "Never activates without a key and at depth 0. Fix both or turn on Constant."
        }
        (true, false) => "Never activates without a key. Add one or turn on Constant.",
        (false, _) => "Never activates at depth 0. Raise the depth or turn on Constant.",
    };
    Some(hint.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, keys: &[&str]) -> Entry {
        Entry {
            title: title.to_owned(),
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            ..Entry::blank()
        }
    }

    #[test]
    fn a_new_book_is_named_after_the_first_free_number() {
        let name = |taken: &[&str]| WorldBookDraft::blank(taken.iter().copied()).name;

        assert_eq!(name(&[]), "New World book");
        assert_eq!(name(&["new WORLD book"]), "New World book 2");
        assert_eq!(
            name(&["New World book", "New World book 2", "New World book 4"]),
            "New World book 3"
        );
    }

    #[test]
    fn a_row_announces_its_name_place_and_what_marks_it() {
        let titled = entry("Harbour", &["docks"]);
        let keyed = entry("", &["a", "b"]);
        let keyless = entry("", &[]);
        let disabled = Entry {
            enabled: false,
            ..entry("Off", &["x"])
        };

        assert_eq!(entry_label(&titled, 0, 4), "Harbour, entry 1 of 4");
        assert_eq!(entry_label(&keyed, 1, 4), "a, b, entry 2 of 4");
        assert_eq!(
            entry_label(&keyless, 2, 4),
            "No keys, entry 3 of 4, never activates"
        );
        assert_eq!(entry_label(&disabled, 3, 4), "Off, entry 4 of 4, disabled");
    }

    #[test]
    fn the_filter_matches_titles_and_keys_in_any_capitalisation() {
        let harbour = Entry {
            secondary_keys: vec!["Ships".to_owned()],
            ..entry("Harbour", &["docks"])
        };

        assert!(entry_matches(&harbour, "HARB"));
        assert!(entry_matches(&harbour, "dock"));
        assert!(entry_matches(&harbour, "ship"));
        assert!(!entry_matches(&harbour, "lighthouse"));
        assert!(entry_matches(&harbour, ""));
    }

    #[test]
    fn the_hint_names_each_reason_an_entry_never_activates() {
        let hint = |entry: &Entry| never_activates_hint(entry);

        assert_eq!(hint(&entry("", &["key"])), None);
        assert_eq!(
            hint(&entry("", &[])).as_deref(),
            Some("Never activates without a key. Add one or turn on Constant.")
        );
        assert_eq!(
            hint(&Entry {
                depth: 0,
                ..entry("", &["key"])
            })
            .as_deref(),
            Some("Never activates at depth 0. Raise the depth or turn on Constant.")
        );
        assert_eq!(
            hint(&Entry {
                depth: 0,
                ..entry("", &[])
            })
            .as_deref(),
            Some("Never activates without a key and at depth 0. Fix both or turn on Constant.")
        );
        assert_eq!(
            hint(&Entry {
                constant: true,
                ..entry("", &[])
            }),
            None
        );
    }
}
