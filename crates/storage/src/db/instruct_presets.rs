//! Instruct preset rows.

use adamantine_core::preset::{InstructPreset, NamedPreset as _, StopSequence};
use rusqlite::Row;
use rusqlite::types::{Type, Value};
use uuid::Uuid;

use super::presets::PresetRow;
use crate::error::{DbError, ObjectKind, Result};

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

impl PresetRow for InstructPreset {
    const OBJECT: ObjectKind = ObjectKind::Preset(Self::KIND);
    const TABLE: &'static str = "instruct_presets";
    const CONTENT_COLUMNS: &'static [&'static str] = &[
        "input_sequence",
        "output_sequence",
        "system_sequence",
        "input_suffix",
        "output_suffix",
        "system_suffix",
        "first_input_sequence",
        "last_input_sequence",
        "first_output_sequence",
        "last_output_sequence",
        "separator_sequence",
        "stop_sequence",
        "system_same_as_user",
        "sequences_as_stop_strings",
    ];

    fn row_name(&self) -> &str {
        &self.name
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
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
        })
    }

    fn content(&self, id: Uuid) -> Result<Vec<Value>> {
        let stop_sequence =
            serde_json::to_string(&self.stop_sequence).map_err(|source| DbError::Json {
                context: format!("failed to encode the stop sequence of instruct preset {id}"),
                source: source.into(),
            })?;
        Ok(vec![
            Value::from(self.input_sequence.clone()),
            Value::from(self.output_sequence.clone()),
            Value::from(self.system_sequence.clone()),
            Value::from(self.input_suffix.clone()),
            Value::from(self.output_suffix.clone()),
            Value::from(self.system_suffix.clone()),
            Value::from(self.first_input_sequence.clone()),
            Value::from(self.last_input_sequence.clone()),
            Value::from(self.first_output_sequence.clone()),
            Value::from(self.last_output_sequence.clone()),
            Value::from(self.separator_sequence.clone()),
            Value::from(stop_sequence),
            Value::from(self.system_same_as_user),
            Value::from(self.sequences_as_stop_strings),
        ])
    }
}
