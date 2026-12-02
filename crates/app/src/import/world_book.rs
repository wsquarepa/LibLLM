//! The World book adapter: normalized and SillyTavern lorebook JSON.

use std::collections::HashSet;

use adamantine_core::text::folded_name;
use adamantine_core::worldinfo::{WorldBook, parse_worldbook_json};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use uuid::Uuid;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem};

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

pub(super) fn name_key(name: &str) -> String {
    folded_name(name)
}

/// The UUID this adapter stored `stored` under.
#[expect(
    clippy::expect_used,
    reason = "this adapter makes every World book's key from its UUID"
)]
fn id(stored: &StoredItem) -> Uuid {
    Uuid::parse_str(stored.key()).expect("a World book is keyed by its UUID")
}

fn stored_item(id: Uuid, name: String) -> StoredItem {
    StoredItem {
        kind: KIND,
        key: id.to_string(),
        name,
    }
}

/// The book whose name equals `name` case-insensitively.
pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(db
        .find_worldbook(name)?
        .map(|listing| stored_item(listing.id, listing.name)))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_worldbooks()?
        .into_iter()
        .map(|listing| folded_name(&listing.name))
        .collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_worldbooks()?
        .into_iter()
        .map(|listing| listing.name)
        .collect())
}

/// The sessions the book is attached to.
pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    db.count_sessions_with_worldbook(id(stored))
}

/// Stores the book under a new UUIDv4.
pub(super) fn insert(db: &Database, book: &WorldBook) -> Result<StoredItem, DbError> {
    let id = db.insert_worldbook(book)?;
    Ok(stored_item(id, book.name.trim().to_owned()))
}

/// Replaces the stored book's name and entries, keeping its UUID.
pub(super) fn replace(db: &Database, stored: &StoredItem, book: &WorldBook) -> Result<(), DbError> {
    db.save_worldbook(id(stored), book)
}
