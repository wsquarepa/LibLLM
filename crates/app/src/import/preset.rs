//! What the instruct, context and reasoning adapters share: reading a preset from a JSON object
//! and storing it as a row of its kind's table. A preset is keyed by UUID (ADR-0018, ADR-0029),
//! so any non-blank name can be stored, and an import stores a story string with diagnostics as
//! given, as [`crate::preset_store::create`] does.

use std::collections::HashSet;

use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{FileContent, ImportError, ImportKind, StoredItem};
use crate::preset_store::{self, GlobalPreset};

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

const NAME_KEY: &str = "name";

/// The preset `object` holds, its name trimmed, and named by the file stem when `object` has no
/// `name` or a null one, as a sampling preset is. Keys the preset does not have are ignored, and
/// keys it has that `object` lacks are empty.
///
/// Errors with [`ImportError::FileNameNotUtf8`] when a nameless preset's file stem is not UTF-8,
/// and with [`ImportError::InvalidPreset`] when a key holds the wrong kind of value.
pub(super) fn from_object<T: DeserializeOwned>(
    file: &FileContent<'_>,
    kind: ImportKind,
    mut object: Map<String, Value>,
) -> Result<T, ImportError> {
    let name = match object.remove(NAME_KEY) {
        None | Some(Value::Null) => Value::String(file.name_from_stem()?),
        Some(Value::String(name)) => Value::String(name.trim().to_owned()),
        Some(other) => other,
    };
    object.insert(NAME_KEY.to_owned(), name);
    serde_json::from_value(Value::Object(object)).map_err(|source| ImportError::InvalidPreset {
        path: file.path.to_owned(),
        kind,
        source: source.into(),
    })
}

fn stored_item<T: GlobalPreset>(kind: ImportKind, id: Uuid, preset: &T) -> StoredItem {
    StoredItem {
        kind,
        key: id.to_string(),
        name: preset.name().to_owned(),
    }
}

#[expect(
    clippy::expect_used,
    reason = "the preset adapters make every preset's key from its UUID"
)]
pub(super) fn preset_id(stored: &StoredItem) -> Uuid {
    Uuid::parse_str(stored.key()).expect("a preset is keyed by its UUID")
}

pub(super) fn find<T: GlobalPreset>(
    kind: ImportKind,
    db: &Database,
    name: &str,
) -> Result<Option<StoredItem>, DbError> {
    let key = folded_name(name);
    Ok(db
        .list_presets::<T>()?
        .into_iter()
        .find(|row| folded_name(row.preset.name()) == key)
        .map(|row| stored_item(kind, row.id, &row.preset)))
}

pub(super) fn keys<T: GlobalPreset>(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_presets::<T>()?
        .iter()
        .map(|row| folded_name(row.preset.name()))
        .collect())
}

pub(super) fn names<T: GlobalPreset>(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_presets::<T>()?
        .into_iter()
        .map(|row| row.preset.name().to_owned())
        .collect())
}

/// Stores the preset under a new UUIDv4.
pub(super) fn insert<T: GlobalPreset>(
    kind: ImportKind,
    db: &Database,
    preset: &T,
) -> Result<StoredItem, DbError> {
    let id = preset_store::create(db, preset)?;
    let stored = db.get_preset::<T>(id)?;
    Ok(stored_item(kind, id, &stored.preset))
}

/// Overwrites the name and content of the stored preset, keeping its UUID. Errors with
/// [`DbError::LockedPreset`] for Raw and Off.
pub(super) fn replace<T: GlobalPreset>(
    db: &Database,
    stored: &StoredItem,
    preset: &T,
) -> Result<(), DbError> {
    db.save_preset(preset_id(stored), preset)
}
