//! The Macro store (ADR-0021): Macros keyed by name, unique ignoring case, and running one from
//! the composer.

use std::collections::HashSet;

use adamantine_core::macros::{MacroError, expand, validate};
use adamantine_core::text::{first_free_name, folded_name};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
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
    let stored = db.find_macro(name)?.ok_or_else(|| DbError::MacroNotFound {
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
    let stored = db.find_macro(name)?.ok_or_else(|| RunError::UnknownName {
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

#[cfg(test)]
mod tests {
    use adamantine_core::macros::Macro;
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
    fn an_exported_macro_is_a_kind_name_template_object_named_after_the_macro() {
        let (_dir, db) = database();
        db.insert_macro(&stored("Greet", "Hi {{1}}\nbye")).unwrap();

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
        db.insert_macro(&stored("broken", "{{0}}")).unwrap();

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
        db.insert_macro(&stored("Greet", "Hi {{1}}, from {{2..}}"))
            .unwrap();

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
        db.insert_macro(&stored("say", "[{{}}]")).unwrap();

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
        db.insert_macro(&stored("bad", "{{0}}")).unwrap();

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
        db.insert_macro(&stored("Blank", " {{1}}\n")).unwrap();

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
}
