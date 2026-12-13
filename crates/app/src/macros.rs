//! The Macro store (ADR-0021): Macros keyed by name, unique ignoring case, and running one from
//! the composer.

use std::collections::HashSet;

use adamantine_core::macros::{Macro, MacroError, expand, validate};
use adamantine_core::text::{first_free_name, folded_name};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::export_file::ExportFile;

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

#[derive(Debug, Error)]
pub enum MacroExportError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("the macro could not be written as JSON")]
    Serialize(#[from] serde_json::Error),
}

/// A Macro as the Library exports it.
#[derive(Debug)]
pub struct MacroExport {
    pub file: ExportFile,
    /// Why the template is not valid, when it is not. The file is written as stored, but
    /// importing it is refused until its template is fixed.
    pub template_error: Option<MacroError>,
}

/// The Macro named `name` (ignoring case) as the file the Library exports it as, with the error
/// of a template that is not valid, such as one the migration of 3.x macros kept as written.
/// Returns `MacroNotFound` when there is none.
pub fn export(db: &Database, name: &str) -> std::result::Result<MacroExport, MacroExportError> {
    let stored = find(db, name)?.ok_or_else(|| DbError::MacroNotFound {
        name: name.to_owned(),
    })?;
    let template_error = validate(&stored.template).err();
    let file = MacroFile {
        kind: FILE_KIND.to_owned(),
        name: stored.name,
        template: stored.template,
    };
    let json = serde_json::to_string_pretty(&file)?;
    Ok(MacroExport {
        file: ExportFile::new(file.name, json, FALLBACK_EXPORT_STEM),
        template_error,
    })
}

/// Why a typed Macro invocation sends nothing. Its message is the composer's note.
#[derive(Debug, Error)]
pub enum RunError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("Unknown macro \"{name}\".")]
    UnknownName { name: String },
    #[error(transparent)]
    Expansion(#[from] MacroError),
    /// The expansion is empty or only whitespace, which the composer would not send if typed.
    #[error("Macro \"{name}\" expanded to an empty message.")]
    EmptyExpansion { name: String },
}

/// The message the composer sends for `invocation`, its text as typed: a command word such as
/// `/macro` or `/m`, whitespace, the Macro's name (ignoring case), then the arguments. The
/// arguments are everything after the one whitespace character that follows the name, so `{{}}`
/// keeps any further whitespace.
///
/// Returns `UnknownName` when no Macro has the name, `Expansion` when its template is invalid,
/// `EmptyExpansion` when the result is blank, or `Database` when the store cannot be read.
pub fn expand_invocation(db: &Database, invocation: &str) -> std::result::Result<String, RunError> {
    let named = invocation
        .split_once(char::is_whitespace)
        .map_or("", |(_, rest)| rest.trim_start());
    let (name, arguments) = named.split_once(char::is_whitespace).unwrap_or((named, ""));
    let stored = find(db, name)?.ok_or_else(|| RunError::UnknownName {
        name: name.to_owned(),
    })?;
    let text = expand(&stored.template, arguments)?;
    if text.trim().is_empty() {
        return Err(RunError::EmptyExpansion {
            name: name.to_owned(),
        });
    }
    Ok(text)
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
/// or `NameInUse` when another Macro has the name ignoring case.
pub fn create(db: &Database, stored: &Macro) -> Result<()> {
    db.insert_macro(stored)
}

/// Replaces the Macro named `name` (ignoring case) with `stored`, which may rename it. Returns
/// `MacroNotFound`, `InvalidMacroName`, or `NameInUse` when another Macro has the new name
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
    use adamantine_core::macros::MacroNameError;
    use adamantine_storage::{DbError, ObjectKind};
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

        let MacroExport {
            file: exported,
            template_error,
        } = export(&db, "gREET").unwrap();

        assert_eq!(template_error, None);
        assert_eq!(exported.name, "Greet");
        assert_eq!(exported.file_name, "Greet.json");
        let written: serde_json::Value = serde_json::from_slice(&exported.contents).unwrap();
        assert_eq!(
            written,
            serde_json::json!({"kind": "macro", "name": "Greet", "template": "Hi {{1}}\nbye"})
        );
    }

    #[test]
    fn a_macro_with_an_invalid_template_is_exported_as_stored_with_the_template_error() {
        let (_dir, db) = database();
        create(&db, &stored("broken", "{{0}}")).unwrap();

        let exported = export(&db, "broken").unwrap();

        assert_eq!(
            exported.template_error,
            Some(MacroError::ZeroIndex {
                placeholder: "{{0}}".to_owned()
            })
        );
        let written: serde_json::Value = serde_json::from_slice(&exported.file.contents).unwrap();
        assert_eq!(written["template"], "{{0}}");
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
    fn an_invocation_expands_the_named_macro_in_any_case() {
        let (_dir, db) = database();
        create(&db, &stored("Greet", "Hi {{1}}, from {{2..}}")).unwrap();

        assert_eq!(
            expand_invocation(&db, "/macro gREET Ann  the   team").unwrap(),
            "Hi Ann, from the team"
        );
        assert_eq!(
            expand_invocation(&db, "/m\t greet Ann").unwrap(),
            "Hi Ann, from "
        );
    }

    #[test]
    fn an_invocation_drops_only_the_one_separator_after_the_name() {
        let (_dir, db) = database();
        create(&db, &stored("say", "[{{}}]")).unwrap();

        assert_eq!(expand_invocation(&db, "/m say  a  b ").unwrap(), "[ a  b ]");
        assert_eq!(expand_invocation(&db, "/m say\n\tx").unwrap(), "[\tx]");
        assert_eq!(expand_invocation(&db, "/m say").unwrap(), "[]");
    }

    #[test]
    fn an_invocation_of_an_unknown_macro_names_it() {
        let (_dir, db) = database();

        let error = expand_invocation(&db, "/macro nope arg").unwrap_err();

        assert!(
            matches!(&error, RunError::UnknownName { name } if name == "nope"),
            "{error:?}"
        );
        assert_eq!(error.to_string(), "Unknown macro \"nope\".");
    }

    #[test]
    fn an_invocation_of_an_invalid_template_gives_the_template_error() {
        let (_dir, db) = database();
        create(&db, &stored("bad", "{{0}}")).unwrap();

        let error = expand_invocation(&db, "/m bad x").unwrap_err();

        let RunError::Expansion(template_error) = &error else {
            panic!("expected a template error, got {error:?}");
        };
        assert_eq!(error.to_string(), template_error.to_string());
        assert!(error.to_string().contains("{{0}}"));
    }

    #[test]
    fn an_invocation_that_expands_to_blank_text_is_refused() {
        let (_dir, db) = database();
        create(&db, &stored("Blank", " {{1}}\n")).unwrap();

        let error = expand_invocation(&db, "/m blank").unwrap_err();

        assert!(
            matches!(&error, RunError::EmptyExpansion { name } if name == "blank"),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            "Macro \"blank\" expanded to an empty message."
        );
        assert_eq!(expand_invocation(&db, "/m blank x").unwrap(), " x\n");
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
                matches!(&result, Err(DbError::NameInUse { kind: ObjectKind::Macro, name }) if name.eq_ignore_ascii_case("one")),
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
}
