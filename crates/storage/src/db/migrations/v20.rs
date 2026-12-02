//! v20 moves the regex rules into the database: a table holding the one ordered list, filled
//! with the `[[regex]]` entries of `config.toml` as they were written.

use rusqlite::Connection;
use uuid::Uuid;

use super::{MigrationInputs, query_error};
use crate::db::regex_rules;
use crate::error::Result;

pub(super) const VERSION: i64 = 20;

pub(super) fn migrate(conn: &Connection, inputs: &MigrationInputs) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE regex_rules (
            id TEXT PRIMARY KEY NOT NULL,
            position INTEGER NOT NULL UNIQUE,
            name TEXT NOT NULL,
            pattern TEXT NOT NULL,
            replacement TEXT NOT NULL,
            scopes TEXT NOT NULL,
            targets TEXT NOT NULL,
            enabled INTEGER NOT NULL
        );",
    )
    .map_err(query_error("failed to create the regex rule table"))?;
    for (position, rule) in (0_i64..).zip(&inputs.regex_rules) {
        regex_rules::insert(conn, Uuid::new_v4(), Some(position), rule)?;
    }
    Ok(())
}
