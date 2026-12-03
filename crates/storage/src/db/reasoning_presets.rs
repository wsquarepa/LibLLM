//! Reasoning preset rows.

use adamantine_core::preset::{ReasoningPreset, Stored};
use rusqlite::Row;

use super::{Database, read_uuid};
use crate::error::Result;

fn read_preset(row: &Row<'_>) -> rusqlite::Result<Stored<ReasoningPreset>> {
    Ok(Stored {
        id: read_uuid(row, 0)?,
        preset: ReasoningPreset {
            name: row.get(1)?,
            prefix: row.get(2)?,
            suffix: row.get(3)?,
        },
    })
}

impl Database {
    /// The reasoning presets ordered by name.
    pub fn list_reasoning_presets(&self) -> Result<Vec<Stored<ReasoningPreset>>> {
        let mut statement = self
            .conn
            .prepare("SELECT id, name, prefix, suffix FROM reasoning_presets ORDER BY name")?;
        Ok(statement
            .query_map([], read_preset)?
            .collect::<rusqlite::Result<_>>()?)
    }
}
