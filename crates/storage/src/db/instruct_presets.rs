//! Instruct preset rows.

use adamantine_core::preset::{InstructPreset, StopSequence, Stored};
use rusqlite::{Row, types::Type};

use super::{Database, read_uuid};
use crate::error::Result;

const SELECT_PRESET: &str = "SELECT id, name, input_sequence, output_sequence, system_sequence,
                                   input_suffix, output_suffix, system_suffix,
                                   first_input_sequence, last_input_sequence,
                                   first_output_sequence, last_output_sequence,
                                   separator_sequence, stop_sequence, system_same_as_user,
                                   sequences_as_stop_strings
                            FROM instruct_presets";

/// `stop_sequence` holds the JSON form of one string or a list of them.
fn read_stop_sequence(row: &Row<'_>, index: usize) -> rusqlite::Result<StopSequence> {
    let json: String = row.get(index)?;
    serde_json::from_str(&json).map_err(|source| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            Type::Text,
            Box::new(adamantine_core::redact::JsonError::from(source)),
        )
    })
}

fn read_preset(row: &Row<'_>) -> rusqlite::Result<Stored<InstructPreset>> {
    Ok(Stored {
        id: read_uuid(row, 0)?,
        preset: InstructPreset {
            name: row.get(1)?,
            input_sequence: row.get(2)?,
            output_sequence: row.get(3)?,
            system_sequence: row.get(4)?,
            input_suffix: row.get(5)?,
            output_suffix: row.get(6)?,
            system_suffix: row.get(7)?,
            first_input_sequence: row.get(8)?,
            last_input_sequence: row.get(9)?,
            first_output_sequence: row.get(10)?,
            last_output_sequence: row.get(11)?,
            separator_sequence: row.get(12)?,
            stop_sequence: read_stop_sequence(row, 13)?,
            system_same_as_user: row.get(14)?,
            sequences_as_stop_strings: row.get(15)?,
        },
    })
}

impl Database {
    /// The instruct presets ordered by name.
    pub fn list_instruct_presets(&self) -> Result<Vec<Stored<InstructPreset>>> {
        let mut statement = self
            .conn
            .prepare(&format!("{SELECT_PRESET} ORDER BY name"))?;
        Ok(statement
            .query_map([], read_preset)?
            .collect::<rusqlite::Result<_>>()?)
    }
}
