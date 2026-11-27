//! Reasoning preset rows.

use adamantine_core::preset::{ReasoningPreset, Stored};
use rusqlite::{Connection, Row, params};

use super::{Database, read_uuid};
use crate::error::{DbError, Result};

fn read_preset(row: &Row<'_>) -> rusqlite::Result<Stored<ReasoningPreset>> {
    Ok(Stored {
        id: read_uuid(row, 0)?,
        preset: ReasoningPreset {
            name: row.get(1)?,
            prefix: row.get(2)?,
            suffix: row.get(3)?,
            separator: row.get(4)?,
        },
    })
}

pub(super) fn insert(conn: &Connection, stored: &Stored<ReasoningPreset>) -> Result<()> {
    let Stored { id, preset } = stored;
    conn.execute(
        "INSERT INTO reasoning_presets (id, name, prefix, suffix, separator)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id.to_string(),
            preset.name,
            preset.prefix,
            preset.suffix,
            preset.separator,
        ],
    )
    .map_err(|source| DbError::Query {
        context: format!(
            "failed to insert reasoning preset {id} named {:?}",
            preset.name
        ),
        source,
    })?;
    Ok(())
}

impl Database {
    /// The reasoning presets ordered by name.
    pub fn list_reasoning_presets(&self) -> Result<Vec<Stored<ReasoningPreset>>> {
        let mut statement = self.conn.prepare(
            "SELECT id, name, prefix, suffix, separator FROM reasoning_presets ORDER BY name",
        )?;
        Ok(statement
            .query_map([], read_preset)?
            .collect::<rusqlite::Result<_>>()?)
    }
}
