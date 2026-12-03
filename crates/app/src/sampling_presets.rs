//! Operations on the sampling preset library and per-session choice.

use adamantine_core::sampling::{
    DEFAULT_SAMPLING_PRESET_ID, SamplingOverrides, SamplingParams, SamplingPreset,
};
use adamantine_core::text::{first_free_name, folded_name};
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::export_file::ExportFile;
use crate::preset_store::{FALLBACK_EXPORT_STEM, PresetExportError};

/// A sampling preset as a JSON file holds it: one flat object of its `name` and its seven
/// parameters, which is what `admc preset show` prints and an export writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamplingDocument {
    pub name: String,
    #[serde(flatten)]
    pub params: SamplingParams,
}

/// Preset `id` as the file the Library exports, as [`SamplingDocument`] writes it. Errors with
/// `SamplingPresetNotFound` or a serialization failure.
pub fn export(db: &Database, id: Uuid) -> std::result::Result<ExportFile, PresetExportError> {
    let preset = get(db, id)?;
    let json = serde_json::to_string_pretty(&SamplingDocument {
        name: preset.name.clone(),
        params: preset.params,
    })?;
    Ok(ExportFile::new(preset.name, json, FALLBACK_EXPORT_STEM))
}

/// Lists sampling presets ordered by name. Returns a database error if the rows cannot be read.
pub fn list(db: &Database) -> Result<Vec<SamplingPreset>> {
    db.list_sampling_presets()
}

/// Loads the preset identified by `id`, or returns `SamplingPresetNotFound` if it is absent.
pub fn get(db: &Database, id: Uuid) -> Result<SamplingPreset> {
    db.get_sampling_preset(id)
}

/// Creates a preset under a new UUID, its name trimmed. Returns `BlankSamplingPresetName`,
/// `SamplingPresetNameInUse` when another preset has the name in any case, or
/// `NonFiniteSamplingParameter` for a nonfinite value.
pub fn create(db: &Database, name: &str, params: &SamplingParams) -> Result<Uuid> {
    let id = Uuid::new_v4();
    db.insert_sampling_preset(id, name, params)?;
    Ok(id)
}

/// Changes only the name, trimmed. Returns `SamplingPresetNotFound` for a missing ID,
/// `BlankSamplingPresetName`, or `SamplingPresetNameInUse` when another preset has the name in
/// any case.
pub fn rename(db: &Database, id: Uuid, name: &str) -> Result<()> {
    db.rename_sampling_preset(id, name)
}

/// Replaces the name and parameters together, or neither. Returns `SamplingPresetNotFound`,
/// `BlankSamplingPresetName`, `SamplingPresetNameInUse` or `NonFiniteSamplingParameter`.
pub fn save(db: &Database, id: Uuid, name: &str, params: &SamplingParams) -> Result<()> {
    db.save_sampling_preset(id, name, params)
}

/// The first of "`source` copy", "`source` copy 2", "`source` copy 3" and so on that is not
/// `taken`.
pub(crate) fn first_free_copy_name(source: &str, taken: impl Fn(&str) -> bool) -> String {
    first_free_name(
        format!("{source} copy"),
        |number| format!("{source} copy {number}"),
        taken,
    )
}

/// The first of "`source` copy", "`source` copy 2", "`source` copy 3" and so on that no name in
/// `taken` equals in any case.
fn copy_name(source: &str, taken: &[&str]) -> String {
    let taken: Vec<String> = taken.iter().map(|name| folded_name(name)).collect();
    first_free_copy_name(source, |name| taken.contains(&folded_name(name)))
}

/// The name and parameters a copy of the preset starts with: a copy of its name that no preset
/// has yet, and its parameters. Stores nothing. Returns `SamplingPresetNotFound` for a missing
/// source.
pub fn copy_of(db: &Database, id: Uuid) -> Result<(String, SamplingParams)> {
    let source = get(db, id)?;
    let presets = list(db)?;
    let taken: Vec<&str> = presets.iter().map(|preset| preset.name.as_str()).collect();
    Ok((copy_name(&source.name, &taken), source.params))
}

/// Stores the copy [`copy_of`] describes and returns its UUID. Returns `SamplingPresetNotFound`
/// for a missing source.
pub fn duplicate_as_copy(db: &Database, id: Uuid) -> Result<Uuid> {
    let (name, params) = copy_of(db, id)?;
    create(db, &name, &params)
}

/// The number of sessions that deleting the preset would move to Default.
pub fn session_count(db: &Database, id: Uuid) -> Result<usize> {
    db.count_sessions_using_sampling_preset(id)
}

/// Creates a preset under a new UUID and copies the source's parameters. Returns
/// `SamplingPresetNotFound` for a missing source or `SamplingPresetNameInUse` for a duplicate name.
pub fn duplicate(db: &Database, id: Uuid, name: &str) -> Result<Uuid> {
    create(db, name, &get(db, id)?.params)
}

/// Moves any sessions using `id` to Default and deletes the preset in one transaction. Returns
/// the number moved. Returns `DeleteDefaultSamplingPreset` for Default or
/// `SamplingPresetNotFound` for a missing preset.
pub fn delete(db: &mut Database, id: Uuid) -> Result<usize> {
    db.delete_sampling_preset(id)
}

/// Looks up the sampling preset linked to `session_id`. Returns `SessionNotFound` for a missing
/// session.
pub fn for_session(db: &Database, session_id: &str) -> Result<SamplingPreset> {
    db.session_sampling_preset(session_id)
}

/// Assigns a preset to a session. Returns `SessionNotFound` or `SamplingPresetNotFound` if either
/// ID is missing.
pub fn set_for_session(db: &Database, session_id: &str, preset_id: Uuid) -> Result<()> {
    db.set_session_sampling_preset(session_id, preset_id)
}

/// Resolves a session's linked sampling, or Default for a new session. Applies the supplied
/// per-run overrides without persisting them. Returns a missing-session or database error.
pub fn resolve(
    db: &Database,
    session_id: Option<&str>,
    overrides: &SamplingOverrides,
) -> Result<SamplingParams> {
    let preset = match session_id {
        Some(id) => for_session(db, id)?,
        None => get(db, DEFAULT_SAMPLING_PRESET_ID)?,
    };
    Ok(preset.params.with_overrides(overrides))
}

#[cfg(test)]
mod tests {
    use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
    use adamantine_storage::db::Database;

    use super::*;

    #[test]
    fn a_copy_takes_the_first_free_copy_name() {
        assert_eq!(copy_name("Creative", &[]), "Creative copy");
        assert_eq!(
            copy_name("Creative", &["Creative copy", "Creative copy 2"]),
            "Creative copy 3"
        );
        assert_eq!(copy_name("Creative", &["Creative copy 2"]), "Creative copy");
        assert_eq!(copy_name("Creative", &["CREATIVE COPY"]), "Creative copy 2");
    }

    #[test]
    fn duplicating_as_a_copy_stores_the_parameters_under_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();

        let first = duplicate_as_copy(&db, DEFAULT_SAMPLING_PRESET_ID).unwrap();
        let second = duplicate_as_copy(&db, DEFAULT_SAMPLING_PRESET_ID).unwrap();

        assert_eq!(get(&db, first).unwrap().name, "Default copy");
        assert_eq!(get(&db, second).unwrap().name, "Default copy 2");
        assert_eq!(get(&db, second).unwrap().params, SamplingParams::default());
    }
}
