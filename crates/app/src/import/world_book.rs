//! The World book adapter: normalized and SillyTavern lorebook JSON.

use adamantine_core::worldinfo::{WorldBook, parse_worldbook_json};

use super::{FileContent, ImportError, ImportObject};

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

/// A JSON object with an `entries` field.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .is_some_and(|object| object.contains_key("entries"))
}

/// Parses the book, naming it by the file stem when the file has no name. Errors with
/// [`ImportError::FileNameNotUtf8`] when the stem is not UTF-8, as the other kinds named by
/// their stem do.
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    parse_worldbook_json(file.text()?, file.stem()?)
        .map(ImportObject::WorldBook)
        .map_err(|source| ImportError::WorldBook {
            path: file.path.to_owned(),
            source,
        })
}

/// The book's entry count.
pub(super) fn preview(book: &WorldBook) -> String {
    match book.entries.len() {
        1 => "1 entry".to_owned(),
        count => format!("{count} entries"),
    }
}
