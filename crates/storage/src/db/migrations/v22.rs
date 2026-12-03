//! v22 moves the Macros into the database (ADR-0021): a table keyed by the folded name, filled
//! with the `[macros]` table of `config.toml`.
//!
//! Every entry is kept, its template as written whether or not it is valid. The 3.x table is a
//! map with no order, so names are taken in byte order of the original name. A name that breaks
//! the name rule is rewritten to the nearest valid name, and a name equal to an earlier one
//! ignoring case gets the first free `-N` suffix from `-2`. Each rename is logged.

use std::collections::{HashMap, HashSet};

use adamantine_core::macros::{Macro, MacroNameError, check_macro_name};
use adamantine_core::text::{first_free_name, folded_name};
use rusqlite::Connection;

use super::{MigrationInputs, query_error};
use crate::db::macros;
use crate::error::Result;

pub(super) const VERSION: i64 = 22;

/// What an empty 3.x name is stored as.
const EMPTY_NAME_REPLACEMENT: &str = "macro";

/// One entry of a 3.x `[macros]` table as the import stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyMacro {
    /// The entry's name in the 3.x table.
    pub original_name: String,
    /// The row the import stores for it.
    pub stored: Macro,
    /// The rule the original name broke, when it broke one: an empty name became `macro`, and
    /// each whitespace run of any other became `-`.
    pub name_error: Option<MacroNameError>,
    /// Whether that name was taken ignoring case by an earlier entry, and so got a `-N` suffix.
    pub suffixed: bool,
}

impl LegacyMacro {
    /// Whether the import stores the entry under another name than the 3.x table gave it.
    pub fn is_renamed(&self) -> bool {
        self.stored.name != self.original_name
    }

    /// Why the entry was renamed, as a log field, or `None` when it keeps its 3.x name.
    fn rename_reason(&self) -> Option<&'static str> {
        match (self.name_error, self.suffixed) {
            (None, false) => None,
            (None, true) => Some("case_collision"),
            (Some(MacroNameError::Empty), false) => Some("empty"),
            (Some(MacroNameError::Empty), true) => Some("empty_and_case_collision"),
            (Some(MacroNameError::Whitespace), false) => Some("whitespace"),
            (Some(MacroNameError::Whitespace), true) => Some("whitespace_and_case_collision"),
        }
    }
}

/// The rows the import stores for the 3.x `[macros]` table `table` (name to template), in byte
/// order of the original name. A pure function of `table`, so a caller can tell what an import
/// of the same table did.
pub fn legacy_macros(table: &HashMap<String, String>) -> Vec<LegacyMacro> {
    let mut entries: Vec<(&String, &String)> = table.iter().collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
    let mut taken = HashSet::new();
    entries
        .into_iter()
        .map(|(original, template)| {
            let name_error = check_macro_name(original).err();
            let base = match name_error {
                None => original.clone(),
                Some(MacroNameError::Empty) => EMPTY_NAME_REPLACEMENT.to_owned(),
                Some(MacroNameError::Whitespace) => dashed(original),
            };
            let name = first_free_name(
                base.clone(),
                |number| format!("{base}-{number}"),
                |candidate| taken.contains(&folded_name(candidate)),
            );
            taken.insert(folded_name(&name));
            LegacyMacro {
                original_name: original.clone(),
                suffixed: name != base,
                stored: Macro {
                    name,
                    template: template.clone(),
                },
                name_error,
            }
        })
        .collect()
}

/// `name` with each run of whitespace replaced by one `-`.
fn dashed(name: &str) -> String {
    let mut dashed = String::with_capacity(name.len());
    let mut in_run = false;
    for character in name.chars() {
        if character.is_whitespace() {
            if !in_run {
                dashed.push('-');
            }
            in_run = true;
        } else {
            dashed.push(character);
            in_run = false;
        }
    }
    dashed
}

pub(super) fn migrate(conn: &Connection, inputs: &MigrationInputs) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE macros (
            name TEXT NOT NULL,
            name_key TEXT NOT NULL,
            template TEXT NOT NULL
        );
        CREATE UNIQUE INDEX idx_macros_name_key ON macros(name_key);",
    )
    .map_err(query_error("failed to create the macro table"))?;
    for entry in legacy_macros(&inputs.macros) {
        macros::insert(conn, &entry.stored)?;
        if let Some(reason) = entry.rename_reason() {
            tracing::warn!(
                original = entry.original_name.as_str(),
                renamed = entry.stored.name.as_str(),
                reason,
                "macro_migration.renamed"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use adamantine_core::macros::{Macro, MacroNameError};

    use crate::db::{Database, MigrationInputs};

    use super::{LegacyMacro, legacy_macros};

    fn table(entries: &[(&str, &str)]) -> HashMap<String, String> {
        entries
            .iter()
            .map(|(name, template)| ((*name).to_owned(), (*template).to_owned()))
            .collect()
    }

    fn entry(
        original: &str,
        name: &str,
        template: &str,
        name_error: Option<MacroNameError>,
        suffixed: bool,
    ) -> LegacyMacro {
        LegacyMacro {
            original_name: original.to_owned(),
            stored: Macro {
                name: name.to_owned(),
                template: template.to_owned(),
            },
            name_error,
            suffixed,
        }
    }

    #[test]
    fn names_are_taken_in_byte_order_and_a_case_collision_gets_the_first_free_suffix() {
        let legacy = table(&[
            ("tr", "lower"),
            ("TR", "upper"),
            ("Tr", "title"),
            ("TR-2", "taken first"),
        ]);

        assert_eq!(
            legacy_macros(&legacy),
            [
                entry("TR", "TR", "upper", None, false),
                entry("TR-2", "TR-2", "taken first", None, false),
                entry("Tr", "Tr-3", "title", None, true),
                entry("tr", "tr-4", "lower", None, true),
            ]
        );
    }

    #[test]
    fn a_name_that_breaks_the_rule_is_rewritten_and_then_suffixed_when_taken() {
        let legacy = table(&[
            ("", "empty"),
            ("Macro", "taken by the empty one's new name"),
            ("two  words\there", "spaced"),
            (" \t", "blank"),
            (" lead", "leading space"),
            ("Two-Words-Here", "plain"),
        ]);

        assert_eq!(
            legacy_macros(&legacy),
            [
                entry("", "macro", "empty", Some(MacroNameError::Empty), false),
                entry(" \t", "macro-2", "blank", Some(MacroNameError::Empty), true),
                entry(
                    " lead",
                    "-lead",
                    "leading space",
                    Some(MacroNameError::Whitespace),
                    false
                ),
                entry(
                    "Macro",
                    "Macro-3",
                    "taken by the empty one's new name",
                    None,
                    true
                ),
                entry("Two-Words-Here", "Two-Words-Here", "plain", None, false),
                entry(
                    "two  words\there",
                    "two-words-here-2",
                    "spaced",
                    Some(MacroNameError::Whitespace),
                    true
                ),
            ]
        );
    }

    #[test]
    fn the_import_stores_every_entry_with_its_template_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let inputs = MigrationInputs {
            macros: table(&[
                ("ok", "{{1}} and {{2}}"),
                ("bad", "{{0}} {{x}"),
                ("a b", "{{}}"),
            ]),
            ..MigrationInputs::default()
        };

        let db = Database::open_with_inputs(&dir.path().join("data.db"), None, &inputs).unwrap();

        let stored = |name: &str, template: &str| Macro {
            name: name.to_owned(),
            template: template.to_owned(),
        };
        assert_eq!(
            db.list_macros().unwrap(),
            [
                stored("a-b", "{{}}"),
                stored("bad", "{{0}} {{x}"),
                stored("ok", "{{1}} and {{2}}"),
            ]
        );
    }
}
