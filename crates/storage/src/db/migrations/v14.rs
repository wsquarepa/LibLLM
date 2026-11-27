//! v14 adds sampling presets and links all sessions to the seeded Default row.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME};
use rusqlite::Connection;

use super::MigrationInputs;
use crate::db::sampling_presets;
use crate::error::{DbError, Result};

pub(super) const VERSION: i64 = 14;

pub(super) fn migrate(conn: &Connection, inputs: &MigrationInputs) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE sampling_presets (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL UNIQUE,
            temperature REAL NOT NULL,
            top_k INTEGER NOT NULL,
            top_p REAL NOT NULL,
            min_p REAL NOT NULL,
            repeat_last_n INTEGER NOT NULL,
            repeat_penalty REAL NOT NULL,
            max_tokens INTEGER NOT NULL
        );",
    )
    .map_err(|source| DbError::Query {
        context: "failed to create sampling presets".to_owned(),
        source,
    })?;

    sampling_presets::insert(
        conn,
        DEFAULT_SAMPLING_PRESET_ID,
        DEFAULT_SAMPLING_PRESET_NAME,
        &inputs.sampling,
    )?;

    conn.execute_batch(&format!(
        "ALTER TABLE sessions ADD COLUMN sampling_preset_id TEXT NOT NULL
             DEFAULT '{DEFAULT_SAMPLING_PRESET_ID}' REFERENCES sampling_presets(id);
         CREATE INDEX idx_sessions_sampling_preset ON sessions(sampling_preset_id);",
    ))
    .map_err(|source| DbError::Query {
        context: "failed to link sessions to the Default sampling preset".to_owned(),
        source,
    })
}
