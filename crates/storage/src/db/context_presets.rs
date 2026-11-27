//! Context preset rows.

use adamantine_core::preset::{ContextPreset, Stored};
use rusqlite::{Connection, Row, params};

use super::{Database, read_uuid};
use crate::error::{DbError, Result};

fn read_preset(row: &Row<'_>) -> rusqlite::Result<Stored<ContextPreset>> {
    Ok(Stored {
        id: read_uuid(row, 0)?,
        preset: ContextPreset {
            name: row.get(1)?,
            story_string: row.get(2)?,
            example_separator: row.get(3)?,
            chat_start: row.get(4)?,
        },
    })
}

pub(super) fn insert(conn: &Connection, stored: &Stored<ContextPreset>) -> Result<()> {
    let Stored { id, preset } = stored;
    conn.execute(
        "INSERT INTO context_presets (id, name, story_string, example_separator, chat_start)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id.to_string(),
            preset.name,
            preset.story_string,
            preset.example_separator,
            preset.chat_start,
        ],
    )
    .map_err(|source| DbError::Query {
        context: format!(
            "failed to insert context preset {id} named {:?}",
            preset.name
        ),
        source,
    })?;
    Ok(())
}

impl Database {
    /// The context presets ordered by name.
    pub fn list_context_presets(&self) -> Result<Vec<Stored<ContextPreset>>> {
        let mut statement = self.conn.prepare(
            "SELECT id, name, story_string, example_separator, chat_start
             FROM context_presets ORDER BY name",
        )?;
        Ok(statement
            .query_map([], read_preset)?
            .collect::<rusqlite::Result<_>>()?)
    }
}
