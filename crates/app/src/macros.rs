//! The Macro store (ADR-0021): Macros keyed by name, unique ignoring case.

use std::collections::HashSet;

use adamantine_core::text::{first_free_name, folded_name};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::worldbooks::export_file_name;

pub use adamantine_storage::db::{Macro, MacroNameError, check_macro_name};

/// The `kind` value that marks a file as a Macro file.
pub const FILE_KIND: &str = "macro";

const FALLBACK_EXPORT_STEM: &str = "macro";

/// The JSON object of a Macro file: `{"kind": "macro", "name": ..., "template": ...}`. The
/// import adapter reads it and [`export`] writes it, so the shape lives here once.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MacroFile {
    pub(crate) kind: String,
    pub(crate) name: String,
    pub(crate) template: String,
}

/// A Macro as the Library writes it to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroExport {
    pub name: String,
    /// The file name the save dialog suggests: the name, made safe to use as one.
    pub file_name: String,
    /// The Macro file's JSON.
    pub json: String,
}

#[derive(Debug, Error)]
pub enum MacroExportError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("the macro could not be written as JSON")]
    Serialize(#[from] serde_json::Error),
}

/// The Macro named `name` (ignoring case) as the file the Library exports it as. Returns
/// `MacroNotFound` when there is none.
pub fn export(db: &Database, name: &str) -> std::result::Result<MacroExport, MacroExportError> {
    let stored = find(db, name)?.ok_or_else(|| DbError::MacroNotFound {
        name: name.to_owned(),
    })?;
    let file = MacroFile {
        kind: FILE_KIND.to_owned(),
        name: stored.name,
        template: stored.template,
    };
    Ok(MacroExport {
        file_name: export_file_name(&file.name, FALLBACK_EXPORT_STEM),
        json: serde_json::to_string_pretty(&file)?,
        name: file.name,
    })
}

/// Names a copy of `source` with the first free suffix: `-copy`, then `-copy-2` and up.
/// `taken` supplies existing names, compared with the Macro store's folded name key.
pub fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<_> = taken.into_iter().map(folded_name).collect();
    let base = format!("{source}-copy");
    first_free_name(
        base.clone(),
        |number| format!("{base}-{number}"),
        |name| taken.contains(&folded_name(name)),
    )
}

/// Every Macro, by name ignoring case. Returns a database error if the rows cannot be read.
pub fn list(db: &Database) -> Result<Vec<Macro>> {
    db.list_macros()
}

/// The Macro whose name equals `name` ignoring case and surrounding whitespace, if there is one.
pub fn find(db: &Database, name: &str) -> Result<Option<Macro>> {
    db.find_macro(name)
}

/// Stores `stored` as a new Macro. Returns `InvalidMacroName` when its name breaks the name rule,
/// or `MacroNameInUse` when another Macro has the name ignoring case.
pub fn create(db: &Database, stored: &Macro) -> Result<()> {
    db.insert_macro(stored)
}

/// Replaces the Macro named `name` (ignoring case) with `stored`, which may rename it. Returns
/// `MacroNotFound`, `InvalidMacroName`, or `MacroNameInUse` when another Macro has the new name
/// ignoring case; nothing changes then.
pub fn update(db: &Database, name: &str, stored: &Macro) -> Result<()> {
    db.update_macro(name, stored)
}

/// Deletes the Macro named `name`, ignoring case. Returns `MacroNotFound`.
pub fn delete(db: &Database, name: &str) -> Result<()> {
    db.delete_macro(name)
}

#[cfg(test)]
mod tests {
    use adamantine_storage::DbError;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_macro_copy_takes_the_first_copy_name_free_ignoring_case() {
        assert_eq!(copy_name("Greet", []), "Greet-copy");
        assert_eq!(copy_name("Greet", ["GREET-COPY"]), "Greet-copy-2");
        assert_eq!(copy_name("Écho", ["éCHO-COPY"]), "Écho-copy-2");
        assert_eq!(
            copy_name("Greet", ["GREET-COPY", "greet-COPY-2", "Greet-copy-4"]),
            "Greet-copy-3",
        );
        assert_eq!(
            copy_name("Greet-copy", ["Greet-copy", "GREET-COPY-COPY"]),
            "Greet-copy-copy-2",
        );
    }

    fn database() -> (TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        (dir, db)
    }

    fn stored(name: &str, template: &str) -> Macro {
        Macro {
            name: name.to_owned(),
            template: template.to_owned(),
        }
    }

    #[test]
    fn macros_are_listed_by_name_ignoring_case_with_their_templates() {
        let (_dir, db) = database();
        for (name, template) in [("beta", "b {{1}}"), ("Alpha", "a {{}}"), ("gamma", "{{0}}")] {
            create(&db, &stored(name, template)).unwrap();
        }

        assert_eq!(
            list(&db).unwrap(),
            [
                stored("Alpha", "a {{}}"),
                stored("beta", "b {{1}}"),
                stored("gamma", "{{0}}"),
            ]
        );
    }

    #[test]
    fn an_exported_macro_is_a_kind_name_template_object_named_after_the_macro() {
        let (_dir, db) = database();
        create(&db, &stored("Greet", "Hi {{1}}\nbye")).unwrap();

        let exported = export(&db, "gREET").unwrap();

        assert_eq!(exported.name, "Greet");
        assert_eq!(exported.file_name, "Greet.json");
        let written: serde_json::Value = serde_json::from_str(&exported.json).unwrap();
        assert_eq!(
            written,
            serde_json::json!({"kind": "macro", "name": "Greet", "template": "Hi {{1}}\nbye"})
        );
    }

    #[test]
    fn exporting_a_macro_that_is_gone_says_so() {
        let (_dir, db) = database();

        let error = export(&db, "gone").unwrap_err();

        assert!(
            matches!(&error, MacroExportError::Database(DbError::MacroNotFound { name }) if name == "gone"),
            "{error:?}"
        );
    }

    #[test]
    fn a_macro_is_found_by_its_name_in_any_case() {
        let (_dir, db) = database();
        create(&db, &stored("Translate", "t {{}}")).unwrap();

        assert_eq!(
            find(&db, "tRANSLATE").unwrap(),
            Some(stored("Translate", "t {{}}"))
        );
        assert_eq!(find(&db, "translat").unwrap(), None);
    }

    #[test]
    fn a_name_taken_ignoring_case_is_refused_on_create_and_rename() {
        let (_dir, db) = database();
        create(&db, &stored("one", "1")).unwrap();
        create(&db, &stored("two", "2")).unwrap();

        let created = create(&db, &stored("ONE", "x"));
        let renamed = update(&db, "two", &stored("One", "2"));

        for result in [created, renamed] {
            assert!(
                matches!(&result, Err(DbError::MacroNameInUse { name }) if name.eq_ignore_ascii_case("one")),
                "{result:?}"
            );
        }
        assert_eq!(list(&db).unwrap(), [stored("one", "1"), stored("two", "2")]);
    }

    #[test]
    fn an_update_replaces_the_template_and_can_rename_including_a_change_of_case() {
        let (_dir, db) = database();
        create(&db, &stored("greet", "hi {{1}}")).unwrap();

        update(&db, "GREET", &stored("Greet", "hello {{1}}")).unwrap();
        assert_eq!(list(&db).unwrap(), [stored("Greet", "hello {{1}}")]);
        update(&db, "greet", &stored("salute", "hello {{1}}")).unwrap();

        assert_eq!(list(&db).unwrap(), [stored("salute", "hello {{1}}")]);
        assert_eq!(find(&db, "greet").unwrap(), None);
    }

    #[test]
    fn a_deleted_macro_is_gone_and_its_name_is_free_again() {
        let (_dir, db) = database();
        create(&db, &stored("gone", "x")).unwrap();
        create(&db, &stored("kept", "y")).unwrap();

        delete(&db, "GONE").unwrap();
        create(&db, &stored("Gone", "z")).unwrap();

        assert_eq!(
            list(&db).unwrap(),
            [stored("Gone", "z"), stored("kept", "y")]
        );
    }

    #[test]
    fn updating_or_deleting_a_missing_macro_is_refused_as_not_found() {
        let (_dir, db) = database();
        create(&db, &stored("present", "x")).unwrap();

        for result in [
            update(&db, "absent", &stored("absent", "y")),
            delete(&db, "absent"),
        ] {
            assert!(
                matches!(&result, Err(DbError::MacroNotFound { name }) if name == "absent"),
                "{result:?}"
            );
        }
        assert_eq!(list(&db).unwrap(), [stored("present", "x")]);
    }

    #[test]
    fn a_name_that_breaks_the_rule_is_refused_on_create_and_update() {
        let (_dir, db) = database();
        create(&db, &stored("valid", "x")).unwrap();

        let results = [
            create(&db, &stored("two words", "x")),
            create(&db, &stored("  ", "x")),
            update(&db, "valid", &stored("tab\there", "x")),
            update(&db, "valid", &stored("", "x")),
        ];

        let reasons: Vec<_> = results
            .iter()
            .map(|result| match result {
                Err(DbError::InvalidMacroName { reason, .. }) => *reason,
                other => panic!("expected an invalid name, got {other:?}"),
            })
            .collect();
        assert_eq!(
            reasons,
            [
                MacroNameError::Whitespace,
                MacroNameError::Empty,
                MacroNameError::Whitespace,
                MacroNameError::Empty,
            ]
        );
        assert_eq!(list(&db).unwrap(), [stored("valid", "x")]);
    }

    #[test]
    fn a_name_is_valid_when_it_is_not_empty_and_holds_no_whitespace() {
        assert_eq!(check_macro_name("tr"), Ok(()));
        assert_eq!(check_macro_name("é-{x}_1"), Ok(()));
        assert_eq!(check_macro_name(""), Err(MacroNameError::Empty));
        assert_eq!(check_macro_name(" \t\n"), Err(MacroNameError::Empty));
        assert_eq!(check_macro_name("a b"), Err(MacroNameError::Whitespace));
        assert_eq!(check_macro_name(" lead"), Err(MacroNameError::Whitespace));
        assert_eq!(
            check_macro_name("nb\u{a0}sp"),
            Err(MacroNameError::Whitespace)
        );
    }
}
