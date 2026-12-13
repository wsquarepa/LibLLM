//! What moving the 3.x `[macros]` table into the database leaves the user to hear (ADR-0021),
//! and the config rewrite that removes the table once the import has committed.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use adamantine_core::macros::Macro;
use adamantine_core::text::error_chain;
use adamantine_storage::db::{Database, LegacyMacro, legacy_macros};

/// The `[macros]` entries one open of the database renamed or did not import.
#[derive(Debug)]
pub struct MacroMigrationReport {
    /// The entries the import run by this open stored under another name, in byte order of the
    /// original name.
    pub renamed: Vec<LegacyMacro>,
    /// The entries of a `[macros]` table found after the import, removed from `config.toml`, that
    /// the database holds neither under their own name nor under the name the import would give
    /// them, with the same template. In byte order of the name.
    pub unheld: Vec<Macro>,
}

impl MacroMigrationReport {
    /// The report, or `None` when it has nothing to say.
    pub(crate) fn of(renamed: Vec<LegacyMacro>, unheld: Vec<Macro>) -> Option<Self> {
        (!renamed.is_empty() || !unheld.is_empty()).then_some(Self { renamed, unheld })
    }

    /// One sentence for each rename, then one for each entry not imported, as `admc` and the
    /// desktop app say them.
    pub fn lines(&self) -> Vec<String> {
        let renames = self.renamed.iter().map(|entry| {
            let reasons: Vec<String> = entry
                .name_error
                .map(|error| error.to_string())
                .into_iter()
                .chain(entry.suffixed.then(|| SUFFIX_REASON.to_owned()))
                .collect();
            format!(
                "Macro {:?} was imported as {:?}: {}",
                entry.original_name,
                entry.stored.name,
                reasons.join(", and ")
            )
        });
        let unheld = self.unheld.iter().map(|entry| {
            format!(
                "Macro {:?} (template {:?}) was removed from config.toml without being imported: \
                 macros are kept in the database now, so add it again in the desktop app's Library › Macros",
                entry.name, entry.template
            )
        });
        renames.chain(unheld).collect()
    }
}

const SUFFIX_REASON: &str = "an earlier macro has that name, ignoring case";

/// The entries the import of `table` stores under another name. Only an open whose migrations
/// ran that import reports them.
pub(crate) fn renames(table: &HashMap<String, String>) -> Vec<LegacyMacro> {
    legacy_macros(table)
        .into_iter()
        .filter(LegacyMacro::is_renamed)
        .collect()
}

/// Drops the `[macros]` table from `config`. The database has committed the import by now, so
/// nothing is imported from the table; each entry `database` does not hold is logged and
/// returned, once the file without the table is written. A table that cannot be read as 3.x
/// macros, or compared because the stored Macros cannot be read, is logged and kept, so no entry
/// goes unreported; a file that cannot be read, parsed or replaced is logged and left for the next
/// open to retry.
pub(crate) fn remove_config_macros(config: &Path, database: &Database) -> Vec<Macro> {
    let mut unheld = Vec::new();
    let rewritten = adamantine_config::rewrite_config(config, |document| {
        let Some(found) = adamantine_config::legacy_macro_table(config, document) else {
            return false;
        };
        let found = found.inspect_err(|error| {
            tracing::warn!(error = %error_chain(error), "macro_migration.config_table_unreadable");
        });
        let stored = database.list_macros().inspect_err(|error| {
            tracing::warn!(error = %error_chain(error), "macro_migration.stored_macros_unreadable");
        });
        let (Ok(found), Ok(stored)) = (found, stored) else {
            return false;
        };
        unheld = unheld_entries(&found, &stored);
        document.remove(adamantine_config::LEGACY_MACROS_KEY);
        true
    });
    match rewritten {
        Ok(()) => {
            for entry in &unheld {
                tracing::warn!(
                    name = entry.name.as_str(),
                    "macro_migration.config_entry_not_imported"
                );
            }
            unheld
        }
        Err(error) => {
            tracing::warn!(error = %error_chain(&error), "macro_migration.config_rewrite_failed");
            Vec::new()
        }
    }
}

/// The entries of `found` that `stored` holds neither under their own name nor under the name
/// the import gives them, with the same template.
fn unheld_entries(found: &HashMap<String, String>, stored: &[Macro]) -> Vec<Macro> {
    let held: HashSet<(&str, &str)> = stored
        .iter()
        .map(|row| (row.name.as_str(), row.template.as_str()))
        .collect();
    legacy_macros(found)
        .into_iter()
        .filter(|entry| {
            let template = entry.stored.template.as_str();
            !held.contains(&(entry.original_name.as_str(), template))
                && !held.contains(&(entry.stored.name.as_str(), template))
        })
        .map(|entry| Macro {
            name: entry.original_name,
            template: entry.stored.template,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use adamantine_core::macros::{Macro, MacroNameError};
    use adamantine_storage::db::LegacyMacro;
    use adamantine_storage::db::migrations::rewind::rewind_schema;

    use super::MacroMigrationReport;
    use crate::data_dir::{open_plaintext, set_up_plaintext};

    const KEPT_CONFIG: &str = "# Keep this comment\napi_url = \"http://example.test/v1\"\n";

    const LEGACY_MACROS: &str = r#"
[macros]
tr = "Translate {{1}} to {{2}}: {{3..}}"
TR = "{{0}} is not valid"
"two words" = "{{}}"
"" = "empty name"
"#;

    fn stored(name: &str, template: &str) -> Macro {
        Macro {
            name: name.to_owned(),
            template: template.to_owned(),
        }
    }

    fn imported() -> Vec<Macro> {
        vec![
            stored("macro", "empty name"),
            stored("TR", "{{0}} is not valid"),
            stored("tr-2", "Translate {{1}} to {{2}}: {{3..}}"),
            stored("two-words", "{{}}"),
        ]
    }

    fn renamed(original: &str, name: &str, template: &str) -> (String, String, String) {
        (original.to_owned(), name.to_owned(), template.to_owned())
    }

    fn renames(report: &MacroMigrationReport) -> Vec<(String, String, String)> {
        report
            .renamed
            .iter()
            .map(|entry: &LegacyMacro| {
                renamed(
                    &entry.original_name,
                    &entry.stored.name,
                    &entry.stored.template,
                )
            })
            .collect()
    }

    /// Turns the database of `dir` back into one the macro import has yet to run on.
    fn rewind_before_macro_import(dir: &Path) {
        let connection = rusqlite::Connection::open(dir.join("data.db")).unwrap();
        rewind_schema(&connection, 24).unwrap();
    }

    fn upgrade_with_legacy_macros(dir: &Path) {
        drop(set_up_plaintext(dir).unwrap());
        rewind_before_macro_import(dir);
        fs::write(
            dir.join("config.toml"),
            format!("{KEPT_CONFIG}{LEGACY_MACROS}"),
        )
        .unwrap();
    }

    #[test]
    fn upgrading_imports_every_macro_removes_the_table_and_reports_each_rename() {
        let dir = tempfile::tempdir().unwrap();
        upgrade_with_legacy_macros(dir.path());

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(opened.database.list_macros().unwrap(), imported());
        assert_eq!(
            fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            KEPT_CONFIG
        );
        let report = opened
            .report
            .macro_migration
            .expect("the renames are reported");
        assert_eq!(
            renames(&report),
            [
                renamed("", "macro", "empty name"),
                renamed("tr", "tr-2", "Translate {{1}} to {{2}}: {{3..}}"),
                renamed("two words", "two-words", "{{}}"),
            ]
        );
        assert!(report.unheld.is_empty());
        assert_eq!(
            report.lines(),
            [
                r#"Macro "" was imported as "macro": a macro needs a name"#,
                r#"Macro "tr" was imported as "tr-2": an earlier macro has that name, ignoring case"#,
                r#"Macro "two words" was imported as "two-words": a macro name cannot contain whitespace"#,
            ]
        );
    }

    #[test]
    fn a_macro_table_a_failed_rewrite_left_is_removed_on_the_next_open_and_nothing_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        upgrade_with_legacy_macros(dir.path());
        drop(open_plaintext(dir.path()).unwrap());
        let config = dir.path().join("config.toml");
        fs::write(&config, format!("{KEPT_CONFIG}{LEGACY_MACROS}")).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(opened.database.list_macros().unwrap(), imported());
        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
        assert!(opened.report.macro_migration.is_none());
    }

    #[test]
    fn a_macro_table_added_after_the_import_is_removed_and_only_the_entries_not_held_are_reported()
    {
        let dir = tempfile::tempdir().unwrap();
        let db = set_up_plaintext(dir.path()).unwrap().database;
        db.insert_macro(&stored("held", "same")).unwrap();
        db.insert_macro(&stored("two-words", "dashed")).unwrap();
        db.insert_macro(&stored("edited", "new text")).unwrap();
        drop(db);
        let config = dir.path().join("config.toml");
        fs::write(
            &config,
            format!(
                "{KEPT_CONFIG}[macros]\nheld = \"same\"\n\"two words\" = \"dashed\"\n\
                 edited = \"old text\"\nHELD = \"other\"\nlate = \"{{{{1}}}}\"\n"
            ),
        )
        .unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(fs::read_to_string(&config).unwrap(), KEPT_CONFIG);
        assert_eq!(
            opened.database.list_macros().unwrap(),
            [
                stored("edited", "new text"),
                stored("held", "same"),
                stored("two-words", "dashed"),
            ]
        );
        let report = opened
            .report
            .macro_migration
            .expect("the unheld entries are reported");
        assert!(report.renamed.is_empty());
        assert_eq!(
            report.unheld,
            [
                stored("HELD", "other"),
                stored("edited", "old text"),
                stored("late", "{{1}}"),
            ]
        );
        assert_eq!(
            report.lines()[0],
            "Macro \"HELD\" (template \"other\") was removed from config.toml without being \
             imported: macros are kept in the database now, so add it again in the desktop \
             app's Library › Macros"
        );
    }

    #[test]
    fn a_macro_table_that_is_not_names_to_templates_stays_in_the_config_and_nothing_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        drop(set_up_plaintext(dir.path()).unwrap());
        let config = dir.path().join("config.toml");
        let unreadable = format!("{KEPT_CONFIG}[macros]\ncount = 3\n");
        fs::write(&config, &unreadable).unwrap();

        let opened = open_plaintext(dir.path()).unwrap();

        assert_eq!(fs::read_to_string(&config).unwrap(), unreadable);
        assert!(opened.report.macro_migration.is_none());
    }

    #[test]
    fn a_rename_for_two_reasons_names_both() {
        let report = MacroMigrationReport {
            renamed: adamantine_storage::db::legacy_macros(
                &[("A-b", "x"), ("a b", "y")]
                    .map(|(name, template)| (name.to_owned(), template.to_owned()))
                    .into(),
            )
            .into_iter()
            .filter(LegacyMacro::is_renamed)
            .collect(),
            unheld: Vec::new(),
        };

        assert_eq!(
            report.renamed[0].name_error,
            Some(MacroNameError::Whitespace)
        );
        assert_eq!(
            report.lines(),
            [
                r#"Macro "a b" was imported as "a-b-2": a macro name cannot contain whitespace, and an earlier macro has that name, ignoring case"#
            ]
        );
    }
}
