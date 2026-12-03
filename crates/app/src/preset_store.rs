//! Operations on the stored instruct, context and reasoning presets, which the Library and
//! `admc preset` share. Each works the same for every kind; [`GlobalPreset`] says which Settings
//! default a kind has.

use std::path::Path;

use adamantine_config::ConfigError;
use adamantine_core::config::Config;
use adamantine_core::preset::{
    ContextPreset, InstructPreset, ReasoningPreset, Severity, Stored, blocks_save,
};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, PresetRow};
use adamantine_storage::error::Result;
use thiserror::Error;
use uuid::Uuid;

use crate::presets::PresetKind;
use crate::sampling_presets::first_free_copy_name;

/// A preset kind that is global (ADR-0029): Settings › Generation holds the one default every
/// session uses.
pub trait GlobalPreset: PresetRow + Clone + PartialEq {
    /// The Settings default of the kind.
    const PRESET_KIND: PresetKind;
}

impl GlobalPreset for InstructPreset {
    const PRESET_KIND: PresetKind = PresetKind::Instruct;
}

impl GlobalPreset for ContextPreset {
    const PRESET_KIND: PresetKind = PresetKind::Context;
}

impl GlobalPreset for ReasoningPreset {
    const PRESET_KIND: PresetKind = PresetKind::Reasoning;
}

/// Where a stored preset came from, as a built-in preset is a row with one of the fixed built-in
/// UUIDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Created, duplicated or imported by the user.
    Authored,
    /// A built-in whose name and content are as bundled.
    BuiltIn,
    /// A built-in whose name or content differs from the bundled copy.
    EditedBuiltIn,
}

/// A stored preset as the Library lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct PresetEntry<T> {
    pub id: Uuid,
    pub preset: T,
    pub origin: Origin,
    /// Whether it is the one Settings › Generation uses: the one `config.toml` names, or the
    /// kind's default when that names none that is stored.
    pub default: bool,
    /// Raw and Off: never edited, renamed or deleted.
    pub locked: bool,
}

/// Why a preset was not deleted.
#[derive(Debug, Error)]
pub enum PresetDeleteError {
    #[error(transparent)]
    Database(#[from] DbError),
    /// The preset was the Settings default, and `config.toml` could not be pointed at the kind's
    /// default, so the preset was kept.
    #[error("the Settings default could not be changed, so the preset was kept")]
    Config(#[source] ConfigError),
}

/// Why a preset was not saved.
#[derive(Debug, Error)]
pub enum PresetSaveError {
    #[error(transparent)]
    Database(#[from] DbError),
    /// The content has errors, so it would not work as written: every message the editor shows
    /// as an error.
    #[error("the {kind} preset cannot be saved until its errors are fixed: {}", .errors.join(" "))]
    Blocked {
        kind: &'static str,
        errors: Vec<String>,
    },
}

fn origin<T: GlobalPreset>(row: &Stored<T>, built_ins: &[Stored<T>]) -> Origin {
    match built_ins.iter().find(|built_in| built_in.id == row.id) {
        None => Origin::Authored,
        Some(built_in) if built_in.preset == row.preset => Origin::BuiltIn,
        Some(_) => Origin::EditedBuiltIn,
    }
}

/// The preset of `rows` that Settings uses under `config`.
fn in_use<T: GlobalPreset>(rows: &[Stored<T>], config: &Config) -> Uuid {
    T::PRESET_KIND
        .choice(config)
        .and_then(|choice| Uuid::parse_str(choice).ok())
        .filter(|id| rows.iter().any(|row| row.id == *id))
        .unwrap_or(T::DEFAULT_ID)
}

/// Every stored preset of kind `T`, ordered by name without regard to case, marked as `config`
/// and the bundled copies make them. Errors when the rows cannot be read.
pub fn list<T: GlobalPreset>(db: &Database, config: &Config) -> Result<Vec<PresetEntry<T>>> {
    let rows = db.list_presets::<T>()?;
    let built_ins = T::built_ins();
    let default = in_use(&rows, config);
    let mut entries: Vec<PresetEntry<T>> = rows
        .iter()
        .map(|row| PresetEntry {
            id: row.id,
            preset: row.preset.clone(),
            origin: origin(row, &built_ins),
            default: row.id == default,
            locked: T::LOCKED_ID == Some(row.id),
        })
        .collect();
    entries.sort_by_cached_key(|entry| folded_name(entry.preset.name()));
    Ok(entries)
}

/// The preset `id`. Errors with [`DbError::PresetNotFound`].
pub fn get<T: GlobalPreset>(db: &Database, id: Uuid) -> Result<Stored<T>> {
    db.get_preset(id)
}

/// Stores `preset` under a new UUID, its name trimmed, and returns the UUID. Errors with
/// [`DbError::BlankPresetName`] or [`DbError::PresetNameInUse`].
pub fn create<T: GlobalPreset>(db: &Database, preset: &T) -> Result<Uuid> {
    let id = Uuid::new_v4();
    db.insert_preset(id, preset)?;
    Ok(id)
}

/// Refuses `preset` when its diagnostics include one that blocks saving. [`save`] applies it, and
/// a caller that stores a new preset from an editor applies it before [`create`], which allows
/// such content so that an import can keep what it was given. Errors with
/// [`PresetSaveError::Blocked`].
pub fn ensure_savable<T: GlobalPreset>(preset: &T) -> std::result::Result<(), PresetSaveError> {
    let diagnostics = preset.diagnostics();
    if !blocks_save(&diagnostics) {
        return Ok(());
    }
    let errors = diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.message)
        .collect();
    Err(PresetSaveError::Blocked {
        kind: T::KIND,
        errors,
    })
}

/// Replaces the name and content of preset `id` together, or neither. Errors with
/// [`PresetSaveError::Blocked`] as [`ensure_savable`] does, or [`PresetSaveError::Database`]
/// holding [`DbError::LockedPreset`], [`DbError::BlankPresetName`], [`DbError::PresetNameInUse`]
/// or [`DbError::PresetNotFound`].
pub fn save<T: GlobalPreset>(
    db: &Database,
    id: Uuid,
    preset: &T,
) -> std::result::Result<(), PresetSaveError> {
    ensure_savable(preset)?;
    Ok(db.save_preset(id, preset)?)
}

/// Changes only the name of preset `id`. Errors with [`DbError::LockedPreset`],
/// [`DbError::BlankPresetName`], [`DbError::PresetNameInUse`] or [`DbError::PresetNotFound`].
pub fn rename<T: GlobalPreset>(db: &Database, id: Uuid, name: &str) -> Result<()> {
    db.rename_preset::<T>(id, name)
}

/// Stores a copy of preset `id` at once, under the first of "`name` copy", "`name` copy 2" and so
/// on that no preset of the kind has in any case, and returns its UUID. A copy of a locked preset
/// is an ordinary one. Errors with [`DbError::PresetNotFound`].
pub fn duplicate<T: GlobalPreset>(db: &Database, id: Uuid) -> Result<Uuid> {
    let mut copy = get::<T>(db, id)?.preset;
    let taken: Vec<String> = db
        .list_presets::<T>()?
        .iter()
        .map(|row| folded_name(row.preset.name()))
        .collect();
    let name = first_free_copy_name(copy.name(), |name| taken.contains(&folded_name(name)));
    copy.set_name(name);
    create(db, &copy)
}

/// Deletes preset `id`. When `config.toml` at `config_path` names it as the Settings default, the
/// file is pointed at the kind's default in the same operation: the preset is kept when the file
/// cannot be rewritten. A missing file is left missing. Errors with [`DbError::KeptPreset`] for
/// the kind's default and its locked preset, [`DbError::PresetNotFound`], or
/// [`PresetDeleteError::Config`].
pub fn delete<T: GlobalPreset>(
    db: &mut Database,
    config_path: &Path,
    id: Uuid,
) -> std::result::Result<(), PresetDeleteError> {
    let deleted = id.to_string();
    let fallback = T::DEFAULT_ID.to_string();
    db.delete_preset::<T, PresetDeleteError>(id, || {
        adamantine_config::rewrite_config(config_path, |document| {
            adamantine_config::replace_string(document, T::PRESET_KIND.setting(), |choice| {
                (choice == deleted).then(|| fallback.clone())
            })
        })
        .map_err(PresetDeleteError::Config)
    })
}
