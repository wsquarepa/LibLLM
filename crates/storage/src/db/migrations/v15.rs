//! v15: a content key for persona pictures, as characters have, so an unchanged picture need not
//! be read again.

use rusqlite::{Connection, params};

use crate::db::picture_key;
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 15;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    // As in v13, the key must precede the BLOB so it can be read without walking the picture's
    // overflow pages. A column can only be appended, so the bytes move to a new one after it.
    conn.execute_batch(
        "ALTER TABLE personas ADD COLUMN picture_key TEXT;
         ALTER TABLE personas ADD COLUMN picture_png_after_key BLOB;
         UPDATE personas SET picture_png_after_key = picture_png;
         ALTER TABLE personas DROP COLUMN picture_png;
         ALTER TABLE personas RENAME COLUMN picture_png_after_key TO picture_png;",
    )
    .map_err(|source| DbError::Query {
        context: "failed to add the persona picture key column".to_owned(),
        source,
    })?;
    key_stored_pictures(conn)
}

/// Keys the pictures one at a time, so that only one is held in memory.
fn key_stored_pictures(conn: &Connection) -> Result<()> {
    let query_error = |source| DbError::Query {
        context: "failed to key the stored persona pictures".to_owned(),
        source,
    };
    let slugs: Vec<String> = conn
        .prepare("SELECT slug FROM personas WHERE picture_png IS NOT NULL")
        .and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect())
        .map_err(query_error)?;
    for slug in slugs {
        let png: Vec<u8> = conn
            .query_row(
                "SELECT picture_png FROM personas WHERE slug = ?1",
                [&slug],
                |row| row.get(0),
            )
            .map_err(query_error)?;
        conn.execute(
            "UPDATE personas SET picture_key = ?1 WHERE slug = ?2",
            params![picture_key(&png), slug],
        )
        .map_err(query_error)?;
    }
    Ok(())
}
