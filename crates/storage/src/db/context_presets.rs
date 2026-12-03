//! Context preset rows.

use adamantine_core::preset::ContextPreset;
use rusqlite::Row;
use rusqlite::types::Value;
use uuid::Uuid;

use super::presets::PresetRow;
use crate::error::Result;

impl PresetRow for ContextPreset {
    const TABLE: &'static str = "context_presets";
    const CONTENT_COLUMNS: &'static [&'static str] = &["story_string"];

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get(1)?,
            story_string: row.get(2)?,
        })
    }

    fn content(&self, _id: Uuid) -> Result<Vec<Value>> {
        Ok(vec![Value::from(self.story_string.clone())])
    }
}
