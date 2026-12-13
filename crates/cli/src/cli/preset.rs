//! `admc preset`: the presets stored in the database, and what the desktop app remembers about
//! them.
//!
//! Every command works through the same operations the desktop app's Library uses
//! (`preset_store` for instruct, context and reasoning presets, `sampling_presets` for sampling
//! ones), so each refusal is the app's. A preset is named by its exact name, including case.

use std::marker::PhantomData;
use std::path::Path;

use adamantine_app::export_file::{ExportFile, write_export};
use adamantine_app::import::{ImportKind, import_without_overwrite};
use adamantine_app::preset_store::{self, DeletedRestore, GlobalPreset, Origin};
use adamantine_app::sampling_presets::{self, SamplingDocument};
use adamantine_app::server_template;
use adamantine_app::settings::{self, Environment, SettingChange};
use adamantine_core::config::CliOverrides;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use anyhow::{Context, bail};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use uuid::Uuid;

use crate::cli::{PresetCommand, PresetKindArg};

/// Whether `command` only reads the database, so that it runs on a read-only open without the
/// writer lock. Such an open never upgrades the directory: `list`, `show` and `export` on one
/// that has not been upgraded fail with the schema error, as `admc search` does. `export` writes
/// a file but changes nothing stored, so it needs no lock.
pub(crate) fn is_read_only(command: &PresetCommand) -> bool {
    matches!(
        command,
        PresetCommand::List { .. } | PresetCommand::Show { .. } | PresetCommand::Export { .. }
    )
}

/// Runs `command` against `db`, which the caller opened for writing under the writer lock, or,
/// for a command [`is_read_only`] accepts, read-only.
pub(crate) async fn dispatch(command: &PresetCommand, db: &mut Database) -> anyhow::Result<()> {
    match command {
        PresetCommand::ForgetDismissals => {
            let forgotten = server_template::forget_dismissals(db)?;
            let noun = if forgotten == 1 {
                "suggestion"
            } else {
                "suggestions"
            };
            println!("Forgot {forgotten} dismissed template {noun}.");
        }
        PresetCommand::List { kind } => list(library(*kind).as_ref(), db)?,
        PresetCommand::Show { kind, name } => {
            let library = library(*kind);
            let id = resolve(library.as_ref(), db, name)?.id;
            println!("{}", library.json(db, id)?);
        }
        PresetCommand::Export { kind, name, path } => {
            export(library(*kind).as_ref(), db, name, path)?;
        }
        PresetCommand::Import { kind, path } => import(library(*kind).as_ref(), db, path)?,
        PresetCommand::Rename {
            kind,
            name,
            new_name,
        } => rename(library(*kind).as_ref(), db, name, new_name)?,
        PresetCommand::Duplicate { kind, name } => {
            duplicate(library(*kind).as_ref(), db, name)?;
        }
        PresetCommand::Delete { kind, name } => delete(library(*kind).as_ref(), db, name)?,
        PresetCommand::Restore {
            kind,
            name: Some(name),
            ..
        } => restore(
            global_library(*kind, NotGlobal::NoBuiltIns)?.as_ref(),
            db,
            name,
        )?,
        PresetCommand::Restore {
            kind, name: None, ..
        } => restore_deleted(global_library(*kind, NotGlobal::NoBuiltIns)?.as_ref(), db)?,
        PresetCommand::Edit { kind, name } => edit(library(*kind).as_ref(), db, name).await?,
        PresetCommand::Default { kind, name } => {
            let library = global_library(*kind, NotGlobal::NoSettingsDefault)?;
            set_default(library.as_ref(), db, name)?;
        }
    }
    Ok(())
}

/// A stored preset as `list` shows it.
struct Entry {
    id: Uuid,
    name: String,
    notes: Vec<&'static str>,
    /// Raw and Off, which are never edited, renamed or deleted.
    locked: bool,
}

/// No preset of the kind has the name that was given.
#[derive(Debug, Error)]
#[error("no {kind} preset is named {name:?}. Valid names:{}", .valid.iter().map(|name| format!("\n  {name}")).collect::<String>())]
struct UnknownPreset {
    kind: PresetKindArg,
    name: String,
    valid: Vec<String>,
}

/// One kind of preset, as the commands need it.
trait Library {
    /// The kind as the commands name it.
    fn kind(&self) -> PresetKindArg;
    /// Every preset of the kind, by name.
    fn entries(&self, db: &Database) -> anyhow::Result<Vec<Entry>>;
    /// The name preset `id` has now.
    fn name(&self, db: &Database, id: Uuid) -> anyhow::Result<String>;
    /// Preset `id` as the file `export` writes, apart from its final newline.
    fn export_file(&self, db: &Database, id: Uuid) -> anyhow::Result<ExportFile>;
    /// The JSON of [`Self::export_file`] as the text `show` prints and `edit` hands the editor.
    fn json(&self, db: &Database, id: Uuid) -> anyhow::Result<String> {
        Ok(String::from_utf8(self.export_file(db, id)?.contents)?)
    }
    /// The kind an import of a preset file of this kind is forced to.
    fn import_kind(&self) -> ImportKind;
    /// Replaces preset `id` with what `json` holds, through the app's save.
    fn save_json(&self, db: &Database, id: Uuid, json: &str) -> anyhow::Result<()>;
    fn rename(&self, db: &Database, id: Uuid, name: &str) -> anyhow::Result<()>;
    /// Stores a copy of preset `id` and returns its id.
    fn duplicate(&self, db: &Database, id: Uuid) -> anyhow::Result<Uuid>;
    /// Deletes preset `id` and returns how many sessions moved to the kind's default.
    fn delete(&self, db: &mut Database, id: Uuid) -> anyhow::Result<usize>;
}

/// An instruct, context or reasoning preset kind: one with built-ins to restore and a Settings
/// default.
trait GlobalLibrary: Library {
    /// Resets built-in preset `id` to the bundled copy and returns the name it has again.
    fn restore(&self, db: &Database, id: Uuid) -> anyhow::Result<String>;
    /// Stores every missing built-in again.
    fn restore_deleted(&self, db: &Database) -> anyhow::Result<DeletedRestore>;
    /// Makes preset `id` the Settings default.
    fn set_default(&self, id: Uuid) -> anyhow::Result<()>;
}

/// Why a command that only global preset kinds have was refused for sampling presets.
#[derive(Debug, Error)]
enum NotGlobal {
    #[error(
        "sampling presets have no built-ins to restore: restore applies to instruct, context and \
         reasoning presets"
    )]
    NoBuiltIns,
    #[error(
        "sampling presets have no Settings default: each session links to its own sampling preset"
    )]
    NoSettingsDefault,
}

fn library(kind: PresetKindArg) -> Box<dyn Library> {
    match kind {
        PresetKindArg::Sampling => Box::new(Sampling),
        PresetKindArg::Instruct => Box::new(Global::<InstructPreset>::new()),
        PresetKindArg::Context => Box::new(Global::<ContextPreset>::new()),
        PresetKindArg::Reasoning => Box::new(Global::<ReasoningPreset>::new()),
    }
}

/// The global preset kind `kind`. Errors with `refusal` for sampling presets.
fn global_library(
    kind: PresetKindArg,
    refusal: NotGlobal,
) -> Result<Box<dyn GlobalLibrary>, NotGlobal> {
    match kind {
        PresetKindArg::Sampling => Err(refusal),
        PresetKindArg::Instruct => Ok(Box::new(Global::<InstructPreset>::new())),
        PresetKindArg::Context => Ok(Box::new(Global::<ContextPreset>::new())),
        PresetKindArg::Reasoning => Ok(Box::new(Global::<ReasoningPreset>::new())),
    }
}

/// The preset named exactly `name`, or an error listing the valid names.
fn resolve(library: &dyn Library, db: &Database, name: &str) -> anyhow::Result<Entry> {
    let mut entries = library.entries(db)?;
    match entries.iter().position(|entry| entry.name == name) {
        Some(position) => Ok(entries.swap_remove(position)),
        None => Err(UnknownPreset {
            kind: library.kind(),
            name: name.to_owned(),
            valid: entries.into_iter().map(|entry| entry.name).collect(),
        }
        .into()),
    }
}

fn list(library: &dyn Library, db: &Database) -> anyhow::Result<()> {
    for entry in library.entries(db)? {
        if entry.notes.is_empty() {
            println!("{}", entry.name);
        } else {
            println!("{}  ({})", entry.name, entry.notes.join(", "));
        }
    }
    Ok(())
}

fn export(library: &dyn Library, db: &Database, name: &str, path: &Path) -> anyhow::Result<()> {
    let id = resolve(library, db, name)?.id;
    let mut file = library.export_file(db, id)?;
    file.contents.push(b'\n');
    write_export(path, &file.contents, file.mode)?;
    println!(
        "Exported the {} preset \"{name}\" to {}.",
        library.kind(),
        path.display()
    );
    Ok(())
}

fn import(library: &dyn Library, db: &Database, path: &Path) -> anyhow::Result<()> {
    for result in import_without_overwrite(db, path, Some(library.import_kind()))? {
        let stored = result
            .outcome
            .map_err(|error| anyhow::anyhow!("{}: {}", path.display(), error_chain(&error)))?;
        println!(
            "Imported the {} preset \"{}\".",
            library.kind(),
            stored.name()
        );
    }
    Ok(())
}

fn rename(library: &dyn Library, db: &Database, name: &str, new_name: &str) -> anyhow::Result<()> {
    let id = resolve(library, db, name)?.id;
    library.rename(db, id, new_name)?;
    println!(
        "Renamed the {} preset \"{name}\" to \"{}\".",
        library.kind(),
        library.name(db, id)?
    );
    Ok(())
}

fn duplicate(library: &dyn Library, db: &Database, name: &str) -> anyhow::Result<()> {
    let id = resolve(library, db, name)?.id;
    let copy = library.duplicate(db, id)?;
    println!(
        "Duplicated the {} preset \"{name}\" as \"{}\".",
        library.kind(),
        library.name(db, copy)?
    );
    Ok(())
}

fn delete(library: &dyn Library, db: &mut Database, name: &str) -> anyhow::Result<()> {
    let id = resolve(library, db, name)?.id;
    let moved = match library.delete(db, id)? {
        0 => String::new(),
        1 => " 1 session moved to Default.".to_owned(),
        moved => format!(" {moved} sessions moved to Default."),
    };
    println!("Deleted the {} preset \"{name}\".{moved}", library.kind());
    Ok(())
}

fn restore(library: &dyn GlobalLibrary, db: &Database, name: &str) -> anyhow::Result<()> {
    let id = resolve(library, db, name)?.id;
    println!(
        "Restored the {} preset \"{}\".",
        library.kind(),
        library.restore(db, id)?
    );
    Ok(())
}

fn restore_deleted(library: &dyn GlobalLibrary, db: &Database) -> anyhow::Result<()> {
    let DeletedRestore { restored, refused } = library.restore_deleted(db)?;
    for name in &restored {
        println!("Restored the {} preset \"{name}\".", library.kind());
    }
    if restored.is_empty() && refused.is_empty() {
        println!("No built-in {} presets are missing.", library.kind());
    }
    for refusal in &refused {
        eprintln!("{refusal}");
    }
    if !refused.is_empty() {
        let presets = if refused.len() == 1 {
            "preset was"
        } else {
            "presets were"
        };
        bail!(
            "{} built-in {} {presets} not restored",
            refused.len(),
            library.kind()
        );
    }
    Ok(())
}

async fn edit(library: &dyn Library, db: &Database, name: &str) -> anyhow::Result<()> {
    let entry = resolve(library, db, name)?;
    let id = entry.id;
    // The editor is not opened for a preset the save would refuse, so no edit is thrown away. The
    // save still refuses it: this check only spares the user the editor.
    if let (true, Some(kind)) = (entry.locked, library.kind().global()) {
        return Err(DbError::LockedPreset {
            kind,
            name: entry.name,
        }
        .into());
    }
    let json = library.json(db, id)?;
    crate::edit::edit_in_editor(&id.to_string(), &json, |edited| {
        library.save_json(db, id, edited)
    })
    .await?;
    println!(
        "Saved the {} preset \"{}\".",
        library.kind(),
        library.name(db, id)?
    );
    Ok(())
}

fn set_default(library: &dyn GlobalLibrary, db: &Database, name: &str) -> anyhow::Result<()> {
    let id = resolve(library, db, name)?.id;
    library.set_default(id)?;
    println!(
        "The {} preset \"{name}\" is now the Settings default.",
        library.kind()
    );
    Ok(())
}

/// The instruct, context or reasoning presets, which are global and have a Settings default.
struct Global<T>(PhantomData<T>);

impl<T> Global<T> {
    fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T: GlobalPreset + Serialize + DeserializeOwned> Library for Global<T> {
    fn kind(&self) -> PresetKindArg {
        T::KIND.into()
    }

    fn entries(&self, db: &Database) -> anyhow::Result<Vec<Entry>> {
        let config = adamantine_config::load()?;
        Ok(preset_store::list::<T>(db, &config)?
            .into_iter()
            .map(|entry| {
                let origin = match entry.origin {
                    Origin::Authored => None,
                    Origin::BuiltIn => Some("built-in"),
                    Origin::EditedBuiltIn => Some("edited built-in"),
                };
                let notes = [
                    entry.default.then_some("default"),
                    origin,
                    entry.locked.then_some("locked"),
                ];
                Entry {
                    id: entry.id,
                    name: entry.preset.name().to_owned(),
                    notes: notes.into_iter().flatten().collect(),
                    locked: entry.locked,
                }
            })
            .collect())
    }

    fn name(&self, db: &Database, id: Uuid) -> anyhow::Result<String> {
        Ok(db.get_preset::<T>(id)?.preset.name().to_owned())
    }

    fn export_file(&self, db: &Database, id: Uuid) -> anyhow::Result<ExportFile> {
        Ok(preset_store::export::<T>(db, id)?)
    }

    fn import_kind(&self) -> ImportKind {
        T::KIND.into()
    }

    fn save_json(&self, db: &Database, id: Uuid, json: &str) -> anyhow::Result<()> {
        let preset: T = serde_json::from_str(json)
            .with_context(|| format!("Invalid {} preset JSON", T::KIND))?;
        Ok(preset_store::save(db, id, &preset)?)
    }

    fn rename(&self, db: &Database, id: Uuid, name: &str) -> anyhow::Result<()> {
        Ok(db.rename_preset::<T>(id, name)?)
    }

    fn duplicate(&self, db: &Database, id: Uuid) -> anyhow::Result<Uuid> {
        Ok(preset_store::duplicate::<T>(db, id)?)
    }

    fn delete(&self, db: &mut Database, id: Uuid) -> anyhow::Result<usize> {
        preset_store::delete::<T>(db, &adamantine_config::config_path(), id)?;
        Ok(0)
    }
}

impl<T: GlobalPreset + Serialize + DeserializeOwned> GlobalLibrary for Global<T> {
    fn restore(&self, db: &Database, id: Uuid) -> anyhow::Result<String> {
        preset_store::restore::<T>(db, id)?;
        self.name(db, id)
    }

    fn restore_deleted(&self, db: &Database) -> anyhow::Result<DeletedRestore> {
        Ok(preset_store::restore_deleted::<T>(db)?)
    }

    fn set_default(&self, id: Uuid) -> anyhow::Result<()> {
        Ok(settings::write_settings(
            &adamantine_config::config_path(),
            &Environment::from_process(),
            &CliOverrides::default(),
            &[SettingChange::DefaultPreset(T::KIND, id)],
        )?)
    }
}

/// The sampling presets, which each session links to one of and which have no Settings default.
struct Sampling;

impl Library for Sampling {
    fn kind(&self) -> PresetKindArg {
        PresetKindArg::Sampling
    }

    fn entries(&self, db: &Database) -> anyhow::Result<Vec<Entry>> {
        Ok(sampling_presets::list(db)?
            .into_iter()
            .map(|preset| Entry {
                id: preset.id,
                name: preset.name,
                notes: if preset.id == DEFAULT_SAMPLING_PRESET_ID {
                    vec!["default"]
                } else {
                    Vec::new()
                },
                locked: false,
            })
            .collect())
    }

    fn name(&self, db: &Database, id: Uuid) -> anyhow::Result<String> {
        Ok(sampling_presets::get(db, id)?.name)
    }

    fn export_file(&self, db: &Database, id: Uuid) -> anyhow::Result<ExportFile> {
        Ok(sampling_presets::export(db, id)?)
    }

    fn import_kind(&self) -> ImportKind {
        ImportKind::Sampling
    }

    fn save_json(&self, db: &Database, id: Uuid, json: &str) -> anyhow::Result<()> {
        let document: SamplingDocument =
            serde_json::from_str(json).context("Invalid sampling preset JSON")?;
        Ok(sampling_presets::save(
            db,
            id,
            &document.name,
            &document.params,
        )?)
    }

    fn rename(&self, db: &Database, id: Uuid, name: &str) -> anyhow::Result<()> {
        Ok(sampling_presets::rename(db, id, name)?)
    }

    fn duplicate(&self, db: &Database, id: Uuid) -> anyhow::Result<Uuid> {
        Ok(sampling_presets::duplicate_as_copy(db, id)?)
    }

    fn delete(&self, db: &mut Database, id: Uuid) -> anyhow::Result<usize> {
        Ok(sampling_presets::delete(db, id)?)
    }
}
