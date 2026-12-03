//! v14 adds sampling presets and links all sessions to the seeded Default row.

use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, DEFAULT_SAMPLING_PRESET_NAME};
use rusqlite::{Connection, params};

use super::MigrationInputs;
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

    let sampling = &inputs.sampling;
    conn.execute(
        "INSERT INTO sampling_presets
             (id, name, temperature, top_k, top_p, min_p, repeat_last_n, repeat_penalty, max_tokens)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            DEFAULT_SAMPLING_PRESET_ID.to_string(),
            DEFAULT_SAMPLING_PRESET_NAME,
            sampling.temperature,
            sampling.top_k,
            sampling.top_p,
            sampling.min_p,
            sampling.repeat_last_n,
            sampling.repeat_penalty,
            sampling.max_tokens,
        ],
    )
    .map_err(|source| DbError::Query {
        context: "failed to seed the Default sampling preset".to_owned(),
        source,
    })?;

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
