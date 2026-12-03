//! The reasoning preset adapter: SillyTavern's thinking-block JSON.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::preset::ReasoningPreset;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, preset};

const KIND: ImportKind = ImportKind::Reasoning;

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// A JSON object with both a `prefix` and a `suffix`.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .is_some_and(|object| object.contains_key("prefix") && object.contains_key("suffix"))
}

/// "Reasoning · <prefix>…<suffix>".
pub(super) fn preview(preset: &ReasoningPreset) -> String {
    format!(
        "Reasoning \u{b7} {}\u{2026}{}",
        preset.prefix, preset.suffix
    )
}

/// Reads the preset from `object`, a file's top-level object or the master export's member.
pub(super) fn from_object(
    file: &FileContent<'_>,
    object: serde_json::Map<String, serde_json::Value>,
) -> Result<ImportItem, ImportError> {
    preset::from_object(file, KIND, object).map(ImportItem::Reasoning)
}

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    from_object(file, file.object()?)
}

/// A preset is keyed by UUID, so any name that is not blank can be stored.
pub(super) fn validate_name(_path: &Path, _name: &str) -> Result<(), ImportError> {
    Ok(())
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    preset::find::<ReasoningPreset>(KIND, db, name)
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    preset::keys::<ReasoningPreset>(db)
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    preset::names::<ReasoningPreset>(db)
}

pub(super) fn insert(db: &Database, preset: &ReasoningPreset) -> Result<StoredItem, DbError> {
    preset::insert(KIND, db, preset)
}

pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    preset: &ReasoningPreset,
) -> Result<(), DbError> {
    preset::replace(db, stored, preset)
}
