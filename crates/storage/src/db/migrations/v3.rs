//! v3: add optional assistant thought-duration metadata to messages.

use rusqlite::Connection;

use crate::error::{Result, query_error};

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.migrate", phase = "v3" ; {
        conn.execute_batch(
            "ALTER TABLE messages
             ADD COLUMN thought_seconds INTEGER;",
        )
        .map_err(query_error("failed to run migration v3"))
    })
}
