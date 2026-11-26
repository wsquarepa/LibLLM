//! v12: a nullable `sessions.custom_name` holding the name a user chose.
//!
//! `display_name` is recomputed from the session's characters on every save, so a user's rename
//! needs its own column that saves never write. Existing rows keep NULL and list as before.

use rusqlite::Connection;

use crate::error::{DbError, Result};

use super::v6::table_columns;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    adamantine_core::timed_result!(tracing::Level::INFO, "db.migrate", phase = "v12" ; {
        if table_columns(conn, "sessions")?.iter().any(|c| c == "custom_name") {
            return Ok(());
        }
        conn.execute("ALTER TABLE sessions ADD COLUMN custom_name TEXT", [])
            .map(drop)
            .map_err(|source| DbError::Query {
                context: "failed to add custom_name column to sessions".to_owned(),
                source,
            })
    })
}
