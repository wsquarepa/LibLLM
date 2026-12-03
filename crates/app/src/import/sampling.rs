//! The sampling preset adapter: one flat JSON object of a name and the sampling parameters.
//! Unlike the global preset kinds, every session links to one sampling preset, so replacing one
//! changes what those sessions send.

use std::collections::HashSet;
use std::path::Path;

use adamantine_core::sampling::{SamplingOverrides, SamplingParams};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use serde::Deserialize;
use uuid::Uuid;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem};
use crate::sampling_presets::{self, SamplingDocument};

const KIND: ImportKind = ImportKind::Sampling;

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// The sampling keys besides `temperature`, one of which a sampling file must hold.
const OTHER_KEYS: [&str; 6] = [
    "top_k",
    "top_p",
    "min_p",
    "repeat_last_n",
    "repeat_penalty",
    "max_tokens",
];

/// A JSON object with a `temperature` and at least one other sampling key.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object.as_ref().is_some_and(|object| {
        object.contains_key("temperature") && OTHER_KEYS.iter().any(|key| object.contains_key(*key))
    })
}

/// What the file holds: every key may be missing.
#[derive(Deserialize)]
struct SamplingFile {
    name: Option<String>,
    #[serde(flatten)]
    parameters: SamplingOverrides,
}

/// Reads the preset, naming it by the file stem when the file has no name. A parameter the file
/// lacks takes its value from [`SamplingParams::default`].
///
/// Errors with [`ImportError::InvalidPreset`] when a key holds the wrong kind of value, for
/// example a fractional `top_k`.
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    let object = file.object()?;
    let sampling: SamplingFile = serde_json::from_value(serde_json::Value::Object(object))
        .map_err(|source| ImportError::InvalidPreset {
            path: file.path.to_owned(),
            kind: KIND,
            source: source.into(),
        })?;
    let name = match sampling.name {
        Some(name) => name.trim().to_owned(),
        None => file.name_from_stem()?,
    };
    Ok(ImportItem::Sampling(SamplingDocument {
        name,
        params: SamplingParams::default().with_overrides(&sampling.parameters),
    }))
}

/// "Sampling · temperature T, top-p P".
pub(super) fn preview(preset: &SamplingDocument) -> String {
    format!(
        "Sampling \u{b7} temperature {}, top-p {}",
        preset.params.temperature, preset.params.top_p
    )
}

/// A sampling preset is keyed by UUID, so any name that is not blank can be stored.
pub(super) fn validate_name(_path: &Path, _name: &str) -> Result<(), ImportError> {
    Ok(())
}

pub(super) fn name_key(name: &str) -> String {
    folded_name(name)
}

fn stored_item(id: Uuid, name: String) -> StoredItem {
    StoredItem {
        kind: KIND,
        key: id.to_string(),
        name,
    }
}

#[expect(
    clippy::expect_used,
    reason = "this adapter makes every sampling preset's key from its UUID"
)]
fn preset_id(stored: &StoredItem) -> Uuid {
    Uuid::parse_str(stored.key()).expect("a sampling preset is keyed by its UUID")
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    let key = name_key(name);
    Ok(sampling_presets::list(db)?
        .into_iter()
        .find(|preset| name_key(&preset.name) == key)
        .map(|preset| stored_item(preset.id, preset.name)))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(sampling_presets::list(db)?
        .iter()
        .map(|preset| name_key(&preset.name))
        .collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(sampling_presets::list(db)?
        .into_iter()
        .map(|preset| preset.name)
        .collect())
}

/// The sessions that link the preset.
pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    sampling_presets::session_count(db, preset_id(stored))
}

/// Stores the preset under a new UUIDv4.
pub(super) fn insert(db: &Database, preset: &SamplingDocument) -> Result<StoredItem, DbError> {
    let id = sampling_presets::create(db, &preset.name, &preset.params)?;
    Ok(stored_item(id, preset.name.clone()))
}

/// Overwrites the stored preset's name and parameters, keeping its UUID and the sessions that
/// link it.
pub(super) fn replace(
    db: &Database,
    stored: &StoredItem,
    preset: &SamplingDocument,
) -> Result<(), DbError> {
    sampling_presets::save(db, preset_id(stored), &preset.name, &preset.params)
}
