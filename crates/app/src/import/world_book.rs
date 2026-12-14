//! The World book adapter: normalized and SillyTavern lorebook JSON.

use adamantine_core::worldinfo::{LeftOutEntries, WorldBook, parse_worldbook_json};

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
        .map(|parsed| ImportObject::WorldBook {
            book: parsed.book,
            left_out: parsed.left_out,
        })
        .map_err(|source| ImportError::WorldBook {
            path: file.path.to_owned(),
            source,
        })
}

/// `count` entries, each `described` as that word and a space, or as nothing.
fn entries(count: usize, described: &str) -> String {
    match count {
        1 => format!("1 {described}entry"),
        count => format!("{count} {described}entries"),
    }
}

/// The entries of the file the book does not hold, as "1 disabled entry left out", or `None` when
/// it holds them all.
pub(super) fn left_out(entries_left_out: LeftOutEntries) -> Option<String> {
    let LeftOutEntries { disabled, empty } = entries_left_out;
    let parts: Vec<String> = [(disabled, "disabled "), (empty, "empty ")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, described)| format!("{} left out", entries(count, described)))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

/// The book's entry count.
pub(super) fn preview(book: &WorldBook) -> String {
    entries(book.entries.len(), "")
}
