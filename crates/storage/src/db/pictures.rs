//! The pictures of characters and personas, each stored in its object's row with a content key.

use adamantine_core::session::now_iso8601;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::named_rows::{NamedTable, require_row};
use super::picture_key;
use crate::error::{DbError, Result, query_error};

/// A picture as the database holds it: its PNG bytes and the content key stored beside them,
/// which changes whenever the bytes do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPicture {
    pub key: String,
    pub png: Vec<u8>,
}

impl StoredPicture {
    /// The picture that storing `png` leaves, so a caller that has just stored it need not read
    /// it back.
    pub fn new(png: Vec<u8>) -> Self {
        Self {
            key: picture_key(&png),
            png,
        }
    }
}

/// The PNG bytes of the row `id`, if it has any. Errors with [`DbError::NotFound`] when there is
/// no such row.
pub(super) fn load<T>(
    conn: &Connection,
    NamedTable { kind, table, .. }: &NamedTable<T>,
    id: Uuid,
) -> Result<Option<Vec<u8>>> {
    conn.query_row(
        &format!("SELECT picture_png FROM {table} WHERE id = ?1"),
        [id.to_string()],
        |row| row.get(0),
    )
    .optional()
    .map_err(query_error(format_args!(
        "failed to load the picture of {kind} {id}"
    )))?
    .ok_or(DbError::NotFound { kind: *kind, id })
}

/// The PNG bytes of the row `id`, if they still have the content key `key`.
pub(super) fn load_for_key<T>(
    conn: &Connection,
    NamedTable { kind, table, .. }: &NamedTable<T>,
    id: Uuid,
    key: &str,
) -> Result<Option<Vec<u8>>> {
    conn.query_row(
        &format!("SELECT picture_png FROM {table} WHERE id = ?1 AND picture_key = ?2"),
        [&id.to_string(), key],
        |row| row.get(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(query_error(format_args!(
        "failed to load the picture of {kind} {id}"
    )))
}

/// The content key of the picture of the row `id`, if there is a row and it has a picture.
pub(super) fn load_key<T>(
    conn: &Connection,
    NamedTable { kind, table, .. }: &NamedTable<T>,
    id: Uuid,
) -> Result<Option<String>> {
    conn.query_row(
        &format!("SELECT picture_key FROM {table} WHERE id = ?1"),
        [id.to_string()],
        |row| row.get(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(query_error(format_args!(
        "failed to load the picture key of {kind} {id}"
    )))
}

/// Stores `png` as the picture of the live row `id` and returns it as stored. Errors with
/// [`DbError::NotFound`] when there is none.
pub(super) fn set<T>(
    conn: &Connection,
    NamedTable {
        kind, table, live, ..
    }: &NamedTable<T>,
    id: Uuid,
    png: &[u8],
) -> Result<StoredPicture> {
    let stored = StoredPicture::new(png.to_vec());
    let changed = conn
        .execute(
            &format!(
                "UPDATE {table} SET picture_png = ?1, updated_at = ?2, picture_key = ?3
                 WHERE id = ?4 AND {live}"
            ),
            params![stored.png, now_iso8601(), stored.key, id.to_string()],
        )
        .map_err(query_error(format_args!(
            "failed to set the picture of {kind} {id}"
        )))?;
    require_row(changed, *kind, id)?;
    Ok(stored)
}
