//! v12: a nullable `sessions.custom_name` holding the name a user chose.
//!
//! `display_name` is derived from the session's characters, again whenever those change, so a
//! user's rename needs its own column that the derived name never overwrites. Existing rows keep NULL and list as before.

use rusqlite::Connection;

use crate::error::{Result, query_error};

use super::v6::table_columns;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.migrate", phase = "v12" ; {
        if table_columns(conn, "sessions")?.iter().any(|c| c == "custom_name") {
            return Ok(());
        }
        conn.execute("ALTER TABLE sessions ADD COLUMN custom_name TEXT", [])
            .map(drop)
            .map_err(query_error("failed to add custom_name column to sessions"))
    })
}
