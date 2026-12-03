//! The instruct preset adapter: SillyTavern's instruct template JSON.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::preset::InstructPreset;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, counted, preset};

const KIND: ImportKind = ImportKind::Instruct;

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// A JSON object with an `input_sequence` or an `output_sequence`.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object.as_ref().is_some_and(|object| {
        object.contains_key("input_sequence") || object.contains_key("output_sequence")
    })
}

/// "Instruct · N stop sequences", the count of the preset's stop sequences.
pub(super) fn preview(preset: &InstructPreset) -> String {
    format!(
        "Instruct \u{b7} {}",
        counted(preset.stop_sequence.as_vec().len(), "stop sequence")
    )
}

/// Reads the preset from `object`, a file's top-level object or the master export's member.
pub(super) fn from_object(
    file: &FileContent<'_>,
    object: serde_json::Map<String, serde_json::Value>,
) -> Result<ImportItem, ImportError> {
    preset::from_object(file, KIND, object).map(|preset| ImportItem::Instruct(Box::new(preset)))
}

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    from_object(file, file.object()?)
}

/// A preset is keyed by UUID, so any name that is not blank can be stored.
pub(super) fn validate_name(_path: &Path, _name: &str) -> Result<(), ImportError> {
    Ok(())
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    preset::find::<InstructPreset>(KIND, db, name)
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    preset::keys::<InstructPreset>(db)
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    preset::names::<InstructPreset>(db)
}

pub(super) fn insert(db: &Database, preset: &InstructPreset) -> Result<StoredItem, DbError> {
    preset::insert(KIND, db, preset)
}

pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    preset: &InstructPreset,
) -> Result<(), DbError> {
    preset::replace(db, stored, preset)
}
