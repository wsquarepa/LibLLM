//! Reasoning preset rows.

use adamantine_core::preset::{NamedPreset as _, ReasoningPreset};
use rusqlite::Row;
use rusqlite::types::Value;
use uuid::Uuid;

use super::presets::PresetRow;
use crate::error::{ObjectKind, Result};

impl PresetRow for ReasoningPreset {
    const OBJECT: ObjectKind = ObjectKind::Preset(Self::KIND);
    const TABLE: &'static str = "reasoning_presets";
    const CONTENT_COLUMNS: &'static [&'static str] = &["prefix", "suffix"];

    fn row_name(&self) -> &str {
        &self.name
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get(1)?,
            prefix: row.get(2)?,
            suffix: row.get(3)?,
        })
    }

    fn content(&self, _id: Uuid) -> Result<Vec<Value>> {
        Ok(vec![
            Value::from(self.prefix.clone()),
            Value::from(self.suffix.clone()),
        ])
    }
}
