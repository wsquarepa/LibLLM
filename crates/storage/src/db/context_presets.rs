//! Context preset rows.

use adamantine_core::preset::{ContextPreset, Stored};
use rusqlite::Row;

use super::{Database, read_uuid};
use crate::error::Result;

fn read_preset(row: &Row<'_>) -> rusqlite::Result<Stored<ContextPreset>> {
    Ok(Stored {
        id: read_uuid(row, 0)?,
        preset: ContextPreset {
            name: row.get(1)?,
            story_string: row.get(2)?,
        },
    })
}

impl Database {
    /// The context presets ordered by name.
    pub fn list_context_presets(&self) -> Result<Vec<Stored<ContextPreset>>> {
        let mut statement = self
            .conn
            .prepare("SELECT id, name, story_string FROM context_presets ORDER BY name")?;
        Ok(statement
            .query_map([], read_preset)?
            .collect::<rusqlite::Result<_>>()?)
    }
}
