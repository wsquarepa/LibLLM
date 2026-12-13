//! v4: Adds the dismissed_template_prompts KV table for auto-template-detection.

use rusqlite::Connection;

use crate::error::{Result, query_error};

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.migrate", phase = "v4" ; {
        conn.execute_batch(
            "CREATE TABLE dismissed_template_prompts (
                template_hash TEXT PRIMARY KEY,
                dismissed_at INTEGER NOT NULL
            );",
        )
        .map_err(query_error("failed to create dismissed_template_prompts table"))
    })
}
