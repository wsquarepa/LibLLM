//! The World book adapter: normalized and SillyTavern lorebook JSON.

use adamantine_core::worldinfo::{WorldBook, parse_worldbook_json};

use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem};

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

/// A JSON object with an `entries` field.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .is_some_and(|object| object.contains_key("entries"))
}

/// Parses the book, naming it by the file stem when the file has no name.
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    let fallback_name = file
        .path
        .file_stem()
        .map(|stem| stem.to_string_lossy())
        .unwrap_or_default();
    parse_worldbook_json(file.text()?, &fallback_name)
        .map(ImportItem::WorldBook)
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

pub(super) fn stored(db: &Database) -> Result<Vec<(String, String)>, DbError> {
    db.list_worldbooks()
}

pub(super) fn insert(db: &Database, key: &str, book: &WorldBook) -> Result<(), DbError> {
    db.insert_worldbook(key, book)
}

pub(super) fn replace(db: &Database, key: &str, book: &WorldBook) -> Result<(), DbError> {
    db.update_worldbook(key, book)
}
