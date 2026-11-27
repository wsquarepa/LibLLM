//! v13: optional card creator notes and PNG pictures for characters and personas.

use rusqlite::Connection;

use crate::error::{DbError, Result};

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE characters ADD COLUMN creator_notes TEXT;
         ALTER TABLE characters ADD COLUMN picture_png BLOB;
         ALTER TABLE personas ADD COLUMN picture_png BLOB;",
    )
    .map_err(|source| DbError::Query {
        context: "failed to add character and persona picture columns and character creator notes"
            .to_owned(),
        source,
    })
}
