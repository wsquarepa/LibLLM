//! Operations on the sampling preset library and per-session choice.

use std::path::Path;

use adamantine_core::crypto::DerivedKey;
use adamantine_core::sampling::{
    DEFAULT_SAMPLING_PRESET_ID, SamplingOverrides, SamplingParams, SamplingPreset,
};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

use crate::data_dir::is_not_a_database;

/// The Default preset as a process without the writer lock finds it.
#[derive(Debug, Clone, PartialEq)]
pub enum StoredDefault {
    Params(SamplingParams),
    /// No writer has migrated the database far enough to hold sampling presets.
    NotImported,
    /// The supplied key does not open the database.
    WrongKey,
}

/// Reads Default from the database at `database_path` without migrating or writing it. Returns a
/// database error if an existing database cannot be read, including an encrypted one read with no
/// key; a supplied key that does not open it is [`StoredDefault::WrongKey`].
pub fn read_stored_default(
    database_path: &Path,
    key: Option<&DerivedKey>,
) -> Result<StoredDefault> {
    match Database::open_read_only(database_path, key) {
        Ok(db) => Ok(StoredDefault::Params(
            get(&db, DEFAULT_SAMPLING_PRESET_ID)?.params,
        )),
        Err(DbError::SchemaOutdated { .. }) => Ok(StoredDefault::NotImported),
        Err(error) if key.is_some() && is_not_a_database(&error) => Ok(StoredDefault::WrongKey),
        Err(error) => Err(error),
    }
}

/// Lists sampling presets ordered by name. Returns a database error if the rows cannot be read.
pub fn list(db: &Database) -> Result<Vec<SamplingPreset>> {
    db.list_sampling_presets()
}

/// Loads the preset identified by `id`, or returns `SamplingPresetNotFound` if it is absent.
pub fn get(db: &Database, id: Uuid) -> Result<SamplingPreset> {
    db.get_sampling_preset(id)
}

/// Creates a preset under a new UUID. Returns `SamplingPresetNameInUse` for a duplicate exact
/// name, or `NonFiniteSamplingParameter` for a nonfinite value.
pub fn create(db: &Database, name: &str, params: &SamplingParams) -> Result<Uuid> {
    let id = Uuid::new_v4();
    db.insert_sampling_preset(id, name, params)?;
    Ok(id)
}

/// Changes only the name. Returns `SamplingPresetNotFound` for a missing ID or
/// `SamplingPresetNameInUse` when another preset has that exact name.
pub fn rename(db: &Database, id: Uuid, name: &str) -> Result<()> {
    db.rename_sampling_preset(id, name)
}

/// Replaces the parameters, keeping the preset's name and UUID. Returns `SamplingPresetNotFound`
/// for a missing ID or `NonFiniteSamplingParameter` for a nonfinite value.
pub fn update(db: &Database, id: Uuid, params: &SamplingParams) -> Result<()> {
    db.update_sampling_preset(id, params)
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
