//! The World book adapter: normalized and SillyTavern lorebook JSON.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::worldinfo::{WorldBook, parse_worldbook_json};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, slug_key};

const KIND: ImportKind = ImportKind::WorldBook;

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
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    parse_worldbook_json(file.text()?, file.stem()?)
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

pub(super) fn validate_name(path: &Path, name: &str) -> Result<(), ImportError> {
    slug_key::validate_name(path, KIND, name)
}

pub(super) fn name_key(name: &str) -> String {
    slug_key::key(name)
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(slug_key::find(KIND, db.list_worldbooks()?, name))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_worldbooks()?
        .into_iter()
        .map(|(key, _)| key)
        .collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_worldbooks()?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

/// The sessions the book is attached to.
pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    db.count_sessions_with_worldbook(stored.key())
}

pub(super) fn insert(db: &Database, book: &WorldBook) -> Result<StoredItem, DbError> {
    slug_key::insert(KIND, &book.name, |key| db.insert_worldbook(key, book))
}

pub(super) fn replace(db: &Database, stored: &StoredItem, book: &WorldBook) -> Result<(), DbError> {
    db.update_worldbook(stored.key(), book)
}
