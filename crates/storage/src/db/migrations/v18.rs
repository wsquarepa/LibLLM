//! v18 moves the regex rules into the database: a table holding the one ordered list, filled
//! with the `[[regex]]` entries of `config.toml` as they were written.

use rusqlite::Connection;
use uuid::Uuid;

use super::MigrationInputs;
use crate::db::regex_rules;
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 18;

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
    .map_err(|source| DbError::Query {
        context: "failed to create the regex rule table".to_owned(),
        source,
    })?;
    for (position, rule) in (0_i64..).zip(&inputs.regex_rules) {
        regex_rules::insert(conn, Uuid::new_v4(), position, rule)?;
    }
    Ok(())
}
