//! The context preset adapter: SillyTavern's context template JSON.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::preset::ContextPreset;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, counted, preset};

const KIND: ImportKind = ImportKind::Context;

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// A JSON object with a `story_string`.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .is_some_and(|object| object.contains_key("story_string"))
}

/// "Context \u{b7} story string, N variables", the count of the distinct variables the story
/// string uses.
pub(super) fn preview(preset: &ContextPreset) -> String {
    format!(
        "Context \u{b7} story string, {}",
        counted(preset.variable_names().len(), "variable")
    )
}

/// Reads the preset from `object`, a file's top-level object or the master export's member.
pub(super) fn from_object(
    file: &FileContent<'_>,
    object: serde_json::Map<String, serde_json::Value>,
) -> Result<ImportItem, ImportError> {
    preset::from_object(file, KIND, object).map(ImportItem::Context)
}

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    from_object(file, file.object()?)
}

/// A preset is keyed by UUID, so any name that is not blank can be stored.
pub(super) fn validate_name(_path: &Path, _name: &str) -> Result<(), ImportError> {
    Ok(())
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    preset::find::<ContextPreset>(KIND, db, name)
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    preset::keys::<ContextPreset>(db)
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    preset::names::<ContextPreset>(db)
}

pub(super) fn insert(db: &Database, preset: &ContextPreset) -> Result<StoredItem, DbError> {
    preset::insert(KIND, db, preset)
}

pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    preset: &ContextPreset,
) -> Result<(), DbError> {
    preset::replace(db, stored, preset)
}
