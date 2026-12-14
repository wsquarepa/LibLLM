//! The Macro adapter: a JSON file `{"kind": "macro", "name": ..., "template": ...}` (ADR-0023),
//! which the Library's Export… writes. The `kind` field is what tells it from a Character card,
//! whose parser takes any object with a `name`.

use std::path::Path;

use adamantine_core::macros::{Macro, check_macro_name, validate};

use super::{FileContent, ImportError, ImportObject};
use crate::macros::{FILE_KIND, MacroFile};

const KIND_KEY: &str = "kind";

pub(super) const EXTENSIONS: &[&str] = &["json"];

/// The largest Macro file read, which the shared reader checks against the file's length before
/// reading it into memory once the kind is forced.
pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// A JSON object whose top-level `kind` is the string `"macro"`.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .and_then(|object| object.get(KIND_KEY))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|kind| kind == FILE_KIND)
}

/// Parses the file into a Macro. Errors with [`ImportError::MacroFileShape`] when it is not an
/// object with string `kind`, `name` and `template`, [`ImportError::NotMacroFile`] when its kind
/// is not `"macro"` (a forced read of another kind of file), and
/// [`ImportError::InvalidMacroTemplate`] when the template is invalid. The engine checks the name
/// afterwards, as it does every kind's (see [`check_name`]).
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    let parsed: MacroFile =
        serde_json::from_str(file.text()?).map_err(|source| ImportError::MacroFileShape {
            path: file.path.to_owned(),
            source,
        })?;
    if parsed.kind != FILE_KIND {
        return Err(ImportError::NotMacroFile {
            path: file.path.to_owned(),
            kind: parsed.kind,
        });
    }
    validate(&parsed.template).map_err(|source| ImportError::InvalidMacroTemplate {
        path: file.path.to_owned(),
        name: parsed.name.clone(),
        source,
    })?;
    Ok(ImportObject::Macro(Macro {
        name: parsed.name,
        template: parsed.template,
    }))
}

/// Checks the Macro name rule beyond the emptiness every kind's name is checked for. Errors with
/// [`ImportError::InvalidMacroName`] when the name holds whitespace.
pub(super) fn check_name(path: &Path, name: &str) -> Result<(), ImportError> {
    check_macro_name(name).map_err(|source| ImportError::InvalidMacroName {
        path: path.to_owned(),
        name: name.to_owned(),
        source,
    })
}

/// A Macro name holds no whitespace, so a rename numbers it `name-2`, `name-3` and so on, as the
/// migration of 3.x macros does.
pub(super) fn numbered_name(name: &str, number: u64) -> String {
    format!("{name}-{number}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use adamantine_core::macros::MacroError;
    use adamantine_storage::ObjectKind;
    use tempfile::TempDir;

    use super::*;
    use crate::import::batch::{Batch, BatchEntry, CollisionChoice, Resolution, StoredNames};
    use crate::import::{ImportItem, ImportKind, ImportSurface, ReadAs, read_file};

    const MACRO: ImportKind = ImportKind::Object(ObjectKind::Macro);

    fn write(dir: &TempDir, file_name: &str, contents: &[u8]) -> PathBuf {
        let path = dir.path().join(file_name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn read(
        path: &Path,
        forced: Option<ImportKind>,
    ) -> Result<crate::import::ParsedFile, ImportError> {
        let read_as = forced.map_or(ReadAs::Detected, ReadAs::Chosen);
        read_file(path, read_as, ImportSurface::DesktopApp)
    }

    fn only_macro(parsed: crate::import::ParsedFile) -> Macro {
        let mut items = parsed.into_items();
        assert_eq!(items.len(), 1, "{items:?}");
        match items.remove(0) {
            ImportItem::Object(ImportObject::Macro(stored)) => stored,
            other => panic!("not a Macro: {other:?}"),
        }
    }

    #[test]
    fn a_macro_file_is_detected_as_a_macro_before_a_card_and_previews_its_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            &dir,
            "greet.json",
            br#"{"kind": "macro", "name": "greet", "template": "\nHello {{1}}\nbye", "description": "card-like"}"#,
        );

        let parsed = read(&path, None).unwrap();

        assert_eq!(parsed.kind(), Some(MACRO));
        assert_eq!(parsed.items()[0].preview(), "Hello {{1}}");
        assert_eq!(
            only_macro(parsed),
            Macro {
                name: "greet".to_owned(),
                template: "\nHello {{1}}\nbye".to_owned(),
            }
        );
    }

    #[test]
    fn a_file_whose_kind_is_not_macro_is_not_a_macro_file() {
        let dir = tempfile::tempdir().unwrap();
        let other = write(
            &dir,
            "other.json",
            br#"{"kind": "text", "name": "greet", "template": "Hello"}"#,
        );
        let missing = write(
            &dir,
            "plain.json",
            br#"{"name": "greet", "template": "Hello"}"#,
        );
        let not_text = write(
            &dir,
            "number.json",
            br#"{"kind": 5, "name": "greet", "template": "Hello"}"#,
        );

        for path in [&other, &missing, &not_text] {
            let detected = read(path, None);
            assert!(
                detected.is_err_and(|error| matches!(error, ImportError::KindNotDetected { .. })),
                "{}",
                path.display()
            );
            let forced = read(path, Some(MACRO)).unwrap_err();
            assert!(
                matches!(
                    forced,
                    ImportError::NotMacroFile { .. } | ImportError::MacroFileShape { .. }
                ),
                "{forced:?}"
            );
        }
    }

    #[test]
    fn a_macro_file_with_a_missing_or_non_string_name_or_template_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            (r#"{"kind": "macro", "template": "t"}"#, "name"),
            (r#"{"kind": "macro", "name": 7, "template": "t"}"#, "string"),
            (r#"{"kind": "macro", "name": "n"}"#, "template"),
            (
                r#"{"kind": "macro", "name": "n", "template": null}"#,
                "string",
            ),
        ];

        for (json, reason) in cases {
            let path = write(&dir, "bad.json", json.as_bytes());
            let error = read(&path, None).unwrap_err();
            assert!(
                matches!(&error, ImportError::MacroFileShape { source, .. } if source.to_string().contains(reason)),
                "{json}: {error:?}"
            );
        }
    }

    #[test]
    fn a_name_that_is_not_a_macro_name_or_an_invalid_template_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let spaced = write(
            &dir,
            "spaced.json",
            br#"{"kind": "macro", "name": "two words", "template": "t"}"#,
        );
        let empty = write(
            &dir,
            "empty.json",
            br#"{"kind": "macro", "name": "  ", "template": "t"}"#,
        );
        let bad_template = write(
            &dir,
            "bad-template.json",
            br#"{"kind": "macro", "name": "n", "template": "{{0}}"}"#,
        );

        let spaced = read(&spaced, None).unwrap_err();
        let empty = read(&empty, None).unwrap_err();
        let bad_template = read(&bad_template, None).unwrap_err();

        assert!(
            matches!(&spaced, ImportError::InvalidMacroName { name, .. } if name == "two words"),
            "{spaced:?}"
        );
        assert!(
            matches!(&empty, ImportError::EmptyName { kind: MACRO, .. }),
            "{empty:?}"
        );
        assert!(
            matches!(
                &bad_template,
                ImportError::InvalidMacroTemplate {
                    source: MacroError::ZeroIndex { .. },
                    ..
                }
            ),
            "{bad_template:?}"
        );
        assert!(
            spaced.to_string().contains("whitespace"),
            "the reason is shown: {spaced}"
        );
    }

    #[test]
    fn a_file_over_a_mebibyte_is_refused_naming_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let template = "x".repeat(usize::try_from(SIZE_CAP).unwrap());
        let path = write(
            &dir,
            "big.json",
            format!(r#"{{"kind": "macro", "name": "big", "template": "{template}"}}"#).as_bytes(),
        );

        for forced in [None, Some(MACRO)] {
            let error = read(&path, forced).unwrap_err();
            assert!(
                matches!(&error, ImportError::TooLarge { limit, .. } if *limit == SIZE_CAP),
                "{forced:?}: {error:?}"
            );
            assert!(
                error.to_string().ends_with("the limit is 1.0 MB"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_renamed_macro_is_numbered_with_a_hyphen_so_it_stays_a_valid_name() {
        let entry = |name| BatchEntry {
            kind: MACRO,
            name,
            choice: CollisionChoice::Rename,
        };

        let stored = StoredNames::default();
        let mut batch = Batch::new(&stored);

        let names: Vec<_> = ["greet", "GREET", "Greet"]
            .into_iter()
            .map(|name| match batch.resolve(entry(name)) {
                Resolution::Store { name, .. } => name,
                other => panic!("not stored: {other:?}"),
            })
            .collect();
        assert_eq!(names, ["greet", "GREET-2", "Greet-3"]);
    }
}
